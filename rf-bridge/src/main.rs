//! Art-Net to Pro Micro / nRF24L01+ bridge.
#[allow(dead_code)]
mod artnet;

use clap::Parser;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const FRAME_PERIOD: Duration = Duration::from_nanos(33_333_334);
const DATA: usize = 18;
const SYMBOL: usize = 29;
const PACKETS: usize = 20;

#[derive(Parser)]
#[command(about = "Broadcast four Art-Net universes over an nRF24L01+ USB transmitter")]
struct Args {
    /// USB CDC serial port, e.g. /dev/cu.usbmodem141301
    #[arg(long)]
    port: String,
    /// Local IPv4 address to listen on
    #[arg(long, default_value = "127.0.0.1")]
    bind: Ipv4Addr,
    /// Stop repeating a universe this many milliseconds after its last ArtDmx
    #[arg(long, default_value_t = 2500)]
    timeout_ms: u64,
}

#[derive(Clone)]
struct Universe {
    slots: [u8; 512],
    received: Option<Instant>,
}
impl Default for Universe {
    fn default() -> Self {
        Self {
            slots: [0; 512],
            received: None,
        }
    }
}

// RFC 5510 section 8: GF(256), polynomial x^8+x^4+x^3+x^2+1.
fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut result = 0;
    for _ in 0..8 {
        if b & 1 != 0 {
            result ^= a;
        }
        a = (a << 1) ^ if a & 0x80 != 0 { 0x1d } else { 0 };
        b >>= 1;
    }
    result
}

fn pow(mut a: u8, mut n: u16) -> u8 {
    let mut r = 1;
    while n != 0 {
        if n & 1 != 0 {
            r = mul(r, a);
        }
        a = mul(a, a);
        n >>= 1;
    }
    r
}

// Lagrange interpolation gives columns 18 and 19 of V(18,18)^-1 V(18,20).
fn coefficients() -> [[u8; DATA]; 2] {
    let mut c = [[0; DATA]; 2];
    for (r, row) in c.iter_mut().enumerate() {
        let y = pow(2, (DATA + r) as u16);
        for (i, coefficient) in row.iter_mut().enumerate() {
            let x = pow(2, i as u16);
            let (mut numerator, mut denominator) = (1, 1);
            for j in 0..DATA {
                if i != j {
                    let xj = pow(2, j as u16);
                    numerator = mul(numerator, y ^ xj);
                    denominator = mul(denominator, x ^ xj);
                }
            }
            *coefficient = mul(numerator, pow(denominator, 254));
        }
    }
    c
}

fn encode(universe: u8, seq: u8, slots: &[u8; 512], c: &[[u8; DATA]; 2]) -> [[u8; 32]; PACKETS] {
    let mut out = [[0; 32]; PACKETS];
    for (i, packet) in out.iter_mut().enumerate() {
        packet[..3].copy_from_slice(&[universe, seq, i as u8]);
    }
    for (i, &v) in slots.iter().enumerate() {
        out[i / SYMBOL][3 + i % SYMBOL] = v;
    }
    for r in 0..2 {
        for i in 0..DATA {
            for j in 0..SYMBOL {
                out[DATA + r][3 + j] ^= mul(c[r][i], out[i][3 + j]);
            }
        }
    }
    out
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    if args.timeout_ms == 0 {
        return Err("--timeout-ms must be positive".into());
    }
    let socket = UdpSocket::bind(SocketAddrV4::new(args.bind, artnet::ARTNET_PORT))?;
    let mut serial = serialport::new(&args.port, 115200)
        .timeout(Duration::from_secs(2))
        .open()?;
    serial.write_data_terminal_ready(true)?;
    // Arduino USB CDC may reset/re-enumerate on open. A successful handshake is
    // required before sending any binary data.
    serial.write_all(b"H")?;
    let mut reply = [0];
    serial.read_exact(&mut reply)?;
    if reply[0] != b'R' {
        return Err("transmitter did not initialize its radio".into());
    }
    eprintln!("Listening on {}:6454; transmitter {}", args.bind, args.port);

    let shared = Arc::new(Mutex::new(std::array::from_fn::<_, 4, _>(|_| {
        Universe::default()
    })));
    let incoming = Arc::clone(&shared);
    thread::spawn(move || {
        let mut buf = [0u8; 2048];
        loop {
            match socket.recv_from(&mut buf) {
                Ok((len, _)) => {
                    if let Some(artnet::Packet::Dmx {
                        port_address, data, ..
                    }) = artnet::parse(&buf[..len])
                    {
                        if port_address < 4 {
                            let mut universes = incoming.lock().unwrap();
                            let u = &mut universes[port_address as usize];
                            u.slots.fill(0);
                            u.slots[..data.len()].copy_from_slice(data);
                            u.received = Some(Instant::now());
                        }
                    }
                }
                Err(e) => {
                    eprintln!("Art-Net receive error: {e}");
                    break;
                }
            }
        }
    });

    let c = coefficients();
    let mut next = [Instant::now(); 4];
    let mut sequences = [0u8; 4];
    let mut cursor = 0;
    loop {
        let now = Instant::now();
        let mut selected = None;
        {
            let universes = shared.lock().unwrap();
            for offset in 0..4 {
                let i = (cursor + offset) % 4;
                if now >= next[i]
                    && universes[i].received.is_some_and(|t| {
                        now.duration_since(t) < Duration::from_millis(args.timeout_ms)
                    })
                {
                    selected = Some((i, universes[i].slots));
                    break;
                }
            }
        }
        if let Some((i, slots)) = selected {
            // Schedule from the actual send, not a backlog of missed deadlines.
            next[i] = Instant::now() + FRAME_PERIOD;
            cursor = (i + 1) % 4;
            let packets = encode(i as u8, sequences[i], &slots, &c);
            sequences[i] = sequences[i].wrapping_add(1);
            let mut command = [b'F'; 1 + PACKETS * 32];
            for (dest, packet) in command[1..].chunks_exact_mut(32).zip(&packets) {
                dest.copy_from_slice(packet);
            }
            serial.write_all(&command)?;
            serial.read_exact(&mut reply)?;
            let error = match reply[0] {
                b'K' => continue,
                b'T' => "transmitter timed out reading the USB burst",
                b'B' => "transmitter received an invalid burst",
                b'X' => "transmitter radio did not finish sending the burst",
                _ => "transmitter returned an unexpected USB response",
            };
            return Err(io::Error::other(error).into());
        } else {
            thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_repair_vector_and_padding() {
        let mut slots = [0; 512];
        slots[0] = 1;
        slots[29] = 0x80;
        let p = encode(2, 42, &slots, &coefficients());
        assert_eq!(&p[0][..3], &[2, 42, 0]);
        assert_eq!(p[18][3], 0x1a);
        assert_eq!(p[19][3], 0x58);
        assert!(p[17][22..].iter().all(|&b| b == 0));
    }

    #[test]
    fn recovers_every_two_packet_erasure() {
        let c = coefficients();
        let mut slots = [0; 512];
        for (i, b) in slots.iter_mut().enumerate() {
            *b = (i * 73 + 19) as u8;
        }
        let packets = encode(0, 7, &slots, &c);
        for a in 0..PACKETS {
            for b in a + 1..PACKETS {
                let missing: Vec<_> = (0..DATA).filter(|&i| i == a || i == b).collect();
                if missing.is_empty() {
                    continue;
                }
                let rows: Vec<_> = (0..2).filter(|r| DATA + r != a && DATA + r != b).collect();
                assert!(rows.len() >= missing.len());
                for col in 0..SYMBOL {
                    let mut rhs = [0u8; 2];
                    for (n, &r) in rows.iter().take(missing.len()).enumerate() {
                        rhs[n] = packets[DATA + r][3 + col];
                        for (i, packet) in packets.iter().enumerate().take(DATA) {
                            if !missing.contains(&i) {
                                rhs[n] ^= mul(c[r][i], packet[3 + col]);
                            }
                        }
                    }
                    if missing.len() == 1 {
                        let recovered = mul(rhs[0], pow(c[rows[0]][missing[0]], 254));
                        assert_eq!(recovered, packets[missing[0]][3 + col]);
                    } else {
                        let (x, y) = (missing[0], missing[1]);
                        let (aa, bb) = (c[rows[0]][x], c[rows[0]][y]);
                        let (cc, dd) = (c[rows[1]][x], c[rows[1]][y]);
                        let inverse = pow(mul(aa, dd) ^ mul(bb, cc), 254);
                        let rx = mul(mul(rhs[0], dd) ^ mul(bb, rhs[1]), inverse);
                        let ry = mul(mul(aa, rhs[1]) ^ mul(rhs[0], cc), inverse);
                        assert_eq!(rx, packets[x][3 + col], "lost {a}, {b}");
                        assert_eq!(ry, packets[y][3 + col], "lost {a}, {b}");
                    }
                }
            }
        }
    }
}

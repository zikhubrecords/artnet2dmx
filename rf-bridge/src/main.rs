//! Art-Net to Pro Micro / nRF24L01+ bridge.
mod artnet;
mod stats;

use clap::{Parser, ValueEnum};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::artnet::{NodeIdentity, Packet, POLL_REPLY_LEN};
use crate::stats::Stats;

const UNIVERSES: usize = 4;
const PORT_ADDRESSES: [Option<u16>; UNIVERSES] = [Some(0), Some(1), Some(2), Some(3)];
const FRAME_PERIOD: Duration = Duration::from_nanos(33_333_334);
const DATA: usize = 18;
const SYMBOL: usize = 29;
const PACKETS: usize = 20;

fn next_deadline(deadline: Instant, started: Instant) -> Instant {
    // Keep the cadence through normal wake-up jitter. After a stall or an
    // idle universe comes back, start a new cadence instead of catching up.
    if started.duration_since(deadline) >= FRAME_PERIOD / 2 {
        started + FRAME_PERIOD
    } else {
        deadline + FRAME_PERIOD
    }
}

#[derive(Parser)]
#[command(
    version,
    about = "Broadcast four Art-Net universes over an nRF24L01+ USB transmitter"
)]
struct Args {
    /// USB CDC serial port, e.g. /dev/cu.usbmodem141301
    #[arg(long)]
    port: String,
    /// Local IPv4 address to listen on; use 0.0.0.0 for LAN discovery broadcasts
    #[arg(long, default_value = "127.0.0.1")]
    bind: Ipv4Addr,
    /// Stop repeating a universe this many milliseconds after its last ArtDmx
    #[arg(long, default_value_t = 2500)]
    timeout_ms: u64,
    /// Seconds between statistics lines
    #[arg(short, long, default_value_t = 5, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    stats_interval: u64,
    #[arg(long, value_enum, default_value_t = LogLevel::Info)]
    log_level: LogLevel,
}

#[derive(Clone, Copy, ValueEnum)]
enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl From<LogLevel> for log::LevelFilter {
    fn from(level: LogLevel) -> Self {
        match level {
            LogLevel::Error => Self::Error,
            LogLevel::Warn => Self::Warn,
            LogLevel::Info => Self::Info,
            LogLevel::Debug => Self::Debug,
            LogLevel::Trace => Self::Trace,
        }
    }
}

#[derive(Clone)]
struct Universe {
    slots: [u8; 512],
    received: Option<Instant>,
    sent: Option<Instant>,
}
impl Default for Universe {
    fn default() -> Self {
        Self {
            slots: [0; 512],
            received: None,
            sent: None,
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

fn reply_to_poll(
    socket: &UdpSocket,
    controller: Ipv4Addr,
    transmitting: [bool; UNIVERSES],
    report_count: u16,
) -> io::Result<()> {
    let destination = SocketAddrV4::new(controller, artnet::ARTNET_PORT);
    let SocketAddr::V4(mut local) = socket.local_addr()? else {
        return Err(io::Error::other("Art-Net socket is not IPv4"));
    };
    if local.ip().is_unspecified() {
        // Ask the kernel which local address reaches this controller. UDP
        // connect here only selects the route; it sends no datagram.
        let probe = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        probe.connect(destination)?;
        let SocketAddr::V4(routed) = probe.local_addr()? else {
            return Err(io::Error::other("Art-Net route is not IPv4"));
        };
        local = routed;
    }

    let mut reply = [0; POLL_REPLY_LEN];
    artnet::build_poll_reply(
        &mut reply,
        &NodeIdentity {
            ip: *local.ip(),
            mac: [0; 6],
            short_name: "artnet2dmx RF",
            long_name: concat!("artnet2dmx RF ", env!("CARGO_PKG_VERSION")),
            node_report: &format!("#0001 [{report_count:04}] RF transmitter ready"),
            port_addresses: PORT_ADDRESSES,
            transmitting,
        },
    );
    socket.send_to(&reply, destination)?;
    Ok(())
}

fn bind_artnet(address: SocketAddrV4) -> io::Result<UdpSocket> {
    #[cfg(target_os = "macos")]
    if !address.ip().is_unspecified() {
        use socket2::{Domain, Protocol, Socket, Type};

        // QLC+ listens on a wildcard socket. Share the port on a specific
        // local IP so the kernel delivers matching unicast to this bridge.
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        socket.bind(&address.into())?;
        return Ok(socket.into());
    }

    UdpSocket::bind(address)
}

fn main() {
    let args = Args::parse();
    env_logger::Builder::new()
        .filter_level(args.log_level.into())
        .format_timestamp_secs()
        .init();
    if let Err(error) = run(args) {
        log::error!("{}", error);
        std::process::exit(1);
    }
}

fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    if args.timeout_ms == 0 {
        return Err("--timeout-ms must be positive".into());
    }
    let timeout = Duration::from_millis(args.timeout_ms);
    let address = SocketAddrV4::new(args.bind, artnet::ARTNET_PORT);
    let socket = bind_artnet(address)
        .map_err(|error| io::Error::other(format!("cannot listen on {address}: {error}")))?;
    log::info!("listening on {}, ArtDmx and ArtPoll", address);
    log::debug!("opening USB transmitter {}", args.port);
    let mut serial = serialport::new(&args.port, 115200)
        .timeout(Duration::from_secs(2))
        .open()
        .map_err(|error| io::Error::other(format!("cannot open {}: {error}", args.port)))?;
    serial.write_data_terminal_ready(true)?;
    // Arduino USB CDC may reset/re-enumerate on open. A successful handshake is
    // required before sending any binary data.
    let mut reply = [0];
    serial
        .write_all(b"H")
        .and_then(|_| serial.read_exact(&mut reply))
        .map_err(|error| {
            io::Error::other(format!("USB handshake on {} failed: {error}", args.port))
        })?;
    match reply[0] {
        b'R' => {}
        b'E' => {
            return Err(format!("transmitter on {} did not initialize its radio", args.port).into())
        }
        response => {
            return Err(format!(
                "unexpected USB handshake response 0x{response:02x} on {}",
                args.port
            )
            .into())
        }
    }
    log::info!("USB transmitter {} ready", args.port);
    log::info!(
        "{} output(s) at 30 Hz ({:.1} ms/frame), timeout {} ms",
        UNIVERSES,
        FRAME_PERIOD.as_secs_f64() * 1000.0,
        timeout.as_millis()
    );

    let stats = Arc::new(Stats::default());
    let interval_stats = Arc::clone(&stats);
    let interval = Duration::from_secs(args.stats_interval);
    thread::Builder::new()
        .name("stats".into())
        .spawn(move || loop {
            thread::sleep(interval);
            interval_stats.report();
        })?;

    let shared = Arc::new(Mutex::new(std::array::from_fn::<_, UNIVERSES, _>(|_| {
        Universe::default()
    })));
    let incoming = Arc::clone(&shared);
    let input_stats = Arc::clone(&stats);
    thread::Builder::new()
        .name("artnet-rx".into())
        .spawn(move || {
            let mut buf = [0u8; artnet::MAX_PACKET_LEN];
            let mut previous_sequences = [0; UNIVERSES];
            let mut report_count = 0;
            loop {
                let (len, source) = match socket.recv_from(&mut buf) {
                    Ok(packet) => packet,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        log::error!("socket receive failed: {}", error);
                        break;
                    }
                };
                match artnet::parse(&buf[..len]) {
                    Some(Packet::Dmx {
                        port_address,
                        sequence,
                        data,
                    }) => {
                        input_stats.dmx.fetch_add(1, Relaxed);
                        let index = usize::from(port_address);
                        if index >= UNIVERSES {
                            input_stats.ignored.fetch_add(1, Relaxed);
                            continue;
                        }

                        let now = Instant::now();
                        let mut universes = incoming.lock().unwrap();
                        let universe = &mut universes[index];
                        let was_active = universe
                            .received
                            .is_some_and(|t| now.duration_since(t) < timeout);
                        universe.slots.fill(0);
                        universe.slots[..data.len()].copy_from_slice(data);
                        universe.received = Some(now);
                        drop(universes);

                        if was_active {
                            if artnet::is_out_of_order(previous_sequences[index], sequence) {
                                input_stats.seq_err.fetch_add(1, Relaxed);
                            }
                        } else {
                            log::debug!("ArtDmx universe {} active from {}", port_address, source);
                        }
                        previous_sequences[index] = sequence;
                    }
                    Some(Packet::Poll { target }) => {
                        input_stats.poll.fetch_add(1, Relaxed);
                        if target.is_some_and(|range| {
                            !PORT_ADDRESSES
                                .iter()
                                .flatten()
                                .any(|port| range.contains(port))
                        }) {
                            continue;
                        }

                        let SocketAddr::V4(controller) = source else {
                            continue;
                        };
                        let now = Instant::now();
                        let transmitting = {
                            let universes = incoming.lock().unwrap();
                            std::array::from_fn(|i| {
                                let output = &universes[i];
                                output.sent.is_some_and(|t| now.duration_since(t) < timeout)
                                    && output
                                        .received
                                        .is_some_and(|t| now.duration_since(t) < timeout)
                            })
                        };
                        match reply_to_poll(&socket, *controller.ip(), transmitting, report_count) {
                            Ok(()) => {
                                report_count = (report_count + 1) % 10_000;
                                log::debug!("sent ArtPollReply to {}", controller.ip());
                            }
                            Err(error) => {
                                log::warn!(
                                    "cannot send ArtPollReply to {}: {}",
                                    controller.ip(),
                                    error
                                );
                            }
                        }
                    }
                    Some(Packet::Ignored) => {
                        input_stats.ignored.fetch_add(1, Relaxed);
                    }
                    None => {
                        input_stats.malformed.fetch_add(1, Relaxed);
                    }
                }
            }
        })?;

    let c = coefficients();
    let mut next = [Instant::now(); UNIVERSES];
    let mut sequences = [0u8; UNIVERSES];
    let mut cursor = 0;
    loop {
        let now = Instant::now();
        let mut selected = None;
        {
            let universes = shared.lock().unwrap();
            for offset in 0..UNIVERSES {
                let i = (cursor + offset) % UNIVERSES;
                if now >= next[i]
                    && universes[i]
                        .received
                        .is_some_and(|t| now.duration_since(t) < timeout)
                {
                    selected = Some((i, universes[i].slots));
                    break;
                }
            }
        }
        if let Some((i, slots)) = selected {
            let started = Instant::now();
            next[i] = next_deadline(next[i], started);
            cursor = (i + 1) % UNIVERSES;
            let sequence = sequences[i];
            let packets = encode(i as u8, sequence, &slots, &c);
            sequences[i] = sequence.wrapping_add(1);
            let mut command = [b'F'; 1 + PACKETS * 32];
            for (dest, packet) in command[1..].chunks_exact_mut(32).zip(&packets) {
                dest.copy_from_slice(packet);
            }
            let result = serial
                .write_all(&command)
                .and_then(|_| serial.read_exact(&mut reply))
                .and_then(|_| match reply[0] {
                    b'K' => Ok(()),
                    b'T' => Err(io::Error::other(
                        "transmitter timed out reading the USB burst",
                    )),
                    b'B' => Err(io::Error::other("transmitter received an invalid burst")),
                    b'X' => Err(io::Error::other(
                        "transmitter radio did not finish sending the burst",
                    )),
                    response => Err(io::Error::other(format!(
                        "unexpected USB response 0x{response:02x}"
                    ))),
                });
            if let Err(error) = result {
                stats.tx_err.fetch_add(1, Relaxed);
                stats.report();
                return Err(io::Error::other(format!("universe {i}: {error}")).into());
            }
            shared.lock().unwrap()[i].sent = Some(Instant::now());
            stats.frames[i].fetch_add(1, Relaxed);
            log::trace!(
                "universe {} sequence {}: transmitter confirmed burst in {:.2} ms",
                i,
                sequence,
                started.elapsed().as_secs_f64() * 1000.0
            );
        } else {
            thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn loopback_artnet_receives_unicast_alongside_a_dual_stack_wildcard_listener() {
        use socket2::{Domain, Protocol, Socket, Type};
        use std::net::{Ipv6Addr, SocketAddrV6};

        let console = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)).unwrap();
        console.set_only_v6(false).unwrap();
        console.set_reuse_address(true).unwrap();
        console
            .bind(&SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, 0, 0, 0).into())
            .unwrap();
        let console = UdpSocket::from(console);
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, console.local_addr().unwrap().port());
        let bridge = bind_artnet(address).unwrap();
        bridge
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();

        let destination = SocketAddrV6::new(address.ip().to_ipv6_mapped(), address.port(), 0, 0);
        console.send_to(artnet::ARTNET_ID, destination).unwrap();
        let mut bytes = [0; 8];
        let (len, _) = bridge.recv_from(&mut bytes).unwrap();
        assert_eq!(&bytes[..len], artnet::ARTNET_ID);
    }

    #[test]
    fn refresh_cadence_keeps_its_phase_through_small_delays_and_resets_after_stalls() {
        let deadline = Instant::now();
        let slightly_late = deadline + Duration::from_millis(1);
        assert_eq!(
            next_deadline(deadline, slightly_late),
            deadline + FRAME_PERIOD
        );
        let after_stall = deadline + Duration::from_secs(1);
        assert_eq!(
            next_deadline(deadline, after_stall),
            after_stall + FRAME_PERIOD
        );
    }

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

use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::thread;
use std::time::{Duration, Instant};

const ARTNET_PORT: u16 = 6454;
const UNIVERSES: [u8; 2] = [0, 1];
const FPS: u64 = 30;
const SCENE_FRAMES: u64 = 10 * FPS;
const STROBE_BPM: u64 = 225;
const STROBE_ON_MS: u64 = 100;
const NANOS_PER_SECOND: u64 = 1_000_000_000;

const DMX_SLOTS: usize = 512;
const ARTDMX_HEADER: usize = 18;
const SUB_UNI: usize = 14;

fn hue_rgb(frame: u64) -> [u8; 3] {
    let phase = frame * 6;
    let rising = ((phase % SCENE_FRAMES) * 255 / SCENE_FRAMES) as u8;
    let falling = 255 - rising;
    match phase / SCENE_FRAMES {
        0 => [255, rising, 0],
        1 => [falling, 255, 0],
        2 => [0, 255, rising],
        3 => [0, falling, 255],
        4 => [rising, 0, 255],
        _ => [255, 0, falling],
    }
}

fn art_dmx(frame: u64, sequence: u8) -> [u8; ARTDMX_HEADER + DMX_SLOTS] {
    let mut packet = [0; ARTDMX_HEADER + DMX_SLOTS];
    packet[..8].copy_from_slice(b"Art-Net\0");
    packet[8..10].copy_from_slice(&0x5000u16.to_le_bytes()); // OpDmx
    packet[10..12].copy_from_slice(&14u16.to_be_bytes()); // Protocol version
    packet[12] = sequence;
    packet[16..18].copy_from_slice(&(DMX_SLOTS as u16).to_be_bytes());

    let slots = &mut packet[ARTDMX_HEADER..];
    slots[0] = 255; // Channel 1: master dimmer
    let cycle_frame = frame % (2 * SCENE_FRAMES);
    if cycle_frame < SCENE_FRAMES {
        slots[1..4].copy_from_slice(&hue_rgb(cycle_frame));
    } else {
        // Keep the beat phase without rounding the interval to whole frames.
        let beat = 60 * FPS;
        let phase = ((cycle_frame - SCENE_FRAMES) * STROBE_BPM) % beat;
        if phase * 1000 < STROBE_BPM * FPS * STROBE_ON_MS {
            slots[4] = 255; // Channel 5: white; RGB is zero for this whole scene.
        }
    }
    packet
}

fn main() -> io::Result<()> {
    let mut destination_ip = None;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "Usage: demo-rf [--steady] [destination-ipv4]\n\
                     Default destination: 127.0.0.1\n\
                     --steady  Use {STROBE_BPM} BPM (eight frames per beat, the default)"
                );
                return Ok(());
            }
            "--steady" => {} // Accept existing commands that select the steady mode.
            ip if destination_ip.is_none() => {
                destination_ip = Some(ip.parse::<Ipv4Addr>().map_err(|error| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("invalid destination IPv4 address {ip}: {error}"),
                    )
                })?);
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected one destination IPv4 address",
                ));
            }
        }
    }
    let destination = SocketAddrV4::new(destination_ip.unwrap_or(Ipv4Addr::LOCALHOST), ARTNET_PORT);
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    eprintln!(
        "Sending ArtDmx to {destination}, universes {} and {} at {FPS} Hz. \
         10 s hue wheel / 10 s white strobe at {STROBE_BPM} BPM. Ctrl+C to stop.",
        UNIVERSES[0], UNIVERSES[1]
    );

    let started = Instant::now();
    let mut sequence = 1u8;
    loop {
        let elapsed = started.elapsed();
        let frame =
            elapsed.as_secs() * FPS + u64::from(elapsed.subsec_nanos()) * FPS / NANOS_PER_SECOND;
        let mut packet = art_dmx(frame, sequence);
        for universe in UNIVERSES {
            packet[SUB_UNI] = universe;
            socket.send_to(&packet, destination)?;
        }
        sequence = if sequence == u8::MAX { 1 } else { sequence + 1 };

        // Schedule against the original clock so jitter doesn't accumulate.
        // If delayed, the next iteration sends the latest look, not a backlog.
        let next = frame + 1;
        let nanos = (next % FPS * NANOS_PER_SECOND).div_ceil(FPS) as u32;
        let deadline = Duration::new(next / FPS, nanos);
        thread::sleep(deadline.saturating_sub(started.elapsed()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hue_wheel_visits_all_six_colors_and_loops() {
        let colors = [
            [255, 0, 0],
            [255, 255, 0],
            [0, 255, 0],
            [0, 255, 255],
            [0, 0, 255],
            [255, 0, 255],
        ];
        for (i, color) in colors.iter().enumerate() {
            let frame = i as u64 * SCENE_FRAMES / 6;
            let packet = art_dmx(frame, 42);
            assert_eq!(&packet[..18], b"Art-Net\0\0\x50\0\x0e\x2a\0\0\0\x02\0");
            let slots = &packet[ARTDMX_HEADER..];
            assert_eq!(slots[0], 255);
            assert_eq!(&slots[1..4], color);
            assert_eq!(slots[4..], [0; DMX_SLOTS - 4]);
        }
        assert_eq!(art_dmx(2 * SCENE_FRAMES, 1), art_dmx(0, 1));
    }

    #[test]
    fn strobe_flashes_only_white_for_three_frames_every_eight_frames() {
        for offset in 0..SCENE_FRAMES {
            let packet = art_dmx(SCENE_FRAMES + offset, 1);
            let slots = &packet[ARTDMX_HEADER..];
            assert_eq!(slots[..4], [255, 0, 0, 0]);
            assert_eq!(slots[4], if offset % 8 < 3 { 255 } else { 0 });
            assert_eq!(slots[5..], [0; DMX_SLOTS - 5]);
        }
    }
}

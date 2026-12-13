use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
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
const PIXELS: usize = 16;
const CHASE_SLOTS: usize = PIXELS * 4;
const FRAMES_PER_PIXEL: u64 = 5;
const CHASE_FRAMES: u64 = 3 * PIXELS as u64 * FRAMES_PER_PIXEL;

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

fn packet<const N: usize>(sequence: u8) -> [u8; N] {
    let mut packet = [0; N];
    packet[..8].copy_from_slice(b"Art-Net\0");
    packet[8..10].copy_from_slice(&0x5000u16.to_le_bytes()); // OpDmx
    packet[10..12].copy_from_slice(&14u16.to_be_bytes()); // Protocol version
    packet[12] = sequence;
    packet[16..18].copy_from_slice(&((N - ARTDMX_HEADER) as u16).to_be_bytes());
    packet
}

fn strobe_on(frame: u64) -> bool {
    let phase = (frame * STROBE_BPM) % (60 * FPS);
    phase * 1000 < STROBE_BPM * FPS * STROBE_ON_MS
}

fn ring_blackout(sequence: u8) -> [u8; ARTDMX_HEADER + CHASE_SLOTS] {
    let mut packet = packet::<{ ARTDMX_HEADER + CHASE_SLOTS }>(sequence);
    packet[SUB_UNI] = 3;
    packet
}

fn chase(frame: u64, sequence: u8) -> [u8; ARTDMX_HEADER + CHASE_SLOTS] {
    let mut packet = ring_blackout(sequence);
    let frame = frame % (CHASE_FRAMES + SCENE_FRAMES);
    if frame < CHASE_FRAMES {
        let step = (frame / FRAMES_PER_PIXEL) as usize;
        let offset = ARTDMX_HEADER + (step % PIXELS) * 4;
        packet[offset] = 128;
        packet[offset + 1 + step / PIXELS] = 255;
    } else if strobe_on(frame - CHASE_FRAMES) {
        packet[ARTDMX_HEADER..].fill(255); // All 16 dimmers and RGB channels.
    }
    packet
}

fn art_dmx(frame: u64, sequence: u8) -> [u8; ARTDMX_HEADER + DMX_SLOTS] {
    let mut packet = packet::<{ ARTDMX_HEADER + DMX_SLOTS }>(sequence);
    let slots = &mut packet[ARTDMX_HEADER..];
    slots[0] = 255; // Channel 1: master dimmer
    let cycle_frame = frame % (2 * SCENE_FRAMES);
    if cycle_frame < SCENE_FRAMES {
        slots[1..4].copy_from_slice(&hue_rgb(cycle_frame));
    } else if strobe_on(cycle_frame - SCENE_FRAMES) {
        slots[4] = 255; // Channel 5: white; RGB is zero for this whole scene.
    }
    packet
}

fn main() -> io::Result<()> {
    let mut destination_ip = None;
    let mut chase_mode = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "Usage: demo-rf [--chase] [destination-ipv4]\n\
                     --chase  Loop the RGB chase and white strobe on universe 3.\n\
                     Default destination: 127.0.0.1"
                );
                return Ok(());
            }
            "--chase" => chase_mode = true,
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
    let stop = Arc::new(AtomicBool::new(false));
    if chase_mode {
        #[cfg(unix)]
        signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop))?;
        eprintln!(
            "Sending ArtDmx to {destination}, universe 3 at {FPS} Hz. \
             8 s RGB chase / 10 s white strobe at {STROBE_BPM} BPM. Ctrl+C to stop."
        );
    } else {
        eprintln!(
            "Sending ArtDmx to {destination}, universes {} and {} at {FPS} Hz. \
             10 s hue wheel / 10 s white strobe at {STROBE_BPM} BPM. Ctrl+C to stop.",
            UNIVERSES[0], UNIVERSES[1]
        );
    }

    let started = Instant::now();
    let mut sequence = 1u8;
    let mut blackouts = 0;
    loop {
        let elapsed = started.elapsed();
        let frame =
            elapsed.as_secs() * FPS + u64::from(elapsed.subsec_nanos()) * FPS / NANOS_PER_SECOND;
        if chase_mode {
            if stop.load(Ordering::Relaxed) {
                socket.send_to(&ring_blackout(sequence), destination)?;
                blackouts += 1;
                if blackouts == 3 {
                    return Ok(());
                }
            } else {
                socket.send_to(&chase(frame, sequence), destination)?;
            }
        } else {
            let mut packet = art_dmx(frame, sequence);
            for universe in UNIVERSES {
                packet[SUB_UNI] = universe;
                socket.send_to(&packet, destination)?;
            }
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
    fn chase_visits_every_pixel_then_strobes_the_whole_ring_and_loops() {
        for frame in 0..540 {
            let packet = chase(frame, 42);
            assert_eq!(&packet[12..18], &[42, 0, 3, 0, 0, 64]);
            let mut expected = [0; 64];
            if frame < 240 {
                let offset = (frame as usize % 80) / 5 * 4;
                expected[offset] = 128;
                expected[offset + 1 + frame as usize / 80] = 255;
            } else if (frame - 240) % 8 < 3 {
                expected.fill(255);
            }
            assert_eq!(&packet[ARTDMX_HEADER..], expected);
        }
        assert_eq!(chase(540, 42), chase(0, 42));
    }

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

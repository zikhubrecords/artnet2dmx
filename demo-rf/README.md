# RF lighting demo

Start the [RF bridge](../rf-bridge/README.md) on its default address, then
run this from the repository root:

```sh
cargo run --release --manifest-path demo-rf/Cargo.toml
```

For a Raspberry Pi running [`artnet2dmx` with RF enabled](../README.md#raspberry-pi-rf-output),
pass its LAN IPv4 address to send Art-Net directly to it:

```sh
cargo run --release --manifest-path demo-rf/Cargo.toml -- 192.168.1.79
```

Replace the example address with the Pi's current address.

## LilyPad chase

Use `--chase` for the [16-pixel LilyPad ring](../rf-Lily/README.md).
Start the bridge and disable other outputs on universe 3. Run:

```sh
cargo run --release --manifest-path demo-rf/Cargo.toml -- --chase
```

To send to a Pi, append its IPv4 address and configure RF output 3 for
Art-Net port-address 3. The chase sends only universe 3, channels 1–64.
Each pixel lights for five frames at 30 Hz with dimmer 128. After one
red, one green, and one blue lap (eight seconds total), all 16 pixels
flash white together at 225 BPM for ten seconds. Each flash sets all
64 channels to 255 for 100 ms. The cycle repeats until you press Ctrl+C.
On macOS and Linux, Ctrl+C sends three blackout frames before exit.

## Default hue and strobe loop

The 225 BPM strobe uses three white frames and five dark frames per beat at
30 Hz. To remove Wi-Fi from the timing test, run the demo on the Pi:

```sh
~/demo-rf
```

Set one receiver to Art-Net port-address **0**, the other to **1**, and set
both PAR fixtures to DMX start address **1** in 8-channel mode. If QLC+ is
open, disable its output on these universes so it doesn't mix with the demo.

The demo sends 512 slots per universe at **30 updates/s** to UDP port 6454
(`127.0.0.1` by default). It sends the same slots and sequence number to
universes 0 and 1 back-to-back. Every 20 seconds it repeats this cycle:

| Time | Pattern | Channels |
|---|---|---|
| 0–10 s | One full hue rotation | Master dimmer (1) at 255, RGB (2–4) animates, white (5) at 0 |
| 10–20 s | White strobe at 225 BPM (3.75 Hz) | Master dimmer (1) stays at 255, RGB (2–4) stays at 0, white (5) pulses to 255 for 100 ms per beat |

Channels 6–512 are always zero. Stop with **Ctrl+C**. This stops sending
Art-Net; it does not send a blackout. The RF receiver holds its last look
after signal loss.

## What to measure

- **Range:** Keep one receiver close as a reference and move the other
  away. Compare `repaired` and `lost` over equal intervals using the
  [receiver's USB diagnostics](../rf-receiver/README.md#usb-verification).
  Repairs indicate RF loss that was corrected; `lost` counts updates that
  did not reach the DMX output.
- **Synchronization:** Film both PARs in the same 240 fps shot and count
  video frames between their white pulse onsets (about 4.2 ms per video
  frame). The Art-Net updates share a clock; RF bursts and the receivers'
  DMX output clocks are independent.

Art-Net™ Designed by and Copyright Artistic Licence.

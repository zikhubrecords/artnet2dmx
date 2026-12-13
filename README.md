# artnet2dmx

`artnet2dmx` receives Art-Net on UDP port `6454`. It sends wired DMX512 through an FTDI FT4232H.
It can also send DMX frames over an nRF24L01+ radio.

## Reference Raspberry Pi installation

| Item | Value |
|---|---|
| Hardware | Raspberry Pi 3 Model B Rev 1.2 |
| Operating system | Debian 13 (trixie), 64-bit ARM (`aarch64`) |
| Network | Wi-Fi on `wlan0` |
| Art-Net listener | `0.0.0.0:6454` |
| Art-Net discovery | Advertises the Pi's IPv4 address and sends replies to the subnet broadcast address |
| Installed binary | `/usr/local/bin/artnet2dmx`, version `0.3.0`, with FTDI and RF support |
| Config file | `/etc/artnet2dmx/config.yaml` |
| Service | `artnet2dmx.service`, starts at boot under the configured service account |
| Effective CPU affinity | Cores 2 and 3 |

| Art-Net universe | Wired DMX port | RF receiver selection |
|---|---|---|
| 0 | A | 0 (red) |
| 1 | B | 1 (green) |
| 2 | C | None |
| 3 | D | None |

Wired ports send 30 frames per second. They continue to send the last frame when Art-Net input stops.
The Pi sends RF updates at 30 Hz for each active mapping. It stops sending RF after 2.5 seconds without ArtDmx for that mapping.
The RF receiver continues to send its last complete DMX frame.

## Run the demo

1. Select RF output **0** or **1** on the receiver.
2. Set the PAR fixture to DMX start address **1** in **8-channel mode**.
3. Replace `192.0.2.10` with the Pi's LAN IPv4 address.
4. Run this command on the Mac from the repository root:

   ```sh
   cargo run --release --manifest-path demo-rf/Cargo.toml -- 192.0.2.10
   ```

5. Press **Ctrl+C** to stop the demo.

By default, the demo sends universes 0 and 1 to the Pi. The Pi forwards them to wired ports A and B and to RF outputs 0 and 1.
The demo alternates 10 seconds of RGB color changes with 10 seconds of white pulses at 225 BPM.
The default loop does not send a blackout when it stops. See the [demo instructions](demo-rf/README.md) for range and timing tests.
Use [`--chase`](demo-rf/README.md#lilypad-chase) to test a LilyPad ring on universe 3 instead.

## Check the service

Replace `pi-user` and `pi-host` with your SSH username and the Pi's hostname or IPv4 address.
Connect to the Pi:

```sh
ssh -4 pi-user@pi-host
```

Run these commands on the Pi:

```sh
/usr/local/bin/artnet2dmx --version
systemctl status artnet2dmx.service
systemctl show artnet2dmx.service -p CPUAffinity
journalctl -u artnet2dmx.service -f
```

The service logs statistics every 15 seconds. During the demo, read these fields:

| Log field | What to check |
|---|---|
| `dmx` | If this stays at zero, check the demo destination and the Pi's Wi-Fi address. |
| `frames[A=… B=… C=… D=…]` | Each wired port sends about 450 frames per interval. |
| `rf_frames[0=… 1=…]` | Each active RF output sends about 450 updates per interval. |
| `rf_tx_err` | Zero means the Pi radio reported no errors when it sent frames. |

The Pi's counters describe its own radio. Use the [receiver USB diagnostics](rf-receiver/README.md#usb-verification) to check complete, repaired, and lost frames.
During valid reception, the receiver LED breathes red on output 0 or green on output 1.
If the LED breathes and the fixture stays dark, check the DMX connection. Check the fixture address and mode.

### RF test results

The 0.3.0 acceptance test used `demo-rf` over Wi-Fi with both RF outputs active on channel 90.
One receiver measured each universe for two minutes in turn. All sampled frame checksums matched the demo.

| Universe | Complete frames | Repaired frames | Lost frames |
|---|---:|---:|---:|
| 0 | 3,600 | 0 | 0 |
| 1 | 3,599 | 0 | 0 |

The Pi reported no local RF errors. The test did not count missed copies of repeated packets.
After the CPU affinity change, the installed mixed service delivered 480 complete frames on universe 0 in 16 seconds.
It sent both RF outputs and all four wired ports during that test. The receiver reported zero repairs and zero losses.
The tests did not measure the DMX waveform or the fixture response.

## Raspberry Pi RF output

Enable SPI in `sudo raspi-config` under **Interface Options → SPI**.
On this Pi, `/boot/firmware/config.txt` contains `dtparam=spi=on`.
The service user belongs to the `spi` and `gpio` groups. These groups give access to `/dev/spidev0.0` and `/dev/gpiomem`.

| nRF24L01+ pin | Raspberry Pi header |
|---|---|
| VCC | 3.3 V, pin 1 |
| GND | Ground, pin 6 |
| CE | BCM GPIO25, pin 22 |
| CSN | SPI0 CE0, BCM GPIO8, pin 24 |
| SCK | SPI0 SCLK, BCM GPIO11, pin 23 |
| MOSI | SPI0 MOSI, BCM GPIO10, pin 19 |
| MISO | SPI0 MISO, BCM GPIO9, pin 21 |
| IRQ | Leave disconnected |

The Pi radio sends at 2 Mbps and maximum power (`PA_MAX`). It uses channel 90 (2490 MHz).
It uses the same packet format and addresses as the [Pro Micro transmitter](rf-transmitter/README.md).
With one or two RF mappings, the Pi sends the 18 data packets twice before the two repair packets.
With three or four RF mappings, the Pi sends the data packets once before the two repair packets.

The [rf-Lily wearable fixture](rf-Lily/README.md) receives universe 3 and controls a 16-pixel RGB ring.

To change the frequency channel, edit `RF_CHANNEL` in the applicable source files:

- [`src/rf.rs`](src/rf.rs)
- [`rf-transmitter/src/main.cpp`](rf-transmitter/src/main.cpp)
- [`rf-receiver/src/main.cpp`](rf-receiver/src/main.cpp)
- [`rf-Lily/src/main.cpp`](rf-Lily/src/main.cpp)

Rebuild the programs that use the new channel. Set each transmitter and receiver on the same link to the same channel.

## Build and install

### Build on the Pi

Install the [Rust toolchain](https://rustup.rs/) and the system build tools.
From the repository root, build the binary with both FTDI and RF support:

```sh
sudo apt install build-essential pkg-config
cargo build --locked --release --features rf
```

The binary path is `target/release/artnet2dmx`. Use `--no-default-features --features rf` for an RF-only build.
For RF-only operation, omit the top-level `mappings` from the YAML file. Keep `rf.enabled: true` and `rf.mappings`.

### Cross-compile from Linux

Use the 64-bit ARM target for this Pi. The `libftd2xx` crate supplies the D2XX library.

```sh
sudo apt install gcc-aarch64-linux-gnu
rustup target add aarch64-unknown-linux-gnu
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
  cargo build --locked --release --features rf --target aarch64-unknown-linux-gnu
```

The binary path is `target/aarch64-unknown-linux-gnu/release/artnet2dmx`. Copy this binary to the Pi before you install it.
For a 32-bit ARMv7 system, use `armv7-unknown-linux-gnueabihf` and `gcc-arm-linux-gnueabihf`.
The repository selects that linker in [`.cargo/config.toml`](.cargo/config.toml).

### Set up FTDI access

The Linux `ftdi_sio` driver can claim the FT4232H interface before D2XX opens it.
This Pi uses `/etc/modprobe.d/artnet2dmx.conf` to prevent the kernel from loading these modules automatically:

```text
blacklist ftdi_sio
blacklist usbserial
```

This Pi uses `/etc/udev/rules.d/99-ft4232h.rules` to give the service user access to the raw USB device:

```udev
SUBSYSTEM=="usb", ATTR{idVendor}=="0403", ATTR{idProduct}=="6011", MODE="0666"
```

On a new installation, restart the Pi after you create these files.

### Install the binary and config

For a new installation, run these commands on the Pi after a native build:

```sh
sudo install -m 755 target/release/artnet2dmx /usr/local/bin/artnet2dmx
sudo install -d -m 755 /etc/artnet2dmx
sudoedit /etc/artnet2dmx/config.yaml
```

Use the settings below to reproduce the reference config. If the file already exists, keep a backup before you edit it.

```yaml
mask: "0.0.0.255"
stats_interval_sec: 15
refresh_hz: 30
frame_timeout_ms: 0
timeout_behavior: "hold"

mappings:
  - universe: 0
    output_channel: 0
  - universe: 1
    output_channel: 1
  - universe: 2
    output_channel: 2
  - universe: 3
    output_channel: 3

rf:
  enabled: true
  mappings:
    - universe: 0
      output_channel: 0
    - universe: 1
      output_channel: 1
```

The installed config omits `bind`, `advertise`, and `rf.timeout_ms`. The program uses its defaults for these options.
See [`config.example.yaml`](config.example.yaml) for other settings.

### Configure systemd

For a new installation, create `/etc/systemd/system/artnet2dmx.service` with these settings.
Set `User` and `Group` to the account and group for the service.

```ini
[Unit]
Description=Art-Net to DMX Bridge (artnet2dmx)
After=network.target network-online.target
Wants=network-online.target

[Service]
Type=simple
User=pi-user
Group=pi-group
ExecStartPre=/bin/sleep 15
ExecStart=/usr/local/bin/artnet2dmx --config /etc/artnet2dmx/config.yaml
CPUSchedulingPolicy=fifo
CPUSchedulingPriority=70
CPUAffinity=3
LimitMEMLOCK=infinity
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
```

Create `/etc/systemd/system/artnet2dmx.service.d/50-allow-rf-worker-core.conf` with these settings:

```ini
[Service]
CPUAffinity=
CPUAffinity=2 3
```

The empty assignment clears the original CPU setting. The next assignment gives the service two cores.
In the bench test, pinning the mixed service to core 3 alone reduced the RF update rate.
The two-core setting restored a measured rate of 30 Hz.

Apply the unit files. Enable the service at boot and start it now:

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now artnet2dmx.service
```

After you change the YAML file or replace the binary, restart the service:

```sh
sudo systemctl restart artnet2dmx.service
```

The service waits 15 seconds before it starts `artnet2dmx`. After a failure, systemd waits 5 seconds before it attempts a restart.

## Configuration reference

`universe` is the Art-Net port-address, from 0 to 32767.
For wired output, `output_channel` selects port A, B, C, or D (0 to 3).
For RF, `output_channel` selects the receiver setting, from 0 to 3. The receiver setting differs from the radio frequency channel.
Each RF output accepts one source. An Art-Net universe can send frames to more than one RF output or to a wired port.

| CLI option | Function |
|---|---|
| `-o`, `--output <DEVICE>` | Select an FT4232H by serial number or zero-based index. The default selects the first device. |
| `-c`, `--config <PATH>` | Select a YAML file. Without one, the default maps universe 0 to wired port A. |
| `-b`, `--bind <IFACE_OR_IP>` | Select the listening interface name or IPv4 address. The default is `0.0.0.0`. |
| `-a`, `--advertise <IP>` | Select the IPv4 address in ArtPollReply. The default uses an address from a local interface. |
| `-m`, `--mask <MASK>` | Set the host mask for the ArtPollReply broadcast. The default is `0.0.0.255`. |
| `-s`, `--stats-interval <SECONDS>` | Set the time between log reports. The program defaults to 5 seconds. |
| `--log-level <LEVEL>` | Set the log level to `error`, `warn`, `info`, `debug`, or `trace`. The default is `info`. |

### Art-Net addressing

Keep the listener on `0.0.0.0` to receive both unicast ArtDmx and broadcast ArtPoll.
A bind to an interface name uses its IPv4 address. If that interface has no IPv4 address, the program logs a warning and uses `0.0.0.0`.
Set `advertise` if the Pi has multiple network interfaces and the controller needs a specific address.

A host mask is the inverse of a subnet mask. A `/24` network uses `0.0.0.255` as its host mask.
The program combines the advertised address and host mask with bitwise OR. For example, `192.0.2.10` and `0.0.0.255` give `192.0.2.255`.
The program rejects `255.255.255.0` as a host mask.

To check the addresses that the controller sends packets to, use [`tools/artnet-probe.py`](tools/artnet-probe.py) on Linux:

```sh
python3 tools/artnet-probe.py
```

## Timing and limits

- The program drives wired DMX at 250 kbaud with 8 data bits, no parity, and 2 stop bits.
- The program sets the FTDI latency timer to 1 ms. The default FTDI timer value of 16 ms prevents full-length frames at 30 Hz.
- The program uses a 110 µs break and a 16 µs mark after break. The respective DMX minimums are 88 µs and 8 µs.
- A 512-slot frame takes about 23 ms. The wired output can reach about 44 Hz on a full frame.
- Linux schedules the output threads. Measure DMX timing on the target hardware.
- `artnet2dmx` handles `ArtDmx` and `ArtPoll`. It ignores other opcodes, including `ArtSync`.
- The wired ArtPollReply uses the first active port for its net and subnet. The program still sends frames for wired mappings on other nets.
- The program groups RF discovery replies by net and subnet. All ArtPollReply messages use a zero MAC address.
- After 30 consecutive write errors on an output, the program exits. The service restarts it and opens the hardware again.
- The program stops output on shutdown. It does not send a blackout frame.

To test the protocol and configuration on a host without hardware, run:

```sh
cargo test --locked --no-default-features
```

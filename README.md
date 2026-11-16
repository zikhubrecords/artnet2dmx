# artnet2dmx

A unidirectional Art-Net to DMX512 bridge for FTDI FT4232H interfaces, built for
Raspberry Pi 2.

It listens for Art-Net on UDP 6454, maps universes onto the four FT4232H UARTs,
and drives each output with a continuous DMX512 frame stream. Reception and
transmission are decoupled: every output keeps emitting its latest frame at the
configured rate whether or not packets are arriving.

- Art-Net: `ArtDmx` and `ArtPoll` / `ArtPollReply`. Other opcodes are ignored.
- DMX512: 250 kbaud, 8N2, break and mark-after-break generated through the FTDI
  line state. The baud rate is never changed.
- One receive thread, one transmit thread per active output, one stats thread.
  No async runtime, no allocation in the steady state.

## Building

### Natively on Raspberry Pi OS

```sh
sudo apt install build-essential pkg-config
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
cargo build --release
```

The binary lands in `target/release/artnet2dmx`.

### Cross-compiling from a Linux host

```sh
sudo apt install gcc-arm-linux-gnueabihf
rustup target add armv7-unknown-linux-gnueabihf
cargo build --release --target armv7-unknown-linux-gnueabihf
```

The linker is already wired up in `.cargo/config.toml`, and the D2XX driver is
vendored for ARMv7 by the `libftd2xx` crate, so no FTDI SDK install is needed.

### Verifying the ARM build without a Pi

Docker closes the build half of the gap. This cross-compiles and links the real
binary, including the vendored ARMv7 D2XX library, and runs the test suite under
QEMU so 32 bit assumptions are exercised on the target architecture:

```sh
docker run --rm -v "$PWD":/w -w /w -e CARGO_TARGET_DIR=/tmp/t \
  -e CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_RUNNER="qemu-arm-static -L /usr/arm-linux-gnueabihf" \
  rust:1-bookworm bash -c '
    apt-get update -qq && apt-get install -y -qq gcc-arm-linux-gnueabihf qemu-user-static
    rustup target add armv7-unknown-linux-gnueabihf
    cargo build --release --target armv7-unknown-linux-gnueabihf
    cargo test --release --no-default-features --target armv7-unknown-linux-gnueabihf'
```

What this does **not** prove: there is no virtual FT4232H, and QEMU reproduces
neither kernel scheduling latency nor the USB bus, so every timing figure in the
Timing section has to be measured on real hardware.

### Without hardware

`--no-default-features` drops the FT4232H backend, leaving the protocol,
configuration and output logic. This is what the test suite runs on, and it
builds on any host:

```sh
cargo test --no-default-features
```

## Host setup (required)

The Linux kernel binds FT4232H interfaces to `ftdi_sio`, which prevents the
D2XX driver from opening them. Unbind it:

```sh
sudo rmmod ftdi_sio usbserial
```

To make that stick across reboots:

```sh
echo -e "blacklist ftdi_sio\nblacklist usbserial" | sudo tee /etc/modprobe.d/artnet2dmx.conf
```

To run without root, grant access to the raw USB device:

```sh
echo 'SUBSYSTEM=="usb", ATTR{idVendor}=="0403", ATTR{idProduct}=="6011", MODE="0666"' \
  | sudo tee /etc/udev/rules.d/99-ft4232h.rules
sudo udevadm control --reload-rules && sudo udevadm trigger
```

## Running

```sh
# First FT4232H found, universe 0 on port A, auto-detected interface
artnet2dmx

# Explicit device, config file and interface
artnet2dmx --output FT1ABCDE --config /etc/artnet2dmx.yaml --bind eth0
```

| Option | Description |
| --- | --- |
| `-o`, `--output <DEVICE>` | FT4232H serial number or zero-based index. Defaults to the first one found. |
| `-c`, `--config <PATH>` | YAML configuration. Without one, universe 0 maps to port A. |
| `-b`, `--bind <IFACE_OR_IP>` | Interface name or IPv4 address to listen on. Defaults to `0.0.0.0`. |
| `-a`, `--advertise <IP>` | Address advertised in ArtPollReply. Defaults to the detected local one. |
| `-m`, `--mask <MASK>` | Host mask used to derive the ArtPollReply broadcast. Defaults to `0.0.0.255`. |
| `-s`, `--stats-interval <SECONDS>` | Seconds between statistics lines. Defaults to `5`. |
| `--log-level <LEVEL>` | `error`, `warn`, `info` (default), `debug`, `trace`. |

### Addressing

The socket binds to `0.0.0.0` and should stay there. A socket bound to one
address only ever receives datagrams addressed to exactly that address, which
on Linux gives:

| Socket bound to | unicast to the node | broadcast to the network |
| --- | --- | --- |
| `0.0.0.0` | received | received |
| the node's own address | received | **dropped** |
| the network's broadcast address | **dropped** | received |

ArtPoll is broadcast and ArtDmx is usually unicast, so any binding but
`0.0.0.0` loses half of Art-Net. Use `--bind` only to pin the socket to one
interface on a multi-homed machine.

Because the socket no longer identifies the node, `--advertise` carries that
job: it is the address controllers read out of ArtPollReply to decide where to
unicast ArtDmx. `--mask` is a *host* mask, the inverse of a subnet mask
(`0.0.0.255` for a /24, not `255.255.255.0`); it is OR-ed with the advertised
address to derive the directed broadcast ArtPollReply is sent to, which reaches
controllers that drop the limited `255.255.255.255` broadcast. A subnet mask
given by mistake is refused at startup with the value you meant.

`tools/artnet-probe.py` reports the address each Art-Net packet is actually
delivered to, which is how to confirm what a given controller does:

```sh
python3 tools/artnet-probe.py
```

See `config.example.yaml` for the configuration reference.

Statistics are logged every five seconds:

```
INFO artnet2dmx poll=2 dmx=1503 malformed=0 ignored=0 seq_err=0 tx_err=0 frames[A=150 B=150]
```

### As a service

```ini
[Unit]
Description=Art-Net to DMX512 bridge
After=network-online.target

[Service]
ExecStart=/usr/local/bin/artnet2dmx --config /etc/artnet2dmx.yaml
Restart=always
RestartSec=2

[Install]
WantedBy=multi-user.target
```

## Timing

DMX frames are generated from Linux userspace, so timing is best effort. Two
things matter in practice, and both are handled:

- The FTDI latency timer is set to 1 ms. Left at its 16 ms default, the frame
  rate cannot reach 30 Hz.
- Break and mark-after-break are padded to 110 us and 16 us, above the 88 us and
  8 us minimums, to absorb scheduler jitter. At startup each output measures
  whether `sleep` is precise enough and falls back to busy-waiting if not.

A full 512 slot frame takes about 23 ms on the wire, so the practical ceiling is
around 44 Hz. The default of 30 Hz leaves headroom for jitter.

## Not in this version

- `ArtSync` is parsed as an unknown opcode and ignored.
- The device is not reopened in place if it is unplugged while running. After
  about one second of consecutive write errors on an output (30 frames), the
  process exits with an error so that the service manager restarts it and the
  device is opened again; run it under systemd with `Restart=on-failure` (or
  `always`). The first error of a streak is logged as a warning.
- `ArtPollReply` advertises a zeroed MAC address, and its node-wide
  `NetSwitch` / `SubSwitch` describe the first active output only. Outputs
  mapped to a different net are still driven correctly.
- No blackout frame is sent on shutdown; outputs simply stop.
- `--bind <interface>` resolves the interface's IPv4 address; if it has none
  yet, a warning is logged and the socket falls back to `0.0.0.0` rather than
  failing, so a service survives starting before the network is up.

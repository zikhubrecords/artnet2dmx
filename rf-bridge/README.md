# Art-Net RF bridge

The `artnet-rf` Rust program accepts ArtDmx for port-addresses 0–3, generates
RFC 5510 systematic RS(20,18) symbols, and sends each burst over USB to the
[Pro Micro RF transmitter](../rf-transmitter/README.md).

## Run

After flashing the transmitter, run this from the repository root:

```sh
cargo run --release --manifest-path rf-bridge/Cargo.toml -- --port /dev/cu.usbmodem141301
```

Replace `/dev/cu.usbmodem141301` with the transmitter's USB serial port. A
failed serial handshake or burst exits the bridge; after fixing the problem,
reset the board and restart the process.

## Art-Net input and discovery

For a local console, set its Art-Net unicast destination to `127.0.0.1` UDP
6454. For a controller on the LAN, add `--bind 0.0.0.0` to receive
broadcast ArtPoll and unicast ArtDmx, or bind to the Mac's specific LAN IPv4
address for unicast only. The bridge replies to ArtPoll by unicast and
advertises four outputs at port-addresses 0, 1, 2 and 3. Output activity
reflects successful local RF sends; it does not confirm receiver delivery.
ArtSync and source merging are not implemented.

When QLC+ runs on the same Mac, keep the bridge on its default
`--bind 127.0.0.1` and configure QLC+ to send unicast to `127.0.0.1`.
The bridge shares UDP 6454 with QLC+'s wildcard listener on macOS, so
either program can start first. Use `--bind 0.0.0.0` for LAN discovery
when no other local Art-Net application owns UDP 6454.

The most recent input is repeated at up to 30 Hz per universe. Repetition
stops 2500 ms after the last input, configurable with `--timeout-ms`. Pick a
timeout compatible with the console's refresh behaviour. Short ArtDmx frames
are padded with zeroes.

## Logging

The bridge logs interval statistics every five seconds, in the same format
as the wired bridge:

```text
poll=0 dmx=600 malformed=0 ignored=0 seq_err=0 tx_err=0 frames[0=150 1=150 2=150 3=150]
```

`frames` counts bursts acknowledged by the transmitter, including repeats;
it does not indicate delivery to a receiver. `ignored` counts unsupported
opcodes and ArtDmx for unmapped universes; `seq_err` counts out-of-order
ArtDmx without dropping it. Use `--stats-interval <seconds>` to change
the reporting interval, `--log-level debug` to see when input becomes
active, or `--log-level trace` for per-burst timing.

Art-Net™ Designed by and Copyright Artistic Licence.

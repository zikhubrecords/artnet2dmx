# USB Art-Net to nRF24L01+ transmitter

The Pro Micro sends USB bursts from the [Rust Art-Net bridge](../rf-bridge/README.md)
over RF to the [matching receiver](../rf-receiver/README.md).

## Wiring

Pro Micro: D16/MOSI, D14/MISO, D15/SCK, D10/CSN, D9/CE; IRQ is unused.
Connect radio GND to common GND and radio VCC to a suitably regulated 3.3 V
supply with local decoupling. A 5 V Pro Micro requires appropriate 3.3 V
logic-level translation; do not connect 5 V outputs directly to the radio.
PA/LNA modules may require a separate adequately sized regulator.

## Build and upload

Select the environment matching the **actual board voltage and clock**.
Uploading replaces the board's existing firmware.

```sh
pio run -d rf-transmitter -e promicro16
pio run -d rf-transmitter -e promicro16 -t upload
# For a 3.3 V / 8 MHz board, use -e promicro8 instead.
```

The Pro Micro bootloader can appear as a different USB port during upload;
follow PlatformIO's reset instructions if needed. After uploading, follow the
[bridge setup instructions](../rf-bridge/README.md#run).

## Radio and packet format

Both radios are configured for channel 90 (2490 MHz), 2 Mbps, 16-bit
hardware CRC, fixed 32-byte payloads, and no acknowledgements. **2490 MHz is
outside the usual 2400–2483.5 MHz licence-exempt band.** Use this setting
only where authorised, or select a permitted channel in
`rf-radio-settings.h` and rebuild both ends. The transmitter uses
`RF24_PA_MAX`; the external amplifier and antenna determine how that
setting translates to radiated power.

For an in-band bench comparison, build both ends with
`PLATFORMIO_BUILD_FLAGS=-DRF_CHANNEL_OVERRIDE=82` (2482 MHz). Without
the override, builds use the saved channel.
The five address bytes as passed to RF24 `openWritingPipe` are:

```
universe 0: 35 d3 79 a6 4b
universe 1: 6a d3 79 a6 4b
universe 2: 9c d3 79 a6 4b
universe 3: c7 d3 79 a6 4b
```

Each RF payload is `[universe, sequence, symbol ID, 29 symbol bytes]`.
Symbol IDs 0–17 carry 512 slots and 10 zero padding bytes; 18–19 carry
RFC 5510 section 8 systematic Reed–Solomon repair symbols over GF(256),
polynomial 0x11d, generator matrix `V(18,18)^-1 * V(18,20)`. No authentication
or encryption is provided. Any 18 of 20 distinct CRC-valid symbols from the
same universe and sequence suffice for recovery.

USB uses a private binary handshake: host sends `H`, device replies `R`
(ready) or `E` (radio error). Host then sends `F` and exactly 640 bytes
(20 RF payloads); device replies `K` after transmission.
Burst errors are `T` (incomplete USB input), `B` (invalid burst), or `X`
(radio transmission failed).
`K` indicates local radio transmission only, not receiver delivery.
Reset both sides after a partial transaction or disconnect.

For a timing check, send `?` after a burst. The reply contains two durations
in microseconds: USB payload reception and validation (after the `F` byte),
then radio transmission. The host round trip also includes USB scheduling
before the `F` byte and delivery of the reply afterward.

The transmitter sends groups of up to three packets, draining the radio
FIFO between groups. This avoids refilling a continuously active FIFO,
which dropped packets on the bench radios. On the 16 MHz Pro Micros at
2482 MHz, the median radio time per universe was 5.21 ms and the median USB
round trip was 6.91 ms. With all four universes fed at 30 Hz, the receiver
completed 29.83–30.00 frames/s per universe in 12-second samples, with no
unrecovered frames in those samples.

Before a performance, validate sustained 4-universe throughput, end-to-end
latency, packet loss, RF coexistence and fixture behaviour on actual hardware.

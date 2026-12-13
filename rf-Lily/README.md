# rf-Lily — 16-pixel wearable

Use a **LilyPad Arduino USB** (ATmega32U4, 3.3 V, 8 MHz), a standard
nRF24L01+ module with a PCB antenna, and a 16-pixel RGB NeoPixel ring.
The [SparkFun board layout](https://github.com/sparkfun/LilyPad_Arduino_USB/tree/master/Hardware)
has small test points for hardware SPI. This firmware uses software SPI on
the large sew tabs instead. The LilyPad USB Plus has a different layout.

## Wire the receiver

Unplug USB and the battery before soldering. Look at the component side
with the USB socket at the top. Use the labels on the board and radio.

```text
                         USB
              SCK → A2         11 → ring IN
         MOSI → A3                  10 → CSN
        MISO → A4       LilyPad       9 → CE
                A5                   3
                     −     +     2
                    GND   3.3 V
```

| nRF24L01+ signal | LilyPad tab |
|---|---|
| GND | `−` (common ground with ring) |
| VCC | `+` (regulated 3.3 V) |
| CE | `9` |
| CSN | `10` |
| SCK | `A2` |
| MOSI | `A3` |
| MISO | `A4` |
| IRQ | Leave open |

Fit a 10–47 µF capacitor and a 100 nF ceramic capacitor across VCC and GND
at the radio. Connect the negative lead of a polarized capacitor to GND.
Never connect the radio to 5 V or the LiPo directly (up to 4.2 V).
Keep the SPI wires short. Use flexible insulated wire, not conductive thread.

Connect tab `11` to the ring's **Data Input** through a 330 Ω resistor near
the ring. Leave Data Out open. Connect black to `−`. Check the ring supply
rating before connecting red: the LilyPad `+` tab supplies **3.3 V**.
A ring marked 5 V can be unreliable at 3.3 V. For a 5 V ring use a separate
regulated 5 V supply rated for at least 1 A and a 5 V 74AHCT125 data buffer
(enable low). Join grounds, and keep 5 V off the LilyPad `+` tab and radio.

## Patch

Send ArtDmx to port-address **3** (Net 0, Sub-Net 0, Universe 3). The first
data byte is offset **0**, or **channel 1** on a one-based console. In QLC+
map an output to Art-Net port-address 3 and patch 16 four-channel Dim/R/G/B
fixtures at addresses 1, 5, 9, …, 61. Pixel 1 is nearest the data input.

| Pixel | Dim | Red | Green | Blue |
|---|---:|---:|---:|---:|
| 1 | 1 | 2 | 3 | 4 |
| 2 | 5 | 6 | 7 | 8 |
| 16 | 61 | 62 | 63 | 64 |

Each component is multiplied by its own pixel's dimmer. All four inputs
range from 0 to 255. `MAX_PWM` in `src/fixture.h` caps the output at 16/255
for initial tests. This is a brightness limit, not a current regulator.
The receiver applies the first 64 slots together. It can repair up to two
missing symbols. It starts dark and blacks out after one second without a
usable RF frame. The bridge can repeat the last input for another 2.5 seconds
before this timer starts. Send a blackout cue for an immediate stop.

## Build and test

From the repository root, identify the **LilyPad USB** and **Pro Micro**
ports. Replace the example paths below. Upload replaces the LilyPad sketch.

```sh
pio device list
pio run -d rf-Lily
pio run -d rf-Lily -t upload --upload-port /dev/cu.usbmodem143401
```

The receiver uses the [existing transmitter protocol](../rf-transmitter/README.md#radio-and-packet-format).
Channel 90 (2490 MHz) is outside the usual 2.4 GHz licence-exempt band.
For shows, select an authorized channel on [both ends](../README.md#raspberry-pi-rf-output).

Start the bridge with the **Pro Micro** port:

```sh
cargo run --release --manifest-path rf-bridge/Cargo.toml -- --port /dev/cu.usbmodem143301
```

Disable other universe 3 outputs. In another terminal, run:

```sh
cargo run --release --manifest-path demo-rf/Cargo.toml -- --chase
```

The demo repeats eight seconds of red, green, and blue laps followed by
ten seconds of white flashes on all 16 pixels at 225 BPM. Stop with Ctrl+C.
The chase controls the first 64 slots and the bridge zero-fills the rest
of universe 3. The regular `demo-rf` sends only universes 0 and 1.

Send `?` to the LilyPad USB serial port at 115200 baud. `R 3 240 1 0`
means the radio initialized, universe 3, 240 displayed frames, one of
them repaired, and zero unusable bursts observed. `E` means radio setup
failed. Check power and SPI wiring, then reset. Entirely missed bursts
do not increment the counters.

## Before wearing

Test on the bench with the intended battery and a sustained all-white cue.
Measure current, check for regulator heating and resets, then run a full
rehearsal with the performer moving. Keep the antenna away from the battery
and skin. Insulate solder joints, add strain relief and put a protected LiPo
in a removable pocket where it cannot bend or be punctured. Keep the power
switch accessible. Remove the battery from the costume for charging.

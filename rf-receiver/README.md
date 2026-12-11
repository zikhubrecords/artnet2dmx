# Pro Micro nRF24L01+ to DMX receiver

The receiver listens on RF channel 90 (2490 MHz) to one of the four universes
from the [USB RF transmitter](../rf-transmitter/README.md) or
[Raspberry Pi transmitter](../README.md#raspberry-pi-rf-output). It rebuilds 512-slot
frames, including RFC 5510 repair for up to two missing packets, and
outputs DMX at 30 Hz through the Pro Micro's hardware UART.

## Wiring and upload

| Device pin | Connect to |
|---|---|
| nRF24L01+ `MOSI` | Pro Micro `D16` / `MOSI` |
| nRF24L01+ `MISO` | `D14` / `MISO` |
| nRF24L01+ `SCK` | `D15` / `SCK` |
| nRF24L01+ `CSN` | `D10` |
| nRF24L01+ `CE` | `D9` |
| nRF24L01+ `IRQ` | Leave disconnected (polled over SPI) |
| nRF24L01+ `VCC`, `GND` | Regulated 3.3 V, common GND |
| 3.3 V RS-485 `DI` | `D1` / `TXO` |
| RS-485 `DE`, `/RE` | Tie both to 3.3 V (transmit only) |
| RS-485 `RO` | Leave disconnected |
| RS-485 `VCC`, `GND` | Regulated 3.3 V, common GND |
| RS-485 `D−`, `D+` | DMX XLR pins 2 and 3, respectively |
| DMX signal common | XLR pin 1, common GND on a non-isolated transceiver |
| Setup button | Momentary switch between `D4` and GND (internal pull-up) |
| WS2812B `DIN` | `D3` through a 330–470 Ω series resistor near the LED |
| WS2812B `VDD`, `GND` | Regulated 5 V, common GND |
| WS2812B `DOUT` | Leave disconnected (only one pixel is driven) |

Use the LED's **DIN** end. On a 5 V Pro Micro, D3 can drive DIN directly
through the resistor. On a 3.3 V Pro Micro, use a 5 V-powered `74AHCT125`
or equivalent between D3 and the LED's data resistor. For the 3.3 V radio
and RS-485 inputs driven by a 5 V Pro Micro, use appropriate level
translation unless the specific inputs are rated for 5 V. Use local
supply decoupling at the radio and a 100 nF capacitor across the LED's
power pins if it is a bare pixel. Check the transceiver
datasheet for `A`/`B` polarity; those labels vary. XLR pins 4 and 5
are unused.

```sh
pio run -d rf-receiver -e promicro16 -t upload --upload-port /dev/cu.usbmodem143401
# For a 3.3 V / 8 MHz Pro Micro, use -e promicro8 instead.
```

Check the receiver's current USB path before uploading; macOS can assign
a different name when the board is moved or reconnected.

## Universe selection

Hold the button for one second to enter setup, then tap it to cycle
red (0), green (1), blue (2), and yellow (3). Hold again to save to
EEPROM and exit.

| State | WS2812B |
|---|---|
| Receiving complete frames | The selected color breathes at **60 BPM**: 500 ms up, 500 ms down, with a dim glow at the bottom. |
| Unrecoverable update or detected sequence gap | During normal operation, bright white for 50 ms from the latest loss, then back to the current status. There is no cooldown; frequent losses can merge into sustained white. |
| Setup | The preview color pulses every 500 ms. |
| No complete frame in the past second | Solid dim white; DMX holds the last look. |
| Radio initialization failed | White pulses every 500 ms. |

The fades use gamma correction and run independently of packet arrivals.
Successfully repaired updates do not flash. The pixel is refreshed only
in the gap between DMX frames.

## USB verification

Open the receiver's USB CDC port at 115200 baud. Send `0`–`3` (without a
line ending) to select a universe for testing without changing EEPROM, or
send `?` for a report:

```text
R <universe> <complete> <repaired> <lost> <slot CRC> <last incomplete packet mask>
```

`R` means the receiver radio initialized; `E` means it did not. The slot
CRC is CRC-16 with reflected polynomial `0xA001`, initial value `0xFFFF`,
and no final XOR, calculated across all 512 slots. An increasing
complete-frame counter and matching slot CRC verify that the payload
reached the receiver. This check does not measure the RS-485 waveform
or verify a lighting fixture.

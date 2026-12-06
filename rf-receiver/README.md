# Pro Micro nRF24L01+ to DMX receiver

The receiver listens to one of the four universes from the
[USB RF transmitter](../rf-transmitter/README.md). It rebuilds 512-slot
frames, including RFC 5510 repair for up to two missing packets, and
outputs DMX at 30 Hz through the Pro Micro's hardware UART.

## Wiring and upload

| Signal | Pro Micro |
|---|---|
| nRF24L01+ MOSI, MISO, SCK | D16, D14, D15 |
| nRF24L01+ CSN, CE | D10, D9 |
| nRF24L01+ IRQ | Unused |
| RS-485 DI | D1 / TXO |
| Setup button | D4 to GND; firmware uses the internal pull-up |
| RGB LED (common cathode) | D3 red, D5 green, D6 blue, each through its own resistor |

Use 3.3 V and common GND for the radio and 3.3 V RS-485 transceiver. Use
appropriate logic levels if the Pro Micro is a 5 V model. Tie the
transceiver's `DE` and `/RE` high and leave `RO` disconnected. Wire DMX
`D−`, `D+`, and signal common to XLR pins 2, 3, and 1, respectively.

```sh
pio run -d rf-receiver -e promicro16 -t upload --upload-port /dev/cu.usbmodem141401
# For a 3.3 V / 8 MHz Pro Micro, use -e promicro8 instead.
```

## Universe selection

Hold the button for one second to enter setup, then tap it to cycle
red (0), green (1), blue (2), and yellow (3). Hold again to save to
EEPROM and exit. During operation, the selected color blinks while
complete frames arrive. Solid white means no complete frame in the past
second; the DMX output holds the last look. Blinking white means radio
initialization failed.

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

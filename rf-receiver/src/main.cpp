#include <Arduino.h>
#include <EEPROM.h>
#include <RF24.h>
#include <util/atomic.h>
#include <util/crc16.h>
#include "../../rf-radio-settings.h"

namespace {
constexpr uint8_t DATA_PACKETS = 18;
constexpr uint8_t SYMBOL_BYTES = 29;
constexpr uint16_t DMX_SLOTS = 512;
constexpr uint32_t DATA_MASK = (1UL << DATA_PACKETS) - 1;
constexpr uint32_t SIGNAL_TIMEOUT_MS = 1000;
constexpr uint32_t LONG_PRESS_MS = 1000;
constexpr uint8_t BUTTON_PIN = 4;
constexpr uint8_t LED_PINS[] = {3, 5, 6};
constexpr uint8_t COLORS[] = {0b001, 0b010, 0b100, 0b011};
constexpr uint8_t ADDRESSES[][5] = {
    {0x35, 0xD3, 0x79, 0xA6, 0x4B},
    {0x6A, 0xD3, 0x79, 0xA6, 0x4B},
    {0x9C, 0xD3, 0x79, 0xA6, 0x4B},
    {0xC7, 0xD3, 0x79, 0xA6, 0x4B},
};

// RFC 5510 V(18,18)^-1 * V(18,20), repair columns 18 and 19.
const uint8_t REPAIR_COEFFICIENTS[2][DATA_PACKETS] PROGMEM = {
    {0x92, 0xd9, 0x43, 0x20, 0x4b, 0xad, 0x52, 0x49, 0xdc,
     0xf0, 0xd7, 0xc7, 0xaf, 0x95, 0x71, 0xb7, 0xfb, 0xef},
    {0x1f, 0xcf, 0xb0, 0xef, 0x62, 0x32, 0x7d, 0xd3, 0x60,
     0xe9, 0xde, 0xaf, 0x7d, 0x07, 0xc5, 0xb6, 0x85, 0x04},
};

RF24 radio(9, 10);
bool radioReady = false;
uint8_t universe = 0;
uint8_t choice = 0;
bool setupMode = false;

// The main loop assembles into its own buffer; only a DMX break can take
// ownership of a completed buffer. A newer frame can replace a pending frame.
uint8_t frames[3][DATA_PACKETS * SYMBOL_BYTES];
volatile uint8_t active = 0;
volatile uint8_t pending = 1;
volatile bool pendingReady = false;
uint8_t staging = 2;
uint8_t repairs[2][SYMBOL_BYTES];
uint32_t receivedMask = 0;
uint8_t sequence = 0;
bool assembling = false;
bool complete = false;
bool hasSignal = false;
uint32_t lastCompleteMs = 0;

uint32_t goodFrames = 0;
uint32_t repairedFrames = 0;
uint32_t lostFrames = 0;
uint32_t lastIncompleteMask = 0;
uint16_t lastCrc = 0;

// Timer1 at F_CPU / 64; these durations are exact at both supported clocks.
constexpr uint16_t TIMER_TICKS_PER_US_DIVISOR = 64000000UL / F_CPU;
constexpr uint16_t BREAK_TICKS = 120 / TIMER_TICKS_PER_US_DIVISOR;
constexpr uint16_t MARK_TICKS = 16 / TIMER_TICKS_PER_US_DIVISOR;
constexpr uint16_t FRAME_TICKS = 33336 / TIMER_TICKS_PER_US_DIVISOR;
constexpr uint16_t UART_DIVISOR = F_CPU / (16UL * 250000UL) - 1;

enum class DmxPhase : uint8_t { BREAK, MARK, DATA };
DmxPhase nextDmxPhase = DmxPhase::BREAK;
uint16_t nextBreak = 0;
uint16_t txSlot = 0;

void startDmx() {
    ATOMIC_BLOCK(ATOMIC_RESTORESTATE) {
        UCSR1B = 0;
        DDRD |= _BV(PD3); // Pro Micro D1/TXO
        PORTD |= _BV(PD3);
        UBRR1 = UART_DIVISOR;
        UCSR1A = 0;
        UCSR1C = _BV(USBS1) | _BV(UCSZ11) | _BV(UCSZ10); // 250000, 8N2
        TCCR1A = 0;
        TCCR1B = 0;
        TCNT1 = 0;
        OCR1A = FRAME_TICKS;
        TIFR1 = _BV(OCF1A);
        TIMSK1 = _BV(OCIE1A);
        TCCR1B = _BV(CS11) | _BV(CS10);
    }
}

void publish() {
    ATOMIC_BLOCK(ATOMIC_RESTORESTATE) {
        const uint8_t nextStaging = pending;
        pending = staging;
        staging = nextStaging;
        pendingReady = true;
    }
}

uint8_t multiply(uint8_t a, uint8_t b) {
    uint8_t result = 0;
    while (b != 0) {
        if (b & 1) result ^= a;
        a = (a & 0x80) ? (a << 1) ^ 0x1d : a << 1;
        b >>= 1;
    }
    return result;
}

uint8_t inverse(uint8_t value) {
    uint8_t result = 1;
    for (uint8_t power = 254; power != 0; power >>= 1) {
        if (power & 1) result = multiply(result, value);
        value = multiply(value, value);
    }
    return result;
}

uint8_t coefficient(uint8_t row, uint8_t symbol) {
    return pgm_read_byte(&REPAIR_COEFFICIENTS[row][symbol]);
}

bool recover() {
    uint8_t missing[2];
    uint8_t count = 0;
    for (uint8_t symbol = 0; symbol < DATA_PACKETS; ++symbol) {
        if (receivedMask & (1UL << symbol)) continue;
        if (count == 2) return false;
        missing[count++] = symbol;
    }
    if (count == 0) return true;

    const uint8_t repairMask = receivedMask >> DATA_PACKETS;
    if (repairMask == 0 || (count == 2 && repairMask != 3)) return false;
    const uint8_t firstRow = (repairMask & 1) ? 0 : 1;
    uint8_t rhs[2][SYMBOL_BYTES];
    for (uint8_t row = 0; row < count; ++row) {
        const uint8_t repair = row == 0 ? firstRow : 1;
        memcpy(rhs[row], repairs[repair], SYMBOL_BYTES);
        for (uint8_t symbol = 0; symbol < DATA_PACKETS; ++symbol) {
            if (!(receivedMask & (1UL << symbol))) continue;
            const uint8_t factor = coefficient(repair, symbol);
            const uint8_t* data = &frames[staging][symbol * SYMBOL_BYTES];
            for (uint8_t i = 0; i < SYMBOL_BYTES; ++i) {
                rhs[row][i] ^= multiply(factor, data[i]);
            }
        }
    }
    uint8_t* first = &frames[staging][missing[0] * SYMBOL_BYTES];
    const uint8_t a = coefficient(firstRow, missing[0]);
    if (count == 1) {
        const uint8_t scale = inverse(a);
        for (uint8_t i = 0; i < SYMBOL_BYTES; ++i) first[i] = multiply(scale, rhs[0][i]);
        return true;
    }
    uint8_t* second = &frames[staging][missing[1] * SYMBOL_BYTES];
    const uint8_t b = coefficient(0, missing[1]);
    const uint8_t c = coefficient(1, missing[0]);
    const uint8_t d = coefficient(1, missing[1]);
    const uint8_t scale = inverse(multiply(a, d) ^ multiply(b, c));
    const uint8_t x0 = multiply(scale, d);
    const uint8_t x1 = multiply(scale, b);
    const uint8_t y0 = multiply(scale, c);
    const uint8_t y1 = multiply(scale, a);
    for (uint8_t i = 0; i < SYMBOL_BYTES; ++i) {
        first[i] = multiply(x0, rhs[0][i]) ^ multiply(x1, rhs[1][i]);
        second[i] = multiply(y0, rhs[0][i]) ^ multiply(y1, rhs[1][i]);
    }
    return true;
}

void receivePacket(const uint8_t* packet) {
    const uint8_t symbol = packet[2];
    if (packet[0] != universe || symbol >= DATA_PACKETS + 2) return;
    if (!assembling || sequence != packet[1]) {
        if (assembling) {
            if (!complete) {
                ++lostFrames;
                lastIncompleteMask = receivedMask;
            }
            const uint8_t delta = packet[1] - sequence;
            if (delta > 1 && delta < 128) lostFrames += delta - 1;
        }
        sequence = packet[1];
        receivedMask = 0;
        assembling = true;
        complete = false;
    }
    const uint32_t bit = 1UL << symbol;
    if (complete || (receivedMask & bit)) return;
    receivedMask |= bit;
    if (symbol < DATA_PACKETS) {
        memcpy(&frames[staging][symbol * SYMBOL_BYTES], packet + 3, SYMBOL_BYTES);
        // The sender sends repairs last; don't try decoding on each data packet.
        if ((receivedMask & DATA_MASK) != DATA_MASK) return;
    } else {
        memcpy(repairs[symbol - DATA_PACKETS], packet + 3, SYMBOL_BYTES);
        if (!recover()) return;
        ++repairedFrames;
    }

    lastCrc = 0xffff;
    for (uint16_t slot = 0; slot < DMX_SLOTS; ++slot) {
        lastCrc = _crc16_update(lastCrc, frames[staging][slot]);
    }
    publish();
    ++goodFrames;
    complete = true;
    lastCompleteMs = millis();
    hasSignal = true;
}

void selectUniverse(uint8_t value) {
    if (universe != value) {
        memset(frames[staging], 0, sizeof(frames[staging]));
        publish();
    }
    universe = value;
    hasSignal = false;
    assembling = false;
    goodFrames = repairedFrames = lostFrames = lastIncompleteMask = 0;
    lastCrc = 0;
    if (radioReady) {
        radio.stopListening();
        radio.flush_rx();
        radio.openReadingPipe(1, ADDRESSES[universe]);
        radio.startListening();
    }
}

void handleButton(uint32_t now) {
    static bool rawPressed = false;
    static bool pressed = false;
    static bool longPress = false;
    static uint32_t changedAt = 0;
    static uint32_t pressedAt = 0;
    const bool down = digitalRead(BUTTON_PIN) == LOW;
    if (down != rawPressed) {
        rawPressed = down;
        changedAt = now;
    }
    if (pressed != rawPressed && now - changedAt >= 25) {
        pressed = rawPressed;
        if (pressed) {
            pressedAt = now;
            longPress = false;
        } else if (setupMode && !longPress) {
            choice = (choice + 1) % 4;
        }
    }
    if (!pressed || longPress || now - pressedAt < LONG_PRESS_MS) return;
    longPress = true;
    if (setupMode) {
        EEPROM.update(0, choice);
        if (choice != universe) selectUniverse(choice);
    } else {
        choice = universe;
    }
    setupMode = !setupMode;
}

void updateLed(uint32_t now) {
    uint8_t color = 0b111;
    if (!radioReady) {
        if ((now / 250) & 1) color = 0;
    } else if (setupMode || hasSignal) {
        color = ((now / 250) & 1) ? 0 : COLORS[setupMode ? choice : universe];
    }
    for (uint8_t i = 0; i < 3; ++i) digitalWrite(LED_PINS[i], (color >> i) & 1);
}

void handleUsb() {
    const int command = Serial.read();
    if (command >= '0' && command <= '3' && !setupMode) {
        selectUniverse(command - '0'); // bench selection, never persisted
    } else if (command == '?' && Serial.availableForWrite() >= 53) {
        // Keep the entire report shorter than a USB endpoint buffer.
        char report[54];
        const int length = snprintf(report, sizeof(report), "%c %u %lu %lu %lu %04x %05lx\n",
            radioReady ? 'R' : 'E', universe, goodFrames, repairedFrames, lostFrames,
            lastCrc, lastIncompleteMask);
        Serial.write(reinterpret_cast<const uint8_t*>(report), length);
    }
}
} // namespace

ISR(TIMER1_COMPA_vect) {
    switch (nextDmxPhase) {
    case DmxPhase::BREAK:
        UCSR1B = 0;
        PORTD &= ~_BV(PD3);
        nextBreak = TCNT1 + FRAME_TICKS;
        OCR1A = TCNT1 + BREAK_TICKS;
        if (pendingReady) {
            const uint8_t previous = active;
            active = pending;
            pending = previous;
            pendingReady = false;
        }
        nextDmxPhase = DmxPhase::MARK;
        break;
    case DmxPhase::MARK:
        PORTD |= _BV(PD3);
        OCR1A = TCNT1 + MARK_TICKS;
        nextDmxPhase = DmxPhase::DATA;
        break;
    case DmxPhase::DATA:
        txSlot = 0;
        UCSR1B = _BV(TXEN1) | _BV(UDRIE1);
        OCR1A = nextBreak;
        nextDmxPhase = DmxPhase::BREAK;
        break;
    }
}

ISR(USART1_UDRE_vect) {
    UDR1 = txSlot == 0 ? 0 : frames[active][txSlot - 1];
    if (++txSlot > DMX_SLOTS) UCSR1B = _BV(TXEN1);
}

void setup() {
    Serial.begin(115200);
    pinMode(BUTTON_PIN, INPUT_PULLUP);
    for (uint8_t pin : LED_PINS) pinMode(pin, OUTPUT);
    radioReady = radio.begin() && radio.setDataRate(RF24_2MBPS);
    if (radioReady) {
        radio.setAutoAck(false);
        radio.setChannel(RF_CHANNEL);
        radio.setCRCLength(RF24_CRC_16);
        radio.setPayloadSize(32);
    }
    const uint8_t saved = EEPROM.read(0);
    selectUniverse(saved < 4 ? saved : 0);
    startDmx();
}

void loop() {
    while (radioReady && radio.available()) {
        uint8_t packet[32];
        radio.read(packet, sizeof(packet));
        receivePacket(packet);
    }
    const uint32_t now = millis();
    if (hasSignal && now - lastCompleteMs >= SIGNAL_TIMEOUT_MS) {
        if (assembling && !complete) {
            ++lostFrames;
            lastIncompleteMask = receivedMask;
        }
        hasSignal = false;
        assembling = false;
    }
    handleButton(now);
    updateLed(now);
    handleUsb();
}

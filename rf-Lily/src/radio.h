#pragma once

#include <Arduino.h>

// LilyPad USB: use sew tabs instead of the tiny hardware SPI test points.
// ATmega32U4: A2 = PF5 (clock), A3 = PF4 (MOSI), A4 = PF1 (MISO).
namespace radio {
constexpr uint8_t CE = 9;
constexpr uint8_t CSN = 10;
constexpr uint8_t CLOCK_MASK = _BV(PF5);

inline void writeByte(uint8_t value) {
    for (uint8_t mask = 0x80; mask; mask >>= 1) {
        if (value & mask) PORTF |= _BV(PF4);
        else PORTF &= ~_BV(PF4);
        PINF = CLOCK_MASK; // Writing a one toggles just the clock output.
        PINF = CLOCK_MASK;
    }
}

// Unroll the payload read to keep up with groups of three packets at 2 Mbps.
template<uint8_t bit>
inline __attribute__((always_inline)) void readBit(uint8_t& value) {
    PINF = CLOCK_MASK;
    asm volatile("nop"); // Allow for the AVR input synchronizer.
    if (PINF & _BV(PF1)) value |= _BV(bit);
    PINF = CLOCK_MASK;
}

inline __attribute__((always_inline)) uint8_t readByte() {
    uint8_t value = 0;
    readBit<7>(value);
    readBit<6>(value);
    readBit<5>(value);
    readBit<4>(value);
    readBit<3>(value);
    readBit<2>(value);
    readBit<1>(value);
    readBit<0>(value);
    return value;
}

inline void select() { PORTB &= ~_BV(PB6); } // D10
inline void deselect() { PORTB |= _BV(PB6); }

inline void setRegister(uint8_t reg, uint8_t value) {
    select();
    writeByte(0x20 | reg);
    writeByte(value);
    deselect();
}

inline uint8_t getRegister(uint8_t reg) {
    select();
    writeByte(reg);
    const uint8_t value = readByte();
    deselect();
    return value;
}

inline bool begin(uint8_t channel) {
    pinMode(CE, OUTPUT);
    digitalWrite(CE, LOW);
    digitalWrite(CSN, HIGH);
    pinMode(CSN, OUTPUT);
    pinMode(A2, OUTPUT);
    pinMode(A3, OUTPUT);
    pinMode(A4, INPUT_PULLUP);
    delay(100);
    setRegister(0x00, 0x0c); // Power down, 16-bit CRC
    setRegister(0x01, 0);    // No auto-ack
    setRegister(0x02, 2);    // Only pipe 1
    setRegister(0x03, 3);    // Five address bytes
    setRegister(0x05, channel);
    setRegister(0x06, 0x0e); // 2 Mbps, maximum PA
    setRegister(0x12, 32);   // RX_PW_P1
    setRegister(0x1c, 0);    // Fixed payloads
    select();
    writeByte(0x2b); // W_REGISTER RX_ADDR_P1, universe 3
    const uint8_t address[] = {0xc7, 0xd3, 0x79, 0xa6, 0x4b};
    for (uint8_t byte : address) writeByte(byte);
    deselect();
    select();
    writeByte(0xe2); // FLUSH_RX
    deselect();
    setRegister(0x07, 0x70); // Clear IRQ flags
    setRegister(0x00, 0x0f); // Power up in receive mode
    delay(5);
    if (getRegister(0x05) != channel || getRegister(0x00) != 0x0f) return false;
    digitalWrite(CE, HIGH);
    return true;
}

inline bool receive(uint8_t (&packet)[32]) {
    if (getRegister(0x17) & 1) return false; // FIFO_STATUS.RX_EMPTY
    select();
    writeByte(0x61); // R_RX_PAYLOAD
    for (uint8_t& byte : packet) byte = readByte();
    deselect();
    return true;
}
} // namespace radio

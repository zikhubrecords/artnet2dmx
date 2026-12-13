#pragma once

#include "../../rf-protocol/repair.h"

constexpr uint8_t UNIVERSE = 3;
constexpr uint8_t PIXELS = 16;
constexpr uint8_t MAX_PWM = 16; // Shared 3.3 V rail: start at low brightness.
constexpr uint8_t CHANNELS = PIXELS * 4;
constexpr uint8_t REQUIRED = (CHANNELS + rf::SYMBOL_BYTES - 1) / rf::SYMBOL_BYTES;
constexpr uint32_t REQUIRED_MASK = (1UL << REQUIRED) - 1;

inline uint8_t scale(uint8_t color, uint8_t dimmer) {
    const uint16_t level = (uint16_t(color) * dimmer + 127U) / 255U;
    return (level * MAX_PWM + 127U) / 255U;
}

struct Frame {
    uint8_t slots[rf::DATA_PACKETS * rf::SYMBOL_BYTES];
    uint8_t repairs[2][rf::SYMBOL_BYTES];
    uint32_t mask = 0;
    uint8_t sequence = 0;
    uint32_t lastPacket = 0;

    void accept(const uint8_t* packet, uint32_t now) {
        const uint8_t id = packet[2];
        if (packet[0] != UNIVERSE || id >= rf::DATA_PACKETS + 2) return;
        if (packet[1] != sequence) mask = 0;
        sequence = packet[1];
        lastPacket = now;
        const uint32_t bit = 1UL << id;
        if (mask & bit) return;
        mask |= bit;
        uint8_t* dst = id < rf::DATA_PACKETS ? slots + id * rf::SYMBOL_BYTES
                                              : repairs[id - rf::DATA_PACKETS];
        memcpy(dst, packet + 3, rf::SYMBOL_BYTES);
    }

    bool complete() const { return (mask & REQUIRED_MASK) == REQUIRED_MASK; }
};

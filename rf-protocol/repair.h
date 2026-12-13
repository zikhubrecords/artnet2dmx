#pragma once

#include <avr/pgmspace.h>
#include <string.h>

namespace rf {
constexpr uint8_t DATA_PACKETS = 18;
constexpr uint8_t SYMBOL_BYTES = 29;

// RFC 5510 V(18,18)^-1 * V(18,20), repair columns 18 and 19.
const uint8_t REPAIR_COEFFICIENTS[2][DATA_PACKETS] PROGMEM = {
    {0x92, 0xd9, 0x43, 0x20, 0x4b, 0xad, 0x52, 0x49, 0xdc,
     0xf0, 0xd7, 0xc7, 0xaf, 0x95, 0x71, 0xb7, 0xfb, 0xef},
    {0x1f, 0xcf, 0xb0, 0xef, 0x62, 0x32, 0x7d, 0xd3, 0x60,
     0xe9, 0xde, 0xaf, 0x7d, 0x07, 0xc5, 0xb6, 0x85, 0x04},
};

inline uint8_t multiply(uint8_t a, uint8_t b) {
    uint8_t result = 0;
    while (b != 0) {
        if (b & 1) result ^= a;
        a = (a & 0x80) ? (a << 1) ^ 0x1d : a << 1;
        b >>= 1;
    }
    return result;
}

inline uint8_t inverse(uint8_t value) {
    uint8_t result = 1;
    for (uint8_t power = 254; power != 0; power >>= 1) {
        if (power & 1) result = multiply(result, value);
        value = multiply(value, value);
    }
    return result;
}

inline uint8_t coefficient(uint8_t row, uint8_t symbol) {
    return pgm_read_byte(&REPAIR_COEFFICIENTS[row][symbol]);
}

inline bool recover(uint8_t (&frame)[DATA_PACKETS * SYMBOL_BYTES],
                    const uint8_t (&repairs)[2][SYMBOL_BYTES], uint32_t receivedMask) {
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
            const uint8_t* data = &frame[symbol * SYMBOL_BYTES];
            for (uint8_t i = 0; i < SYMBOL_BYTES; ++i) {
                rhs[row][i] ^= multiply(factor, data[i]);
            }
        }
    }
    uint8_t* first = &frame[missing[0] * SYMBOL_BYTES];
    const uint8_t a = coefficient(firstRow, missing[0]);
    if (count == 1) {
        const uint8_t scale = inverse(a);
        for (uint8_t i = 0; i < SYMBOL_BYTES; ++i) first[i] = multiply(scale, rhs[0][i]);
        return true;
    }
    uint8_t* second = &frame[missing[1] * SYMBOL_BYTES];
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

} // namespace rf

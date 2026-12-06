#pragma once

#include <stdint.h>

// nRF24 channel centers are 2400 MHz + channel. Both ends must match.
constexpr uint8_t RF_CHANNEL = 90; // 2490 MHz; outside the usual licence-exempt band.

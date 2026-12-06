#pragma once

#include <stdint.h>

// nRF24 channel centers are 2400 MHz + channel. Both ends must match.
#ifndef RF_CHANNEL_OVERRIDE
#define RF_CHANNEL_OVERRIDE 90 // 2490 MHz; outside the usual licence-exempt band.
#endif
constexpr uint8_t RF_CHANNEL = RF_CHANNEL_OVERRIDE;

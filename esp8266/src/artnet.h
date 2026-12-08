#pragma once
#include <Arduino.h>
#include <WiFiUdp.h>
#include "config.h"
#include "dmx_uart.h"

struct ArtNetStats {
    uint32_t pollPackets = 0;
    uint32_t dmxPackets = 0;
    uint32_t ignoredPackets = 0;
    uint32_t malformedPackets = 0;
};

class ArtNetReceiver {
public:
    void begin();
    void poll(const NodeConfig& cfg, DmxUart& dmx);
    const ArtNetStats& stats() const { return _stats; }

private:
    WiFiUDP _udp;
    bool _started = false;
    uint8_t _rxBuf[600];
    ArtNetStats _stats;

    void sendPollReply(const NodeConfig& cfg, const IPAddress& remoteIp);
};

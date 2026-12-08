#include "artnet.h"
#include "logger.h"
#include <ESP8266WiFi.h>

static constexpr uint16_t ARTNET_PORT = 6454;
static constexpr uint16_t OP_POLL = 0x2000;
static constexpr uint16_t OP_POLL_REPLY = 0x2100;
static constexpr uint16_t OP_DMX = 0x5000;

void ArtNetReceiver::begin() {
    if (_started) return;
    if (_udp.begin(ARTNET_PORT)) {
        _started = true;
        LOG_INFO("Listening for Art-Net on UDP %u", ARTNET_PORT);
    } else {
        LOG_ERROR("Failed to bind UDP %u", ARTNET_PORT);
    }
}

void ArtNetReceiver::poll(const NodeConfig& cfg, DmxUart& dmx) {
    if (!_started) return;

    // Greedily drain all queued UDP packets to eliminate queue latency
    int packetSize = _udp.parsePacket();
    while (packetSize > 0) {
        int len = _udp.read(_rxBuf, sizeof(_rxBuf));
        if (len < 10 || memcmp(_rxBuf, "Art-Net\0", 8) != 0) {
            _stats.malformedPackets++;
            packetSize = _udp.parsePacket();
            continue;
        }

        uint16_t opcode = (uint16_t)_rxBuf[8] | ((uint16_t)_rxBuf[9] << 8);
        if (opcode == OP_POLL) {
            if (len < 14) {
                _stats.malformedPackets++;
            } else {
                _stats.pollPackets++;
                sendPollReply(cfg, _udp.remoteIP());
            }
        } else if (opcode == OP_DMX) {
            if (len < 18) {
                _stats.malformedPackets++;
            } else {
                uint8_t subUni = _rxBuf[14];
                uint8_t net = _rxBuf[15] & 0x7F;
                uint16_t portAddress = ((uint16_t)net << 8) | subUni;
                uint16_t dmxLen = ((uint16_t)_rxBuf[16] << 8) | _rxBuf[17];

                if (dmxLen > 512 || (18 + dmxLen) > (uint16_t)len) {
                    _stats.malformedPackets++;
                } else if (portAddress == cfg.universe) {
                    _stats.dmxPackets++;
                    dmx.updateFrame(&_rxBuf[18], dmxLen);
                } else {
                    _stats.ignoredPackets++;
                }
            }
        } else {
            _stats.ignoredPackets++;
        }

        packetSize = _udp.parsePacket();
    }
}

void ArtNetReceiver::sendPollReply(const NodeConfig& cfg, const IPAddress& remoteIp) {
    uint8_t reply[239];
    memset(reply, 0, sizeof(reply));

    memcpy(reply, "Art-Net\0", 8);
    reply[8] = (uint8_t)(OP_POLL_REPLY & 0xFF);
    reply[9] = (uint8_t)(OP_POLL_REPLY >> 8);

    IPAddress ip = WiFi.localIP();
    reply[10] = ip[0];
    reply[11] = ip[1];
    reply[12] = ip[2];
    reply[13] = ip[3];

    reply[14] = (uint8_t)(ARTNET_PORT & 0xFF);
    reply[15] = (uint8_t)(ARTNET_PORT >> 8);

    // NetSwitch & SubSwitch for configured universe
    reply[18] = (uint8_t)((cfg.universe >> 8) & 0x7F);
    reply[19] = (uint8_t)((cfg.universe >> 4) & 0x0F);

    // OEM / Status
    reply[20] = 0xFF;
    reply[21] = 0xFF;
    reply[23] = 0xD0; // Normal status, UBEA not present

    // ShortName (18 bytes at offset 26)
    strncpy((char*)&reply[26], cfg.nodeName.c_str(), 17);
    // LongName (64 bytes at offset 44)
    strncpy((char*)&reply[44], "artnet2dmx ESP8266 Art-Net to DMX512 Node", 63);

    // NumPorts = 1 (offset 172..173 big-endian)
    reply[172] = 0x00;
    reply[173] = 0x01;
    // PortTypes[0] = 0x80 (DMX512 output)
    reply[174] = 0x80;
    // GoodOutputA[0] = 0x80 (data transmitted)
    reply[182] = 0x80;
    // SwOut[0] = low 4 bits of universe
    reply[190] = (uint8_t)(cfg.universe & 0x0F);

    // MAC address (offset 201..206)
    uint8_t mac[6];
    WiFi.macAddress(mac);
    memcpy(&reply[201], mac, 6);

    // BindIp (offset 207..210)
    reply[207] = ip[0];
    reply[208] = ip[1];
    reply[209] = ip[2];
    reply[210] = ip[3];
    reply[211] = 0x01;

    // Broadcast reply on subnet broadcast (or remoteIp fallback)
    IPAddress bcast = WiFi.localIP();
    IPAddress mask = WiFi.subnetMask();
    for (int i = 0; i < 4; i++) {
        bcast[i] = bcast[i] | ~mask[i];
    }
    _udp.beginPacket(bcast, ARTNET_PORT);
    _udp.write(reply, sizeof(reply));
    _udp.endPacket();

    if (remoteIp != bcast) {
        _udp.beginPacket(remoteIp, ARTNET_PORT);
        _udp.write(reply, sizeof(reply));
        _udp.endPacket();
    }
}

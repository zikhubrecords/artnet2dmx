#pragma once
#include <Arduino.h>

struct NodeConfig {
    String wifiSsid;
    String wifiPass;
    uint16_t universe = 0;
    String outputPort = "uart1"; // "uart1" (GPIO2 / D4) or "uart0" (GPIO1 / TX)
    String nodeName = "artnet2dmx-esp";
    uint8_t fps = 30;
    String timeoutBehavior = "hold"; // "hold" or "zero"
    uint32_t timeoutMs = 2000;
};

bool loadConfig(NodeConfig& cfg);
bool saveConfig(const NodeConfig& cfg);
void clearWifiConfig(NodeConfig& cfg);
String configToJson(const NodeConfig& cfg, bool includePassword = false);

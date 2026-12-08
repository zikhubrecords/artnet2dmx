#pragma once
#include <Arduino.h>
#include <DNSServer.h>
#include <ESP8266WebServer.h>
#include <ESP8266HTTPUpdateServer.h>
#include "config.h"
#include "artnet.h"
#include "dmx_uart.h"

class WebPortal {
public:
    void begin(NodeConfig* cfg, ArtNetReceiver* artnet, DmxUart* dmx, bool apMode);
    void loop();

private:
    ESP8266WebServer _server{80};
    ESP8266HTTPUpdateServer _httpUpdater;
    DNSServer _dns;
    NodeConfig* _cfg = nullptr;
    ArtNetReceiver* _artnet = nullptr;
    DmxUart* _dmx = nullptr;
    bool _apMode = false;
    bool _pendingReboot = false;
    uint32_t _rebootAtMs = 0;

    void handleRoot();
    void handleStatus();
    void handleScan();
    void handleSaveConfig();
    void handleLogs();
    void handleResetWifi();
    void handleUpdateForm();
    void handleNotFound();
};

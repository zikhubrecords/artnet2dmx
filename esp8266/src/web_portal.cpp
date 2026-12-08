#include "web_portal.h"
#include "web_ui.h"
#include "logger.h"
#include <ESP8266WiFi.h>

void WebPortal::begin(NodeConfig* cfg, ArtNetReceiver* artnet, DmxUart* dmx, bool apMode) {
    _cfg = cfg;
    _artnet = artnet;
    _dmx = dmx;
    _apMode = apMode;

    if (_apMode) {
        _dns.start(53, "*", WiFi.softAPIP());
        LOG_INFO("Captive Portal DNS started on %s", WiFi.softAPIP().toString().c_str());
    }

    _server.on("/", HTTP_GET, [this]() { handleRoot(); });
    _server.on("/api/status", HTTP_GET, [this]() { handleStatus(); });
    _server.on("/api/scan", HTTP_GET, [this]() { handleScan(); });
    _server.on("/api/config", HTTP_POST, [this]() { handleSaveConfig(); });
    _server.on("/api/logs", HTTP_GET, [this]() { handleLogs(); });
    _server.on("/api/reset-wifi", HTTP_POST, [this]() { handleResetWifi(); });
    // Register GET /update before ESP8266HTTPUpdateServer::setup():
    // ESP8266WebServer uses first-match handler precedence, so our styled
    // UPDATE_HTML handles GET /update while _httpUpdater handles POST /update.
    _server.on("/update", HTTP_GET, [this]() { handleUpdateForm(); });
    _server.onNotFound([this]() { handleNotFound(); });

    _httpUpdater.setup(&_server, "/update");

    _server.begin();
    LOG_INFO("HTTP server & Styled Web OTA (/update) started on port 80");
}

void WebPortal::loop() {
    if (_apMode) {
        _dns.processNextRequest();
    }
    _server.handleClient();

    if (_pendingReboot && (int32_t)(millis() - _rebootAtMs) >= 0) {
        LOG_INFO("Rebooting...");
        delay(100);
        ESP.restart();
    }
}

void WebPortal::handleRoot() {
    _server.send_P(200, "text/html", INDEX_HTML);
}

void WebPortal::handleUpdateForm() {
    _server.send_P(200, "text/html", UPDATE_HTML);
}

void WebPortal::handleStatus() {
    String ip = _apMode ? WiFi.softAPIP().toString() : WiFi.localIP().toString();
    int32_t rssi = _apMode ? 0 : WiFi.RSSI();
    const auto& st = _artnet->stats();

    String j = "{";
    j += "\"mode\":\"" + String(_apMode ? "AP Setup" : "STA Live") + "\",";
    j += "\"ip\":\"" + ip + "\",";
    j += "\"rssi\":" + String(rssi) + ",";
    j += "\"poll\":" + String(st.pollPackets) + ",";
    j += "\"dmx\":" + String(st.dmxPackets) + ",";
    j += "\"ignored\":" + String(st.ignoredPackets) + ",";
    j += "\"malformed\":" + String(st.malformedPackets) + ",";
    j += "\"frames\":" + String(_dmx->framesSent()) + ",";
    j += "\"config\":" + configToJson(*_cfg, false);
    j += "}";
    _server.send(200, "application/json", j);
}

void WebPortal::handleScan() {
    int n = WiFi.scanNetworks();
    String j = "[";
    for (int i = 0; i < n; i++) {
        if (i > 0) j += ',';
        String ssid = WiFi.SSID(i);
        ssid.replace("\\", "\\\\");
        ssid.replace("\"", "\\\"");
        j += "{\"ssid\":\"" + ssid + "\",\"rssi\":" + String(WiFi.RSSI(i)) + "}";
    }
    j += "]";
    WiFi.scanDelete();
    _server.send(200, "application/json", j);
}

void WebPortal::handleSaveConfig() {
    if (_server.hasArg("wifiSsid")) {
        _cfg->wifiSsid = _server.arg("wifiSsid");
        _cfg->wifiSsid.trim();
    }
    if (_server.hasArg("wifiPass") && _server.arg("wifiPass").length() > 0) {
        _cfg->wifiPass = _server.arg("wifiPass");
    }
    if (_server.hasArg("universe")) {
        long u = _server.arg("universe").toInt();
        _cfg->universe = (uint16_t)constrain(u, 0, 32767);
    }
    if (_server.hasArg("outputPort")) {
        String p = _server.arg("outputPort");
        if (p == "uart0" || p == "uart1") _cfg->outputPort = p;
    }
    if (_server.hasArg("nodeName")) {
        String n = _server.arg("nodeName");
        n.trim();
        if (n.length() > 0) _cfg->nodeName = n.substring(0, 17);
    }
    if (_server.hasArg("fps")) {
        long f = _server.arg("fps").toInt();
        _cfg->fps = (uint8_t)constrain(f, 1, 30);
    }
    if (_server.hasArg("timeoutBehavior")) {
        String b = _server.arg("timeoutBehavior");
        if (b == "hold" || b == "zero") _cfg->timeoutBehavior = b;
    }
    if (_server.hasArg("timeoutMs")) {
        long t = _server.arg("timeoutMs").toInt();
        _cfg->timeoutMs = (uint32_t)max(0L, t);
    }

    saveConfig(*_cfg);
    LOG_INFO("Config saved (U%u, %s, %u Hz). Scheduling reboot.",
             _cfg->universe, _cfg->outputPort.c_str(), _cfg->fps);

    _server.send(200, "application/json", "{\"ok\":true}");
    _pendingReboot = true;
    _rebootAtMs = millis() + 600;
}

void WebPortal::handleLogs() {
    _server.send(200, "application/json", loggerGetJson());
}

void WebPortal::handleResetWifi() {
    clearWifiConfig(*_cfg);
    LOG_WARN("Wi-Fi config cleared via Web UI. Rebooting into AP mode.");
    _server.send(200, "application/json", "{\"ok\":true}");
    _pendingReboot = true;
    _rebootAtMs = millis() + 600;
}

void WebPortal::handleNotFound() {
    if (_apMode) {
        _server.sendHeader("Location", String("http://") + WiFi.softAPIP().toString() + "/", true);
        _server.send(302, "text/plain", "");
    } else {
        _server.send(404, "text/plain", "Not found");
    }
}

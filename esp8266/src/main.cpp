#include <Arduino.h>
#include <ArduinoOTA.h>
#include <ESP8266WiFi.h>
#include <ESP8266mDNS.h>
#include "config.h"
#include "logger.h"
#include "dmx_uart.h"
#include "artnet.h"
#include "web_portal.h"

static constexpr uint8_t RESET_BTN_PIN = 0; // GPIO0 / FLASH button on NodeMCU / D1 Mini
static const char* AP_SSID = "ArtNet2DMX-Setup";

static NodeConfig g_cfg;
static DmxUart g_dmx;
static ArtNetReceiver g_artnet;
static WebPortal g_portal;
static bool g_apMode = false;
static uint32_t g_btnLowSinceMs = 0;

static void startCaptivePortal() {
    g_apMode = true;
    WiFi.mode(WIFI_AP);
    WiFi.setSleepMode(WIFI_NONE_SLEEP);
    WiFi.softAPConfig(IPAddress(192, 168, 4, 1),
                      IPAddress(192, 168, 4, 1),
                      IPAddress(255, 255, 255, 0));
    WiFi.softAP(AP_SSID);
    LOG_WARN("Entered Captive Portal AP mode: SSID='%s' IP=%s",
             AP_SSID, WiFi.softAPIP().toString().c_str());
}

static bool connectStation() {
    if (g_cfg.wifiSsid.length() == 0) {
        return false;
    }

    WiFi.mode(WIFI_STA);
    WiFi.setSleepMode(WIFI_NONE_SLEEP); // Eliminates 100-300ms modem sleep UDP spikes
    WiFi.hostname(g_cfg.nodeName);
    WiFi.begin(g_cfg.wifiSsid.c_str(), g_cfg.wifiPass.c_str());
    LOG_INFO("Connecting to Wi-Fi '%s'...", g_cfg.wifiSsid.c_str());

    uint32_t startMs = millis();
    while (WiFi.status() != WL_CONNECTED && (millis() - startMs) < 15000) {
        delay(250);
    }

    if (WiFi.status() == WL_CONNECTED) {
        LOG_INFO("Connected! IP=%s RSSI=%d dBm",
                 WiFi.localIP().toString().c_str(), WiFi.RSSI());
        return true;
    }

    LOG_ERROR("Wi-Fi connection timed out; falling back to Captive Portal.");
    return false;
}

static void setupOta() {
    ArduinoOTA.setHostname(g_cfg.nodeName.c_str());
    ArduinoOTA.onStart([]() {
        g_dmx.setPaused(true);
        LOG_WARN("OTA update started; DMX paused");
    });
    ArduinoOTA.onEnd([]() {
        LOG_INFO("OTA update complete; rebooting");
    });
    ArduinoOTA.onError([](ota_error_t error) {
        g_dmx.setPaused(false);
        LOG_ERROR("OTA error (%u)", (unsigned)error);
    });
    ArduinoOTA.begin();
    LOG_INFO("ArduinoOTA ready (hostname: %s.local)", g_cfg.nodeName.c_str());
}

void setup() {
    pinMode(RESET_BTN_PIN, INPUT_PULLUP);

    bool loaded = loadConfig(g_cfg);
    loggerInit(g_cfg.outputPort != "uart0");
    LOG_INFO("artnet2dmx ESP8266 @ %u MHz starting (%s)",
             ESP.getCpuFreqMHz(),
             loaded ? "loaded config" : "default config");

    // Hold FLASH (GPIO0) for 2.5s at boot to force Captive Portal reset
    if (digitalRead(RESET_BTN_PIN) == LOW) {
        uint32_t t0 = millis();
        while (digitalRead(RESET_BTN_PIN) == LOW && (millis() - t0) < 2500) {
            delay(50);
        }
        if (digitalRead(RESET_BTN_PIN) == LOW) {
            LOG_WARN("Boot button held: clearing Wi-Fi credentials");
            clearWifiConfig(g_cfg);
        }
    }

    if (!connectStation()) {
        startCaptivePortal();
    } else {
        if (MDNS.begin(g_cfg.nodeName.c_str())) {
            MDNS.addService("http", "tcp", 80);
            LOG_INFO("mDNS ready: http://%s.local", g_cfg.nodeName.c_str());
        }
        setupOta();
        g_artnet.begin();
    }

    g_dmx.begin(g_cfg);
    g_portal.begin(&g_cfg, &g_artnet, &g_dmx, g_apMode);
}

void loop() {
    // Hold FLASH (GPIO0) for 3s during runtime to reset Wi-Fi into Captive Portal
    if (digitalRead(RESET_BTN_PIN) == LOW) {
        if (g_btnLowSinceMs == 0) {
            g_btnLowSinceMs = millis();
        } else if ((millis() - g_btnLowSinceMs) > 3000) {
            LOG_WARN("FLASH button held 3s: clearing Wi-Fi & rebooting");
            clearWifiConfig(g_cfg);
            delay(100);
            ESP.restart();
        }
    } else {
        g_btnLowSinceMs = 0;
    }

    if (!g_apMode) {
        ArduinoOTA.handle();
        MDNS.update();
        g_artnet.poll(g_cfg, g_dmx);
    }
    g_dmx.tick(g_cfg);
    g_portal.loop();
}

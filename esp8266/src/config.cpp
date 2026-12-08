#include "config.h"
#include <LittleFS.h>

static const char* CONFIG_PATH = "/config.json";

static String escapeJson(const String& s) {
    String out;
    out.reserve(s.length() + 8);
    for (size_t i = 0; i < s.length(); i++) {
        char c = s[i];
        if (c == '"') out += "\\\"";
        else if (c == '\\') out += "\\\\";
        else if (c == '\n') out += "\\n";
        else if (c == '\r') out += "\\r";
        else out += c;
    }
    return out;
}

static bool extractJsonString(const String& json, const char* key, String& out) {
    String pattern = String("\"") + key + "\"";
    int idx = json.indexOf(pattern);
    if (idx < 0) return false;
    int colon = json.indexOf(':', idx + pattern.length());
    if (colon < 0) return false;
    int q1 = json.indexOf('"', colon + 1);
    if (q1 < 0) return false;
    String val;
    for (int i = q1 + 1; i < (int)json.length(); i++) {
        char c = json[i];
        if (c == '\\' && i + 1 < (int)json.length()) {
            char next = json[++i];
            if (next == 'n') val += '\n';
            else if (next == 'r') val += '\r';
            else val += next;
        } else if (c == '"') {
            out = val;
            return true;
        } else {
            val += c;
        }
    }
    return false;
}

static bool extractJsonUint(const String& json, const char* key, uint32_t& out) {
    String pattern = String("\"") + key + "\"";
    int idx = json.indexOf(pattern);
    if (idx < 0) return false;
    int colon = json.indexOf(':', idx + pattern.length());
    if (colon < 0) return false;
    int pos = colon + 1;
    while (pos < (int)json.length() && (json[pos] == ' ' || json[pos] == '\t')) pos++;
    if (pos >= (int)json.length() || !isDigit(json[pos])) return false;
    out = (uint32_t)json.substring(pos).toInt();
    return true;
}

bool loadConfig(NodeConfig& cfg) {
    if (!LittleFS.begin()) {
        return false;
    }
    if (!LittleFS.exists(CONFIG_PATH)) {
        return false;
    }
    File f = LittleFS.open(CONFIG_PATH, "r");
    if (!f) return false;
    String json = f.readString();
    f.close();

    extractJsonString(json, "wifiSsid", cfg.wifiSsid);
    extractJsonString(json, "wifiPass", cfg.wifiPass);
    extractJsonString(json, "outputPort", cfg.outputPort);
    extractJsonString(json, "nodeName", cfg.nodeName);
    extractJsonString(json, "timeoutBehavior", cfg.timeoutBehavior);

    uint32_t u = 0;
    if (extractJsonUint(json, "universe", u)) {
        cfg.universe = (uint16_t)min<uint32_t>(u, 32767);
    }
    if (extractJsonUint(json, "fps", u)) {
        cfg.fps = (uint8_t)constrain(u, 1, 30);
    }
    if (extractJsonUint(json, "timeoutMs", u)) {
        cfg.timeoutMs = u;
    }

    if (cfg.outputPort != "uart0" && cfg.outputPort != "uart1") {
        cfg.outputPort = "uart1";
    }
    if (cfg.timeoutBehavior != "hold" && cfg.timeoutBehavior != "zero") {
        cfg.timeoutBehavior = "hold";
    }
    if (cfg.nodeName.length() == 0) {
        cfg.nodeName = "artnet2dmx-esp";
    }
    return true;
}

bool saveConfig(const NodeConfig& cfg) {
    if (!LittleFS.begin()) {
        return false;
    }
    File f = LittleFS.open(CONFIG_PATH, "w");
    if (!f) return false;
    f.print(configToJson(cfg, true));
    f.close();
    return true;
}

void clearWifiConfig(NodeConfig& cfg) {
    cfg.wifiSsid = "";
    cfg.wifiPass = "";
    saveConfig(cfg);
}

String configToJson(const NodeConfig& cfg, bool includePassword) {
    String j = "{";
    j += "\"wifiSsid\":\"" + escapeJson(cfg.wifiSsid) + "\",";
    if (includePassword) {
        j += "\"wifiPass\":\"" + escapeJson(cfg.wifiPass) + "\",";
    }
    j += "\"universe\":" + String(cfg.universe) + ",";
    j += "\"outputPort\":\"" + escapeJson(cfg.outputPort) + "\",";
    j += "\"nodeName\":\"" + escapeJson(cfg.nodeName) + "\",";
    j += "\"fps\":" + String(cfg.fps) + ",";
    j += "\"timeoutBehavior\":\"" + escapeJson(cfg.timeoutBehavior) + "\",";
    j += "\"timeoutMs\":" + String(cfg.timeoutMs);
    j += "}";
    return j;
}

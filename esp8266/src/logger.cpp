#include "logger.h"

static constexpr size_t LOG_CAPACITY = 48;
static constexpr size_t LOG_LINE_LEN = 128;

static char g_lines[LOG_CAPACITY][LOG_LINE_LEN];
static size_t g_head = 0;
static size_t g_count = 0;
static uint32_t g_seq = 0;
static bool g_serialEnabled = true;

void loggerInit(bool serialEnabled) {
    g_serialEnabled = serialEnabled;
    if (g_serialEnabled) {
        Serial.begin(115200);
        delay(50);
    }
}

void logLine(const char* level, const char* fmt, ...) {
    char msg[96];
    va_list args;
    va_start(args, fmt);
    vsnprintf(msg, sizeof(msg), fmt, args);
    va_end(args);

    char full[LOG_LINE_LEN];
    snprintf(full, sizeof(full), "[%lu.%03lu] %s: %s",
             millis() / 1000, millis() % 1000, level, msg);

    if (g_serialEnabled) {
        Serial.println(full);
    }

    strncpy(g_lines[g_head], full, LOG_LINE_LEN - 1);
    g_lines[g_head][LOG_LINE_LEN - 1] = '\0';
    g_head = (g_head + 1) % LOG_CAPACITY;
    if (g_count < LOG_CAPACITY) {
        g_count++;
    }
    g_seq++;
}

String loggerGetJson() {
    String out = "{\"seq\":";
    out += String(g_seq);
    out += ",\"lines\":[";
    size_t start = (g_head + LOG_CAPACITY - g_count) % LOG_CAPACITY;
    for (size_t i = 0; i < g_count; i++) {
        size_t idx = (start + i) % LOG_CAPACITY;
        if (i > 0) out += ',';
        out += '"';
        for (size_t j = 0; g_lines[idx][j] != '\0'; j++) {
            char c = g_lines[idx][j];
            if (c == '"') out += "\\\"";
            else if (c == '\\') out += "\\\\";
            else if (c >= 32) out += c;
        }
        out += '"';
    }
    out += "]}";
    return out;
}

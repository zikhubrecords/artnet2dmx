#pragma once
#include <Arduino.h>
#include <stdarg.h>

void loggerInit(bool serialEnabled);
void logLine(const char* level, const char* fmt, ...);
String loggerGetJson();

#define LOG_INFO(...)  logLine("INFO", __VA_ARGS__)
#define LOG_WARN(...)  logLine("WARN", __VA_ARGS__)
#define LOG_ERROR(...) logLine("ERROR", __VA_ARGS__)

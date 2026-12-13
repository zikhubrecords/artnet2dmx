#include <Arduino.h>
#include <Adafruit_NeoPixel.h>
#include "fixture.h"
#include "radio.h"

namespace {
constexpr uint8_t RF_CHANNEL = 90;
constexpr uint8_t DATA_PIN = 11;
constexpr uint16_t SIGNAL_TIMEOUT_MS = 1000;
Adafruit_NeoPixel ring(PIXELS, DATA_PIN, NEO_GRB + NEO_KHZ800);
Frame frame;
bool ready = false;
bool active = false;
uint32_t shownAt = 0;
uint32_t displayed = 0;
uint32_t repaired = 0;
uint32_t incomplete = 0;

void display() {
    if (!frame.complete()) {
        if (!rf::recover(frame.slots, frame.repairs, frame.mask)) {
            ++incomplete;
            return;
        }
        ++repaired;
    }
    for (uint8_t i = 0; i < PIXELS; ++i) {
        const uint8_t* p = frame.slots + 4 * i;
        ring.setPixelColor(i, scale(p[1], p[0]), scale(p[2], p[0]), scale(p[3], p[0]));
    }
    ring.show();
    ++displayed;
    active = true;
    shownAt = millis();
}
} // namespace

void setup() {
    Serial.begin(115200);
    ring.begin();
    ring.clear();
    ring.show();
    ready = radio::begin(RF_CHANNEL);
}

void loop() {
    uint8_t packet[32];
    if (ready && radio::receive(packet)) {
        frame.accept(packet, micros());
    }
    // A NeoPixel write blocks for ~480 us. Wait for the last repair packet
    // or a quiet radio so the write cannot interrupt the middle of a burst.
    if (frame.mask && ((frame.mask & (1UL << 19)) || micros() - frame.lastPacket >= 2000)) {
        display();
        frame.mask = 0;
    }
    if (active && millis() - shownAt >= SIGNAL_TIMEOUT_MS) {
        ring.clear();
        ring.show();
        active = false;
    }
    if (!frame.mask && Serial.available() && Serial.read() == '?' && Serial.availableForWrite() >= 40) {
        Serial.print(ready ? F("R 3 ") : F("E 3 "));
        Serial.print(displayed);
        Serial.print(' ');
        Serial.print(repaired);
        Serial.print(' ');
        Serial.println(incomplete);
    }
}

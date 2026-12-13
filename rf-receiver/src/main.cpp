#include <Arduino.h>
#include <Adafruit_NeoPixel.h>
#include <EEPROM.h>
#include <RF24.h>
#include <util/atomic.h>
#include <util/crc16.h>
#include "../../rf-protocol/repair.h"

namespace {
constexpr uint8_t RF_CHANNEL = 90; // 2490 MHz
using rf::DATA_PACKETS;
using rf::SYMBOL_BYTES;
constexpr uint16_t DMX_SLOTS = 512;
constexpr uint32_t DATA_MASK = (1UL << DATA_PACKETS) - 1;
constexpr uint32_t SIGNAL_TIMEOUT_MS = 1000;
constexpr uint32_t LONG_PRESS_MS = 1000;
constexpr uint8_t BUTTON_PIN = 4;
constexpr uint8_t LED_DATA_PIN = 3;
constexpr uint16_t BREATH_PERIOD_MS = 1000; // 60 BPM, one full rise and fall.
constexpr uint16_t STATUS_PULSE_MS = 500;
constexpr uint8_t LOSS_FLASH_MS = 50;
constexpr uint8_t LED_SAMPLE_MS = 8;
constexpr uint8_t LED_PEAK_PWM = 32;
constexpr uint8_t LED_IDLE_PWM = 6;
constexpr uint8_t BREATH_FLOOR = 64; // Perceptual level, before gamma correction.
constexpr uint8_t COLORS[] = {0b001, 0b010, 0b100, 0b011};
constexpr uint8_t ADDRESSES[][5] = {
    {0x35, 0xD3, 0x79, 0xA6, 0x4B},
    {0x6A, 0xD3, 0x79, 0xA6, 0x4B},
    {0x9C, 0xD3, 0x79, 0xA6, 0x4B},
    {0xC7, 0xD3, 0x79, 0xA6, 0x4B},
};

RF24 radio(9, 10);
Adafruit_NeoPixel statusLed(1, LED_DATA_PIN, NEO_GRB + NEO_KHZ800);
bool radioReady = false;
uint8_t universe = 0;
uint8_t choice = 0;
bool setupMode = false;

// The main loop assembles into its own buffer; only a DMX break can take
// ownership of a completed buffer. A newer frame can replace a pending frame.
uint8_t frames[3][DATA_PACKETS * SYMBOL_BYTES];
volatile uint8_t active = 0;
volatile uint8_t pending = 1;
volatile bool pendingReady = false;
uint8_t staging = 2;
uint8_t repairs[2][SYMBOL_BYTES];
uint32_t receivedMask = 0;
uint8_t sequence = 0;
bool assembling = false;
bool frameFinished = false;
bool hasSignal = false;
uint32_t lastCompleteMs = 0;
uint32_t sequenceStartedMs = 0;

uint32_t goodFrames = 0;
uint32_t repairedFrames = 0;
uint32_t lostFrames = 0;
uint32_t lastIncompleteMask = 0;
uint16_t lastCrc = 0;
bool lossFlashActive = false;
uint32_t lastLossMs = 0;

// Timer1 at F_CPU / 64; these durations are exact at both supported clocks.
constexpr uint16_t TIMER_TICKS_PER_US_DIVISOR = 64000000UL / F_CPU;
constexpr uint16_t BREAK_TICKS = 120 / TIMER_TICKS_PER_US_DIVISOR;
constexpr uint16_t MARK_TICKS = 16 / TIMER_TICKS_PER_US_DIVISOR;
constexpr uint16_t FRAME_TICKS = 33336 / TIMER_TICKS_PER_US_DIVISOR;
constexpr uint16_t UART_DIVISOR = F_CPU / (16UL * 250000UL) - 1;
// One pixel takes ~30 us on the wire. Leave margin before the next break.
constexpr int16_t LED_GUARD_TICKS = 128 / TIMER_TICKS_PER_US_DIVISOR;

enum class DmxPhase : uint8_t { BREAK, MARK, DATA };
volatile DmxPhase nextDmxPhase = DmxPhase::BREAK;
uint16_t nextBreak = 0;
uint16_t txSlot = 0;

void startDmx() {
    ATOMIC_BLOCK(ATOMIC_RESTORESTATE) {
        UCSR1B = 0;
        DDRD |= _BV(PD3); // Pro Micro D1/TXO
        PORTD |= _BV(PD3);
        UBRR1 = UART_DIVISOR;
        UCSR1A = 0;
        UCSR1C = _BV(USBS1) | _BV(UCSZ11) | _BV(UCSZ10); // 250000, 8N2
        TCCR1A = 0;
        TCCR1B = 0;
        TCNT1 = 0;
        OCR1A = FRAME_TICKS;
        TIFR1 = _BV(OCF1A);
        TIMSK1 = _BV(OCIE1A);
        TCCR1B = _BV(CS11) | _BV(CS10);
    }
}

void publish() {
    ATOMIC_BLOCK(ATOMIC_RESTORESTATE) {
        const uint8_t nextStaging = pending;
        pending = staging;
        staging = nextStaging;
        pendingReady = true;
    }
}

void noteLoss(uint8_t count, uint32_t now) {
    lostFrames += count;
    lastLossMs = now;
    lossFlashActive = true;
}

void discardIncompleteFrame(uint32_t now) {
    if (frameFinished) return;
    lastIncompleteMask = receivedMask;
    frameFinished = true;
    noteLoss(1, now);
}

void receivePacket(const uint8_t* packet) {
    const uint8_t symbol = packet[2];
    if (packet[0] != universe || symbol >= DATA_PACKETS + 2) return;
    if (!assembling || sequence != packet[1]) {
        const uint32_t now = millis();
        if (assembling) {
            discardIncompleteFrame(now);
            const uint8_t delta = packet[1] - sequence;
            if (delta > 1 && delta < 128) noteLoss(delta - 1, now);
        }
        sequence = packet[1];
        sequenceStartedMs = now;
        receivedMask = 0;
        assembling = true;
        frameFinished = false;
    }
    const uint32_t bit = 1UL << symbol;
    if (frameFinished || (receivedMask & bit)) return;
    receivedMask |= bit;
    if (symbol < DATA_PACKETS) {
        memcpy(&frames[staging][symbol * SYMBOL_BYTES], packet + 3, SYMBOL_BYTES);
        // The sender sends repairs last; don't try decoding on each data packet.
        if ((receivedMask & DATA_MASK) != DATA_MASK) return;
    } else {
        memcpy(repairs[symbol - DATA_PACKETS], packet + 3, SYMBOL_BYTES);
        if (!rf::recover(frames[staging], repairs, receivedMask)) {
            // The final repair symbol ends the sender's burst.
            if (symbol == DATA_PACKETS + 1) discardIncompleteFrame(millis());
            return;
        }
        ++repairedFrames;
    }

    lastCrc = 0xffff;
    for (uint16_t slot = 0; slot < DMX_SLOTS; ++slot) {
        lastCrc = _crc16_update(lastCrc, frames[staging][slot]);
    }
    publish();
    ++goodFrames;
    frameFinished = true;
    lastCompleteMs = millis();
    hasSignal = true;
}

void selectUniverse(uint8_t value) {
    if (universe != value) {
        memset(frames[staging], 0, sizeof(frames[staging]));
        publish();
    }
    universe = value;
    hasSignal = false;
    assembling = false;
    lossFlashActive = false;
    goodFrames = repairedFrames = lostFrames = lastIncompleteMask = 0;
    lastCrc = 0;
    if (radioReady) {
        radio.stopListening();
        radio.flush_rx();
        radio.openReadingPipe(1, ADDRESSES[universe]);
        radio.startListening();
    }
}

void handleButton(uint32_t now) {
    static bool rawPressed = false;
    static bool pressed = false;
    static bool longPress = false;
    static uint32_t changedAt = 0;
    static uint32_t pressedAt = 0;
    const bool down = digitalRead(BUTTON_PIN) == LOW;
    if (down != rawPressed) {
        rawPressed = down;
        changedAt = now;
    }
    if (pressed != rawPressed && now - changedAt >= 25) {
        pressed = rawPressed;
        if (pressed) {
            pressedAt = now;
            longPress = false;
        } else if (setupMode && !longPress) {
            choice = (choice + 1) % 4;
        }
    }
    if (!pressed || longPress || now - pressedAt < LONG_PRESS_MS) return;
    longPress = true;
    if (setupMode) {
        EEPROM.update(0, choice);
        if (choice != universe) selectUniverse(choice);
    } else {
        choice = universe;
    }
    setupMode = !setupMode;
}

enum class LedMode : uint8_t { Idle, Receiving, Setup, Fault };

void updateLed(uint32_t now) {
    static LedMode mode = LedMode::Idle;
    static uint32_t cycleStart = 0;
    static uint32_t sampledAt = 0;
    static uint32_t shown = 0;

    LedMode desired = LedMode::Idle;
    if (!radioReady) desired = LedMode::Fault;
    else if (setupMode) desired = LedMode::Setup;
    else if (hasSignal) desired = LedMode::Receiving;

    if (mode != desired) {
        mode = desired;
        cycleStart = now;
    }
    if (lossFlashActive && now - lastLossMs >= LOSS_FLASH_MS) lossFlashActive = false;
    const bool showLoss = lossFlashActive && (mode == LedMode::Receiving || mode == LedMode::Idle);
    // Skip animation work while the USART is still sending the DMX frame.
    if ((!showLoss && now - sampledAt < LED_SAMPLE_MS) || (UCSR1B & _BV(UDRIE1)) ||
        !(UCSR1A & _BV(TXC1)) || !statusLed.canShow()) return;
    sampledAt = now;

    uint8_t brightness = LED_IDLE_PWM;
    uint8_t color = 0b111; // White for idle or radio fault.
    if (showLoss) {
        brightness = LED_PEAK_PWM;
    } else if (mode != LedMode::Idle) {
        const uint16_t period = mode == LedMode::Receiving ? BREATH_PERIOD_MS : STATUS_PULSE_MS;
        const uint32_t elapsed = now - cycleStart;
        const uint16_t phase = elapsed % period;
        cycleStart = now - phase;
        // Start at the sine trough. Gamma makes the sinusoidal envelope
        // approximate a smooth change in perceived brightness.
        const uint8_t angle = 192 + (phase * 256UL) / period;
        const uint8_t wave = Adafruit_NeoPixel::sine8(angle);
        const uint8_t floor = mode == LedMode::Receiving ? BREATH_FLOOR : 0;
        const uint8_t level = floor + (wave * (255U - floor) + 127U) / 255U;
        brightness = (Adafruit_NeoPixel::gamma8(level) * LED_PEAK_PWM + 127U) / 255U;
        if (mode == LedMode::Receiving) color = COLORS[universe];
        else if (mode == LedMode::Setup) color = COLORS[choice];
    }

    const uint32_t pixel = Adafruit_NeoPixel::Color((color & 1) ? brightness : 0,
                                                  (color & 2) ? brightness : 0,
                                                  (color & 4) ? brightness : 0);
    if (pixel == shown) return;
    statusLed.setPixelColor(0, pixel);
    ATOMIC_BLOCK(ATOMIC_RESTORESTATE) {
        // TXC1 means the final stop bit has left the wire. NeoPixel masks
        // interrupts during the write, so don't start it near a DMX edge.
        if (nextDmxPhase == DmxPhase::BREAK && !(UCSR1B & _BV(UDRIE1)) &&
            (UCSR1A & _BV(TXC1)) &&
            static_cast<int16_t>(OCR1A - TCNT1) > LED_GUARD_TICKS) {
            statusLed.show();
            shown = pixel;
        }
    }
}

void handleUsb() {
    const int command = Serial.read();
    if (command >= '0' && command <= '3' && !setupMode) {
        selectUniverse(command - '0'); // bench selection, never persisted
    } else if (command == '?' && Serial.availableForWrite() >= 53) {
        // Keep the entire report shorter than a USB endpoint buffer.
        char report[54];
        const int length = snprintf(report, sizeof(report), "%c %u %lu %lu %lu %04x %05lx\n",
            radioReady ? 'R' : 'E', universe, goodFrames, repairedFrames, lostFrames,
            lastCrc, lastIncompleteMask);
        Serial.write(reinterpret_cast<const uint8_t*>(report), length);
    }
}
} // namespace

ISR(TIMER1_COMPA_vect) {
    switch (nextDmxPhase) {
    case DmxPhase::BREAK:
        UCSR1B = 0;
        PORTD &= ~_BV(PD3);
        nextBreak = TCNT1 + FRAME_TICKS;
        OCR1A = TCNT1 + BREAK_TICKS;
        if (pendingReady) {
            const uint8_t previous = active;
            active = pending;
            pending = previous;
            pendingReady = false;
        }
        nextDmxPhase = DmxPhase::MARK;
        break;
    case DmxPhase::MARK:
        PORTD |= _BV(PD3);
        OCR1A = TCNT1 + MARK_TICKS;
        nextDmxPhase = DmxPhase::DATA;
        break;
    case DmxPhase::DATA:
        txSlot = 0;
        UCSR1B = _BV(TXEN1) | _BV(UDRIE1);
        OCR1A = nextBreak;
        nextDmxPhase = DmxPhase::BREAK;
        break;
    }
}

ISR(USART1_UDRE_vect) {
    UDR1 = txSlot == 0 ? 0 : frames[active][txSlot - 1];
    if (++txSlot > DMX_SLOTS) {
        UCSR1A = _BV(TXC1); // Clear any earlier completion before the final slot finishes.
        UCSR1B = _BV(TXEN1);
    }
}

void setup() {
    Serial.begin(115200);
    pinMode(BUTTON_PIN, INPUT_PULLUP);
    statusLed.begin();
    statusLed.show(); // Start dark; DMX has not started yet.
    radioReady = radio.begin() && radio.setDataRate(RF24_2MBPS);
    if (radioReady) {
        radio.setAutoAck(false);
        radio.setChannel(RF_CHANNEL);
        radio.setCRCLength(RF24_CRC_16);
        radio.setPayloadSize(32);
    }
    const uint8_t saved = EEPROM.read(0);
    selectUniverse(saved < 4 ? saved : 0);
    startDmx();
}

void loop() {
    while (radioReady && radio.available()) {
        uint8_t packet[32];
        radio.read(packet, sizeof(packet));
        receivePacket(packet);
    }
    const uint32_t now = millis();
    if (hasSignal && now - lastCompleteMs >= SIGNAL_TIMEOUT_MS) hasSignal = false;
    if (assembling && now - sequenceStartedMs >= SIGNAL_TIMEOUT_MS) {
        discardIncompleteFrame(now);
        assembling = false;
    }
    handleButton(now);
    updateLed(now);
    handleUsb();
}

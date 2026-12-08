#pragma once
#include <Arduino.h>
#include "config.h"

class DmxUart {
public:
    void begin(const NodeConfig& cfg);
    void updateFrame(const uint8_t* slots, uint16_t len);
    void tick(const NodeConfig& cfg);
    void setPaused(bool paused) { _paused = paused; }

    uint32_t framesSent() const { return _framesSent; }
    bool hasReceived() const { return _hasReceived; }
    uint32_t lastUpdateMs() const { return _lastUpdateMs; }

private:
    enum class TxState : uint8_t {
        IDLE,
        SENDING,
        DRAINING
    };

    HardwareSerial* _uart = nullptr;
    uint8_t _frame[513] = {0};
    uint8_t _txBuf[513] = {0};
    bool _hasReceived = false;
    bool _dirty = false;
    bool _paused = false;

    TxState _state = TxState::IDLE;
    uint16_t _txPos = 0;
    uint32_t _lastUpdateMs = 0;
    uint32_t _frameStartMs = 0;
    uint32_t _fifoEmptyAtUs = 0;
    uint32_t _framesSent = 0;

    void startFrame(bool blank);
};

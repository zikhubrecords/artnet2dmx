#include "dmx_uart.h"
#include "logger.h"

static constexpr uint32_t MIN_FRAME_PERIOD_MS = 33; // 30 Hz exactly (~33.3 ms per frame)

void DmxUart::begin(const NodeConfig& cfg) {
    if (cfg.outputPort == "uart0") {
        _uart = &Serial;
    } else {
        _uart = &Serial1;
    }
    _uart->begin(250000, SERIAL_8N2);
    memset(_frame, 0, sizeof(_frame));
    memset(_txBuf, 0, sizeof(_txBuf));
    _hasReceived = false;
    _dirty = false;
    _paused = false;
    _state = TxState::IDLE;
    _frameStartMs = millis();

    LOG_INFO("DMX output initialized on %s (%s) at 250000 baud 8N2 (30 Hz cap)",
             cfg.outputPort.c_str(),
             cfg.outputPort == "uart0" ? "GPIO1/TX" : "GPIO2/D4");
}

void DmxUart::updateFrame(const uint8_t* slots, uint16_t len) {
    uint16_t n = min<uint16_t>(len, 512);
    _frame[0] = 0x00; // DMX dimmer start code
    memcpy(&_frame[1], slots, n);
    if (n < 512) {
        memset(&_frame[1 + n], 0, 512 - n);
    }
    _hasReceived = true;
    _dirty = true;
    _lastUpdateMs = millis();
}

void DmxUart::startFrame(bool blank) {
    if (!_uart) return;

    if (blank) {
        memset(_txBuf, 0, sizeof(_txBuf));
    } else {
        memcpy(_txBuf, _frame, sizeof(_txBuf));
    }
    _dirty = false;
    _frameStartMs = millis();

    // Generate DMX512 Break (112.5 us LOW) + MAB (25 us HIGH) via hardware baud switch:
    // At 80,000 baud 8N2, 0x00 = 1 start + 8 zero bits (112.5 us) + 2 stop bits (25 us).
    _uart->updateBaudRate(80000);
    _uart->write((uint8_t)0x00);
    _uart->flush();
    delayMicroseconds(140);

    // Restore 250,000 baud and begin non-blocking chunked FIFO writes
    _uart->updateBaudRate(250000);
    _txPos = 0;
    _state = TxState::SENDING;
}

void DmxUart::tick(const NodeConfig& cfg) {
    if (!_uart || _paused) return;

    if (_state == TxState::SENDING) {
        int avail = _uart->availableForWrite();
        if (avail > 0 && _txPos < 513) {
            size_t chunk = min((size_t)avail, (size_t)(513 - _txPos));
            _uart->write(&_txBuf[_txPos], chunk);
            _txPos += chunk;
        }
        if (_txPos >= 513) {
            _state = TxState::DRAINING;
            _fifoEmptyAtUs = 0;
        }
        return;
    }

    if (_state == TxState::DRAINING) {
        // Wait until the 128-byte HW TX FIFO is empty, then 55 us for the final shift-register byte
        if (_uart->availableForWrite() >= 127) {
            if (_fifoEmptyAtUs == 0) {
                _fifoEmptyAtUs = micros();
            } else if ((uint32_t)(micros() - _fifoEmptyAtUs) >= 55) {
                _state = TxState::IDLE;
                _framesSent++;
            }
        }
        return;
    }

    // TxState::IDLE: trigger immediately when new ArtDmx arrives (capped at 30 Hz / 33 ms),
    // otherwise maintain the configured refresh rate.
    uint32_t now = millis();
    uint32_t elapsed = (uint32_t)(now - _frameStartMs);
    uint32_t idlePeriodMs = max<uint32_t>(MIN_FRAME_PERIOD_MS, 1000 / max<uint8_t>(1, cfg.fps));

    bool triggerNow = (_dirty && elapsed >= MIN_FRAME_PERIOD_MS) || (elapsed >= idlePeriodMs);
    if (!triggerNow) {
        return;
    }

    bool shouldBlank = false;
    if (cfg.timeoutBehavior == "zero" && cfg.timeoutMs > 0) {
        if (!_hasReceived || (uint32_t)(now - _lastUpdateMs) > cfg.timeoutMs) {
            shouldBlank = true;
        }
    }
    startFrame(shouldBlank);
}

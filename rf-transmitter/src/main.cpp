#include <Arduino.h>
#include <SPI.h>
#include <RF24.h>
#include <util/atomic.h>

// Pro Micro: D9 CE, D10 CSN, D16 MOSI, D14 MISO, D15 SCK.
constexpr uint8_t CE_PIN = 9;
constexpr uint8_t RF_CHANNEL = 90; // 2490 MHz
constexpr uint8_t PACKETS_PER_BURST = 20;
constexpr uint8_t TX_FIFO_DEPTH = 3;
RF24 radio(CE_PIN, 10);
static const uint8_t addresses[4][5] = {
    {0x35, 0xD3, 0x79, 0xA6, 0x4B},
    {0x6A, 0xD3, 0x79, 0xA6, 0x4B},
    {0x9C, 0xD3, 0x79, 0xA6, 0x4B},
    {0xC7, 0xD3, 0x79, 0xA6, 0x4B},
};
static uint8_t burst[PACKETS_PER_BURST][32];
static bool ready = false;
static uint32_t lastUsbUs = 0;
static uint32_t lastRadioUs = 0;

static int readUsb(uint8_t* bytes, uint16_t size) {
    const int count = USB_Recv(CDC_RX, bytes, size);
    if (count != 0) return count;
    // The AVR Arduino core only releases nonempty OUT packets. A USB
    // zero-length packet can otherwise leave later writes stuck behind it.
    ATOMIC_BLOCK(ATOMIC_RESTORESTATE) {
        const uint8_t endpoint = UENUM;
        UENUM = CDC_RX;
        if ((UEINTX & _BV(RXOUTI)) && UEBCLX == 0) {
            UEINTX = 0x6B; // Release the OUT bank, as in the Arduino USB core.
        }
        UENUM = endpoint;
    }
    return 0;
}

static bool sendBurst(uint8_t universe) {
    radio.openWritingPipe(addresses[universe]);
    const uint32_t started = micros();
    for (uint8_t first = 0; first < PACKETS_PER_BURST; first += TX_FIFO_DEPTH) {
        const uint8_t end = min(first + TX_FIFO_DEPTH, PACKETS_PER_BURST);
        for (uint8_t index = first; index < end; ++index) {
            radio.startFastWrite(burst[index], sizeof(burst[index]), false);
        }
        // Drain each group before refilling. Keeping the FIFO continuously
        // full caused repeatable losses on the bench radios.
        while (!radio.isFifo(true, true)) {
            if (micros() - started >= 12000) {
                digitalWrite(CE_PIN, LOW);
                radio.flush_tx();
                return false;
            }
        }
    }
    digitalWrite(CE_PIN, LOW);
    bool transmitted, failed, received;
    radio.whatHappened(transmitted, failed, received);
    return transmitted && !failed;
}

void setup() {
    Serial.begin(115200); // USB CDC; baud does not limit USB speed.
    ready = radio.begin();
    if (ready) {
        radio.setAutoAck(false);
        ready = radio.setDataRate(RF24_2MBPS);
        radio.setPALevel(RF24_PA_MAX);
        radio.setChannel(RF_CHANNEL);
        radio.setCRCLength(RF24_CRC_16);
        radio.setPayloadSize(32);
        radio.stopListening();
        ready = ready && radio.isChipConnected();
    }
}

void loop() {
    uint8_t command;
    if (readUsb(&command, 1) != 1) return;
    if (command == 'H') {
        Serial.write(ready ? 'R' : 'E');
        return;
    }
    if (command == '?') {
        Serial.print(lastUsbUs);
        Serial.write(' ');
        Serial.println(lastRadioUs);
        return;
    }
    if (command != 'F' || !ready) return;
    // A partial USB transaction is fatal to framing. Restart the board and host.
    uint16_t offset = 0;
    const uint32_t started = micros();
    while (offset < sizeof(burst)) {
        const int count = readUsb(reinterpret_cast<uint8_t*>(burst) + offset,
                                  sizeof(burst) - offset);
        if (count > 0) {
            offset += count;
        } else if (count < 0 || micros() - started >= 1000000UL) {
            ready = false;
            Serial.write('T');
            return;
        }
    }
    uint8_t universe = burst[0][0];
    bool valid = universe < 4;
    for (uint8_t i = 0; i < PACKETS_PER_BURST; ++i)
        valid = valid && burst[i][0] == universe &&
                burst[i][1] == burst[0][1] && burst[i][2] == i;
    if (!valid) {
        Serial.write('B');
        return;
    }
    const uint32_t radioStarted = micros();
    const bool transmitted = sendBurst(universe);
    lastUsbUs = radioStarted - started;
    lastRadioUs = micros() - radioStarted;
    Serial.write(transmitted ? 'K' : 'X');
}

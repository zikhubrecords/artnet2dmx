# artnet2dmx — ESP8266 Firmware

Low-latency Art-Net to DMX512 bridge firmware for ESP8266EX (NodeMCU v2 / WeMos D1 Mini Pro), built with PlatformIO (Arduino framework).

---

## Supported Boards

| Board | Environment (USB) | Environment (OTA) | Flash / Notes |
| :--- | :--- | :--- | :--- |
| **NodeMCU 1.0 (`ESP-12E`)** | `nodemcuv2` *(default)* | `nodemcuv2_ota` | 4 MB flash, onboard PCB antenna |
| **WeMos D1 Mini Pro** | `d1_mini_pro` | `d1_mini_pro_ota` | 16 MB flash (`dout` mode), external U.FL antenna connector |

---

## Architecture & Latency Optimizations

- **Non-Blocking DMX State Machine:** Replaces blocking 17 ms UART writes with a chunked non-blocking FIFO state machine (`IDLE` -> `SENDING` -> `DRAINING`) driven by `availableForWrite()`, ensuring Art-Net UDP polling packets are never stalled.
- **Immediate Frame Triggering (`_dirty` flag):** As soon as an `ArtDmx` packet arrives and the 30 Hz frame period (`>= 33 ms`) has elapsed, the new frame starts immediately rather than waiting for an idle timer tick.
- **Greedy UDP Drain:** Drains all queued Art-Net UDP packets per loop iteration so the newest frame is always applied without queue lag.
- **Modem Sleep Disabled:** `WiFi.setSleepMode(WIFI_NONE_SLEEP)` is enabled in both STA and AP modes to eliminate 100–300 ms DTIM sleep latency spikes on incoming UDP datagrams.
- **Overclocked CPU:** `board_build.f_cpu = 160000000L` (160 MHz) for reduced LwIP and packet processing overhead.
- **Hardware Break/MAB:** Generates compliant DMX512 breaks via a hardware baud rate switch (`80,000` baud 8N2 sending `0x00` $\rightarrow$ `112.5 µs` break + `25 µs` MAB) before restoring `250,000` baud 8N2.

---

## Hardware Pinout

| ESP8266 Pin | Function | RS-485 / DMX Connection |
| :--- | :--- | :--- |
| **GPIO2 (`D4`)** | DMX TX (`UART1`) | $\rightarrow$ Transceiver `DI` (Driver Input) |
| **GND** | Ground | $\rightarrow$ Transceiver `GND` & XLR Pin 1 |
| **3V3** | Power | $\rightarrow$ Transceiver `VCC` & `DE`/`RE` (tied high) |
| **GPIO0 (`FLASH` / `D3`)** | Reset Button | Pull low (`D3` $\rightarrow$ `GND` on D1 Mini Pro) for 2.5s at boot (or 3s runtime) to clear Wi-Fi & enter AP mode |

*(Note: `UART0` / `GPIO1` TX can be selected via the Web UI to disable USB logs and use standard hardware TX).*

---

## Getting Started (Tech Lead Quick Guide)

### Prerequisites
- [PlatformIO Core](https://docs.platformio.org/en/latest/core/installation/cli.html) installed on your machine (`pio`).

### 1. Build Firmware
```sh
# NodeMCU v2 (default)
pio run -d esp8266

# WeMos D1 Mini Pro (16 MB + external antenna)
pio run -d esp8266 -e d1_mini_pro
```
The compiled binary lands in `esp8266/.pio/build/<env>/firmware.bin`.

### 2. Initial USB Flash (One-Time)
Connect your ESP8266 via USB and run:
```sh
# NodeMCU v2
pio run -d esp8266 -t upload

# WeMos D1 Mini Pro
pio run -d esp8266 -e d1_mini_pro -t upload
```

### 3. Wi-Fi Provisioning (Captive Portal)
1. On first boot (or if Wi-Fi credentials are missing / reset), the device broadcasts an open Wi-Fi network: **`ArtNet2DMX-Setup`**.
2. Connect using an iPhone, iPad, or laptop.
3. The captive portal will trigger automatically (or navigate to `http://192.168.4.1`).
4. Use the built-in Wi-Fi scanner, enter your venue credentials, configure your **Art-Net Universe** (0–32767) and **Frame Rate** (1–30 Hz), and click **Save & Reboot**.

---

## Operating & Monitoring

- **mDNS Hostname:** Once connected to your Wi-Fi, access the node at **`http://artnet2dmx-esp.local`** (or its DHCP IP).
- **Web UI Features:**
  - Live statistics (Art-Net Poll/DMX packet counters, DMX frames sent, Wi-Fi RSSI).
  - Configuration editor (Universe, Port, Node Name, FPS, Signal Loss / Timeout behavior).
  - **Live Log Viewer:** Auto-polling RAM ring buffer displaying recent application logs directly in the browser.

---

## Firmware Update (OTA)

You can push firmware updates wirelessly over Wi-Fi without needing a USB cable:

1. **Via Web Browser:**
   - Navigate to `http://artnet2dmx-esp.local/update`.
   - Select `esp8266/.pio/build/<env>/firmware.bin` and click **Update Firmware**.
2. **Via PlatformIO CLI (Network Upload):**
   ```sh
   # NodeMCU v2
   pio run -d esp8266 -e nodemcuv2_ota -t upload

   # WeMos D1 Mini Pro
   pio run -d esp8266 -e d1_mini_pro_ota -t upload
   ```
   *(Or override target host: `pio run -d esp8266 -e d1_mini_pro -t upload --upload-port <device-ip>`)*

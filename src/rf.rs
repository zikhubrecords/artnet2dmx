//! Direct Raspberry Pi nRF24L01+ output. One radio sends all mapped outputs.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rf_protocol::{Burst, Encoder, DATA, PACKET_SIZE};
use rppal::gpio::{Gpio, OutputPin};
use rppal::spi::{Bus, Mode, SlaveSelect, Spi};

use crate::config::MAX_RF_OUTPUTS;
use crate::dmx::{OutputTable, WriteErrorGuard, FRAME_LEN, MAX_CONSECUTIVE_WRITE_ERRORS};
use crate::error::{Error, Result};
use crate::stats::Stats;

const RF_CHANNEL: u8 = 90; // 2490 MHz
const CE_GPIO: u8 = 25;
const SPI_HZ: u32 = 8_000_000;
const FRAME_PERIOD: Duration = Duration::from_nanos(33_333_334);
// At 2 Mbps, 130 µs of TX settling plus 165 µs on air for a 32-byte packet.
const PACKET_AIRTIME: Duration = Duration::from_micros(295);
const CE_PULSE: Duration = Duration::from_micros(12);
const PACKET_TIMEOUT: Duration = Duration::from_millis(2);
// In SPI byte order, matching the receiver and Pro Micro transmitter.
const ADDRESSES: [[u8; 5]; rf_protocol::OUTPUT_COUNT] = [
    [0x35, 0xD3, 0x79, 0xA6, 0x4B],
    [0x6A, 0xD3, 0x79, 0xA6, 0x4B],
    [0x9C, 0xD3, 0x79, 0xA6, 0x4B],
    [0xC7, 0xD3, 0x79, 0xA6, 0x4B],
];

const CONFIG: u8 = 0x00;
const EN_AA: u8 = 0x01;
const EN_RXADDR: u8 = 0x02;
const SETUP_AW: u8 = 0x03;
const SETUP_RETR: u8 = 0x04;
const RF_CH: u8 = 0x05;
const RF_SETUP: u8 = 0x06;
const STATUS: u8 = 0x07;
const TX_ADDR: u8 = 0x10;
const FIFO_STATUS: u8 = 0x17;
const DYNPD: u8 = 0x1C;
const FEATURE: u8 = 0x1D;

const WRITE_REGISTER: u8 = 0x20;
const WRITE_TX_PAYLOAD: u8 = 0xA0;
const FLUSH_TX: u8 = 0xE1;
const NOP: u8 = 0xFF;
const CONFIG_CRC_16: u8 = 0b0000_1100;
const CONFIG_POWER_UP: u8 = 0b0000_0010;
const RATE_2_MBPS: u8 = 0b0000_1000;
const PA_MAX: u8 = 0b0000_0110;
const SI24R1_HIGH_GAIN: u8 = 0b0000_0001; // RF24's default for compatible Si24R1 radios
const RF_RATE_AND_POWER: u8 = 0b0010_1110;
const ALL_INTERRUPTS: u8 = 0x70;
const TX_SENT: u8 = 0x20;
const MAX_RETRIES: u8 = 0x10;
const TX_EMPTY: u8 = 0x10;

pub struct Radio {
    spi: Spi,
    ce: OutputPin,
}

impl Radio {
    pub fn open() -> Result<Self> {
        let gpio = Gpio::new().map_err(|e| Error::Radio(format!("cannot initialize GPIO: {e}")))?;
        let ce = gpio
            .get(CE_GPIO)
            .map_err(|e| Error::Radio(format!("cannot open BCM GPIO{CE_GPIO}: {e}")))?
            .into_output_low();
        let spi = Spi::new(Bus::Spi0, SlaveSelect::Ss0, SPI_HZ, Mode::Mode0).map_err(|e| {
            Error::Radio(format!("cannot open SPI0 CE0 (enable SPI on the Pi): {e}"))
        })?;
        let mut radio = Self { spi, ce };
        radio
            .configure()
            .map_err(|e| Error::Radio(format!("cannot initialize nRF24L01+: {e}")))?;
        log::info!(
            "nRF24L01+ on SPI0 CE0, GPIO{CE_GPIO} CE, RF channel {RF_CHANNEL}, 2 Mbps, PA_MAX"
        );
        Ok(radio)
    }

    fn configure(&mut self) -> io::Result<()> {
        // Keep CE low and configure PTX before powering up the radio.
        for (reg, value) in [
            (CONFIG, CONFIG_CRC_16),
            (SETUP_AW, 0x03), // Five-byte RF addresses
            (EN_AA, 0),
            (EN_RXADDR, 0),
            (SETUP_RETR, 0),
            (FEATURE, 0), // Fixed 32-byte payloads, sent using W_TX_PAYLOAD
            (DYNPD, 0),
            (RF_CH, RF_CHANNEL),
            (RF_SETUP, RATE_2_MBPS | PA_MAX | SI24R1_HIGH_GAIN),
        ] {
            self.write_register(reg, value)?;
        }
        self.write(&[FLUSH_TX])?;
        self.write_register(STATUS, ALL_INTERRUPTS)?;
        self.write_register(CONFIG, CONFIG_CRC_16 | CONFIG_POWER_UP)?;
        thread::sleep(Duration::from_millis(5));

        if self.read_register(CONFIG)? != (CONFIG_CRC_16 | CONFIG_POWER_UP)
            || self.read_register(SETUP_AW)? != 0x03
            || self.read_register(RF_CH)? != RF_CHANNEL
            || self.read_register(RF_SETUP)? & RF_RATE_AND_POWER != (RATE_2_MBPS | PA_MAX)
            || self.read_register(EN_AA)? != 0
            || self.read_register(FEATURE)? != 0
            || self.read_register(DYNPD)? != 0
        {
            return Err(io::Error::other("radio register readback did not match"));
        }
        Ok(())
    }

    fn send(&mut self, channel: u8, burst: &Burst, repeat_data: bool) -> io::Result<()> {
        let result = self.send_burst(&ADDRESSES[usize::from(channel)], burst, repeat_data);
        if result.is_err() {
            self.ce.set_low();
            let _ = self.write(&[FLUSH_TX]);
        }
        result
    }

    fn send_burst(
        &mut self,
        address: &[u8; 5],
        burst: &Burst,
        repeat_data: bool,
    ) -> io::Result<()> {
        let mut command = [WRITE_REGISTER | TX_ADDR; 6];
        command[1..].copy_from_slice(address);
        self.write(&command)?;
        // Repeat the data symbols with the same sequence and symbol IDs. A
        // receiver can ignore duplicates and only sees the repairs at the end.
        // At three or four outputs there is only time for one pass.
        if repeat_data {
            for packet in &burst[..DATA] {
                self.send_packet(packet)?;
            }
        }
        for packet in burst {
            self.send_packet(packet)?;
        }
        Ok(())
    }

    fn send_packet(&mut self, packet: &[u8; PACKET_SIZE]) -> io::Result<()> {
        self.write_register(STATUS, ALL_INTERRUPTS)?;
        let mut command = [WRITE_TX_PAYLOAD; 1 + PACKET_SIZE];
        command[1..].copy_from_slice(packet);
        self.write(&command)?;
        // Pulse CE for a single packet and leave SPI idle during transmission.
        // Sending back-to-back from the FIFO dropped symbols on the Pi.
        self.ce.set_high();
        let started = Instant::now();
        spin_until(started + CE_PULSE);
        self.ce.set_low();
        spin_until(started + PACKET_AIRTIME);
        loop {
            let [status, fifo] = self.transfer(&[FIFO_STATUS, NOP])?;
            if status & MAX_RETRIES != 0 {
                return Err(io::Error::other(
                    "radio reported max retries with auto-ACK off",
                ));
            }
            if status & TX_SENT != 0 && fifo & TX_EMPTY != 0 {
                return Ok(());
            }
            if started.elapsed() >= PACKET_TIMEOUT {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "radio did not confirm local TX",
                ));
            }
        }
    }

    fn write_register(&mut self, register: u8, value: u8) -> io::Result<()> {
        self.write(&[WRITE_REGISTER | register, value])
    }

    fn read_register(&self, register: u8) -> io::Result<u8> {
        Ok(self.transfer(&[register, NOP])?[1])
    }

    fn write(&mut self, command: &[u8]) -> io::Result<()> {
        let count = self.spi.write(command).map_err(io::Error::other)?;
        if count != command.len() {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "short SPI write"));
        }
        Ok(())
    }

    fn transfer<const N: usize>(&self, command: &[u8; N]) -> io::Result<[u8; N]> {
        let mut response = [0; N];
        let count = self
            .spi
            .transfer(&mut response, command)
            .map_err(io::Error::other)?;
        if count != N {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "short SPI transfer",
            ));
        }
        Ok(response)
    }
}

fn spin_until(deadline: Instant) {
    while Instant::now() < deadline {
        std::hint::spin_loop();
    }
}

impl Drop for Radio {
    fn drop(&mut self) {
        self.ce.set_low();
        let _ = self.write_register(CONFIG, CONFIG_CRC_16);
    }
}

pub fn run(
    mut radio: Radio,
    outputs: &OutputTable,
    timeout_ms: u64,
    stats: &Stats,
    running: &AtomicBool,
    failed: &AtomicBool,
    epoch: Instant,
) {
    let encoder = Encoder::default();
    let timeout_us = Duration::from_millis(timeout_ms).as_micros();
    let mut sequences = [0u8; MAX_RF_OUTPUTS];
    let mut errors: [_; MAX_RF_OUTPUTS] =
        std::array::from_fn(|_| WriteErrorGuard::new(MAX_CONSECUTIVE_WRITE_ERRORS));
    let mut deadline = Instant::now();
    let repeat_data = outputs.len() <= 2;

    while running.load(Ordering::Relaxed) {
        let started = Instant::now();
        let now_us = epoch.elapsed().as_micros();
        let mut frames = [[0; FRAME_LEN]; MAX_RF_OUTPUTS];
        let mut active = [false; MAX_RF_OUTPUTS];
        for output in outputs.iter() {
            let index = usize::from(output.channel);
            if output.state.has_received()
                && now_us.saturating_sub(output.state.last_update_us().into()) < timeout_us
            {
                output.state.snapshot(&mut frames[index]);
                active[index] = true;
            } else {
                errors[index].record(true);
            }
        }

        // Snapshot all outputs before sending any burst, and never hold a
        // frame lock across SPI I/O.
        for output in outputs.iter() {
            let index = usize::from(output.channel);
            if !active[index] || !running.load(Ordering::Relaxed) {
                continue;
            }
            let slots = frames[index][1..].try_into().expect("512 DMX slots");
            let burst = encoder.encode(output.channel, sequences[index], slots);
            sequences[index] = sequences[index].wrapping_add(1);
            let result = radio.send(output.channel, &burst, repeat_data);
            match &result {
                Ok(()) => stats.note_rf_frame(output.channel),
                Err(error) => {
                    stats.note_rf_error();
                    if errors[index].consecutive() == 0 {
                        log::warn!("RF output {}: {error}", output.channel);
                    } else {
                        log::debug!("RF output {}: {error}", output.channel);
                    }
                }
            }
            if errors[index].record(result.is_ok()) {
                log::error!(
                    "RF output {} failed repeatedly; exiting to reopen radio",
                    output.channel
                );
                failed.store(true, Ordering::Relaxed);
                running.store(false, Ordering::Relaxed);
                return;
            }
        }

        // Keep phase through normal jitter and skip catch-up after overruns.
        deadline = if started.duration_since(deadline) >= FRAME_PERIOD / 2 {
            started + FRAME_PERIOD
        } else {
            deadline + FRAME_PERIOD
        };
        let now = Instant::now();
        if deadline <= now {
            deadline = now + FRAME_PERIOD;
        }
        thread::sleep(deadline.saturating_duration_since(now));
    }
}

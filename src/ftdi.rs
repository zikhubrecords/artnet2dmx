//! FT4232H backend built on the D2XX driver.
//!
//! The D2XX driver enumerates each FT4232H UART as its own device, with the
//! chip serial number suffixed by the port letter (`...A` through `...D`), so
//! every output is opened independently.
//!
//! On Linux the kernel claims these interfaces through `ftdi_sio`; it must be
//! unbound or blacklisted before this backend can open them. See README.md.

use std::time::Duration;

use libftd2xx::{list_devices, BitsPerWord, DeviceType, Ftdi, FtdiCommon, Parity, StopBits};

use crate::dmx::DmxBackend;
use crate::error::{Error, Result};

const DMX_BAUD_RATE: u32 = 250_000;
const USB_IN_TRANSFER_SIZE: u32 = 65536;
const IO_TIMEOUT: Duration = Duration::from_millis(500);

/// Base serial number of an FT4232H, without the port letter.
pub struct Device {
    pub serial: String,
    pub description: String,
}

/// Finds the FT4232H to drive.
///
/// `selector` accepts a serial number (with or without the port letter) or a
/// zero-based index into the detected devices. Without one, the first
/// FT4232H found is used.
pub fn find_device(selector: Option<&str>) -> Result<Device> {
    let infos =
        list_devices().map_err(|e| Error::Backend(format!("cannot list devices: {}", e)))?;

    // Collapse the four per-port entries down to one entry per chip.
    let mut devices: Vec<Device> = Vec::new();
    for info in infos
        .iter()
        .filter(|i| i.device_type == DeviceType::FT4232H)
    {
        let serial = base_serial(&info.serial_number);
        if serial.is_empty() || devices.iter().any(|d| d.serial == serial) {
            continue;
        }
        devices.push(Device {
            serial,
            description: info.description.clone(),
        });
    }

    if devices.is_empty() {
        return Err(Error::NoDevice);
    }

    let Some(selector) = selector else {
        return Ok(devices.remove(0));
    };

    if let Some(position) = devices
        .iter()
        .position(|d| d.serial == base_serial(selector))
    {
        return Ok(devices.remove(position));
    }
    if let Ok(index) = selector.parse::<usize>() {
        if index < devices.len() {
            return Ok(devices.remove(index));
        }
    }
    Err(Error::DeviceNotFound(selector.to_string()))
}

/// Strips a trailing port letter from an FT4232H serial number.
fn base_serial(serial: &str) -> String {
    match serial.chars().last() {
        Some('A'..='D') => serial[..serial.len() - 1].to_string(),
        _ => serial.to_string(),
    }
}

pub struct FtdiPort {
    ftdi: Ftdi,
    port: char,
}

impl FtdiPort {
    /// Opens and configures one UART of `serial` for DMX512 output.
    pub fn open(serial: &str, channel: u8) -> Result<Self> {
        let port = (b'A' + channel) as char;
        let full_serial = format!("{}{}", serial, port);

        let mut ftdi = Ftdi::with_serial_number(&full_serial)
            .map_err(|e| Error::Backend(format!("cannot open {}: {}", full_serial, e)))?;

        let mut configure = || -> std::result::Result<(), libftd2xx::FtStatus> {
            ftdi.reset()?;
            ftdi.purge_all()?;
            ftdi.set_timeouts(IO_TIMEOUT, IO_TIMEOUT)?;
            ftdi.set_baud_rate(DMX_BAUD_RATE)?;
            ftdi.set_data_characteristics(BitsPerWord::Bits8, StopBits::Bits2, Parity::No)?;
            ftdi.set_flow_control_none()?;
            // The default 16 ms latency timer would cap the frame rate well
            // below 30 Hz; 1 ms is what every DMX-over-FTDI implementation uses.
            ftdi.set_latency_timer(Duration::from_millis(1))?;
            ftdi.set_usb_parameters(USB_IN_TRANSFER_SIZE)?;
            Ok(())
        };

        configure()
            .map_err(|e| Error::Backend(format!("cannot configure port {}: {}", port, e)))?;

        log::info!(
            "port {}: opened {} at {} baud, 8N2",
            port,
            full_serial,
            DMX_BAUD_RATE
        );
        Ok(Self { ftdi, port })
    }
}

impl DmxBackend for FtdiPort {
    /// Break is toggled through the D2XX line state, never by changing the
    /// baud rate: the port stays at 250 kbaud for the whole session.
    fn set_break(&mut self, on: bool) -> Result<()> {
        let result = if on {
            self.ftdi.set_break_on()
        } else {
            self.ftdi.set_break_off()
        };
        result.map_err(|e| {
            Error::Backend(format!(
                "port {}: cannot set break {}: {}",
                self.port,
                if on { "on" } else { "off" },
                e
            ))
        })
    }

    fn write_frame(&mut self, frame: &[u8]) -> Result<()> {
        self.ftdi
            .write_all(frame)
            .map_err(|e| Error::Backend(format!("port {}: write failed: {}", self.port, e)))
    }

    fn reset(&mut self) -> Result<()> {
        // Leaving the line in break would hold every downstream fixture in reset.
        let _ = self.ftdi.set_break_off();
        let _ = self.ftdi.purge_all();
        self.ftdi
            .close()
            .map_err(|e| Error::Backend(format!("port {}: close failed: {}", self.port, e)))
    }
}

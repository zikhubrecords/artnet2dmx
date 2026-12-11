//! Interval counters, reported every 5 seconds.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::config::{MAX_OUTPUTS, MAX_RF_OUTPUTS};

#[derive(Default)]
pub struct Stats {
    artpoll: AtomicU64,
    artdmx: AtomicU64,
    malformed: AtomicU64,
    ignored: AtomicU64,
    out_of_order: AtomicU64,
    write_errors: AtomicU64,
    frames: [AtomicU64; MAX_OUTPUTS],
    rf_errors: AtomicU64,
    rf_frames: [AtomicU64; MAX_RF_OUTPUTS],
}

impl Stats {
    pub fn note_poll(&self) {
        self.artpoll.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_dmx(&self) {
        self.artdmx.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_malformed(&self) {
        self.malformed.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_ignored(&self) {
        self.ignored.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_out_of_order(&self) {
        self.out_of_order.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_write_error(&self) {
        self.write_errors.fetch_add(1, Ordering::Relaxed);
    }
    pub fn note_frame(&self, channel: u8) {
        if let Some(counter) = self.frames.get(channel as usize) {
            counter.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[cfg(all(feature = "rf", target_os = "linux"))]
    pub fn note_rf_error(&self) {
        self.rf_errors.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(all(feature = "rf", target_os = "linux"))]
    pub fn note_rf_frame(&self, channel: u8) {
        self.rf_frames[usize::from(channel)].fetch_add(1, Ordering::Relaxed);
    }

    /// Logs one line covering the elapsed interval and resets every counter.
    pub fn report(&self, active_channels: &[u8], rf_channels: &[u8]) {
        let mut frames = String::new();
        for &channel in active_channels {
            let count = self.frames[channel as usize].swap(0, Ordering::Relaxed);
            if !frames.is_empty() {
                frames.push(' ');
            }
            frames.push_str(&format!("{}={}", (b'A' + channel) as char, count));
        }

        let mut rf = String::new();
        if !rf_channels.is_empty() {
            let counts = rf_channels
                .iter()
                .map(|&channel| {
                    let count = self.rf_frames[usize::from(channel)].swap(0, Ordering::Relaxed);
                    format!("{channel}={count}")
                })
                .collect::<Vec<_>>()
                .join(" ");
            let errors = self.rf_errors.swap(0, Ordering::Relaxed);
            rf = format!(" rf_tx_err={errors} rf_frames[{counts}]");
        }
        log::info!(
            "poll={} dmx={} malformed={} ignored={} seq_err={} tx_err={} frames[{}]{}",
            self.artpoll.swap(0, Ordering::Relaxed),
            self.artdmx.swap(0, Ordering::Relaxed),
            self.malformed.swap(0, Ordering::Relaxed),
            self.ignored.swap(0, Ordering::Relaxed),
            self.out_of_order.swap(0, Ordering::Relaxed),
            self.write_errors.swap(0, Ordering::Relaxed),
            frames,
            rf,
        );
    }
}

//! Interval counters, reported every 5 seconds.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::config::MAX_OUTPUTS;

pub const REPORT_INTERVAL_SECS: u64 = 5;

#[derive(Default)]
pub struct Stats {
    artpoll: AtomicU64,
    artdmx: AtomicU64,
    malformed: AtomicU64,
    ignored: AtomicU64,
    out_of_order: AtomicU64,
    write_errors: AtomicU64,
    frames: [AtomicU64; MAX_OUTPUTS],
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

    /// Logs one line covering the elapsed interval and resets every counter.
    pub fn report(&self, active_channels: &[u8]) {
        let mut frames = String::new();
        for &channel in active_channels {
            let count = self.frames[channel as usize].swap(0, Ordering::Relaxed);
            if !frames.is_empty() {
                frames.push(' ');
            }
            frames.push_str(&format!("{}={}", (b'A' + channel) as char, count));
        }

        log::info!(
            "poll={} dmx={} malformed={} ignored={} seq_err={} tx_err={} frames[{}]",
            self.artpoll.swap(0, Ordering::Relaxed),
            self.artdmx.swap(0, Ordering::Relaxed),
            self.malformed.swap(0, Ordering::Relaxed),
            self.ignored.swap(0, Ordering::Relaxed),
            self.out_of_order.swap(0, Ordering::Relaxed),
            self.write_errors.swap(0, Ordering::Relaxed),
            frames,
        );
    }
}

//! Interval counters for Art-Net input and transmitter acknowledgments.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[derive(Default)]
pub struct Stats {
    pub poll: AtomicU64,
    pub dmx: AtomicU64,
    pub malformed: AtomicU64,
    pub ignored: AtomicU64,
    pub seq_err: AtomicU64,
    pub tx_err: AtomicU64,
    pub frames: [AtomicU64; crate::UNIVERSES],
}

impl Stats {
    pub fn report(&self) {
        let [u0, u1, u2, u3] = &self.frames;
        log::info!(
            "poll={} dmx={} malformed={} ignored={} seq_err={} tx_err={} frames[0={} 1={} 2={} 3={}]",
            self.poll.swap(0, Relaxed),
            self.dmx.swap(0, Relaxed),
            self.malformed.swap(0, Relaxed),
            self.ignored.swap(0, Relaxed),
            self.seq_err.swap(0, Relaxed),
            self.tx_err.swap(0, Relaxed),
            u0.swap(0, Relaxed),
            u1.swap(0, Relaxed),
            u2.swap(0, Relaxed),
            u3.swap(0, Relaxed),
        );
    }
}

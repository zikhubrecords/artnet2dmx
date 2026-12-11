//! DMX512 output: shared frame state, backend abstraction and transmit loop.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::artnet;
use crate::config::TimeoutBehavior;
use crate::error::Result;
use crate::stats::Stats;

pub const DMX_SLOTS: usize = 512;
/// Start code plus every slot.
pub const FRAME_LEN: usize = DMX_SLOTS + 1;

/// DMX512 requires at least 88 us of break and 8 us of mark after break.
/// These match QLC+, which pads both to absorb userspace scheduling noise.
pub const BREAK_US: u64 = 110;
pub const MAB_US: u64 = 16;

/// Consecutive failed frames after which an output gives up, about one second
/// at 30 Hz. A device that was unplugged and came back keeps returning errors on
/// its old handle, so the only way back is to exit and let the service manager
/// restart the process, which reopens the device.
pub const MAX_CONSECUTIVE_WRITE_ERRORS: u32 = 30;

/// Counts consecutive failed frames on one output.
pub struct WriteErrorGuard {
    consecutive: u32,
    limit: u32,
}

impl WriteErrorGuard {
    pub fn new(limit: u32) -> Self {
        Self {
            consecutive: 0,
            limit,
        }
    }

    /// Records one frame; returns true once `limit` frames in a row have failed.
    pub fn record(&mut self, ok: bool) -> bool {
        self.consecutive = if ok { 0 } else { self.consecutive + 1 };
        self.consecutive >= self.limit
    }

    pub fn consecutive(&self) -> u32 {
        self.consecutive
    }
}

/// Hardware access, kept behind a trait so protocol logic never sees FTDI.
pub trait DmxBackend: Send {
    fn set_break(&mut self, on: bool) -> Result<()>;
    fn write_frame(&mut self, frame: &[u8]) -> Result<()>;
    fn reset(&mut self) -> Result<()>;
}

/// The latest frame for one output.
///
/// The receive thread overwrites it in place and the transmit thread snapshots
/// it once per cycle: latest state wins, nothing is queued.
pub struct OutputState {
    frame: Mutex<[u8; FRAME_LEN]>,
    last_update_us: AtomicU64,
    received: AtomicBool,
    last_sequence: AtomicU8,
}

impl Default for OutputState {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputState {
    pub fn new() -> Self {
        Self {
            frame: Mutex::new([0u8; FRAME_LEN]),
            last_update_us: AtomicU64::new(0),
            received: AtomicBool::new(false),
            last_sequence: AtomicU8::new(0),
        }
    }

    /// Applies one ArtDmx payload.
    ///
    /// Slots beyond the packet length are zeroed rather than left alone, so a
    /// short frame can never leave stale values from a previous longer one.
    pub fn update(&self, data: &[u8], now_us: u64) {
        let n = data.len().min(DMX_SLOTS);
        {
            let mut frame = self.lock();
            frame[0] = 0x00; // DMX start code
            frame[1..1 + n].copy_from_slice(&data[..n]);
            frame[1 + n..].fill(0);
        }
        self.last_update_us.store(now_us, Ordering::Release);
        self.received.store(true, Ordering::Release);
    }

    /// Records a sequence number, returning true when it arrived out of order.
    pub fn note_sequence(&self, sequence: u8) -> bool {
        let previous = self.last_sequence.swap(sequence, Ordering::AcqRel);
        artnet::is_out_of_order(previous, sequence)
    }

    /// Copies the current frame into `dst`.
    pub fn snapshot(&self, dst: &mut [u8; FRAME_LEN]) {
        dst.copy_from_slice(&self.lock()[..]);
    }

    pub fn last_update_us(&self) -> u64 {
        self.last_update_us.load(Ordering::Acquire)
    }

    pub fn has_received(&self) -> bool {
        self.received.load(Ordering::Acquire)
    }

    /// A poisoned mutex only means some other thread panicked while holding it;
    /// the frame bytes are still valid, so recovering beats killing the output.
    fn lock(&self) -> std::sync::MutexGuard<'_, [u8; FRAME_LEN]> {
        self.frame.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct OutputConfig {
    /// FT4232H channel index, 0..=3.
    pub channel: u8,
    pub frame_time: Duration,
    /// `None` disables the timeout entirely.
    pub timeout: Option<Duration>,
    pub behavior: TimeoutBehavior,
}

/// Transmit loop for one output. Runs until `running` goes false.
///
/// If the device keeps failing, the output sets `failed`, clears `running` so the
/// whole process shuts down, and returns: see [`MAX_CONSECUTIVE_WRITE_ERRORS`].
pub fn run_output(
    state: Arc<OutputState>,
    mut backend: Box<dyn DmxBackend>,
    config: OutputConfig,
    stats: Arc<Stats>,
    running: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    epoch: Instant,
) {
    let port = (b'A' + config.channel) as char;
    let fine_sleep = has_fine_sleep_granularity();
    if !fine_sleep {
        log::warn!(
            "port {}: sleep granularity is coarse, falling back to busy-waiting for break timing",
            port
        );
    }

    let mut frame = [0u8; FRAME_LEN];
    let timeout_us = config.timeout.map(|t| t.as_micros() as u64);
    let mut guard = WriteErrorGuard::new(MAX_CONSECUTIVE_WRITE_ERRORS);

    while running.load(Ordering::Relaxed) {
        let cycle_start = Instant::now();

        state.snapshot(&mut frame);

        if should_blank(
            state.has_received(),
            state.last_update_us(),
            epoch.elapsed().as_micros() as u64,
            timeout_us,
            config.behavior,
        ) {
            frame.fill(0);
        }

        let result = transmit(backend.as_mut(), &frame, fine_sleep);
        match &result {
            Ok(()) => stats.note_frame(config.channel),
            Err(e) => {
                stats.note_write_error();
                if guard.consecutive() == 0 {
                    log::warn!("port {}: {}", port, e);
                } else {
                    log::debug!("port {}: {}", port, e);
                }
            }
        }
        if guard.record(result.is_ok()) {
            log::error!(
                "port {}: {} frames in a row failed, the device is gone; exiting so it can be reopened",
                port,
                guard.consecutive()
            );
            failed.store(true, Ordering::Relaxed);
            running.store(false, Ordering::Relaxed);
            break;
        }

        // Pace the frame from the start of the cycle so transmit time is
        // absorbed rather than added to the period.
        let elapsed = cycle_start.elapsed();
        if elapsed < config.frame_time {
            sleep_at_least(config.frame_time - elapsed, fine_sleep);
        }
    }

    if let Err(e) = backend.reset() {
        log::warn!("port {}: reset on shutdown failed: {}", port, e);
    }
}

/// Decides whether the outgoing frame must be blanked.
///
/// Only the outgoing copy is ever blanked; the stored frame is left intact so
/// that `hold` keeps working and a recovered stream resumes from real data.
/// An output that has never received anything counts as timed out, otherwise a
/// `zero` output would sit transmitting its initial frame forever.
fn should_blank(
    received: bool,
    last_update_us: u64,
    now_us: u64,
    timeout_us: Option<u64>,
    behavior: TimeoutBehavior,
) -> bool {
    if behavior != TimeoutBehavior::Zero {
        return false;
    }
    let Some(timeout_us) = timeout_us else {
        return false;
    };
    !received || now_us.saturating_sub(last_update_us) > timeout_us
}

/// Emits break, mark after break, then the frame.
fn transmit(backend: &mut dyn DmxBackend, frame: &[u8], fine_sleep: bool) -> Result<()> {
    backend.set_break(true)?;
    sleep_at_least(Duration::from_micros(BREAK_US), fine_sleep);
    backend.set_break(false)?;
    sleep_at_least(Duration::from_micros(MAB_US), fine_sleep);
    backend.write_frame(frame)
}

/// Probes whether `thread::sleep` is precise enough for microsecond delays.
fn has_fine_sleep_granularity() -> bool {
    let start = Instant::now();
    thread::sleep(Duration::from_millis(1));
    start.elapsed() <= Duration::from_millis(3)
}

fn sleep_at_least(duration: Duration, fine_sleep: bool) {
    if fine_sleep {
        thread::sleep(duration);
    } else {
        let start = Instant::now();
        while start.elapsed() < duration {
            std::hint::spin_loop();
        }
    }
}

/// One mapped output: an Art-Net port-address, a backend output channel and the
/// frame the transmit thread reads from.
pub struct Output {
    pub universe: u16,
    pub channel: u8,
    pub state: Arc<OutputState>,
}

/// The active outputs, in configuration order.
pub struct OutputTable(Vec<Output>);

impl OutputTable {
    pub fn from_mappings(mappings: &[crate::config::Mapping]) -> Self {
        Self(
            mappings
                .iter()
                .map(|m| Output {
                    universe: m.universe,
                    channel: m.output_channel,
                    state: Arc::new(OutputState::new()),
                })
                .collect(),
        )
    }

    /// Resolves all outputs listening to an incoming port-address.
    ///
    /// There are at most four outputs, so a linear scan beats any map and keeps
    /// the receive path free of allocation and hashing.
    pub fn matching(&self, port_address: u16) -> impl Iterator<Item = &Output> {
        self.0.iter().filter(move |o| o.universe == port_address)
    }

    pub fn channels(&self) -> Vec<u8> {
        self.0.iter().map(|o| o.channel).collect()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Output> {
        self.0.iter()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Mapping;

    #[derive(Debug, PartialEq, Eq)]
    enum Event {
        BreakOn,
        BreakOff,
        Frame(Vec<u8>),
    }

    #[derive(Default)]
    struct MockBackend {
        events: Vec<Event>,
    }

    impl DmxBackend for MockBackend {
        fn set_break(&mut self, on: bool) -> Result<()> {
            self.events
                .push(if on { Event::BreakOn } else { Event::BreakOff });
            Ok(())
        }
        fn write_frame(&mut self, frame: &[u8]) -> Result<()> {
            self.events.push(Event::Frame(frame.to_vec()));
            Ok(())
        }
        fn reset(&mut self) -> Result<()> {
            Ok(())
        }
    }

    /// A receiver locks onto the frame by seeing break, then mark after break,
    /// then the start code. Emitting these out of order produces a frame no
    /// fixture will accept.
    #[test]
    fn a_frame_is_break_then_mark_then_data() {
        let mut backend = MockBackend::default();
        let frame = [0u8; FRAME_LEN];

        transmit(&mut backend, &frame, true).expect("mock never fails");

        assert_eq!(backend.events.len(), 3);
        assert_eq!(backend.events[0], Event::BreakOn);
        assert_eq!(backend.events[1], Event::BreakOff);
        assert_eq!(backend.events[2], Event::Frame(frame.to_vec()));
    }

    /// DMX512 identifies a dimmer frame by a zero start code. Any other value
    /// addresses a different protocol and fixtures will ignore the frame.
    #[test]
    fn every_frame_carries_the_dimmer_start_code() {
        let state = OutputState::new();
        state.update(&[1, 2, 3], 0);

        let mut frame = [0xFFu8; FRAME_LEN];
        state.snapshot(&mut frame);
        assert_eq!(frame[0], 0x00);
    }

    /// A short packet after a long one must not leave the tail of the previous
    /// frame lit: a fixture on a high channel would stay on with no source.
    #[test]
    fn slots_beyond_a_short_packet_are_cleared() {
        let state = OutputState::new();
        state.update(&[255u8; 512], 0);
        state.update(&[10, 20], 1);

        let mut frame = [0u8; FRAME_LEN];
        state.snapshot(&mut frame);

        assert_eq!(&frame[1..3], &[10, 20], "the new packet is applied");
        assert!(
            frame[3..].iter().all(|&slot| slot == 0),
            "every slot past the short packet is cleared"
        );
    }

    /// Art-Net allows up to 512 slots. More than that cannot be addressed, and
    /// must be dropped rather than overflow the frame.
    #[test]
    fn oversized_payloads_are_clamped_to_512_slots() {
        let state = OutputState::new();
        state.update(&[7u8; 600], 0);

        let mut frame = [0u8; FRAME_LEN];
        state.snapshot(&mut frame);
        assert_eq!(frame[512], 7, "the last addressable slot");
        assert_eq!(frame.len(), FRAME_LEN);
    }

    /// `hold` must keep the last look on stage when a controller drops out;
    /// `zero` must black it out. Confusing the two either freezes a dead show
    /// or kills a live one.
    #[test]
    fn only_zero_behaviour_blanks_a_stale_output() {
        let timeout = Some(1_000u64);

        assert!(!should_blank(
            true,
            0,
            5_000,
            timeout,
            TimeoutBehavior::Hold
        ));
        assert!(should_blank(true, 0, 5_000, timeout, TimeoutBehavior::Zero));
        assert!(
            !should_blank(true, 0, 500, timeout, TimeoutBehavior::Zero),
            "still inside the timeout window"
        );
        assert!(
            !should_blank(true, 0, 5_000, None, TimeoutBehavior::Zero),
            "frame_timeout_ms = 0 disables the timeout entirely"
        );
        assert!(
            should_blank(false, 0, 0, timeout, TimeoutBehavior::Zero),
            "an output that never received data starts blanked, not stuck"
        );
    }

    /// A device that was unplugged keeps failing on its old handle: the output
    /// must give up after a sustained run of failures so the process can be
    /// restarted and reopen it, but an isolated glitch must never take the
    /// whole bridge down in the middle of a show.
    #[test]
    fn only_a_sustained_run_of_write_errors_gives_up() {
        let mut guard = WriteErrorGuard::new(3);
        assert!(!guard.record(false));
        assert!(!guard.record(false));
        assert!(!guard.record(true), "a good frame resets the count");
        assert!(!guard.record(false));
        assert!(!guard.record(false));
        assert!(guard.record(false), "the third failure in a row gives up");
    }

    /// The real limit stays near one second of frames: short enough that the
    /// stage is not left dark for long, long enough to ride out a USB hiccup.
    #[test]
    fn the_give_up_limit_is_about_one_second_at_30_hz() {
        assert!((20..=60).contains(&MAX_CONSECUTIVE_WRITE_ERRORS));
    }

    /// A universe must reach the port the operator patched it to, and traffic
    /// for an unmapped universe must be dropped rather than land somewhere.
    #[test]
    fn universes_route_to_their_configured_port() {
        let table = OutputTable::from_mappings(&[
            Mapping {
                universe: 0,
                output_channel: 0,
            },
            Mapping {
                universe: 1,
                output_channel: 1,
            },
            Mapping {
                universe: 300,
                output_channel: 3,
            },
        ]);

        assert_eq!(table.matching(0).next().map(|o| o.channel), Some(0));
        assert_eq!(table.matching(1).next().map(|o| o.channel), Some(1));
        assert_eq!(table.matching(300).next().map(|o| o.channel), Some(3));
        assert!(
            table.matching(2).next().is_none(),
            "unmapped universe is dropped"
        );
        assert_eq!(table.channels(), vec![0, 1, 3]);
    }
}

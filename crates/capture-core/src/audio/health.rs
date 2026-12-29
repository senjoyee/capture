//! Microphone health: deciding when the stream is broken and what to do about it.
//!
//! Capture used to open the microphone once and ignore every warning cpal sent about it.
//! After sleep or a dock change the stream was dead or delivering nothing, and a take
//! recorded silence. This module is the *judgement* half of the fix. It is pure: no I/O,
//! no threads, no clock of its own. The engine fills a [`Snapshot`] from atomics and
//! calls [`decide`]; tests build snapshots by hand and never sleep.
//!
//! Everything here that is touched from the audio path ([`StreamFault`]) is atomics only,
//! so invariant 1 holds: no allocation, no lock, no logging in the capture callback.
//!
//! The thresholds in [`HealthPolicy`] are guesses. They are meant to be tuned from real
//! logs, not trusted.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::Duration;

use crate::time::Millis;

// ---------------------------------------------------------------------------------------
// Faults reported by the stream
// ---------------------------------------------------------------------------------------

/// What kind of trouble the capture stream reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FaultKind {
    /// Windows changed the default input device. The stream may still run.
    DeviceChanged,
    /// The device went away.
    DeviceLost,
    /// The stream is dead and will never deliver again.
    StreamInvalidated,
    /// Any other stream error.
    Other,
}

impl FaultKind {
    fn to_code(self) -> u8 {
        match self {
            FaultKind::DeviceChanged => 1,
            FaultKind::DeviceLost => 2,
            FaultKind::StreamInvalidated => 3,
            FaultKind::Other => 4,
        }
    }

    fn from_code(code: u8) -> Option<FaultKind> {
        match code {
            1 => Some(FaultKind::DeviceChanged),
            2 => Some(FaultKind::DeviceLost),
            3 => Some(FaultKind::StreamInvalidated),
            4 => Some(FaultKind::Other),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
struct FaultInner {
    /// 0 = none yet, else a [`FaultKind`] code.
    last: AtomicU8,
    count: AtomicU64,
    pending: AtomicBool,
}

/// A fault mailbox shared between cpal's error callback and the engine.
///
/// One is created per opened stream. Clones share the same state.
///
/// [`StreamFault::report`] is called from cpal's realtime thread. It is atomics only:
/// no allocation, no lock, no formatting, no logging (invariant 1). Keep it that way.
#[derive(Debug, Clone, Default)]
pub struct StreamFault {
    inner: Arc<FaultInner>,
}

impl StreamFault {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a fault. Lock-free and allocation-free.
    pub fn report(&self, kind: FaultKind) {
        self.inner.last.store(kind.to_code(), Ordering::Relaxed);
        self.inner.count.fetch_add(1, Ordering::Relaxed);
        self.inner.pending.store(true, Ordering::Release);
    }

    /// The pending fault, if any. Clears the pending flag, so each report is seen once.
    ///
    /// If several faults arrive before this is called, the most recent kind is returned
    /// once; [`count`](Self::count) still counts them all.
    pub fn take(&self) -> Option<FaultKind> {
        if self.inner.pending.swap(false, Ordering::Acquire) {
            FaultKind::from_code(self.inner.last.load(Ordering::Relaxed))
        } else {
            None
        }
    }

    /// Total faults reported on this stream.
    #[must_use]
    pub fn count(&self) -> u64 {
        self.inner.count.load(Ordering::Relaxed)
    }

    /// The most recent fault kind, whether or not it was taken.
    #[must_use]
    pub fn last(&self) -> Option<FaultKind> {
        FaultKind::from_code(self.inner.last.load(Ordering::Relaxed))
    }
}

// ---------------------------------------------------------------------------------------
// Policy
// ---------------------------------------------------------------------------------------

/// Every threshold the health logic uses.
///
/// These values are guesses made before any real log existed. Tune them live.
#[derive(Debug, Clone, PartialEq)]
pub struct HealthPolicy {
    /// No samples for this long means the stream has stalled.
    pub stall_after: Duration,
    /// A wall-clock gap between two checks at least this long means the machine slept.
    pub sleep_gap: Duration,
    /// Idle exact silence this long makes us reopen, once per episode.
    pub idle_silence_reopen: Duration,
    /// Never reopen twice within this interval.
    pub min_reopen_interval: Duration,
    /// Retry cadence while the microphone is unavailable, for the first `retry_fast_for`.
    pub retry_fast: Duration,
    /// How long the fast cadence lasts.
    pub retry_fast_for: Duration,
    /// Retry cadence after `retry_fast_for`.
    pub retry_slow: Duration,
    /// A sample with `|x| <= silence_peak` counts as exact silence (about -100 dBFS).
    pub silence_peak: f32,
    /// During a take, warn "no sound" after this much exact silence.
    pub take_notice_after: Duration,
    /// Takes shorter than this are never judged.
    pub min_judged_take: Duration,
    /// A take with fewer than this fraction of the expected samples is starved.
    pub starved_ratio: f32,
}

impl Default for HealthPolicy {
    fn default() -> Self {
        Self {
            stall_after: Duration::from_secs(1),
            sleep_gap: Duration::from_secs(10),
            idle_silence_reopen: Duration::from_secs(3),
            min_reopen_interval: Duration::from_millis(500),
            retry_fast: Duration::from_secs(1),
            retry_fast_for: Duration::from_secs(30),
            retry_slow: Duration::from_secs(3),
            silence_peak: 1e-5,
            take_notice_after: Duration::from_millis(1500),
            min_judged_take: Duration::from_millis(300),
            starved_ratio: 0.5,
        }
    }
}

// ---------------------------------------------------------------------------------------
// Silence tracking
// ---------------------------------------------------------------------------------------

/// Tracks the peak level and the current run of exact silence.
///
/// Feeding samples in one batch or many gives the same answer (the batch-split
/// invariant), because it only remembers a running peak and a running count.
#[derive(Debug, Clone)]
pub struct SilenceTracker {
    silence_peak: f32,
    peak: f32,
    run: u64,
    total: u64,
}

impl SilenceTracker {
    #[must_use]
    pub fn new(silence_peak: f32) -> Self {
        Self { silence_peak, peak: 0.0, run: 0, total: 0 }
    }

    /// Feed interleaved samples.
    pub fn feed(&mut self, samples: &[f32]) {
        for &s in samples {
            let a = s.abs();
            if a > self.peak {
                self.peak = a;
            }
            // NaN fails this comparison, so a NaN breaks the run. Good: it is not silence.
            if a <= self.silence_peak {
                self.run += 1;
            } else {
                self.run = 0;
            }
        }
        self.total += samples.len() as u64;
    }

    /// Largest absolute sample seen since the last reset.
    #[must_use]
    pub fn peak(&self) -> f32 {
        self.peak
    }

    /// Length of the current run of exact silence, in samples.
    #[must_use]
    pub fn silent_run(&self) -> u64 {
        self.run
    }

    /// Samples fed since the last reset.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.total
    }

    /// The current silent run as a duration, given samples per second (all channels).
    #[must_use]
    pub fn silent_for(&self, samples_per_second: usize) -> Duration {
        if samples_per_second == 0 {
            return Duration::ZERO;
        }
        Duration::from_secs_f64(self.run as f64 / samples_per_second as f64)
    }

    pub fn reset(&mut self) {
        self.peak = 0.0;
        self.run = 0;
        self.total = 0;
    }
}

// ---------------------------------------------------------------------------------------
// Judging a finished take
// ---------------------------------------------------------------------------------------

/// What the engine measured about one take. "Live" means after the key press, so
/// pre-roll is excluded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TakeSignal {
    /// Samples (all channels) that arrived after the key press.
    pub live_samples: u64,
    /// Samples a healthy stream would have delivered over `elapsed`.
    pub expected_samples: u64,
    /// Largest absolute sample among the live samples.
    pub live_peak: f32,
    /// Time from key press to release.
    pub elapsed: Duration,
}

/// The verdict on a finished take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeVerdict {
    Ok,
    /// The stream delivered samples but they were all exact silence.
    Silent,
    /// The stream delivered far fewer samples than it should have.
    Starved,
}

/// Judge a take. Starved wins over Silent: a stream that stopped partway is a stream
/// fault, not a muted microphone. Takes shorter than `min_judged_take` are always Ok.
#[must_use]
pub fn classify_take(signal: &TakeSignal, policy: &HealthPolicy) -> TakeVerdict {
    if signal.elapsed < policy.min_judged_take {
        return TakeVerdict::Ok;
    }
    let needed = signal.expected_samples as f64 * f64::from(policy.starved_ratio);
    if (signal.live_samples as f64) < needed {
        return TakeVerdict::Starved;
    }
    if signal.live_peak <= policy.silence_peak {
        return TakeVerdict::Silent;
    }
    TakeVerdict::Ok
}

// ---------------------------------------------------------------------------------------
// The decision
// ---------------------------------------------------------------------------------------

/// Why the engine is reopening the microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReopenReason {
    DeviceChanged,
    DeviceLost,
    StreamError,
    Stalled,
    /// The wall clock jumped: the machine slept.
    Resumed,
    SilentStream,
    /// First open. Never produced by [`decide`]; the engine supplies it.
    Startup,
    /// The user chose Resume. Never produced by [`decide`]; the engine supplies it.
    UserResume,
}

/// A warning to show while a take is in progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeWarning {
    /// Samples arrive but are exact silence.
    NoSound,
    /// Samples stopped arriving.
    Stopped,
}

/// What the engine should do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    None,
    Reopen(ReopenReason),
    /// The microphone is unavailable and it is time to try opening it again.
    Retry,
    WarnDuringTake(TakeWarning),
}

/// Everything [`decide`] needs, as plain data. The engine fills it from atomics.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Listening is paused by the user. Nothing is ever reopened while paused (privacy).
    pub paused: bool,
    /// A take is in progress. Nothing is reopened while recording.
    pub recording: bool,
    /// No stream could be opened and the engine is retrying.
    pub unavailable: bool,
    /// When the engine became unavailable. Only meaningful if `unavailable`.
    pub unavailable_since: Millis,
    /// When the last open attempt was made while unavailable. `None` means retry now.
    pub last_attempt: Option<Millis>,
    /// When the current stream was opened. Stall time is measured from here until the
    /// first sample arrives.
    pub opened_at: Millis,
    /// When the last sample reached the consumer, if any since the stream opened.
    pub last_sample_at: Option<Millis>,
    /// A fault reported and not yet acted on. The engine must keep it here until a reopen
    /// actually happens (a rate-limited reopen leaves it pending), so peek, do not drain.
    pub fault: Option<FaultKind>,
    /// Wall-clock time since the previous check. Wall clock, because the monotonic clock
    /// may not advance during sleep.
    pub wall_gap: Duration,
    /// Length of the current run of exact silence, when idle.
    pub idle_silence: Duration,
    /// An idle-silence reopen already happened this episode. The engine clears it when
    /// sound returns.
    pub silence_reopened: bool,
    /// The current stream has produced non-silent audio at least once since it opened.
    /// A stream that has ever made sound is never judged "silent" from idle silence alone:
    /// noise-gated microphones (Krisp, NVIDIA Broadcast) send exact zeros between words,
    /// and reopening them would empty the pre-roll (invariant 2) forever.
    pub heard_sound_since_open: bool,
    /// When the last reopen happened, if ever.
    pub last_reopen_at: Option<Millis>,
    /// Length of the current run of exact silence during the take.
    pub take_silence: Duration,
    /// The warning already shown for this take, if any. Warnings are latched once.
    pub take_warned: Option<TakeWarning>,
}

impl Snapshot {
    /// A healthy, idle snapshot opened at `opened_at`. Convenient base for the engine
    /// and for tests to override fields on.
    #[must_use]
    pub fn healthy(opened_at: Millis) -> Self {
        Self {
            paused: false,
            recording: false,
            unavailable: false,
            unavailable_since: Millis::ZERO,
            last_attempt: None,
            opened_at,
            last_sample_at: None,
            fault: None,
            wall_gap: Duration::ZERO,
            idle_silence: Duration::ZERO,
            silence_reopened: false,
            heard_sound_since_open: false,
            last_reopen_at: None,
            take_silence: Duration::ZERO,
            take_warned: None,
        }
    }
}

/// Decide what to do about the microphone right now.
#[must_use]
pub fn decide(s: &Snapshot, policy: &HealthPolicy, now: Millis) -> Decision {
    if s.paused {
        return Decision::None;
    }

    if s.unavailable {
        let cadence = if now.saturating_since(s.unavailable_since) < policy.retry_fast_for {
            policy.retry_fast
        } else {
            policy.retry_slow
        };
        return match s.last_attempt {
            None => Decision::Retry,
            Some(at) if now.saturating_since(at) >= cadence => Decision::Retry,
            Some(_) => Decision::None,
        };
    }

    let since_sample = now.saturating_since(s.last_sample_at.unwrap_or(s.opened_at));
    let stalled = since_sample >= policy.stall_after;

    if s.recording {
        if stalled {
            if s.take_warned != Some(TakeWarning::Stopped) {
                return Decision::WarnDuringTake(TakeWarning::Stopped);
            }
        } else if s.take_warned.is_none() && s.take_silence >= policy.take_notice_after {
            return Decision::WarnDuringTake(TakeWarning::NoSound);
        }
        return Decision::None;
    }

    let reason = if s.wall_gap >= policy.sleep_gap {
        Some(ReopenReason::Resumed)
    } else if let Some(kind) = s.fault {
        match kind {
            FaultKind::DeviceChanged => Some(ReopenReason::DeviceChanged),
            FaultKind::DeviceLost => Some(ReopenReason::DeviceLost),
            FaultKind::StreamInvalidated | FaultKind::Other => Some(ReopenReason::StreamError),
        }
    } else if stalled {
        Some(ReopenReason::Stalled)
    } else if !s.silence_reopened
        && !s.heard_sound_since_open
        && s.idle_silence >= policy.idle_silence_reopen
    {
        Some(ReopenReason::SilentStream)
    } else {
        None
    };

    match reason {
        None => Decision::None,
        Some(r) => {
            if let Some(at) = s.last_reopen_at
                && now.saturating_since(at) < policy.min_reopen_interval
            {
                return Decision::None;
            }
            Decision::Reopen(r)
        }
    }
}

// ---------------------------------------------------------------------------------------
// Counters for diagnostics
// ---------------------------------------------------------------------------------------

/// Running totals for the diagnostics report. Totals include replaced streams.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MicHealth {
    pub stream_errors: u64,
    pub last_fault: Option<FaultKind>,
    pub reopens: u64,
    pub reopen_failures: u64,
    pub stalls: u64,
    pub silent_takes: u64,
    pub starved_takes: u64,
}

impl MicHealth {
    /// One line for the diagnostics report. Counts and reasons only.
    #[must_use]
    pub fn summary(&self) -> String {
        let last = match self.last_fault {
            Some(k) => format!("{k:?}"),
            None => "none".to_string(),
        };
        format!(
            "mic: stream errors {} (last {}), reopens {}, reopen failures {}, stalls {}, \
             silent takes {}, starved takes {}",
            self.stream_errors,
            last,
            self.reopens,
            self.reopen_failures,
            self.stalls,
            self.silent_takes,
            self.starved_takes,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p() -> HealthPolicy {
        HealthPolicy::default()
    }

    /// Idle, healthy, samples arriving right up to `now`.
    fn idle_at(now: u64) -> Snapshot {
        let mut s = Snapshot::healthy(Millis(0));
        s.last_sample_at = Some(Millis(now.saturating_sub(10)));
        s
    }

    #[test]
    fn healthy_idle_does_nothing() {
        assert_eq!(decide(&idle_at(10_000), &p(), Millis(10_000)), Decision::None);
    }

    #[test]
    fn paused_with_a_fault_does_nothing() {
        let mut s = idle_at(10_000);
        s.paused = true;
        s.fault = Some(FaultKind::DeviceLost);
        s.wall_gap = Duration::from_secs(60);
        s.last_sample_at = None;
        assert_eq!(decide(&s, &p(), Millis(10_000)), Decision::None);
    }

    #[test]
    fn recording_with_a_fault_does_not_reopen_but_idle_after_the_take_does() {
        let mut s = idle_at(10_000);
        s.recording = true;
        s.fault = Some(FaultKind::StreamInvalidated);
        assert_eq!(decide(&s, &p(), Millis(10_000)), Decision::None);
        s.recording = false;
        assert_eq!(
            decide(&s, &p(), Millis(10_000)),
            Decision::Reopen(ReopenReason::StreamError)
        );
    }

    #[test]
    fn an_idle_fault_reopens_with_a_matching_reason() {
        for (kind, reason) in [
            (FaultKind::DeviceChanged, ReopenReason::DeviceChanged),
            (FaultKind::DeviceLost, ReopenReason::DeviceLost),
            (FaultKind::StreamInvalidated, ReopenReason::StreamError),
            (FaultKind::Other, ReopenReason::StreamError),
        ] {
            let mut s = idle_at(10_000);
            s.fault = Some(kind);
            assert_eq!(decide(&s, &p(), Millis(10_000)), Decision::Reopen(reason));
        }
    }

    #[test]
    fn stall_just_under_the_threshold_is_fine_and_at_it_reopens() {
        let mut s = Snapshot::healthy(Millis(0));
        s.last_sample_at = Some(Millis(5_000));
        assert_eq!(decide(&s, &p(), Millis(5_999)), Decision::None);
        assert_eq!(decide(&s, &p(), Millis(6_000)), Decision::Reopen(ReopenReason::Stalled));
    }

    #[test]
    fn a_stream_that_never_delivers_stalls_from_its_open_time() {
        let s = Snapshot::healthy(Millis(2_000));
        assert_eq!(decide(&s, &p(), Millis(2_999)), Decision::None);
        assert_eq!(decide(&s, &p(), Millis(3_000)), Decision::Reopen(ReopenReason::Stalled));
    }

    #[test]
    fn a_wall_clock_gap_means_resumed() {
        let mut s = idle_at(100_000);
        s.wall_gap = Duration::from_secs(9);
        assert_eq!(decide(&s, &p(), Millis(100_000)), Decision::None);
        s.wall_gap = Duration::from_secs(10);
        assert_eq!(decide(&s, &p(), Millis(100_000)), Decision::Reopen(ReopenReason::Resumed));
    }

    #[test]
    fn idle_silence_reopens_once_until_sound_returns() {
        let mut s = idle_at(10_000);
        s.idle_silence = Duration::from_millis(2_999);
        assert_eq!(decide(&s, &p(), Millis(10_000)), Decision::None);
        s.idle_silence = Duration::from_secs(3);
        assert_eq!(
            decide(&s, &p(), Millis(10_000)),
            Decision::Reopen(ReopenReason::SilentStream)
        );
        // The engine marks the episode handled; silence continues; no second reopen.
        s.silence_reopened = true;
        s.last_reopen_at = Some(Millis(10_000));
        s.idle_silence = Duration::from_secs(30);
        s.last_sample_at = Some(Millis(39_990));
        assert_eq!(decide(&s, &p(), Millis(40_000)), Decision::None);
        // Sound returns: the engine clears the flag. A new silent stretch reopens again.
        s.silence_reopened = false;
        s.idle_silence = Duration::from_secs(3);
        s.last_sample_at = Some(Millis(59_990));
        assert_eq!(
            decide(&s, &p(), Millis(60_000)),
            Decision::Reopen(ReopenReason::SilentStream)
        );
    }

    #[test]
    fn a_stream_that_has_made_sound_is_never_reopened_for_silence() {
        // A noise-gated microphone: sound once, then exact zeros for as long as you like.
        let mut s = idle_at(10_000);
        s.heard_sound_since_open = true;
        s.idle_silence = Duration::from_secs(600);
        assert_eq!(decide(&s, &p(), Millis(10_000)), Decision::None);
        // A stream that never made sound still is.
        s.heard_sound_since_open = false;
        assert_eq!(
            decide(&s, &p(), Millis(10_000)),
            Decision::Reopen(ReopenReason::SilentStream)
        );
    }

    #[test]
    fn reopens_are_rate_limited() {
        let mut s = idle_at(10_000);
        s.fault = Some(FaultKind::DeviceLost);
        s.last_reopen_at = Some(Millis(9_800));
        assert_eq!(decide(&s, &p(), Millis(10_000)), Decision::None);
        s.last_sample_at = Some(Millis(10_290));
        assert_eq!(decide(&s, &p(), Millis(10_300)), Decision::Reopen(ReopenReason::DeviceLost));
    }

    #[test]
    fn retry_cadence_is_one_second_for_thirty_seconds_then_three() {
        let mut s = Snapshot::healthy(Millis(0));
        s.unavailable = true;
        s.unavailable_since = Millis(1_000);
        // Never tried: retry at once.
        assert_eq!(decide(&s, &p(), Millis(1_000)), Decision::Retry);
        // Fast phase.
        s.last_attempt = Some(Millis(5_000));
        assert_eq!(decide(&s, &p(), Millis(5_999)), Decision::None);
        assert_eq!(decide(&s, &p(), Millis(6_000)), Decision::Retry);
        // Slow phase begins 30 s after unavailable_since.
        s.last_attempt = Some(Millis(40_000));
        assert_eq!(decide(&s, &p(), Millis(41_000)), Decision::None);
        assert_eq!(decide(&s, &p(), Millis(42_999)), Decision::None);
        assert_eq!(decide(&s, &p(), Millis(43_000)), Decision::Retry);
    }

    #[test]
    fn a_paused_engine_never_retries() {
        let mut s = Snapshot::healthy(Millis(0));
        s.unavailable = true;
        s.paused = true;
        assert_eq!(decide(&s, &p(), Millis(10_000)), Decision::None);
    }

    fn take(live: u64, expected: u64, peak: f32, ms: u64) -> TakeSignal {
        TakeSignal {
            live_samples: live,
            expected_samples: expected,
            live_peak: peak,
            elapsed: Duration::from_millis(ms),
        }
    }

    #[test]
    fn an_all_zero_take_is_silent() {
        assert_eq!(classify_take(&take(96_000, 96_000, 0.0, 1_000), &p()), TakeVerdict::Silent);
    }

    #[test]
    fn faint_noise_above_the_threshold_is_ok() {
        assert_eq!(classify_take(&take(96_000, 96_000, 3e-5, 1_000), &p()), TakeVerdict::Ok);
    }

    #[test]
    fn a_take_with_thirty_percent_of_its_samples_is_starved() {
        assert_eq!(classify_take(&take(28_800, 96_000, 0.2, 1_000), &p()), TakeVerdict::Starved);
    }

    #[test]
    fn starved_wins_over_silent() {
        assert_eq!(classify_take(&take(0, 96_000, 0.0, 1_000), &p()), TakeVerdict::Starved);
    }

    #[test]
    fn a_short_take_is_always_ok() {
        assert_eq!(classify_take(&take(0, 28_800, 0.0, 299), &p()), TakeVerdict::Ok);
        assert_eq!(classify_take(&take(0, 28_800, 0.0, 300), &p()), TakeVerdict::Starved);
    }

    #[test]
    fn during_a_take_silence_warns_once_after_the_notice_time() {
        let mut s = idle_at(10_000);
        s.recording = true;
        s.take_silence = Duration::from_millis(1_499);
        assert_eq!(decide(&s, &p(), Millis(10_000)), Decision::None);
        s.take_silence = Duration::from_millis(1_500);
        assert_eq!(
            decide(&s, &p(), Millis(10_000)),
            Decision::WarnDuringTake(TakeWarning::NoSound)
        );
        s.take_warned = Some(TakeWarning::NoSound);
        assert_eq!(decide(&s, &p(), Millis(10_000)), Decision::None);
    }

    #[test]
    fn during_a_take_a_stall_warns_stopped_even_after_a_no_sound_warning() {
        let mut s = Snapshot::healthy(Millis(0));
        s.recording = true;
        s.last_sample_at = Some(Millis(5_000));
        s.take_warned = Some(TakeWarning::NoSound);
        assert_eq!(decide(&s, &p(), Millis(5_500)), Decision::None);
        assert_eq!(
            decide(&s, &p(), Millis(6_000)),
            Decision::WarnDuringTake(TakeWarning::Stopped)
        );
        s.take_warned = Some(TakeWarning::Stopped);
        assert_eq!(decide(&s, &p(), Millis(7_000)), Decision::None);
    }

    #[test]
    fn a_plain_device_change_during_a_take_gives_no_warning() {
        let mut s = idle_at(10_000);
        s.recording = true;
        s.fault = Some(FaultKind::DeviceChanged);
        assert_eq!(decide(&s, &p(), Millis(10_000)), Decision::None);
    }

    #[test]
    fn splitting_batches_does_not_change_the_tracker() {
        let samples: Vec<f32> = (0..1000)
            .map(|i| if i % 97 == 0 { 0.3 } else { 0.0 })
            .chain(std::iter::repeat_n(0.0, 250))
            .collect();
        let mut whole = SilenceTracker::new(1e-5);
        whole.feed(&samples);
        for chunk in [1usize, 7, 64, 333] {
            let mut split = SilenceTracker::new(1e-5);
            for c in samples.chunks(chunk) {
                split.feed(c);
            }
            assert_eq!(split.peak(), whole.peak());
            assert_eq!(split.silent_run(), whole.silent_run());
            assert_eq!(split.total(), whole.total());
        }
        assert!(whole.silent_run() >= 250);
        assert!((whole.peak() - 0.3).abs() < 1e-6);
    }

    #[test]
    fn the_tracker_run_breaks_on_sound_and_resets() {
        let mut t = SilenceTracker::new(1e-5);
        t.feed(&[0.0, 0.0, 0.0]);
        assert_eq!(t.silent_run(), 3);
        t.feed(&[0.5]);
        assert_eq!(t.silent_run(), 0);
        t.feed(&[0.0, 0.0]);
        assert_eq!(t.silent_run(), 2);
        assert_eq!(t.silent_for(2), Duration::from_secs(1));
        t.reset();
        assert_eq!((t.peak(), t.silent_run(), t.total()), (0.0, 0, 0));
    }

    #[test]
    fn a_fault_from_another_thread_is_seen_exactly_once() {
        let fault = StreamFault::new();
        assert_eq!(fault.take(), None);
        let remote = fault.clone();
        std::thread::spawn(move || remote.report(FaultKind::DeviceLost)).join().unwrap();
        assert_eq!(fault.take(), Some(FaultKind::DeviceLost));
        assert_eq!(fault.take(), None);
        assert_eq!(fault.count(), 1);
        assert_eq!(fault.last(), Some(FaultKind::DeviceLost));
    }

    #[test]
    fn several_faults_count_but_report_once() {
        let fault = StreamFault::new();
        fault.report(FaultKind::DeviceChanged);
        fault.report(FaultKind::StreamInvalidated);
        assert_eq!(fault.take(), Some(FaultKind::StreamInvalidated));
        assert_eq!(fault.take(), None);
        assert_eq!(fault.count(), 2);
    }

    #[test]
    fn the_summary_names_every_counter() {
        let h = MicHealth {
            stream_errors: 3,
            last_fault: Some(FaultKind::DeviceLost),
            reopens: 2,
            reopen_failures: 1,
            stalls: 4,
            silent_takes: 5,
            starved_takes: 6,
        };
        let text = h.summary();
        for needle in ["errors 3", "DeviceLost", "reopens 2", "failures 1", "stalls 4", "silent takes 5", "starved takes 6"] {
            assert!(text.contains(needle), "{text} lacks {needle}");
        }
        assert!(MicHealth::default().summary().contains("last none"));
    }
}

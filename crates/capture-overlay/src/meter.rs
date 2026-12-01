//! The model behind the pill's scrolling level meter. Pure: no Win32, no clock, no drawing.
//!
//! The caller feeds it a raw RMS level and the time since the last call ([`Meter::tick`]),
//! and reads back [`METER_BARS`] heights in 0..1 ([`Meter::bars`]), oldest on the left,
//! newest on the right. Taking `dt` as an argument keeps it testable without sleeping, the
//! same reason the PTT state machine takes `Millis`.
//!
//! ## Why decibels
//!
//! Speech spans a huge range of raw amplitude. Plotted linearly, normal speech sits near
//! the bottom of the scale and only shouting moves the bars. Ears hear loudness roughly
//! logarithmically, so [`loudness`] works in dBFS and maps a fixed window of it onto 0..1.
//! The old drawing used `sqrt` of the raw value, which compresses but does not match that.
//!
//! ## Why asymmetric smoothing
//!
//! A single smoothing speed is wrong both ways. Slow enough to look calm, it lags the
//! start of a word and feels dead. Fast enough to feel responsive, it flickers on every
//! pause between syllables. So the envelope rises fast (30 ms) and falls slowly (200 ms),
//! like a classic VU meter: onsets show at once, and the tail fades instead of snapping.
//!
//! ## Why the range is a guess
//!
//! -50 dBFS (silent) to -15 dBFS (full height) is a first estimate, not a measurement.
//! The right window depends on real microphone gain, which varies by device. The two
//! constants below are meant to be tuned by watching the pill with a real mic.

use std::time::Duration;

/// How many bars the pill draws.
pub const METER_BARS: usize = 20;

/// Level at or below which a bar has zero height.
const FLOOR_DBFS: f32 = -50.0;
/// Level at or above which a bar has full height.
const CEIL_DBFS: f32 = -15.0;

/// Smoothing time constant while the level is rising.
const TAU_RISE_S: f32 = 0.030;
/// Smoothing time constant while the level is falling.
const TAU_FALL_S: f32 = 0.200;
/// How often the scrolling history advances by one bar.
const PUSH_PERIOD: Duration = Duration::from_millis(50);
/// Longest step honoured in one tick, so a stalled UI thread cannot cause a jump.
const MAX_DT: Duration = Duration::from_millis(100);

/// Map a raw RMS value (0..1 of full scale) to a bar height in 0..1, in dB.
///
/// NaN, zero, negative or infinite input gives 0.
pub fn loudness(rms: f32) -> f32 {
    if !rms.is_finite() || rms <= 0.0 {
        return 0.0;
    }
    let db = 20.0 * rms.log10();
    ((db - FLOOR_DBFS) / (CEIL_DBFS - FLOOR_DBFS)).clamp(0.0, 1.0)
}

/// Smoothed level plus a short scrolling history of it.
#[derive(Debug, Clone)]
pub struct Meter {
    env: f32,
    history: [f32; METER_BARS],
    since_push: Duration,
}

impl Meter {
    pub fn new() -> Self {
        Self { env: 0.0, history: [0.0; METER_BARS], since_push: Duration::ZERO }
    }

    /// Back to silence. Call when a new recording starts.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Advance by `dt` with the latest raw RMS reading.
    pub fn tick(&mut self, raw_rms: f32, dt: Duration) {
        let dt = dt.min(MAX_DT);
        let target = loudness(raw_rms);
        let tau = if target > self.env { TAU_RISE_S } else { TAU_FALL_S };
        let a = 1.0 - (-dt.as_secs_f32() / tau).exp();
        self.env = (self.env + (target - self.env) * a).clamp(0.0, 1.0);

        self.since_push += dt;
        while self.since_push >= PUSH_PERIOD {
            self.since_push -= PUSH_PERIOD;
            self.history.rotate_left(1);
            self.history[METER_BARS - 1] = self.env;
        }
    }

    /// Bar heights, oldest first. The last bar is the live envelope, so it moves every
    /// tick rather than once per push period.
    pub fn bars(&self) -> [f32; METER_BARS] {
        let mut out = self.history;
        out[METER_BARS - 1] = self.env;
        out
    }
}

impl Default for Meter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: Duration = Duration::from_millis(10);

    #[test]
    fn loudness_of_nothing_is_zero() {
        assert_eq!(loudness(0.0), 0.0);
        assert_eq!(loudness(-1.0), 0.0);
        assert_eq!(loudness(f32::NAN), 0.0);
        assert_eq!(loudness(f32::INFINITY), 0.0);
        assert_eq!(loudness(1e-9), 0.0);
    }

    #[test]
    fn loudness_hits_full_at_ceiling() {
        let v = loudness(0.1778);
        assert!((v - 1.0).abs() < 0.01, "got {v}");
        assert_eq!(loudness(1.0), 1.0);
    }

    #[test]
    fn loudness_is_monotonic() {
        let mut prev = 0.0;
        for i in 0..=1000 {
            let rms = i as f32 / 1000.0;
            let v = loudness(rms);
            assert!(v >= prev, "dropped at {rms}");
            assert!((0.0..=1.0).contains(&v));
            prev = v;
        }
    }

    #[test]
    fn loud_input_rises_fast() {
        let mut m = Meter::new();
        for _ in 0..5 {
            m.tick(0.1, STEP);
        }
        let live = m.bars()[METER_BARS - 1];
        assert!(live > 0.5, "got {live}");
    }

    #[test]
    fn silence_decays() {
        let mut m = Meter::new();
        for _ in 0..20 {
            m.tick(0.3, STEP);
        }
        assert!(m.bars()[METER_BARS - 1] > 0.9);
        for _ in 0..100 {
            m.tick(0.0, STEP);
        }
        assert!(m.bars()[METER_BARS - 1] < 0.05);
    }

    #[test]
    fn history_shifts_after_push_period() {
        let mut m = Meter::new();
        for _ in 0..4 {
            m.tick(0.3, STEP);
        }
        // 40 ms: no push yet, so the stored history is still all zero.
        assert_eq!(m.history, [0.0; METER_BARS]);
        m.tick(0.3, STEP);
        // 50 ms: one push, so the newest history slot holds the envelope.
        assert!(m.history[METER_BARS - 1] > 0.0);
        assert_eq!(m.history[METER_BARS - 2], 0.0);
        // Another 50 ms: it has scrolled one place left and shows in the bars.
        for _ in 0..5 {
            m.tick(0.3, STEP);
        }
        assert!(m.bars()[METER_BARS - 2] > 0.0);
    }

    #[test]
    fn one_long_tick_can_push_twice() {
        let mut m = Meter::new();
        m.tick(0.3, Duration::from_millis(100));
        assert!(m.history[METER_BARS - 1] > 0.0);
        assert!(m.history[METER_BARS - 2] > 0.0);
        assert_eq!(m.history[METER_BARS - 3], 0.0);
    }

    #[test]
    fn reset_zeroes() {
        let mut m = Meter::new();
        for _ in 0..30 {
            m.tick(0.3, STEP);
        }
        m.reset();
        assert_eq!(m.bars(), [0.0; METER_BARS]);
    }

    #[test]
    fn bars_stay_in_range() {
        let mut m = Meter::new();
        let mut x: u32 = 12345;
        for _ in 0..2000 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            let rms = (x >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 0.2;
            let dt = Duration::from_millis(((x >> 3) % 300) as u64);
            m.tick(rms, dt);
            for b in m.bars() {
                assert!((0.0..=1.0).contains(&b), "out of range: {b}");
            }
        }
    }
}

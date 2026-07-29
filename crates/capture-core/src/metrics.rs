//! Per-stage latency instrumentation.
//!
//! `CLAUDE.md`'s standing rule: *"Instrument the latency budget from Phase 0. An
//! unmeasured target is not a target."* This arrived in Phase 2 instead, which is late,
//! and the lateness is the argument for the rule — Phase 1 shipped with everyone's
//! impression of the latency and nobody's measurement of it.
//!
//! G1 is stated as **p50 under 800 ms, p95 under 1.2 s, from key release to text on
//! screen**. The p50 was 600 ms until 2026-07-29, when Phase 2 measured 20 dictations on
//! the target machine and found transcription alone costs 606 ms — more than the whole
//! budget, with every other stage totalling 76 ms. `PRODUCT.md` §2 carries the revision
//! and the reasoning; 600 ms remains the target once §5.1's streaming exists.
//!
//! Two things follow from G1's wording and shape everything here:
//!
//! 1. The clock starts at **key release**, not at the start of speaking. Time spent
//!    talking is the user's, not Capture's.
//! 2. It is a *distribution*, not an average. A mean would hide exactly the tail G1's p95
//!    exists to constrain, so [`Latencies`] keeps the samples and reports percentiles.
//!
//! §8.2 requires these to be visible to the user in a diagnostics pane, not just to a
//! developer with a profiler.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// G1's median target (`PRODUCT.md` §2).
///
/// Named rather than written inline at the one comparison that uses it, because the value
/// also appears in the report string and in tests — three literals that could disagree is
/// how a target quietly stops meaning anything.
pub const G1_P50: Duration = Duration::from_millis(800);

/// G1's tail target. Unchanged by the 2026-07-29 revision: it was met at 883 ms with
/// margin, and it is the number that constrains the delays users actually notice.
pub const G1_P95: Duration = Duration::from_millis(1_200);

/// A stage of the post-release path.
///
/// Only stages *after* key release are timed, because only those are inside G1's budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    /// Draining the recording and handing it over.
    Capture,
    /// Downmix and resample to 16 kHz mono.
    Resample,
    /// Speech to text. Expected to dominate until §5.1's streaming lands.
    Transcribe,
    /// Deterministic transform, and the conditional LLM pass when it runs (Phase 4).
    Transform,
    /// Re-verifying the target window (G2).
    Verify,
    /// Delivering the text.
    ///
    /// Slightly pessimistic against G1's wording. G1 is "to text on **screen**", and with
    /// clipboard injection the text is on screen as soon as the host services the paste —
    /// before the settle delay and the clipboard restore that this measurement includes.
    /// Roughly 60 ms of what is counted here happens after the user has already seen their
    /// dictation.
    ///
    /// Left as-is deliberately. Splitting it would need `inject` to report an intermediate
    /// instant, and the split is worth ~60 ms against a p50 that transcription alone
    /// already exceeds — so it would buy precision on a number that is not the problem.
    /// Worth revisiting if transcription ever drops far enough to make it the difference.
    Inject,
}

impl Stage {
    pub const ALL: [Stage; 6] = [
        Stage::Capture,
        Stage::Resample,
        Stage::Transcribe,
        Stage::Transform,
        Stage::Verify,
        Stage::Inject,
    ];

    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Stage::Capture => "capture",
            Stage::Resample => "resample",
            Stage::Transcribe => "transcribe",
            Stage::Transform => "transform",
            Stage::Verify => "verify",
            Stage::Inject => "inject",
        }
    }
}

/// Times the stages of one dictation.
///
/// Start it at key release. Each [`Timeline::mark`] records the time since the previous
/// mark, so stages are measured back to back with no gaps unaccounted for — a gap between
/// stages is latency too, and averaging it away is how a budget quietly slips.
#[derive(Debug)]
pub struct Timeline {
    start: Instant,
    last: Instant,
    stages: Vec<(Stage, Duration)>,
}

impl Timeline {
    /// Begin timing. Call this the moment the key is released.
    #[must_use]
    pub fn start() -> Self {
        let now = Instant::now();
        Self { start: now, last: now, stages: Vec::with_capacity(Stage::ALL.len()) }
    }

    /// Record the time spent since the previous mark.
    pub fn mark(&mut self, stage: Stage) {
        let now = Instant::now();
        self.stages.push((stage, now.duration_since(self.last)));
        self.last = now;
    }

    /// Total elapsed since key release. This is the number G1 constrains.
    #[must_use]
    pub fn total(&self) -> Duration {
        self.last.duration_since(self.start)
    }

    #[must_use]
    pub fn stages(&self) -> &[(Stage, Duration)] {
        &self.stages
    }

    /// The slowest stage, which is where any optimisation should start.
    #[must_use]
    pub fn slowest(&self) -> Option<(Stage, Duration)> {
        self.stages.iter().copied().max_by_key(|(_, d)| *d)
    }

    /// One-line summary for console output.
    #[must_use]
    pub fn summary(&self) -> String {
        let parts: Vec<String> = self
            .stages
            .iter()
            .map(|(s, d)| format!("{} {}ms", s.label(), d.as_millis()))
            .collect();
        format!("{} = {}ms total", parts.join(" + "), self.total().as_millis())
    }
}

/// Accumulated timings across dictations.
///
/// Keeps every sample rather than a running mean: percentiles cannot be computed from a
/// mean, and G1 is specified in percentiles.
#[derive(Debug, Default)]
pub struct Latencies {
    totals: Vec<Duration>,
    per_stage: BTreeMap<Stage, Vec<Duration>>,
}

impl Latencies {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, timeline: &Timeline) {
        self.totals.push(timeline.total());
        for (stage, d) in timeline.stages() {
            self.per_stage.entry(*stage).or_default().push(*d);
        }
    }

    #[must_use]
    pub fn count(&self) -> usize {
        self.totals.len()
    }

    /// Percentile of total post-release latency. `p` is 0..=100.
    #[must_use]
    pub fn total_percentile(&self, p: u8) -> Option<Duration> {
        percentile(&self.totals, p)
    }

    #[must_use]
    pub fn stage_percentile(&self, stage: Stage, p: u8) -> Option<Duration> {
        self.per_stage.get(&stage).and_then(|v| percentile(v, p))
    }

    /// Whether the measured distribution meets G1.
    ///
    /// Returns `None` until there are enough samples for a p95 to mean anything — claiming
    /// a percentile from three dictations would be worse than reporting nothing.
    #[must_use]
    pub fn meets_g1(&self) -> Option<bool> {
        if self.count() < 20 {
            return None;
        }
        let p50 = self.total_percentile(50)?;
        let p95 = self.total_percentile(95)?;
        Some(p50 < G1_P50 && p95 < G1_P95)
    }

    /// Multi-line report for the diagnostics pane (§8.2).
    #[must_use]
    pub fn report(&self) -> String {
        if self.totals.is_empty() {
            return "no dictations recorded yet".into();
        }
        let ms = |d: Option<Duration>| d.map_or("-".into(), |d| format!("{}ms", d.as_millis()));

        let mut out = format!("{} dictations\n", self.count());
        out.push_str(&format!(
            "  total       p50 {}  p95 {}\n",
            ms(self.total_percentile(50)),
            ms(self.total_percentile(95))
        ));
        for stage in Stage::ALL {
            if self.per_stage.contains_key(&stage) {
                out.push_str(&format!(
                    "  {:<11} p50 {}  p95 {}\n",
                    stage.label(),
                    ms(self.stage_percentile(stage, 50)),
                    ms(self.stage_percentile(stage, 95))
                ));
            }
        }
        match self.meets_g1() {
            Some(true) => out.push_str(&format!(
                "  G1: met (p50 < {}ms, p95 < {}ms)\n",
                G1_P50.as_millis(),
                G1_P95.as_millis()
            )),
            Some(false) => out.push_str("  G1: NOT met\n"),
            None => out.push_str("  G1: too few samples to judge (need 20)\n"),
        }
        out
    }
}

/// Nearest-rank percentile.
///
/// Chosen over interpolation because it always returns a value that actually occurred,
/// which is the right property for a latency budget: p95 should name a real dictation the
/// user experienced, not a number between two of them.
fn percentile(values: &[Duration], p: u8) -> Option<Duration> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let p = p.min(100) as usize;
    // Nearest-rank: ceil(p/100 * n), clamped into range.
    let rank = ((p * sorted.len()).div_ceil(100)).max(1);
    Some(sorted[rank - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn timeline_of(stages: &[(Stage, u64)]) -> Timeline {
        // Construct directly rather than sleeping: a test that sleeps to produce timings
        // is slow and flaky, and what is being tested is the arithmetic.
        let now = Instant::now();
        Timeline {
            start: now,
            last: now + stages.iter().map(|(_, d)| ms(*d)).sum::<Duration>(),
            stages: stages.iter().map(|(s, d)| (*s, ms(*d))).collect(),
        }
    }

    #[test]
    fn percentiles_return_values_that_actually_occurred() {
        let v: Vec<Duration> = (1..=10).map(|n| ms(n * 100)).collect();
        assert_eq!(percentile(&v, 50), Some(ms(500)));
        assert_eq!(percentile(&v, 100), Some(ms(1000)));
        assert_eq!(percentile(&v, 0), Some(ms(100)), "p0 is the fastest sample");
    }

    #[test]
    fn a_single_sample_is_its_own_percentile() {
        assert_eq!(percentile(&[ms(42)], 50), Some(ms(42)));
        assert_eq!(percentile(&[ms(42)], 95), Some(ms(42)));
    }

    #[test]
    fn an_empty_distribution_has_no_percentile() {
        assert_eq!(percentile(&[], 50), None);
    }

    #[test]
    fn the_tail_is_not_averaged_away() {
        // The property G1's p95 exists for: slow dictations must surface rather than being
        // diluted by fast ones.
        //
        // Two slow out of twenty, not one. With nearest-rank, a single outlier in twenty
        // samples is p100 — p95 is the nineteenth value. An earlier version of this test
        // asserted otherwise and failed against correct code, which is the more useful
        // direction for that mistake to run.
        let mut v: Vec<Duration> = (0..18).map(|_| ms(100)).collect();
        v.push(ms(5_000));
        v.push(ms(5_000));

        assert_eq!(percentile(&v, 50), Some(ms(100)), "the median stays fast");
        assert_eq!(percentile(&v, 95), Some(ms(5_000)), "the tail surfaces");
    }

    #[test]
    fn a_timeline_reports_its_slowest_stage() {
        let t = timeline_of(&[
            (Stage::Resample, 5),
            (Stage::Transcribe, 900),
            (Stage::Inject, 40),
        ]);
        assert_eq!(t.slowest(), Some((Stage::Transcribe, ms(900))));
        assert_eq!(t.total(), ms(945));
    }

    #[test]
    fn the_summary_names_every_stage_and_the_total() {
        let t = timeline_of(&[(Stage::Transcribe, 900), (Stage::Inject, 40)]);
        let s = t.summary();
        assert!(s.contains("transcribe 900ms"));
        assert!(s.contains("inject 40ms"));
        assert!(s.contains("940ms total"));
    }

    #[test]
    fn g1_is_not_judged_from_too_few_samples() {
        // Reporting "G1 met" from three dictations would be worse than reporting nothing.
        let mut l = Latencies::new();
        for _ in 0..19 {
            l.record(&timeline_of(&[(Stage::Transcribe, 100)]));
        }
        assert_eq!(l.meets_g1(), None);

        l.record(&timeline_of(&[(Stage::Transcribe, 100)]));
        assert_eq!(l.meets_g1(), Some(true));
    }

    #[test]
    fn the_g1_thresholds_are_the_ones_product_md_states() {
        // Pinned so that lowering a target to make a build pass has to be a deliberate
        // edit to a test that names the document, rather than a one-character change to a
        // constant. §2 was revised once, on 2026-07-29, with a recorded decision; that is
        // the bar for revising it again.
        assert_eq!(G1_P50, ms(800), "PRODUCT.md §2: p50 under 800 ms");
        assert_eq!(G1_P95, ms(1_200), "PRODUCT.md §2: p95 under 1.2 s");
    }

    #[test]
    fn g1_is_judged_at_the_stated_boundary_not_near_it() {
        // 20 identical samples put the same value at every percentile, so this tests the
        // comparison itself: "under 800 ms" excludes 800 ms.
        let judge = |total: u64| {
            let mut l = Latencies::new();
            for _ in 0..20 {
                l.record(&timeline_of(&[(Stage::Transcribe, total)]));
            }
            l.meets_g1()
        };
        assert_eq!(judge(799), Some(true));
        assert_eq!(judge(800), Some(false), "the target is `under`, not `at most`");
    }

    #[test]
    fn g1_fails_when_the_tail_is_slow_even_if_the_median_is_fine() {
        let mut l = Latencies::new();
        for _ in 0..18 {
            l.record(&timeline_of(&[(Stage::Transcribe, 200)]));
        }
        // Two slow, so the slow value lands at p95 rather than only at p100.
        l.record(&timeline_of(&[(Stage::Transcribe, 5_000)]));
        l.record(&timeline_of(&[(Stage::Transcribe, 5_000)]));

        assert_eq!(l.total_percentile(50), Some(ms(200)), "median is comfortable");
        assert_eq!(l.meets_g1(), Some(false), "but the tail breaks the budget");
    }

    #[test]
    fn per_stage_percentiles_are_tracked_separately() {
        let mut l = Latencies::new();
        l.record(&timeline_of(&[(Stage::Transcribe, 1_000), (Stage::Inject, 10)]));
        l.record(&timeline_of(&[(Stage::Transcribe, 2_000), (Stage::Inject, 20)]));

        assert_eq!(l.stage_percentile(Stage::Transcribe, 50), Some(ms(1_000)));
        assert_eq!(l.stage_percentile(Stage::Inject, 100), Some(ms(20)));
        assert_eq!(l.stage_percentile(Stage::Verify, 50), None, "never recorded");
    }

    #[test]
    fn the_report_is_readable_before_any_dictation() {
        assert!(Latencies::new().report().contains("no dictations"));
    }
}

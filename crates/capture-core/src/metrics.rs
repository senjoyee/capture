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

use crate::transform::{RefineOutcome, Rejection, Report};

/// G1's median target (`PRODUCT.md` §2).
///
/// Named rather than written inline at the one comparison that uses it, because the value
/// also appears in the report string and in tests — three literals that could disagree is
/// how a target quietly stops meaning anything.
pub const G1_P50: Duration = Duration::from_millis(800);

/// G1's tail target. Unchanged by the 2026-07-29 revision: it was met at 883 ms with
/// margin, and it is the number that constrains the delays users actually notice.
pub const G1_P95: Duration = Duration::from_millis(1_200);

/// Minimum samples before skip / rejection rates are reported (same floor as [`Latencies::meets_g1`]).
pub const RATE_SAMPLE_FLOOR: usize = 20;

/// Target band for refine skip rate (plan Step 9 / § "sane" table).
pub const SKIP_RATE_TARGET_MIN: f64 = 0.60;
pub const SKIP_RATE_TARGET_MAX: f64 = 0.85;

/// Target ceiling for validation rejection rate among refine attempts.
pub const REJECTION_RATE_TARGET_MAX: f64 = 0.05;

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
    totals_when_skipped: Vec<Duration>,
    totals_when_refined: Vec<Duration>,
    totals_live_on: Vec<Duration>,
    totals_live_off: Vec<Duration>,
    live: LiveStats,
    per_stage: BTreeMap<Stage, Vec<Duration>>,
}

impl Latencies {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a timeline as an unrefined (skipped / disabled) path.
    pub fn record(&mut self, timeline: &Timeline) {
        self.record_with(timeline, false, false);
    }

    /// Record a timeline, splitting the total into refined vs skipped buckets for the report,
    /// and into live-on vs live-off so the near-live pass can be shown not to have cost G1
    /// anything (the A/B check): `live` is whether partials ran during this recording.
    pub fn record_with(&mut self, timeline: &Timeline, refined: bool, live: bool) {
        self.totals.push(timeline.total());
        if live {
            self.totals_live_on.push(timeline.total());
        } else {
            self.totals_live_off.push(timeline.total());
        }
        if refined {
            self.totals_when_refined.push(timeline.total());
        } else {
            self.totals_when_skipped.push(timeline.total());
        }
        for (stage, d) in timeline.stages() {
            self.per_stage.entry(*stage).or_default().push(*d);
        }
    }

    /// Add one recording's near-live numbers to the running totals.
    pub fn add_live_stats(&mut self, stats: &LiveStats) {
        self.live.merge(stats);
    }

    /// The accumulated near-live numbers.
    #[must_use]
    pub fn live_stats(&self) -> LiveStats {
        self.live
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
        if self.count() < RATE_SAMPLE_FLOOR {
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
        if !self.totals_when_skipped.is_empty() {
            out.push_str(&format!(
                "  total-skip  p50 {}  p95 {}\n",
                ms(percentile(&self.totals_when_skipped, 50)),
                ms(percentile(&self.totals_when_skipped, 95))
            ));
        }
        if !self.totals_when_refined.is_empty() {
            out.push_str(&format!(
                "  total-refine p50 {}  p95 {}\n",
                ms(percentile(&self.totals_when_refined, 50)),
                ms(percentile(&self.totals_when_refined, 95))
            ));
        }
        // Only once the live pass has run: before that the split carries no information and
        // the report stays as it was.
        if !self.totals_live_on.is_empty() {
            out.push_str(&format!(
                "  live-on     p50 {}  p95 {}\n",
                ms(percentile(&self.totals_live_on, 50)),
                ms(percentile(&self.totals_live_on, 95))
            ));
            if !self.totals_live_off.is_empty() {
                out.push_str(&format!(
                    "  live-off    p50 {}  p95 {}\n",
                    ms(percentile(&self.totals_live_off, 50)),
                    ms(percentile(&self.totals_live_off, 95))
                ));
            }
        }
        if self.live.requests > 0 {
            out.push_str(&self.live.report());
        }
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
            None => out.push_str(&format!(
                "  G1: too few samples to judge (need {RATE_SAMPLE_FLOOR})\n"
            )),
        }
        out
    }
}

/// What the near-live transcript cost and how it behaved, for the diagnostics pane (§8.2).
///
/// The live pass sends audio the final pass sends again, so its price is a multiple of the
/// one pass the user would have paid for anyway; [`LiveStats::cost_multiple`] is that
/// multiple. Failures are counted rather than retried, so `failed` is the honest rate at
/// which the proxy or provider drops a partial, and `rate_limited` should stay at zero:
/// a 429 on a partial is a 429 the final could have met next.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct LiveStats {
    /// Partial requests sent.
    pub requests: u64,
    /// Requests that failed for any reason other than a 429.
    pub failed: u64,
    /// Requests answered with a 429.
    pub rate_limited: u64,
    /// Replies that arrived after their recording ended or was replaced, and were dropped.
    pub dropped_stale: u64,
    /// Seconds of audio uploaded by partial requests.
    pub audio_sent_secs: f64,
    /// Seconds of audio recorded while the live pass was running.
    pub audio_recorded_secs: f64,
}

impl LiveStats {
    /// Audio uploaded by the live pass divided by audio recorded: 4.0 means the live pass
    /// sent four times as much as the recording contains, on top of the final pass.
    /// `None` until something was recorded.
    #[must_use]
    pub fn cost_multiple(&self) -> Option<f64> {
        (self.audio_recorded_secs > 0.0).then(|| self.audio_sent_secs / self.audio_recorded_secs)
    }

    /// Fold another recording's numbers into these.
    pub fn merge(&mut self, other: &LiveStats) {
        self.requests += other.requests;
        self.failed += other.failed;
        self.rate_limited += other.rate_limited;
        self.dropped_stale += other.dropped_stale;
        self.audio_sent_secs += other.audio_sent_secs;
        self.audio_recorded_secs += other.audio_recorded_secs;
    }

    /// One line for the report.
    #[must_use]
    pub fn report(&self) -> String {
        let cost = self.cost_multiple().map_or("-".into(), |x| format!("{x:.1}x"));
        format!(
            "  live        {} requests ({} failed, {} rate-limited, {} stale)  audio {cost}\n",
            self.requests, self.failed, self.rate_limited, self.dropped_stale
        )
    }
}

/// Refine-pass counters for the diagnostics pane (§8.2).
#[derive(Debug, Default, Clone)]
pub struct Counters {
    pub dictations: usize,
    pub refine_skipped: usize,
    pub refine_attempted: usize,
    pub refine_accepted: usize,
    pub refine_timed_out: usize,
    pub refine_failed: usize,
    pub rejected: BTreeMap<Rejection, usize>,
}

impl Counters {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Fold one pipeline [`Report`] into the counters.
    pub fn record(&mut self, report: &Report) {
        self.dictations += 1;
        match report.refine {
            RefineOutcome::Disabled => {}
            RefineOutcome::Skipped => self.refine_skipped += 1,
            RefineOutcome::Accepted => {
                self.refine_attempted += 1;
                self.refine_accepted += 1;
            }
            RefineOutcome::TimedOut => {
                self.refine_attempted += 1;
                self.refine_timed_out += 1;
            }
            RefineOutcome::Failed => {
                self.refine_attempted += 1;
                self.refine_failed += 1;
            }
            RefineOutcome::Rejected(reason) => {
                self.refine_attempted += 1;
                *self.rejected.entry(reason).or_default() += 1;
            }
        }
    }

    /// Fraction of trigger decisions that skipped. `None` below [`RATE_SAMPLE_FLOOR`].
    #[must_use]
    pub fn skip_rate(&self) -> Option<f64> {
        let decided = self.refine_skipped + self.refine_attempted;
        if decided < RATE_SAMPLE_FLOOR {
            return None;
        }
        Some(self.refine_skipped as f64 / decided as f64)
    }

    /// Fraction of refine attempts rejected by validation. `None` below the sample floor.
    #[must_use]
    pub fn rejection_rate(&self) -> Option<f64> {
        if self.refine_attempted < RATE_SAMPLE_FLOOR {
            return None;
        }
        let rejected: usize = self.rejected.values().sum();
        Some(rejected as f64 / self.refine_attempted as f64)
    }

    #[must_use]
    pub fn dominant_rejection(&self) -> Option<Rejection> {
        self.rejected
            .iter()
            .max_by_key(|(_, n)| *n)
            .map(|(r, _)| *r)
    }

    /// Multi-line refine diagnostics, including the dominant rejection reason.
    #[must_use]
    pub fn report(&self) -> String {
        if self.dictations == 0 {
            return "no dictations recorded yet".into();
        }
        let mut out = format!(
            "{} dictations, {} refine attempted, {} skipped\n",
            self.dictations, self.refine_attempted, self.refine_skipped
        );
        out.push_str(&format!(
            "  accepted {}  timed out {}  failed {}\n",
            self.refine_accepted, self.refine_timed_out, self.refine_failed
        ));
        match self.skip_rate() {
            Some(r) => out.push_str(&format!(
                "  skip rate {:.0}% (target {:.0}-{:.0}%)\n",
                r * 100.0,
                SKIP_RATE_TARGET_MIN * 100.0,
                SKIP_RATE_TARGET_MAX * 100.0
            )),
            None => out.push_str(&format!(
                "  skip rate: too few trigger decisions (need {RATE_SAMPLE_FLOOR})\n"
            )),
        }
        match self.rejection_rate() {
            Some(r) => {
                out.push_str(&format!(
                    "  rejection rate {:.1}% (target < {:.0}%)\n",
                    r * 100.0,
                    REJECTION_RATE_TARGET_MAX * 100.0
                ));
                if let Some(dom) = self.dominant_rejection() {
                    out.push_str(&format!("  dominant rejection: {dom:?}\n"));
                }
            }
            None => out.push_str(&format!(
                "  rejection rate: too few attempts (need {RATE_SAMPLE_FLOOR})\n"
            )),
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

    #[test]
    fn record_with_splits_refined_and_skipped_totals_in_the_report() {
        let mut l = Latencies::new();
        l.record_with(&timeline_of(&[(Stage::Transcribe, 100)]), false, false);
        l.record_with(&timeline_of(&[(Stage::Transcribe, 800)]), true, false);
        let r = l.report();
        assert!(r.contains("total-skip"));
        assert!(r.contains("total-refine"));
        assert_eq!(l.count(), 2);
    }

    #[test]
    fn the_report_splits_live_on_from_live_off_only_once_live_has_run() {
        let mut l = Latencies::new();
        l.record_with(&timeline_of(&[(Stage::Transcribe, 500)]), false, false);
        assert!(!l.report().contains("live-on"), "no live recordings, no live lines");

        l.record_with(&timeline_of(&[(Stage::Transcribe, 700)]), false, true);
        let r = l.report();
        assert!(r.contains("live-on"));
        assert!(r.contains("live-off"));
        assert_eq!(l.count(), 2);
    }

    #[test]
    fn plain_record_counts_as_live_off() {
        let mut l = Latencies::new();
        l.record(&timeline_of(&[(Stage::Transcribe, 500)]));
        l.record_with(&timeline_of(&[(Stage::Transcribe, 600)]), false, true);
        let r = l.report();
        assert!(r.contains("live-off    p50 500ms"), "{r}");
    }

    #[test]
    fn live_cost_is_audio_sent_over_audio_recorded() {
        let s = LiveStats { audio_sent_secs: 40.0, audio_recorded_secs: 10.0, ..Default::default() };
        assert_eq!(s.cost_multiple(), Some(4.0));
        assert_eq!(LiveStats::default().cost_multiple(), None, "nothing recorded, no multiple");
    }

    #[test]
    fn live_stats_accumulate_across_recordings_and_reach_the_report() {
        let mut l = Latencies::new();
        l.record_with(&timeline_of(&[(Stage::Transcribe, 500)]), false, true);
        let one = LiveStats {
            requests: 5,
            failed: 1,
            rate_limited: 0,
            dropped_stale: 2,
            audio_sent_secs: 20.0,
            audio_recorded_secs: 5.0,
        };
        l.add_live_stats(&one);
        l.add_live_stats(&one);
        let total = l.live_stats();
        assert_eq!((total.requests, total.failed, total.dropped_stale), (10, 2, 4));
        assert_eq!(total.cost_multiple(), Some(4.0));
        let r = l.report();
        assert!(r.contains("10 requests (2 failed, 0 rate-limited, 4 stale)"), "{r}");
        assert!(r.contains("4.0x"));
    }

    #[test]
    fn counters_track_each_refine_outcome() {
        use crate::transform::{RefineSignals, Report};

        let mut c = Counters::new();
        c.record(&Report {
            deterministic_changed: false,
            snippet_expanded: false,
            signals: RefineSignals::default(),
            refine: RefineOutcome::Skipped,
        });
        c.record(&Report {
            deterministic_changed: false,
            snippet_expanded: false,
            signals: RefineSignals::default(),
            refine: RefineOutcome::Accepted,
        });
        c.record(&Report {
            deterministic_changed: false,
            snippet_expanded: false,
            signals: RefineSignals::default(),
            refine: RefineOutcome::Rejected(Rejection::Preamble),
        });
        assert_eq!(c.dictations, 3);
        assert_eq!(c.refine_skipped, 1);
        assert_eq!(c.refine_attempted, 2);
        assert_eq!(c.refine_accepted, 1);
        assert_eq!(c.rejected.get(&Rejection::Preamble), Some(&1));
        assert_eq!(c.dominant_rejection(), Some(Rejection::Preamble));
    }

    #[test]
    fn skip_and_rejection_rates_need_the_sample_floor() {
        use crate::transform::{RefineSignals, Report};

        let mut c = Counters::new();
        for _ in 0..(RATE_SAMPLE_FLOOR - 1) {
            c.record(&Report {
                deterministic_changed: false,
                snippet_expanded: false,
                signals: RefineSignals::default(),
                refine: RefineOutcome::Skipped,
            });
        }
        assert_eq!(c.skip_rate(), None);

        c.record(&Report {
            deterministic_changed: false,
            snippet_expanded: false,
            signals: RefineSignals::default(),
            refine: RefineOutcome::Skipped,
        });
        assert_eq!(c.skip_rate(), Some(1.0));
        assert_eq!(c.rejection_rate(), None);
    }

    #[test]
    fn the_refine_rate_targets_are_the_ones_the_plan_states() {
        assert!((SKIP_RATE_TARGET_MIN - 0.60).abs() < f64::EPSILON);
        assert!((SKIP_RATE_TARGET_MAX - 0.85).abs() < f64::EPSILON);
        assert!((REJECTION_RATE_TARGET_MAX - 0.05).abs() < f64::EPSILON);
        assert_eq!(RATE_SAMPLE_FLOOR, 20);
    }
}

//! Property test for the near-live planner.
//!
//! The unit tests next to `LivePlanner` pin each rule. This drives whole simulated
//! recordings, with random speech and pauses, random reply delays and random failures, and
//! asserts what must hold however they fall:
//!
//! - windows stay inside the recording and inside the tail limit;
//! - frozen text only ever grows, by appending;
//! - one request is outstanding at a time;
//! - nothing is sent before the first second;
//! - total audio uploaded stays within 6x the recording, which is what keeps the cost flat
//!   rather than quadratic however long a locked dictation runs.
//!
//! Hand-rolled and seeded, like `tests/ptt.rs`: failures reproduce from the seed.

use capture_core::audio::TARGET_RATE;
use capture_core::stt::LIVE_POLICY;
use capture_core::stt::live::LivePlanner;

const SR: usize = TARGET_RATE as usize;
const TICK_MS: u64 = 50;

/// xorshift64*, as in `tests/ptt.rs`.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Alternating bursts of speech and pauses, `len` samples in all.
fn recording(rng: &mut Rng, len: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(len);
    let mut speaking = true;
    while out.len() < len {
        let run = SR / 10 + rng.below(SR as u64 * 2) as usize;
        let level = if speaking { 0.25 } else { 0.0008 };
        for i in 0..run.min(len - out.len()) {
            out.push(if i % 2 == 0 { level } else { -level });
        }
        speaking = !speaking;
    }
    out
}

#[test]
fn random_recordings_keep_the_planner_inside_its_bounds() {
    let policy = LIVE_POLICY;
    let window = SR * policy.tail_window_ms as usize / 1_000;
    let first = SR * policy.min_first_audio_ms as usize / 1_000;

    let mut commits_seen = 0;
    let mut requests_seen = 0;

    for seed in 1..80u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let seconds = 1 + rng.below(180);
        let total = SR * seconds as usize;
        let audio = recording(&mut rng, total);

        let mut planner = LivePlanner::new(policy);
        // (reply due at, seq, text, fails?) for the one outstanding request.
        let mut pending: Option<(u64, u64, String, bool)> = None;
        let mut sent_samples = 0usize;
        let mut prev_committed = String::new();
        let mut prev_commit_at = 0usize;
        let mut words = 0;

        let mut now = 0u64;
        while now <= seconds * 1_000 {
            if let Some((due, seq, text, fails)) = pending.clone()
                && now >= due
            {
                pending = None;
                if fails {
                    assert!(planner.on_failure(seq), "seed {seed}: failure of the live request");
                } else {
                    assert!(planner.on_reply(seq, &text), "seed {seed}: reply refused");
                }
            }

            let len = SR * now as usize / 1_000;
            let before = planner.requests();
            let req = planner.next(now, len, |a, b| audio[a.min(len)..b.min(len)].to_vec());
            match req {
                Some(r) => {
                    assert!(pending.is_none(), "seed {seed} t={now}: two requests outstanding");
                    assert_eq!(planner.requests(), before + 1);
                    assert!(len >= first, "seed {seed} t={now}: sent before the first second");
                    assert!(r.start >= prev_commit_at, "seed {seed}: window starts before the commit");
                    assert!(r.end <= len, "seed {seed}: window runs past the recording");
                    assert!(r.end > r.start);
                    assert!(r.end - r.start <= window, "seed {seed}: window longer than the limit");
                    assert_eq!(r.samples.len(), r.end - r.start);
                    sent_samples += r.samples.len();

                    words += 1;
                    let fails = rng.below(10) == 0;
                    let latency = 100 + rng.below(1_400);
                    pending = Some((now + latency, r.seq, format!("w{words}"), fails));
                }
                None => assert_eq!(planner.requests(), before),
            }

            let committed = planner.committed();
            assert!(
                committed.starts_with(&prev_committed),
                "seed {seed} t={now}: frozen text was rewritten: {prev_committed:?} -> {committed:?}"
            );
            assert!(planner.commit_at() >= prev_commit_at, "seed {seed}: commit point moved back");
            assert!(planner.display().starts_with(committed));
            prev_committed = committed.to_owned();
            prev_commit_at = planner.commit_at();

            now += TICK_MS;
        }

        assert!(planner.requests() <= policy.max_requests);
        requests_seen += planner.requests();
        commits_seen += usize::from(planner.commit_at() > 0);
        assert!(
            sent_samples <= 6 * total,
            "seed {seed}: sent {sent_samples} samples for a {total}-sample recording \
             ({:.1}x); the cost must stay flat",
            sent_samples as f64 / total as f64
        );
    }

    // Guard against a vacuous pass: the simulation must actually have sent requests and
    // frozen text, or none of the above was exercised.
    assert!(requests_seen > 100, "only {requests_seen} requests across all seeds");
    assert!(commits_seen > 10, "only {commits_seen} recordings ever committed");
}

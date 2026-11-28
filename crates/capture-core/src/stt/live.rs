//! Near-live transcript: words on screen while the key is still held.
//!
//! **Display only.** Nothing produced here is ever typed. The text that reaches the
//! injector comes from the single full pass at key release, exactly as before; a partial
//! that is wrong, late or missing costs the user nothing but a worse preview (invariant 4:
//! there is no path from this module to the injector, and it deliberately has no
//! dependency on one).
//!
//! ## Why this shape
//!
//! The only transcription deployment on the resource is a *batch* one (see
//! [`super::models::AZURE_AUDIO_DEPLOYMENTS`]): it takes a finished file and returns text,
//! and nothing streams. So "live" here means asking the batch endpoint again every second
//! or two, and the work is in keeping that from being quadratic.
//!
//! Resending the whole recording each tick costs 5.5x the audio at 15 s, 20x at 60 s and
//! 60x at three minutes, and a locked dictation has no upper bound. Instead the planner keeps
//! a **committed prefix and a rolling tail**. Each tick sends only audio since the last
//! commit point. When that tail reaches [`LivePolicy::tail_window_ms`], the cut snaps to the
//! quietest 20 ms frame in the last second (so it lands between words, not through one);
//! that text is frozen and the next request starts there, carrying the end of the frozen
//! text as the `prompt` so the model keeps its context. What is shown is the frozen text
//! plus the latest tail. The cost is flat at a few times the final pass's audio, however long
//! the recording runs, and the frozen part can never change under the reader's eyes.
//!
//! ## Pure planner, impure worker
//!
//! [`LivePlanner`] decides what to send and folds replies in. It takes the time and the
//! audio as arguments and does no I/O, so its rules, and the property that total audio sent
//! stays bounded, are tested without a network or a clock. [`LiveTranscriber`] is the thin
//! thread around it.
//!
//! ## One thread, its own connection, an epoch
//!
//! The worker thread lives as long as the app (invariant 3: one thread, not one per
//! recording, with [`Drop`] as its cancellation path). It must not share the final
//! transcriber's queue, or the final waits behind partials, and it must not share its
//! connection (see `AzureTranscriber::for_live`).
//!
//! A blocking request cannot be aborted, so a reply can arrive after the user has already
//! released the key, pressed Esc, or started again. Each recording therefore has an
//! **epoch**; [`LiveTranscriber::end`] sets the shared current epoch to 0 *before it
//! returns*, and a reply is delivered only if the current epoch still equals the request's.
//! Late replies are counted and dropped, never shown.
//!
//! It also never reads the audio callback's data: it copies from [`MonoAudio`], which the
//! consumer thread fills (invariant 1).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::models::{LIVE_POLICY, LivePolicy};
use super::{SttError, Transcriber};
use crate::audio::{MonoAudio, TARGET_RATE};
use crate::metrics::LiveStats;

/// How the worker wakes while a recording is live. Short enough that a reply is acted on
/// promptly, long enough to cost nothing; the real pacing is [`LivePolicy::interval_ms`].
const POLL: Duration = Duration::from_millis(50);

/// What the worker may know about the provider's request quota.
///
/// A trait so this module does not depend on the cloud feature: the Azure transcriber's
/// `RateObserver` implements it, and tests use a fake. 0 means "not reported".
pub trait RateSource: Send + Sync {
    /// Requests per minute the deployment allows.
    fn limit(&self) -> u32;
    /// Requests left in the current window.
    fn remaining(&self) -> u32;
    /// What the last 429 asked the caller to wait, in milliseconds.
    fn retry_after_ms(&self) -> u32;
}

/// Milliseconds as a sample count at the 16 kHz the recording is held in.
fn samples_in(ms: u64) -> usize {
    (ms * u64::from(TARGET_RATE) / 1_000) as usize
}

/// Root mean square level of `samples`; 0 for none.
#[must_use]
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

/// Start index of the quietest whole `frame`-sample frame inside `from..to`.
///
/// Ties go to the *latest* frame, so a stretch of digital silence is cut at its end and as
/// little audio as possible is left for the next request. If not even one frame fits, the
/// cut is at `to`.
#[must_use]
pub fn quietest_frame(samples: &[f32], frame: usize, from: usize, to: usize) -> usize {
    let to = to.min(samples.len());
    if frame == 0 || from >= to || to - from < frame {
        return to;
    }
    let mut best = from;
    let mut best_rms = f32::INFINITY;
    let mut start = from;
    while start + frame <= to {
        let level = rms(&samples[start..start + frame]);
        if level <= best_rms {
            best_rms = level;
            best = start;
        }
        start += frame;
    }
    best
}

/// Decides when the quota allows a request.
///
/// The quota is shared with the final transcription, so a partial may only be sent while
/// there is room to spare. A 429 closes the gate for a cooldown.
///
/// An unknown limit (0) or a quota with no reading left closes it too. Headers are recorded
/// together, so a known limit with 0 remaining means none left, or a response that omitted
/// the header; either way the safe answer is to wait.
#[derive(Debug, Clone)]
pub struct RateGate {
    skip_below_remaining: u32,
    cooldown_ms: u64,
    blocked_until_ms: u64,
}

impl RateGate {
    #[must_use]
    pub fn new(policy: &LivePolicy) -> Self {
        Self {
            skip_below_remaining: policy.skip_below_remaining,
            cooldown_ms: policy.cooldown_ms,
            blocked_until_ms: 0,
        }
    }

    /// Whether a request may be sent at `now_ms`, given the quota as last reported.
    #[must_use]
    pub fn allows(&self, now_ms: u64, limit: u32, remaining: u32) -> bool {
        now_ms >= self.blocked_until_ms && limit != 0 && remaining >= self.skip_below_remaining
    }

    /// A 429 arrived: stay quiet for what Azure asked, or the policy's cooldown if it did
    /// not say.
    pub fn on_rate_limited(&mut self, now_ms: u64, retry_after_ms: u32) {
        let wait = if retry_after_ms > 0 { u64::from(retry_after_ms) } else { self.cooldown_ms };
        self.blocked_until_ms = now_ms + wait;
    }
}

/// One request the planner wants sent.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveRequest {
    /// Echoed back to [`LivePlanner::on_reply`]; a reply for any other number is ignored.
    pub seq: u64,
    /// Audio at 16 kHz mono.
    pub samples: Vec<f32>,
    /// First sample of the recording this request covers.
    pub start: usize,
    /// One past the last sample it covers.
    pub end: usize,
    /// The end of the frozen text, for the model's context. `None` before the first commit.
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct InFlight {
    seq: u64,
    /// `Some(cut)` when this request ends a window and its text will be frozen.
    commit_to: Option<usize>,
}

/// The pure rules of the near-live pass for one recording. See the module docs.
#[derive(Debug, Clone)]
pub struct LivePlanner {
    policy: LivePolicy,
    committed: String,
    commit_at: usize,
    tail: String,
    next_seq: u64,
    in_flight: Option<InFlight>,
    last_eval_ms: Option<u64>,
    last_end: usize,
    requests: u32,
}

impl LivePlanner {
    #[must_use]
    pub fn new(policy: LivePolicy) -> Self {
        Self {
            policy,
            committed: String::new(),
            commit_at: 0,
            tail: String::new(),
            next_seq: 1,
            in_flight: None,
            last_eval_ms: None,
            last_end: 0,
            requests: 0,
        }
    }

    /// The next request to send, if there should be one.
    ///
    /// `now_ms` is any monotonic clock; `total_len` is how many 16 kHz samples the recording
    /// holds; `fetch(start, end)` returns that range of them. The audio is fetched only
    /// once every other condition has passed, so a tick that sends nothing copies nothing.
    ///
    /// Nothing is planned while a request is outstanding, before the first
    /// [`LivePolicy::min_first_audio_ms`], faster than [`LivePolicy::interval_ms`], without
    /// [`LivePolicy::min_new_audio_ms`] of audio not yet covered, past
    /// [`LivePolicy::max_requests`], or for a window that is silence.
    pub fn next(
        &mut self,
        now_ms: u64,
        total_len: usize,
        fetch: impl FnOnce(usize, usize) -> Vec<f32>,
    ) -> Option<LiveRequest> {
        let p = self.policy;
        if self.in_flight.is_some() || self.requests >= p.max_requests {
            return None;
        }
        if total_len < samples_in(p.min_first_audio_ms) || total_len <= self.commit_at {
            return None;
        }
        if let Some(t) = self.last_eval_ms
            && now_ms < t + p.interval_ms
        {
            return None;
        }
        let covered = self.last_end.max(self.commit_at);
        if total_len.saturating_sub(covered) < samples_in(p.min_new_audio_ms) {
            return None;
        }
        // From here the audio is looked at, so count it as a look even if nothing is sent:
        // a silent stretch must not be re-copied every poll.
        self.last_eval_ms = Some(now_ms);

        let start = self.commit_at;
        let window = samples_in(p.tail_window_ms);
        let commit = total_len - start >= window;
        let window_end = total_len.min(start + window);

        let mut samples = fetch(start, window_end);
        if samples.is_empty() {
            return None;
        }
        let end;
        let mut commit_to = None;
        if commit {
            let frame = samples_in(p.commit_frame_ms).max(1);
            let search = samples_in(p.commit_search_ms).min(samples.len());
            let frame_start =
                quietest_frame(&samples, frame, samples.len() - search, samples.len());
            let cut = (frame_start + frame / 2).clamp(1, samples.len());
            samples.truncate(cut);
            end = start + cut;
            commit_to = Some(end);
        } else {
            end = start + samples.len();
        }

        if rms(&samples) < p.silence_rms {
            // Nothing to transcribe, and silence is where the model makes words up. A full
            // window of it still has to be moved past, or the window would grow without limit.
            if let Some(cut) = commit_to {
                self.commit_at = cut;
                self.last_end = cut;
            }
            return None;
        }

        let seq = self.next_seq;
        self.next_seq += 1;
        self.in_flight = Some(InFlight { seq, commit_to });
        self.last_end = end;
        self.requests += 1;
        Some(LiveRequest {
            seq,
            samples,
            start,
            end,
            prompt: prompt_tail(&self.committed, p.prompt_tail_chars),
        })
    }

    /// Fold in the text for request `seq`. Returns whether it was accepted: a reply for
    /// anything but the outstanding request is ignored.
    pub fn on_reply(&mut self, seq: u64, text: &str) -> bool {
        let Some(f) = self.in_flight.filter(|f| f.seq == seq) else {
            return false;
        };
        self.in_flight = None;
        let text = text.trim();
        match f.commit_to {
            Some(cut) => {
                // Append only. Frozen text is never rewritten.
                if !text.is_empty() {
                    if !self.committed.is_empty() {
                        self.committed.push(' ');
                    }
                    self.committed.push_str(text);
                }
                self.commit_at = cut;
                self.tail.clear();
            }
            None => self.tail = text.to_owned(),
        }
        true
    }

    /// Request `seq` failed. The window is left as it was, so the next tick covers the same
    /// audio again. Returns whether `seq` was the outstanding request.
    pub fn on_failure(&mut self, seq: u64) -> bool {
        if self.in_flight.is_some_and(|f| f.seq == seq) {
            self.in_flight = None;
            return true;
        }
        false
    }

    /// What to show: the frozen text followed by the latest tail.
    #[must_use]
    pub fn display(&self) -> String {
        match (self.committed.is_empty(), self.tail.is_empty()) {
            (_, true) => self.committed.clone(),
            (true, false) => self.tail.clone(),
            (false, false) => format!("{} {}", self.committed, self.tail),
        }
    }

    /// The frozen text. Only ever grows, by appending.
    #[must_use]
    pub fn committed(&self) -> &str {
        &self.committed
    }

    /// Sample index the current tail starts at.
    #[must_use]
    pub fn commit_at(&self) -> usize {
        self.commit_at
    }

    /// Requests planned so far.
    #[must_use]
    pub fn requests(&self) -> u32 {
        self.requests
    }
}

/// The last `max` characters of `text`, starting at a word boundary.
///
/// A prompt that begins half-way through a word teaches the model a word that does not
/// exist. `None` when there is nothing to send, or the only candidate is one enormous word.
fn prompt_tail(text: &str, max: usize) -> Option<String> {
    let text = text.trim();
    let count = text.chars().count();
    if text.is_empty() || max == 0 {
        return None;
    }
    if count <= max {
        return Some(text.to_owned());
    }
    let cut = text.char_indices().nth(count - max).map_or(0, |(i, _)| i);
    let tail = &text[cut..];
    let mid_word = !text[..cut].ends_with(char::is_whitespace);
    let tail = if mid_word {
        &tail[tail.find(char::is_whitespace)?..]
    } else {
        tail
    };
    let tail = tail.trim();
    (!tail.is_empty()).then(|| tail.to_owned())
}

/// A partial result for the overlay. Display only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveUpdate {
    /// The recording this belongs to, as passed to [`LiveTranscriber::begin`]. The receiver
    /// should still check it against the recording it is showing.
    pub epoch: u64,
    /// Frozen text plus the latest tail.
    pub text: String,
}

enum Cmd {
    Begin { epoch: u64, audio: MonoAudio },
    End,
    Shutdown,
}

struct Shared {
    /// The epoch of the recording whose updates may be shown; 0 for none.
    current: AtomicU64,
    /// Held while checking `current` and sending, and by [`LiveTranscriber::end`] while it
    /// clears `current`. That makes "no update for this recording after `end` returns" a
    /// guarantee rather than a race.
    deliver: Mutex<()>,
    stats: Mutex<LiveStats>,
    /// The recording in progress, so `end` can read its length synchronously.
    recording: Mutex<Option<MonoAudio>>,
}

/// The background thread that produces the near-live text. See the module docs.
///
/// Created once for the life of the app. Dropping it stops the thread; if a request is in
/// flight that waits for it, which the request timeout bounds.
pub struct LiveTranscriber {
    tx: mpsc::Sender<Cmd>,
    shared: Arc<Shared>,
    handle: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for LiveTranscriber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveTranscriber")
            .field("current", &self.shared.current.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl LiveTranscriber {
    /// Start the worker with [`LIVE_POLICY`]. `transcriber` should own its connection
    /// pool; `rate` is the shared quota view. Updates arrive on the returned receiver.
    #[must_use]
    pub fn start(
        transcriber: Arc<dyn Transcriber>,
        rate: Arc<dyn RateSource>,
    ) -> (Self, mpsc::Receiver<LiveUpdate>) {
        Self::start_with_policy(LIVE_POLICY, transcriber, rate)
    }

    /// As [`LiveTranscriber::start`] with an explicit policy. For tests, which cannot wait
    /// for real intervals.
    #[must_use]
    pub fn start_with_policy(
        policy: LivePolicy,
        transcriber: Arc<dyn Transcriber>,
        rate: Arc<dyn RateSource>,
    ) -> (Self, mpsc::Receiver<LiveUpdate>) {
        let (tx, rx) = mpsc::channel();
        let (out, updates) = mpsc::channel();
        let shared = Arc::new(Shared {
            current: AtomicU64::new(0),
            deliver: Mutex::new(()),
            stats: Mutex::new(LiveStats::default()),
            recording: Mutex::new(None),
        });
        let worker_shared = shared.clone();
        let handle = std::thread::Builder::new()
            .name("capture-live".into())
            .spawn(move || run(policy, &*transcriber, &*rate, &rx, &out, &worker_shared))
            .expect("could not start the near-live thread");
        (Self { tx, shared, handle: Some(handle) }, updates)
    }

    /// Start showing partials for a recording. `epoch` must not be 0, and must differ from
    /// the previous recording's. A recording still running is replaced.
    pub fn begin(&self, epoch: u64, audio: MonoAudio) {
        assert_ne!(epoch, 0, "epoch 0 means no recording");
        self.close_recording();
        {
            let _g = self.shared.deliver.lock().expect("live gate poisoned");
            self.shared.current.store(epoch, Ordering::SeqCst);
        }
        *self.shared.recording.lock().expect("live recording poisoned") = Some(audio.clone());
        // The worker is gone only after Drop, so this cannot fail while `self` exists.
        let _ = self.tx.send(Cmd::Begin { epoch, audio });
    }

    /// Stop showing partials. When this returns no update for the ending recording will be
    /// sent; any already queued are the receiver's to discard by epoch.
    ///
    /// Call it **before** the recording's audio is taken, so its length is still readable.
    pub fn end(&self) {
        {
            let _g = self.shared.deliver.lock().expect("live gate poisoned");
            self.shared.current.store(0, Ordering::SeqCst);
        }
        self.close_recording();
        let _ = self.tx.send(Cmd::End);
    }

    /// Totals since the thread started.
    #[must_use]
    pub fn stats(&self) -> LiveStats {
        *self.shared.stats.lock().expect("live stats poisoned")
    }

    /// Credit the recording in progress, if any, to the stats.
    fn close_recording(&self) {
        let audio = self.shared.recording.lock().expect("live recording poisoned").take();
        if let Some(audio) = audio {
            let secs = audio.len() as f64 / f64::from(TARGET_RATE);
            self.shared.stats.lock().expect("live stats poisoned").audio_recorded_secs += secs;
        }
    }
}

impl Drop for LiveTranscriber {
    fn drop(&mut self) {
        self.shared.current.store(0, Ordering::SeqCst);
        let _ = self.tx.send(Cmd::Shutdown);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct Session {
    epoch: u64,
    audio: MonoAudio,
    planner: LivePlanner,
    /// Set by a 429: no more partials for this recording.
    stopped: bool,
    /// Failures in a row that were not a 429; reset by any success.
    failures: u32,
    last_shown: String,
}

fn run(
    policy: LivePolicy,
    transcriber: &dyn Transcriber,
    rate: &dyn RateSource,
    rx: &mpsc::Receiver<Cmd>,
    out: &mpsc::Sender<LiveUpdate>,
    shared: &Shared,
) {
    let clock = Instant::now();
    let now_ms = || clock.elapsed().as_millis() as u64;
    let mut gate = RateGate::new(&policy);
    let mut session: Option<Session> = None;

    loop {
        // Idle, or finished with 429, there is nothing to poll for: block until told.
        let polling = session.as_ref().is_some_and(|s| !s.stopped);
        let cmd = if polling {
            match rx.recv_timeout(POLL) {
                Ok(c) => Some(c),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => break,
            }
        };
        match cmd {
            Some(Cmd::Begin { epoch, audio }) => {
                session = Some(Session {
                    epoch,
                    audio,
                    planner: LivePlanner::new(policy),
                    stopped: false,
                    failures: 0,
                    last_shown: String::new(),
                });
                continue;
            }
            Some(Cmd::End) => {
                session = None;
                continue;
            }
            Some(Cmd::Shutdown) => break,
            None => {}
        }

        let Some(s) = session.as_mut() else { continue };
        if !gate.allows(now_ms(), rate.limit(), rate.remaining()) {
            continue;
        }
        // `end()` clears the current epoch before the worker sees `Cmd::End`; a tick that
        // lands in that gap must not start a request nobody will show.
        if shared.current.load(Ordering::SeqCst) != s.epoch {
            continue;
        }
        let audio = s.audio.clone();
        let Some(req) = s.planner.next(now_ms(), audio.len(), |a, b| audio.copy_range(a, b))
        else {
            continue;
        };

        {
            let mut st = shared.stats.lock().expect("live stats poisoned");
            st.requests += 1;
            st.audio_sent_secs += req.samples.len() as f64 / f64::from(TARGET_RATE);
        }
        // Blocks for up to the request timeout. Commands sent meanwhile wait in the queue,
        // and the epoch check below is what keeps a late reply from being shown.
        let result =
            transcriber.transcribe_once(&req.samples, MonoAudio::format(), req.prompt.as_deref());

        match result {
            Ok(text) => {
                s.failures = 0;
                s.planner.on_reply(req.seq, &text);
                let shown = s.planner.display();
                let _g = shared.deliver.lock().expect("live gate poisoned");
                if shared.current.load(Ordering::SeqCst) != s.epoch {
                    shared.stats.lock().expect("live stats poisoned").dropped_stale += 1;
                } else if shown != s.last_shown {
                    s.last_shown.clone_from(&shown);
                    // The receiver going away is the app shutting down; nothing to do.
                    let _ = out.send(LiveUpdate { epoch: s.epoch, text: shown });
                }
            }
            Err(SttError::Provider { status: 429, .. }) => {
                shared.stats.lock().expect("live stats poisoned").rate_limited += 1;
                gate.on_rate_limited(now_ms(), rate.retry_after_ms());
                s.planner.on_failure(req.seq);
                s.stopped = true;
            }
            Err(_) => {
                shared.stats.lock().expect("live stats poisoned").failed += 1;
                s.planner.on_failure(req.seq);
                s.failures += 1;
                if s.failures >= policy.max_consecutive_failures {
                    s.stopped = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::DeviceFormat;
    use std::sync::atomic::AtomicUsize;

    const SR: usize = TARGET_RATE as usize;

    fn secs(s: f64) -> usize {
        (s * SR as f64) as usize
    }

    /// Steady "speech": loud enough to pass the silence floor.
    fn speech(n: usize) -> Vec<f32> {
        (0..n).map(|i| if i % 2 == 0 { 0.3 } else { -0.3 }).collect()
    }

    fn quiet(n: usize) -> Vec<f32> {
        vec![0.0; n]
    }

    fn planner() -> LivePlanner {
        LivePlanner::new(LIVE_POLICY)
    }

    /// Plan against a fixed recording.
    fn plan(p: &mut LivePlanner, now_ms: u64, audio: &[f32]) -> Option<LiveRequest> {
        p.next(now_ms, audio.len(), |a, b| audio[a.min(audio.len())..b.min(audio.len())].to_vec())
    }

    // -- helpers -----------------------------------------------------------

    #[test]
    fn rms_of_silence_and_of_a_constant() {
        assert_eq!(rms(&[]), 0.0);
        assert_eq!(rms(&[0.0; 10]), 0.0);
        assert!((rms(&[0.5, -0.5, 0.5, -0.5]) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn the_quietest_frame_is_found_and_ties_go_to_the_latest() {
        let mut a = speech(1_000);
        for s in &mut a[400..500] {
            *s = 0.0;
        }
        assert_eq!(quietest_frame(&a, 20, 0, 1_000), 480, "latest of the silent frames");
        assert_eq!(quietest_frame(&a, 20, 0, 410), 380, "frames must lie inside the range");
        assert_eq!(quietest_frame(&a, 20, 990, 1_000), 1_000, "no whole frame fits: cut at end");
    }

    #[test]
    fn prompt_tail_starts_at_a_word_boundary() {
        assert_eq!(prompt_tail("", 10), None);
        assert_eq!(prompt_tail("short one", 50).as_deref(), Some("short one"));
        // 10 chars from the end is mid-"wonderful"; the partial word is dropped.
        assert_eq!(prompt_tail("hello wonderful world", 10).as_deref(), Some("world"));
        // The cut falls exactly on a boundary: nothing is dropped.
        assert_eq!(prompt_tail("hello wonderful world", 15).as_deref(), Some("wonderful world"));
        assert_eq!(prompt_tail("supercalifragilistic", 5), None, "one giant word has no safe tail");
        // Multi-byte characters are counted as characters and never split.
        assert_eq!(prompt_tail("naïve café déjà vu", 6).as_deref(), Some("vu"));
    }

    // -- the gate ----------------------------------------------------------

    #[test]
    fn the_gate_closes_on_a_low_or_unknown_quota() {
        let g = RateGate::new(&LIVE_POLICY);
        assert!(g.allows(0, 10_000, 9_999));
        assert!(g.allows(0, 10_000, LIVE_POLICY.skip_below_remaining));
        assert!(!g.allows(0, 10_000, LIVE_POLICY.skip_below_remaining - 1));
        assert!(!g.allows(0, 0, 9_999), "an unknown limit fails closed");
    }

    #[test]
    fn a_429_closes_the_gate_for_what_azure_asked_or_the_default_cooldown() {
        let mut g = RateGate::new(&LIVE_POLICY);
        g.on_rate_limited(1_000, 750);
        assert!(!g.allows(1_749, 10_000, 9_999));
        assert!(g.allows(1_750, 10_000, 9_999));

        g.on_rate_limited(10_000, 0);
        assert!(!g.allows(10_000 + LIVE_POLICY.cooldown_ms - 1, 10_000, 9_999));
        assert!(g.allows(10_000 + LIVE_POLICY.cooldown_ms, 10_000, 9_999));
    }

    // -- the planner -------------------------------------------------------

    #[test]
    fn nothing_is_sent_before_the_first_second() {
        let mut p = planner();
        let a = speech(secs(0.99));
        assert!(plan(&mut p, 5_000, &a).is_none());
        let a = speech(secs(1.0));
        assert!(plan(&mut p, 5_000, &a).is_some());
    }

    #[test]
    fn silence_is_never_sent() {
        let mut p = planner();
        assert!(plan(&mut p, 0, &quiet(secs(3.0))).is_none());
        assert_eq!(p.requests(), 0);
        // And a faint noise floor under the threshold counts as silence too.
        let hiss: Vec<f32> = (0..secs(3.0)).map(|i| if i % 2 == 0 { 0.001 } else { -0.001 }).collect();
        assert!(plan(&mut p, 5_000, &hiss).is_none());
    }

    #[test]
    fn only_one_request_is_outstanding_and_the_interval_is_respected() {
        let mut p = planner();
        let a = speech(secs(6.0));
        let r = plan(&mut p, 0, &a).expect("first");
        assert!(plan(&mut p, 10_000, &a).is_none(), "one at a time");
        assert!(p.on_reply(r.seq, "hello"));

        let a = speech(secs(7.0));
        assert!(plan(&mut p, 1_000, &a).is_none(), "too soon after the last look");
        assert!(plan(&mut p, 1_500, &a).is_some());
    }

    #[test]
    fn a_tick_needs_enough_new_audio() {
        let mut p = planner();
        let r = plan(&mut p, 0, &speech(secs(2.0))).unwrap();
        p.on_reply(r.seq, "a");
        // 0.3 s more than last time is under the 0.5 s floor, however late the clock is.
        assert!(plan(&mut p, 10_000, &speech(secs(2.3))).is_none());
        assert!(plan(&mut p, 12_000, &speech(secs(2.6))).is_some());
    }

    #[test]
    fn a_window_under_the_limit_is_sent_whole_from_the_commit_point() {
        let mut p = planner();
        let a = speech(secs(5.0));
        let r = plan(&mut p, 0, &a).unwrap();
        assert_eq!((r.start, r.end), (0, secs(5.0)));
        assert_eq!(r.samples.len(), secs(5.0));
        assert_eq!(r.prompt, None, "nothing is frozen yet");
    }

    #[test]
    fn the_commit_point_lands_in_the_silent_gap() {
        let mut p = planner();
        // 8.5 s of speech with a 100 ms pause 0.4 s before the 8 s mark.
        let mut a = speech(secs(8.5));
        let gap = secs(7.5)..secs(7.6);
        for s in &mut a[gap.clone()] {
            *s = 0.0;
        }
        let r = plan(&mut p, 0, &a).expect("window full");
        assert_eq!(r.start, 0);
        assert!(
            gap.contains(&r.end),
            "cut at {} should be inside the pause {gap:?}",
            r.end
        );
        assert_eq!(r.samples.len(), r.end);
    }

    #[test]
    fn a_commit_freezes_text_and_the_next_window_starts_at_the_cut_with_a_prompt() {
        let mut p = planner();
        let a = speech(secs(9.0));
        let r1 = plan(&mut p, 0, &a).unwrap();
        assert!(p.on_reply(r1.seq, "the quick brown fox"));
        assert_eq!(p.committed(), "the quick brown fox");
        assert_eq!(p.commit_at(), r1.end);

        let a = speech(secs(11.0));
        let r2 = plan(&mut p, 1_500, &a).unwrap();
        assert_eq!(r2.start, r1.end, "the next window begins where the last one froze");
        assert_eq!(r2.prompt.as_deref(), Some("the quick brown fox"));
        assert!(p.on_reply(r2.seq, "jumps over"));
        assert_eq!(p.display(), "the quick brown fox jumps over");
    }

    #[test]
    fn frozen_text_is_never_rewritten() {
        let mut p = planner();
        let r1 = plan(&mut p, 0, &speech(secs(9.0))).unwrap();
        p.on_reply(r1.seq, "one two");
        let frozen = p.committed().to_owned();

        // Later tails come and go, and the frozen part stays a prefix of what is shown.
        let mut t = 1_500;
        let mut len = 10.0;
        for words in ["three", "three four", "tree for", ""] {
            let a = speech(secs(len));
            let r = plan(&mut p, t, &a).unwrap();
            p.on_reply(r.seq, words);
            assert!(p.display().starts_with(&frozen));
            assert_eq!(p.committed(), frozen);
            t += 1_500;
            len += 1.0;
        }
    }

    #[test]
    fn a_stale_or_unknown_reply_is_ignored() {
        let mut p = planner();
        let a = speech(secs(3.0));
        let r = plan(&mut p, 0, &a).unwrap();
        assert!(!p.on_reply(r.seq + 1, "wrong request"));
        assert_eq!(p.display(), "");
        assert!(p.on_reply(r.seq, "right"));
        assert!(!p.on_reply(r.seq, "duplicate"), "a reply is accepted once");
        assert_eq!(p.display(), "right");
    }

    #[test]
    fn a_failure_frees_the_slot_and_the_same_audio_is_tried_again() {
        let mut p = planner();
        let a = speech(secs(3.0));
        let r = plan(&mut p, 0, &a).unwrap();
        assert!(!p.on_failure(r.seq + 7));
        assert!(p.on_failure(r.seq));
        let again = plan(&mut p, 1_500, &speech(secs(4.0))).expect("retried on the next tick");
        assert_eq!(again.start, r.start);
        assert!(again.seq > r.seq);
    }

    #[test]
    fn a_silent_window_is_skipped_without_a_request_and_without_growing_forever() {
        let mut p = planner();
        // 9 s of nothing: the window is full, silent, committed past with no request sent.
        let a = quiet(secs(9.0));
        assert!(plan(&mut p, 0, &a).is_none());
        assert!(p.commit_at() > 0, "the silent window must be moved past");
        assert_eq!(p.requests(), 0);
        assert_eq!(p.display(), "");
    }

    #[test]
    fn the_request_cap_stops_a_runaway_recording() {
        let policy = LivePolicy { max_requests: 3, ..LIVE_POLICY };
        let mut p = LivePlanner::new(policy);
        let mut now = 0;
        let mut sent = 0;
        for i in 0..20 {
            let a = speech(secs(2.0 + f64::from(i)));
            if let Some(r) = plan(&mut p, now, &a) {
                p.on_reply(r.seq, "x");
                sent += 1;
            }
            now += 2_000;
        }
        assert_eq!(sent, 3);
    }

    // -- the worker --------------------------------------------------------

    struct Rate {
        limit: AtomicUsize,
        remaining: AtomicUsize,
        retry_after: AtomicUsize,
    }

    impl Rate {
        fn plenty() -> Arc<Self> {
            Arc::new(Self {
                limit: AtomicUsize::new(10_000),
                remaining: AtomicUsize::new(9_999),
                retry_after: AtomicUsize::new(0),
            })
        }
    }

    impl RateSource for Rate {
        fn limit(&self) -> u32 {
            self.limit.load(Ordering::Relaxed) as u32
        }
        fn remaining(&self) -> u32 {
            self.remaining.load(Ordering::Relaxed) as u32
        }
        fn retry_after_ms(&self) -> u32 {
            self.retry_after.load(Ordering::Relaxed) as u32
        }
    }

    #[derive(Clone, Copy)]
    enum Mode {
        /// Answers at once with "words N".
        Echo,
        /// Announces itself, then waits to be released.
        Block,
        /// Always answers 429.
        TooMany,
        /// Always fails with a non-429 error (a revoked key).
        Fail,
    }

    /// Modelled on `BlockedTranscriber` in the app's session tests.
    struct Fake {
        mode: Mode,
        calls: AtomicUsize,
        prompts: Mutex<Vec<Option<String>>>,
        entered: Mutex<mpsc::Sender<()>>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl Fake {
        fn new(mode: Mode) -> (Arc<Self>, mpsc::Receiver<()>, mpsc::Sender<()>) {
            let (entered, entered_rx) = mpsc::channel();
            let (release_tx, release) = mpsc::channel();
            let f = Arc::new(Self {
                mode,
                calls: AtomicUsize::new(0),
                prompts: Mutex::new(Vec::new()),
                entered: Mutex::new(entered),
                release: Mutex::new(release),
            });
            (f, entered_rx, release_tx)
        }
    }

    impl Transcriber for Fake {
        fn name(&self) -> &str {
            "fake live"
        }
        fn transcribe(&self, _: &[f32], _: DeviceFormat) -> Result<String, SttError> {
            unreachable!("the live worker must call transcribe_once, which never retries")
        }
        fn transcribe_once(
            &self,
            _: &[f32],
            _: DeviceFormat,
            prompt: Option<&str>,
        ) -> Result<String, SttError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            self.prompts.lock().unwrap().push(prompt.map(str::to_owned));
            match self.mode {
                Mode::Echo => Ok(format!("words {n}")),
                Mode::Block => {
                    let _ = self.entered.lock().unwrap().send(());
                    let _ = self.release.lock().unwrap().recv_timeout(Duration::from_secs(5));
                    Ok(format!("words {n}"))
                }
                Mode::TooMany => Err(SttError::Provider { status: 429, message: "slow".into() }),
                Mode::Fail => Err(SttError::Provider { status: 401, message: "denied".into() }),
            }
        }
    }

    /// Fast enough for a test, same rules.
    fn quick() -> LivePolicy {
        LivePolicy {
            interval_ms: 20,
            min_first_audio_ms: 100,
            min_new_audio_ms: 50,
            tail_window_ms: 8_000,
            ..LIVE_POLICY
        }
    }

    fn recording(seconds: f64) -> MonoAudio {
        let audio = MonoAudio::new();
        let mut sink = audio.sink();
        sink.begin(DeviceFormat::new(16_000, 1)).unwrap();
        sink.on_frames(&speech(secs(seconds))).unwrap();
        audio
    }

    fn wait<T>(rx: &mpsc::Receiver<T>) -> T {
        rx.recv_timeout(Duration::from_secs(3)).expect("timed out waiting for the worker")
    }

    fn quiet_period(rx: &mpsc::Receiver<LiveUpdate>) {
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "no update was expected"
        );
    }

    #[test]
    fn a_live_recording_produces_updates_tagged_with_its_epoch() {
        let (fake, _, _) = Fake::new(Mode::Echo);
        let (live, updates) = LiveTranscriber::start_with_policy(quick(), fake.clone(), Rate::plenty());
        live.begin(7, recording(1.0));
        let u = wait(&updates);
        assert_eq!(u.epoch, 7);
        assert_eq!(u.text, "words 1");
        live.end();
    }

    #[test]
    fn nothing_is_delivered_after_end_returns() {
        let (fake, entered, release) = Fake::new(Mode::Block);
        let (live, updates) = LiveTranscriber::start_with_policy(quick(), fake.clone(), Rate::plenty());
        live.begin(1, recording(1.0));
        wait(&entered);

        // The request is in flight. Ending the recording must make its reply worthless.
        live.end();
        release.send(()).unwrap();
        quiet_period(&updates);
        assert_eq!(live.stats().dropped_stale, 1);
        drop(live);
    }

    #[test]
    fn a_reply_for_a_replaced_recording_is_dropped_and_the_new_one_still_shows() {
        let (fake, entered, release) = Fake::new(Mode::Block);
        let (live, updates) = LiveTranscriber::start_with_policy(quick(), fake.clone(), Rate::plenty());
        live.begin(1, recording(1.0));
        wait(&entered);

        live.begin(2, recording(1.0)); // replaced without end()
        release.send(()).unwrap(); // the old request finishes: must be dropped
        wait(&entered); // the new recording's request starts
        release.send(()).unwrap();
        let u = wait(&updates);
        assert_eq!(u.epoch, 2, "the first reply belonged to epoch 1 and must not appear");
        assert_eq!(live.stats().dropped_stale, 1);
        drop(live);
    }

    #[test]
    fn a_429_stops_partials_for_the_rest_of_the_recording() {
        let (fake, _, _) = Fake::new(Mode::TooMany);
        let rate = Rate::plenty();
        rate.retry_after.store(50, Ordering::Relaxed);
        let (live, updates) = LiveTranscriber::start_with_policy(quick(), fake.clone(), rate);
        live.begin(1, recording(2.0));
        quiet_period(&updates);
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1, "one 429, then no more requests");
        let s = live.stats();
        assert_eq!((s.requests, s.rate_limited, s.failed), (1, 1, 0));
    }

    /// Keeps adding audio for `ticks` rounds, so the planner always has something new to send.
    fn keep_talking(audio: &MonoAudio, ticks: usize) {
        let mut sink = audio.sink();
        sink.begin(DeviceFormat::new(16_000, 1)).unwrap();
        for _ in 0..ticks {
            sink.on_frames(&speech(secs(0.2))).unwrap();
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    #[test]
    fn repeated_non_429_failures_stop_partials_for_the_recording() {
        let (fake, _, _) = Fake::new(Mode::Fail);
        let (live, _updates) = LiveTranscriber::start_with_policy(quick(), fake.clone(), Rate::plenty());
        let audio = recording(1.0);
        live.begin(1, audio.clone());
        keep_talking(&audio, 15);
        assert_eq!(
            fake.calls.load(Ordering::SeqCst),
            LIVE_POLICY.max_consecutive_failures as usize,
            "requests stop after the allowed run of failures"
        );
        let s = live.stats();
        assert_eq!((s.rate_limited, s.failed), (0, 3));

        // A new recording starts the count again.
        let audio = recording(1.0);
        live.begin(2, audio.clone());
        keep_talking(&audio, 15);
        assert_eq!(fake.calls.load(Ordering::SeqCst), 6);
    }

    #[test]
    fn a_low_quota_sends_nothing() {
        let (fake, _, _) = Fake::new(Mode::Echo);
        let rate = Rate::plenty();
        rate.remaining.store(LIVE_POLICY.skip_below_remaining as usize - 1, Ordering::Relaxed);
        let (live, updates) = LiveTranscriber::start_with_policy(quick(), fake.clone(), rate.clone());
        live.begin(1, recording(2.0));
        quiet_period(&updates);
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0);

        // The quota recovers and partials start.
        rate.remaining.store(9_999, Ordering::Relaxed);
        assert_eq!(wait(&updates).text, "words 1");
    }

    #[test]
    fn later_requests_carry_the_frozen_text_as_prompt() {
        // Window of 1 s so a commit happens quickly.
        let policy = LivePolicy {
            tail_window_ms: 1_000,
            commit_search_ms: 400,
            min_first_audio_ms: 100,
            ..quick()
        };
        let (fake, _, _) = Fake::new(Mode::Echo);
        let (live, updates) = LiveTranscriber::start_with_policy(policy, fake.clone(), Rate::plenty());
        live.begin(1, recording(2.5));
        let mut last = String::new();
        while let Ok(u) = updates.recv_timeout(Duration::from_millis(400)) {
            last = u.text;
        }
        assert!(last.starts_with("words 1"), "the first commit stays at the front: {last}");
        let prompts = fake.prompts.lock().unwrap().clone();
        assert_eq!(prompts[0], None);
        assert!(prompts.len() > 1);
        assert_eq!(prompts[1].as_deref(), Some("words 1"));
        drop(live);
    }

    #[test]
    fn end_credits_the_recorded_audio_to_the_stats() {
        let (fake, _, _) = Fake::new(Mode::Echo);
        let (live, updates) = LiveTranscriber::start_with_policy(quick(), fake, Rate::plenty());
        live.begin(1, recording(2.0));
        wait(&updates);
        live.end();
        let s = live.stats();
        assert!((s.audio_recorded_secs - 2.0).abs() < 0.1, "{s:?}");
        assert!(s.audio_sent_secs > 0.0);
        assert!(s.cost_multiple().unwrap() > 0.0);
    }

    #[test]
    fn dropping_the_worker_joins_it() {
        let (fake, _, _) = Fake::new(Mode::Echo);
        let (live, _updates) = LiveTranscriber::start_with_policy(quick(), fake, Rate::plenty());
        live.begin(1, recording(1.0));
        drop(live); // would hang here if Shutdown were not honoured
    }

    #[test]
    #[should_panic(expected = "epoch 0")]
    fn epoch_zero_is_reserved() {
        let (fake, _, _) = Fake::new(Mode::Echo);
        let (live, _updates) = LiveTranscriber::start_with_policy(quick(), fake, Rate::plenty());
        live.begin(0, MonoAudio::new());
    }
}

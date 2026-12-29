//! The consumer thread and its owner.
//!
//! ## Why there is exactly one thread
//!
//! Whispr spawned a level-meter task per recording with no cancellation path
//! (`audio.rs:61`), so every dictation left behind a task waking 15 times a second and
//! emitting an IPC event forever. The charter's invariant 3 requires every spawned task
//! to own a cancellation path. This goes one step further: the level meter is computed on
//! the consumer thread that already exists, so a recording spawns nothing at all and
//! there is no cancellation path to get wrong.
//!
//! The engine's own thread is shut down and joined in [`AudioEngine::shutdown`], which
//! [`Drop`] also calls.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use super::health::{
    Decision, FaultKind, HealthPolicy, MicHealth, ReopenReason, SilenceTracker, Snapshot,
    StreamFault, TakeSignal, TakeVerdict, TakeWarning, classify_take, decide,
};
use super::sink::{FrameSink, Outcome, SinkError};
use super::{CaptureSource, DeviceFormat, PreRoll, StreamHandle, ring};
use crate::time::{Clock, Millis};

/// How long the consumer thread sleeps when the ring is empty.
///
/// Short enough that it is a small fraction of the latency budget, long enough that an
/// idle engine is not a busy-wait. The ring absorbs jitter well beyond this.
const IDLE_POLL: Duration = Duration::from_millis(2);

/// How many samples the consumer moves out of the ring per iteration.
const DRAIN_CHUNK: usize = 4096;

/// How long shutdown waits for the reaper to finish closing retired streams before it
/// gives up and detaches the thread. Stopping a WASAPI stream on an unplugged device can
/// block inside Windows; quitting must not.
const REAPER_SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

/// While the microphone stays unavailable with the same error, repeat the report this
/// often so the log shows how long the outage lasted.
const UNAVAILABLE_HEARTBEAT: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("failed to open capture device: {0}")]
    DeviceOpen(String),
    #[error("the consumer thread is gone")]
    ThreadGone,
    #[error("a recording is already in progress")]
    AlreadyRecording,
    #[error("no recording is in progress")]
    NotRecording,
    #[error("listening is paused; there is no open microphone to record from")]
    Paused,
    /// No microphone could be opened (none plugged in, or the device is busy). The engine
    /// keeps running and will be able to record once a device opens.
    #[error("no microphone available: {0}")]
    NoMicrophone(String),
}

enum Command {
    Begin { sinks: Vec<Box<dyn FrameSink>> },
    End { outcome: Outcome, reply: Sender<FinishedRecording> },
    /// The device has been closed. Discard any recording and drop the pre-roll.
    Pause,
    /// A new device is open; take its ring and format.
    Rebind { consumer: ring::Consumer, format: DeviceFormat },
    Shutdown,
}

/// What a finished recording produced.
#[derive(Debug)]
pub struct FinishedRecording {
    /// The sinks, handed back so the caller can take what they accumulated.
    pub sinks: Vec<Box<dyn FrameSink>>,
    /// Failures from sinks that were dropped mid-recording. A non-empty list does **not**
    /// mean the recording failed: the surviving sinks kept their audio, which is the
    /// point of §5.5's independence requirement.
    pub errors: Vec<SinkError>,
    /// Total samples fed, including pre-roll.
    pub samples: usize,
    /// Samples the capture callback had to throw away during this recording because the
    /// consumer thread fell behind.
    ///
    /// Must be zero. A dropped sample does not raise an error anywhere — it produces a
    /// recording with a hole in it, and the transcript that follows is subtly wrong in a
    /// way that reads as a poor model rather than as lost audio. §8.2 surfaces this in
    /// diagnostics for exactly that reason.
    ///
    /// It became worth reporting per recording when resampling moved onto the consumer
    /// thread: `Begin` now filters up to 750 ms of pre-roll in one go while the drain loop
    /// is stalled, and the ring holds about half a second at 48 kHz across four channels.
    pub dropped: u64,
    pub outcome: Outcome,
    /// What the stream delivered during this take (pre-roll excluded).
    pub signal: TakeSignal,
    /// The health verdict on the take. Anything but `Ok` means do not send it to
    /// transcription as if it were a normal recording.
    pub verdict: TakeVerdict,
    /// The last fault the stream reported while this take was in progress, if any.
    pub fault: Option<FaultKind>,
}

/// Something the microphone did that the app may want to show or log.
#[derive(Debug, Clone, PartialEq)]
pub enum MicEvent {
    /// The stream was replaced. The next pre-roll holds only new-device audio.
    Reopened {
        reason: ReopenReason,
        format: DeviceFormat,
        device: Option<String>,
        took: Duration,
    },
    /// A reopen failed; the engine is now unavailable and retrying.
    Unavailable { reason: ReopenReason, error: String },
    /// A microphone opened after the engine had been unavailable.
    Restored { format: DeviceFormat, device: Option<String>, took: Duration },
    /// Something is wrong with the take in progress.
    DuringTake(TakeWarning),
    /// Sound arrived again after an idle-silence reopen.
    SoundReturned,
}

/// "No value yet" in the published atomics.
const NONE: u64 = u64::MAX;

/// What the consumer thread publishes for the engine to read. Atomics only.
#[derive(Debug)]
struct Published {
    /// Clock time the last batch arrived, or `NONE`.
    last_sample: AtomicU64,
    /// Clock time the last batch with any non-silent sample arrived, or `NONE`.
    last_sound: AtomicU64,
    /// Current run of exact silence outside takes, in samples (all channels).
    idle_run: AtomicU64,
    /// Peak of the take in progress, as f32 bits.
    take_peak: AtomicU32,
    /// Live samples (all channels) of the take in progress.
    take_samples: AtomicU64,
    /// Current run of exact silence within the take, in samples.
    take_run: AtomicU64,
}

impl Published {
    fn new() -> Self {
        Self {
            last_sample: AtomicU64::new(NONE),
            last_sound: AtomicU64::new(NONE),
            idle_run: AtomicU64::new(0),
            take_peak: AtomicU32::new(0),
            take_samples: AtomicU64::new(0),
            take_run: AtomicU64::new(0),
        }
    }

    fn reset_stream(&self) {
        self.last_sample.store(NONE, Ordering::Relaxed);
        self.last_sound.store(NONE, Ordering::Relaxed);
        self.idle_run.store(0, Ordering::Relaxed);
    }

    fn reset_take(&self) {
        self.take_peak.store(0.0f32.to_bits(), Ordering::Relaxed);
        self.take_samples.store(0, Ordering::Relaxed);
        self.take_run.store(0, Ordering::Relaxed);
    }
}

/// The consumer thread's side of the health bookkeeping.
struct Watch {
    shared: Arc<Published>,
    clock: Clock,
    idle: SilenceTracker,
    level: Arc<AtomicU32>,
    stall_after: Duration,
}

impl Watch {
    fn observe(&mut self, frames: &[f32], live: Option<&SilenceTracker>) {
        let now = self.clock.now().0;
        self.shared.last_sample.store(now, Ordering::Relaxed);
        self.idle.feed(frames);
        // A run shorter than the batch means the batch held a non-silent sample.
        if self.idle.silent_run() < frames.len() as u64 {
            self.shared.last_sound.store(now, Ordering::Relaxed);
        }
        self.shared.idle_run.store(self.idle.silent_run(), Ordering::Relaxed);
        if let Some(t) = live {
            self.shared.take_peak.store(t.peak().to_bits(), Ordering::Relaxed);
            self.shared.take_samples.store(t.total(), Ordering::Relaxed);
            self.shared.take_run.store(t.silent_run(), Ordering::Relaxed);
        }
    }

    /// Called when nothing arrived: a stalled stream must not leave the meter frozen high.
    fn check_stall(&self) {
        let last = self.shared.last_sample.load(Ordering::Relaxed);
        if last != NONE && self.clock.now().0.saturating_sub(last) >= self.stall_after.as_millis() as u64 {
            self.level.store(0.0f32.to_bits(), Ordering::Relaxed);
        }
    }

    /// A new stream (or none): forget everything about the old one.
    fn reset(&mut self) {
        self.idle.reset();
        self.shared.reset_stream();
        self.level.store(0.0f32.to_bits(), Ordering::Relaxed);
    }
}

/// Ring capacity in samples.
///
/// It only has to cover the consumer thread's scheduling jitter, and it costs one
/// allocation per device open. Two seconds at 48 kHz stereo is well under a megabyte.
const RING_CAPACITY: usize = 48_000 * 2 * 2;

/// The microphone's state, as the engine sees it.
///
/// Three states, because "no microphone" must not be fatal: a laptop can be docked with
/// no mic at login, and a Resume from the tray can fail. The engine keeps its consumer
/// thread either way and reopens the device when it can.
enum Mic {
    /// The device is open. Dropping the handle closes it.
    Open(Box<dyn StreamHandle>, StreamFault),
    /// The user paused listening. Nothing is retried while paused (privacy).
    Paused,
    /// No device could be opened and the engine is retrying.
    Unavailable {
        /// Open attempts made since the microphone became unavailable.
        attempts: u32,
        /// When the last open attempt was made.
        last_attempt: Millis,
        /// When the microphone became unavailable.
        since: Millis,
        last_error: String,
    },
}

impl std::fmt::Debug for Mic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Mic::Open(..) => f.write_str("Open"),
            Mic::Paused => f.write_str("Paused"),
            Mic::Unavailable { attempts, last_error, .. } => {
                write!(f, "Unavailable({attempts} attempts: {last_error})")
            }
        }
    }
}

/// One long-lived thread that closes retired streams, so the app loop never waits on a
/// device that will not close (invariant 3: it has a cancellation path, the channel).
///
/// Dropping a real stream joins its device thread, and stopping a WASAPI stream on an
/// unplugged device can block. That used to freeze the app loop inside a reopen.
#[derive(Debug)]
struct Reaper {
    tx: Sender<Box<dyn StreamHandle>>,
    done: Receiver<()>,
    thread: JoinHandle<()>,
}

impl Reaper {
    fn spawn() -> Result<Self, EngineError> {
        let (tx, rx) = channel::<Box<dyn StreamHandle>>();
        let (done_tx, done) = channel();
        let thread = std::thread::Builder::new()
            .name("capture-audio-reaper".into())
            .spawn(move || {
                // Ends when the engine drops its sender.
                for handle in rx {
                    drop(handle);
                }
                let _ = done_tx.send(());
            })
            .map_err(|e| EngineError::DeviceOpen(e.to_string()))?;
        Ok(Self { tx, done, thread })
    }

    /// Stop accepting handles and wait a bounded time for the queue to empty. A reaper
    /// still stuck inside Windows is detached, not joined.
    fn finish(self) {
        let Reaper { tx, done, thread } = self;
        drop(tx);
        if done.recv_timeout(REAPER_SHUTDOWN_WAIT).is_ok() {
            let _ = thread.join();
        }
    }
}

/// What was last reported as unavailable, so a failing retry stays quiet unless the
/// error changes or the heartbeat is due.
#[derive(Debug)]
struct UnavailableReport {
    error: String,
    at: Millis,
    reason: ReopenReason,
}

/// Owns the capture source, the capture stream, and the single consumer thread.
#[derive(Debug)]
pub struct AudioEngine {
    tx: Sender<Command>,
    thread: Option<JoinHandle<()>>,
    /// Closes retired streams off the caller's thread. `None` after shutdown.
    reaper: Option<Reaper>,
    /// The source is retained, not just the stream: [`AudioEngine::resume`] has to reopen
    /// the device after a pause, and doing that by rebuilding the whole engine would
    /// throw away the consumer thread, the pre-roll, and the level handle.
    source: Box<dyn CaptureSource>,
    mic: Mic,
    /// The last format a device opened with. `None` until one has.
    format: Option<DeviceFormat>,
    /// The name of the device behind the open stream, if the source knows it.
    device: Option<String>,
    level: Arc<AtomicU32>,
    recording: bool,
    policy: HealthPolicy,
    clock: Clock,
    shared: Arc<Published>,
    /// When the current stream was opened.
    opened_at: Millis,
    last_wall: Option<SystemTime>,
    last_reopen_at: Option<Millis>,
    /// An idle-silence reopen happened and sound has not yet returned.
    silence_reopened: bool,
    take_warned: Option<TakeWarning>,
    /// The stream's fault count when the current take began.
    take_fault_base: u64,
    /// Faults reported by streams that have since been replaced.
    retired_errors: u64,
    last_fault: Option<FaultKind>,
    counters: MicHealth,
    /// Events produced outside `maintain` (by `ensure_open`), returned one per `maintain`.
    /// App-loop thread only; the audio callback never sees it.
    deferred: VecDeque<MicEvent>,
    /// Wall-clock gap seen while recording, held until the first idle check after the take
    /// so a sleep during a take is still noticed.
    pending_wall_gap: Duration,
    /// The last unavailable report, or `None` while the microphone is not unavailable.
    unavailable_report: Option<UnavailableReport>,
}

/// Format the consumer thread starts with when no device opened. It is replaced by the
/// first successful open (a `Rebind`), so the value only has to be valid.
const PLACEHOLDER_FORMAT: DeviceFormat = DeviceFormat { sample_rate: 16_000, channels: 1 };

impl AudioEngine {
    /// Open the device and start the consumer thread, with the default health policy.
    ///
    /// Invariant 2: this happens at application start, not on hotkey press. From this
    /// moment the pre-roll buffer is filling continuously.
    ///
    /// Lenient: if the device cannot be opened the engine still starts, in the
    /// unavailable state (see [`AudioEngine::is_available`]). Only failing to spawn the
    /// consumer thread is an error.
    pub fn start(
        source: Box<dyn CaptureSource>,
        preroll_window: Duration,
    ) -> Result<Self, EngineError> {
        Self::start_with(source, preroll_window, HealthPolicy::default())
    }

    /// As [`AudioEngine::start`], with an explicit health policy.
    pub fn start_with(
        mut source: Box<dyn CaptureSource>,
        preroll_window: Duration,
        policy: HealthPolicy,
    ) -> Result<Self, EngineError> {
        let clock = Clock::new();
        let (producer, consumer) = ring::ring(RING_CAPACITY);
        // Taken before the device can deliver anything, so no sample is stamped earlier
        // than the stream's own open time.
        let opened_at = clock.now();
        let (mic, format, device, consumer, initial_format) = match source.open(producer) {
            Ok(opened) => (
                Mic::Open(opened.handle, opened.fault),
                Some(opened.format),
                opened.device,
                consumer,
                opened.format,
            ),
            Err(e) => {
                let now = clock.now();
                let mic = Mic::Unavailable {
                    attempts: 1,
                    last_attempt: now,
                    since: now,
                    last_error: e.to_string(),
                };
                // The producer was dropped with the failed open; the consumer holds a
                // ring nothing will ever fill until a `Rebind` replaces it.
                (mic, None, None, consumer, PLACEHOLDER_FORMAT)
            }
        };
        let idle = !matches!(mic, Mic::Open(..));
        let unavailable_report = match &mic {
            Mic::Unavailable { last_error, since, .. } => Some(UnavailableReport {
                error: last_error.clone(),
                at: *since,
                reason: ReopenReason::Startup,
            }),
            _ => None,
        };

        let reaper = Reaper::spawn()?;
        let level = Arc::new(AtomicU32::new(0));
        let (tx, rx) = channel();

        let shared = Arc::new(Published::new());
        let watch = Watch {
            shared: Arc::clone(&shared),
            clock: clock.clone(),
            idle: SilenceTracker::new(policy.silence_peak),
            level: Arc::clone(&level),
            stall_after: policy.stall_after,
        };
        let thread_policy = policy.clone();
        let thread = std::thread::Builder::new()
            .name("capture-audio-consumer".into())
            .spawn(move || {
                consumer_loop(consumer, rx, initial_format, preroll_window, watch, thread_policy);
            })
            .map_err(|e| EngineError::DeviceOpen(e.to_string()))?;

        if idle {
            // No microphone: put the consumer in its idle state.
            let _ = tx.send(Command::Pause);
        }

        Ok(Self {
            tx,
            thread: Some(thread),
            reaper: Some(reaper),
            source,
            mic,
            format,
            device,
            level,
            recording: false,
            policy,
            opened_at,
            clock,
            shared,
            last_wall: None,
            last_reopen_at: None,
            silence_reopened: false,
            take_warned: None,
            take_fault_base: 0,
            retired_errors: 0,
            last_fault: None,
            counters: MicHealth::default(),
            deferred: VecDeque::new(),
            pending_wall_gap: Duration::ZERO,
            unavailable_report,
        })
    }

    /// The format of the last device that opened, or `None` if none ever has.
    #[must_use]
    pub fn format(&self) -> Option<DeviceFormat> {
        self.format
    }

    /// The name of the open device, if the source reported one.
    #[must_use]
    pub fn device_name(&self) -> Option<&str> {
        self.device.as_deref()
    }

    /// The health policy this engine was started with.
    #[must_use]
    pub fn policy(&self) -> &HealthPolicy {
        &self.policy
    }

    /// Why the microphone is unavailable, or `None` if it is open or paused.
    #[must_use]
    pub fn unavailable_reason(&self) -> Option<&str> {
        match &self.mic {
            Mic::Unavailable { last_error, .. } => Some(last_error),
            _ => None,
        }
    }

    /// Current input level, 0.0 to 1.0 (RMS over the most recent batch).
    ///
    /// §3 keeps Whispr's live meter: it is cheap and it is the only feedback that the
    /// microphone is actually working.
    #[must_use]
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// Mark the start of a recording. The pre-roll is included, so the recording begins
    /// inside audio already captured (§5.2).
    pub fn begin(&mut self, sinks: Vec<Box<dyn FrameSink>>) -> Result<(), EngineError> {
        if self.recording {
            return Err(EngineError::AlreadyRecording);
        }
        match &self.mic {
            // There is no open microphone to record from. The PTT machine already refuses
            // the hotkey while paused; this is the engine refusing independently, so a
            // caller that skips the state machine cannot start a silent recording.
            Mic::Paused => return Err(EngineError::Paused),
            Mic::Unavailable { last_error, .. } => {
                return Err(EngineError::NoMicrophone(last_error.clone()));
            }
            Mic::Open(_, fault) => self.take_fault_base = fault.count(),
        }
        self.take_warned = None;
        // Clear the previous take's figures before the consumer starts the new one, so a
        // stale silent run cannot raise a warning in the first moments.
        self.shared.reset_take();
        self.tx.send(Command::Begin { sinks }).map_err(|_| EngineError::ThreadGone)?;
        self.recording = true;
        Ok(())
    }

    /// End the recording and get the sinks back.
    pub fn end(&mut self, outcome: Outcome) -> Result<FinishedRecording, EngineError> {
        if !self.recording {
            return Err(EngineError::NotRecording);
        }
        let (reply, replies) = channel();
        self.tx.send(Command::End { outcome, reply }).map_err(|_| EngineError::ThreadGone)?;
        self.recording = false;
        let mut finished = replies.recv().map_err(|_| EngineError::ThreadGone)?;
        if let Mic::Open(_, fault) = &self.mic
            && fault.count() > self.take_fault_base
        {
            finished.fault = fault.last();
        }
        match finished.verdict {
            TakeVerdict::Silent => self.counters.silent_takes += 1,
            TakeVerdict::Starved => self.counters.starved_takes += 1,
            TakeVerdict::Ok => {}
        }
        Ok(finished)
    }

    /// Samples and peak of the take in progress, as the consumer last published them.
    #[must_use]
    pub fn live_signal(&self) -> (u64, f32) {
        (
            self.shared.take_samples.load(Ordering::Relaxed),
            f32::from_bits(self.shared.take_peak.load(Ordering::Relaxed)),
        )
    }

    /// Running totals for diagnostics. Includes faults from streams already replaced.
    #[must_use]
    pub fn health(&self) -> MicHealth {
        let (live_count, live_last) = match &self.mic {
            Mic::Open(_, f) => (f.count(), f.last()),
            _ => (0, None),
        };
        MicHealth {
            stream_errors: self.retired_errors + live_count,
            last_fault: live_last.or(self.last_fault),
            ..self.counters.clone()
        }
    }

    /// Retire the open stream, keeping its fault totals. The handle is closed by the
    /// reaper thread, so this never waits on the device.
    fn retire_stream(&mut self) {
        if !matches!(self.mic, Mic::Open(..)) {
            return;
        }
        if let Mic::Open(handle, fault) = std::mem::replace(&mut self.mic, Mic::Paused) {
            self.retired_errors += fault.count();
            if fault.last().is_some() {
                self.last_fault = fault.last();
            }
            match &self.reaper {
                // If the reaper is gone the handle comes back in the error and is dropped
                // here, inline: only possible after shutdown.
                Some(r) => drop(r.tx.send(handle)),
                None => drop(handle),
            }
        }
    }

    /// Open a stream on a fresh ring and tell the consumer. Does not touch `mic` on failure.
    fn open_now(
        &mut self,
        now: Millis,
    ) -> Result<(DeviceFormat, Option<String>, Duration), EngineError> {
        let started = Instant::now();
        let (producer, consumer) = ring::ring(RING_CAPACITY);
        let opened = self.source.open(producer)?;
        let format = opened.format;
        let device = opened.device.clone();
        self.format = Some(format);
        self.device = opened.device;
        self.mic = Mic::Open(opened.handle, opened.fault);
        self.opened_at = now;
        self.tx
            .send(Command::Rebind { consumer, format })
            .map_err(|_| EngineError::ThreadGone)?;
        Ok((format, device, started.elapsed()))
    }

    /// Record a failed open while unavailable (or turn into unavailable).
    fn note_open_failed(&mut self, now: Millis, error: String) {
        match &mut self.mic {
            Mic::Unavailable { attempts, last_attempt, last_error, .. } => {
                *attempts = attempts.saturating_add(1);
                *last_attempt = now;
                *last_error = error;
            }
            mic => {
                *mic = Mic::Unavailable {
                    attempts: 1,
                    last_attempt: now,
                    since: now,
                    last_error: error,
                };
                self.device = None;
                // Nothing will fill the old ring; put the consumer in its idle state.
                let _ = self.tx.send(Command::Pause);
            }
        }
    }

    /// Replace the open stream. The caller has checked it is allowed.
    fn reopen(&mut self, reason: ReopenReason, now: Millis) -> MicEvent {
        self.retire_stream();
        self.last_reopen_at = Some(now);
        if reason == ReopenReason::Stalled {
            self.counters.stalls += 1;
        }
        match self.open_now(now) {
            Ok((format, device, took)) => {
                self.counters.reopens += 1;
                // Sticky until sound is heard: a reopened stream that is also silent is
                // not reopened again, and a noise-gated mic cannot loop (invariant 2).
                if reason == ReopenReason::SilentStream {
                    self.silence_reopened = true;
                }
                MicEvent::Reopened { reason, format, device, took }
            }
            Err(e) => {
                self.counters.reopen_failures += 1;
                let error = e.to_string();
                self.note_open_failed(now, error.clone());
                self.unavailable_report =
                    Some(UnavailableReport { error: error.clone(), at: now, reason });
                MicEvent::Unavailable { reason, error }
            }
        }
    }

    /// Try to open while unavailable.
    fn retry_open(&mut self, now: Millis) -> Result<MicEvent, EngineError> {
        match self.open_now(now) {
            Ok((format, device, took)) => {
                self.last_reopen_at = Some(now);
                self.unavailable_report = None;
                Ok(MicEvent::Restored { format, device, took })
            }
            Err(e) => {
                self.note_open_failed(now, e.to_string());
                Err(e)
            }
        }
    }

    /// A retry failed. Stay quiet unless the error text changed since the last report, or
    /// the heartbeat is due, so mic.log records a long outage without one line per try.
    fn report_retry_failure(&mut self, now: Millis, error: String) -> Option<MicEvent> {
        let reason = match &self.unavailable_report {
            Some(r) => {
                let due = now.saturating_since(r.at) >= UNAVAILABLE_HEARTBEAT;
                if r.error == error && !due {
                    return None;
                }
                r.reason
            }
            None => ReopenReason::Startup,
        };
        self.unavailable_report = Some(UnavailableReport { error: error.clone(), at: now, reason });
        Some(MicEvent::Unavailable { reason, error })
    }

    /// Build the health snapshot, and note the wall time for the next call's gap.
    fn snapshot(&mut self, wall: SystemTime) -> Snapshot {
        let seen_gap = self
            .last_wall
            .map_or(Duration::ZERO, |p| wall.duration_since(p).unwrap_or(Duration::ZERO));
        self.last_wall = Some(wall);
        // A sleep during a take cannot be acted on yet (nothing reopens while recording),
        // so keep the largest gap and hand it to the first idle check afterwards.
        let wall_gap = if self.recording {
            self.pending_wall_gap = self.pending_wall_gap.max(seen_gap);
            Duration::ZERO
        } else {
            std::mem::take(&mut self.pending_wall_gap).max(seen_gap)
        };

        let mut s = Snapshot::healthy(self.opened_at);
        s.paused = matches!(self.mic, Mic::Paused);
        s.recording = self.recording;
        s.wall_gap = wall_gap;
        s.take_warned = self.take_warned;
        s.last_reopen_at = self.last_reopen_at;
        s.silence_reopened = self.silence_reopened;
        match &self.mic {
            Mic::Unavailable { since, last_attempt, .. } => {
                s.unavailable = true;
                s.unavailable_since = *since;
                s.last_attempt = Some(*last_attempt);
            }
            Mic::Open(_, fault) => {
                // Peek, do not drain: a rate-limited reopen leaves the fault pending.
                if fault.count() > 0 {
                    s.fault = fault.last();
                }
                let per_second = self.format.map_or(1, |f| f.samples_per_second());
                // A reading older than this stream belongs to the previous one (the
                // consumer has not yet processed the Rebind).
                let last = self.shared.last_sample.load(Ordering::Relaxed);
                if last != NONE && last >= self.opened_at.0 {
                    s.last_sample_at = Some(Millis(last));
                    s.idle_silence = run_duration(
                        self.shared.idle_run.load(Ordering::Relaxed),
                        per_second,
                    );
                    s.heard_sound_since_open = self.sound_since_open();
                }
                if self.recording {
                    s.take_silence = run_duration(
                        self.shared.take_run.load(Ordering::Relaxed),
                        per_second,
                    );
                }
            }
            Mic::Paused => {}
        }
        s
    }

    /// Look at the stream's health and act on it. Call about every 25 ms.
    ///
    /// Reopens a broken stream, retries an unavailable one, and reports warnings during
    /// a take. Never reopens while paused or recording. Returns what happened, if
    /// anything.
    pub fn maintain(&mut self) -> Option<MicEvent> {
        self.maintain_at(self.clock.now(), SystemTime::now())
    }

    /// As [`AudioEngine::maintain`], with the time supplied (for tests). `now` must be on
    /// the engine clock's scale; `wall` is the wall clock, used to notice sleep.
    pub fn maintain_at(&mut self, now: Millis, wall: SystemTime) -> Option<MicEvent> {
        let snap = self.snapshot(wall);
        if let Some(e) = self.deferred.pop_front() {
            return Some(e);
        }
        if self.silence_reopened && self.sound_since_open() {
            self.silence_reopened = false;
            return Some(MicEvent::SoundReturned);
        }
        // Sound began mid-take after "no sound" was shown: clear the notice. The silent run
        // only ever shrinks when sound arrives, so a run shorter than the notice time after
        // the warning means sound came back. Clearing the latch lets a later Stopped (or a
        // fresh NoSound) still be reported.
        if self.recording
            && self.take_warned == Some(TakeWarning::NoSound)
            && snap.take_silence < self.policy.take_notice_after
        {
            self.take_warned = None;
            return Some(MicEvent::SoundReturned);
        }
        match decide(&snap, &self.policy, now) {
            Decision::None => None,
            Decision::Reopen(reason) => Some(self.reopen(reason, now)),
            Decision::Retry => match self.retry_open(now) {
                Ok(event) => Some(event),
                Err(e) => self.report_retry_failure(now, e.to_string()),
            },
            Decision::WarnDuringTake(w) => {
                self.take_warned = Some(w);
                Some(MicEvent::DuringTake(w))
            }
        }
    }

    fn sound_since_open(&self) -> bool {
        let t = self.shared.last_sound.load(Ordering::Relaxed);
        t != NONE && t >= self.opened_at.0
    }

    /// Call at key-down: make sure there is a working microphone now.
    ///
    /// Runs a pending fault reopen, or retries at once if unavailable. Does nothing while
    /// paused or recording (`begin` reports those).
    pub fn ensure_open(&mut self) -> Result<(), EngineError> {
        let now = self.clock.now();
        match &self.mic {
            Mic::Paused => return Ok(()),
            Mic::Unavailable { .. } => {
                let event = match self.retry_open(now) {
                    Ok(event) => event,
                    Err(e) => {
                        // The caller reports this error itself; do not repeat it.
                        let error = e.to_string();
                        let reason = self
                            .unavailable_report
                            .as_ref()
                            .map_or(ReopenReason::Startup, |r| r.reason);
                        self.unavailable_report =
                            Some(UnavailableReport { error: error.clone(), at: now, reason });
                        return Err(EngineError::NoMicrophone(error));
                    }
                };
                self.deferred.push_back(event);
                return Ok(());
            }
            Mic::Open(..) => {}
        }
        if self.recording {
            return Ok(());
        }
        let snap = self.snapshot(SystemTime::now());
        let reason = match (snap.fault, decide(&snap, &self.policy, now)) {
            // A pending fault is acted on now, even inside the rate-limit window.
            (Some(FaultKind::DeviceChanged), _) => Some(ReopenReason::DeviceChanged),
            (Some(FaultKind::DeviceLost), _) => Some(ReopenReason::DeviceLost),
            (Some(_), _) => Some(ReopenReason::StreamError),
            // Opening a stream that was merely quiet would cost the pre-roll for nothing.
            (None, Decision::Reopen(ReopenReason::SilentStream)) => None,
            (None, Decision::Reopen(r)) => Some(r),
            _ => None,
        };
        if let Some(reason) = reason {
            match self.reopen(reason, now) {
                MicEvent::Unavailable { error, .. } => return Err(EngineError::NoMicrophone(error)),
                event => self.deferred.push_back(event),
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn is_recording(&self) -> bool {
        self.recording
    }

    #[must_use]
    pub fn is_paused(&self) -> bool {
        matches!(self.mic, Mic::Paused)
    }

    /// True when the microphone is open. False while paused or unavailable.
    #[must_use]
    pub fn is_available(&self) -> bool {
        matches!(self.mic, Mic::Open(..))
    }

    /// Stop listening: close the device, discard any recording in flight, and drop the
    /// pre-roll. Performs [`crate::ptt::Action::CloseAudioStream`]. Idempotent.
    ///
    /// §7.8: pause is a real control, not a stub. Whispr's tray menu had a "Pause
    /// dictation" item wired to nothing (`lib.rs:141`). Under invariant 2 the microphone
    /// is open at idle, which makes "stop listening" the first control a privacy-conscious
    /// user reaches for, and its absence would undercut §5.2's disclosure obligation.
    ///
    /// The pre-roll is dropped rather than kept, so that resuming cannot splice audio
    /// recorded before the pause into a later dictation. That would be a recording the
    /// user believed was not happening.
    ///
    /// Pausing while the microphone is unavailable also works: it stops the retries.
    pub fn pause(&mut self) -> Result<(), EngineError> {
        if self.is_paused() {
            return Ok(());
        }
        // Order matters: close the device first so no further samples are produced, then
        // tell the consumer to drop what it still holds.
        self.retire_stream();
        self.mic = Mic::Paused;
        self.device = None;
        self.recording = false;
        self.silence_reopened = false;
        self.unavailable_report = None;
        self.tx.send(Command::Pause).map_err(|_| EngineError::ThreadGone)
    }

    /// Resume listening: reopen the device and start filling the pre-roll again.
    /// Performs [`crate::ptt::Action::OpenAudioStream`]. Idempotent.
    ///
    /// The device is re-queried rather than assumed: the default input may have changed
    /// while paused, so the format is read from the newly opened stream and the pre-roll
    /// is resized to match it.
    ///
    /// If the device cannot be opened the engine becomes unavailable (and keeps
    /// retrying) and the open error is returned. The engine remains usable. Calling this
    /// while unavailable tries again at once.
    pub fn resume(&mut self) -> Result<(), EngineError> {
        if self.is_available() {
            return Ok(());
        }
        let now = self.clock.now();
        match self.open_now(now) {
            Ok(_) => {
                self.last_reopen_at = Some(now);
                self.silence_reopened = false;
                self.unavailable_report = None;
                Ok(())
            }
            Err(e) => {
                let error = e.to_string();
                self.note_open_failed(now, error.clone());
                // The caller reports this error itself; do not repeat it on the next retry.
                self.unavailable_report =
                    Some(UnavailableReport { error, at: now, reason: ReopenReason::UserResume });
                Err(e)
            }
        }
    }

    /// Stop the consumer thread and close the device. Idempotent.
    ///
    /// Closing the device happens on the reaper thread. Shutdown waits for it a short,
    /// bounded time and then lets it go, so a device that will not close cannot hang
    /// quitting.
    pub fn shutdown(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        self.retire_stream();
        self.mic = Mic::Paused;
        if let Some(reaper) = self.reaper.take() {
            reaper.finish();
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// State of an in-progress recording, owned entirely by the consumer thread.
struct Active {
    sinks: Vec<Box<dyn FrameSink>>,
    errors: Vec<SinkError>,
    samples: usize,
    /// The ring's cumulative drop count when this recording began, so the reported figure
    /// is this recording's own rather than the engine's lifetime total.
    dropped_before: u64,
    /// When the take began, for the elapsed time the verdict compares against.
    began: Instant,
    /// Peak and silence of the live samples only (after the key press, no pre-roll).
    live: SilenceTracker,
}

impl Active {
    /// Feed frames to every sink independently.
    ///
    /// A sink that errors is removed and its error kept; the others carry on. §5.5
    /// requires the spool to be unaffected by the STT session failing or never having
    /// opened at all, and this is where that holds.
    fn feed(&mut self, frames: &[f32]) {
        let mut errors = std::mem::take(&mut self.errors);
        self.sinks.retain_mut(|s| match s.on_frames(frames) {
            Ok(()) => true,
            Err(e) => {
                errors.push(e);
                false
            }
        });
        self.errors = errors;
        self.samples += frames.len();
    }

    fn finish(
        mut self,
        outcome: Outcome,
        dropped_now: u64,
        per_second: usize,
        policy: &HealthPolicy,
    ) -> FinishedRecording {
        let elapsed = self.began.elapsed();
        let signal = TakeSignal {
            live_samples: self.live.total(),
            expected_samples: (elapsed.as_secs_f64() * per_second as f64) as u64,
            live_peak: self.live.peak(),
            elapsed,
        };
        let verdict = classify_take(&signal, policy);
        for sink in &mut self.sinks {
            if let Err(e) = sink.finish(outcome) {
                self.errors.push(e);
            }
        }
        FinishedRecording {
            sinks: self.sinks,
            errors: self.errors,
            samples: self.samples,
            dropped: dropped_now.saturating_sub(self.dropped_before),
            outcome,
            signal,
            verdict,
            fault: None,
        }
    }
}

fn consumer_loop(
    mut consumer: ring::Consumer,
    rx: Receiver<Command>,
    initial_format: DeviceFormat,
    preroll_window: Duration,
    mut watch: Watch,
    policy: HealthPolicy,
) {
    let mut format = initial_format;
    let mut preroll = PreRoll::for_format(format.sample_rate, format.channels, preroll_window);
    let mut scratch = vec![0.0f32; DRAIN_CHUNK];
    let mut active: Option<Active> = None;

    loop {
        // Drain the ring first, so that a Begin arriving now sees a pre-roll that is as
        // current as possible.
        let moved = drain(&mut consumer, &mut scratch, &mut preroll, &mut active, &mut watch);

        match rx.try_recv() {
            Ok(Command::Begin { mut sinks }) => {
                let mut errors = Vec::new();
                sinks.retain_mut(|s| match s.begin(format) {
                    Ok(()) => true,
                    Err(e) => {
                        errors.push(e);
                        false
                    }
                });
                let mut a = Active {
                    sinks,
                    errors,
                    samples: 0,
                    dropped_before: consumer.dropped(),
                    began: Instant::now(),
                    live: SilenceTracker::new(policy.silence_peak),
                };
                watch.shared.reset_take();
                // The recording starts inside audio that already exists (§5.2).
                let pre = preroll.snapshot();
                if !pre.is_empty() {
                    a.feed(&pre);
                }
                active = Some(a);
            }
            Ok(Command::End { outcome, reply }) => {
                // Drain once more before finishing. The user releases the key at some
                // arbitrary point in this loop's cycle, so between the drain above and
                // this command arriving, the device has almost certainly delivered
                // another buffer period. Finishing without it truncates the tail of every
                // recording by up to one cpal period — usually the last few milliseconds
                // of the final word.
                drain(&mut consumer, &mut scratch, &mut preroll, &mut active, &mut watch);
                if let Some(a) = active.take() {
                    let _ = reply.send(a.finish(
                        outcome,
                        consumer.dropped(),
                        format.samples_per_second(),
                        &policy,
                    ));
                }
            }
            Ok(Command::Pause) => {
                // A recording in flight when the microphone closes is discarded, never
                // half-processed: the audio stops mid-utterance and injecting a truncated
                // sentence is worse than injecting nothing.
                if let Some(a) = active.take() {
                    let _ = a.finish(
                        Outcome::Discard,
                        consumer.dropped(),
                        format.samples_per_second(),
                        &policy,
                    );
                }
                watch.reset();
                // Resuming must not be able to splice in audio from before the pause.
                preroll.clear();
            }
            Ok(Command::Rebind { consumer: next, format: next_format }) => {
                consumer = next;
                watch.reset();
                if next_format != format {
                    // The default input device may have changed while paused. Sizing the
                    // pre-roll from a stale format is how it silently ends up too short
                    // (§5.2).
                    format = next_format;
                    preroll =
                        PreRoll::for_format(format.sample_rate, format.channels, preroll_window);
                } else {
                    preroll.clear();
                }
            }
            Ok(Command::Shutdown) => {
                // An in-flight recording at shutdown is discarded, never half-processed.
                if let Some(a) = active.take() {
                    let _ = a.finish(
                        Outcome::Discard,
                        consumer.dropped(),
                        format.samples_per_second(),
                        &policy,
                    );
                }
                return;
            }
            Err(TryRecvError::Empty) => {
                if moved == 0 {
                    watch.check_stall();
                    std::thread::sleep(IDLE_POLL);
                }
            }
            Err(TryRecvError::Disconnected) => {
                if let Some(a) = active.take() {
                    let _ = a.finish(
                        Outcome::Discard,
                        consumer.dropped(),
                        format.samples_per_second(),
                        &policy,
                    );
                }
                return;
            }
        }
    }
}

/// Move everything available out of the ring into the pre-roll and the active recording.
///
/// Returns how many samples moved, which the caller uses to decide whether to sleep.
fn drain(
    consumer: &mut ring::Consumer,
    scratch: &mut [f32],
    preroll: &mut PreRoll,
    active: &mut Option<Active>,
    watch: &mut Watch,
) -> usize {
    let mut moved = 0usize;
    loop {
        let n = consumer.pop(scratch);
        if n == 0 {
            return moved;
        }
        let frames = &scratch[..n];
        preroll.write(frames);
        if let Some(a) = active.as_mut() {
            a.feed(frames);
            a.live.feed(frames);
        }
        watch.observe(frames, active.as_ref().map(|a| &a.live));
        watch.level.store(rms(frames).to_bits(), Ordering::Relaxed);
        moved += n;
        if n < scratch.len() {
            return moved;
        }
    }
}

/// A run of `run` samples (all channels) as a duration.
fn run_duration(run: u64, per_second: usize) -> Duration {
    if per_second == 0 {
        return Duration::ZERO;
    }
    Duration::from_secs_f64(run as f64 / per_second as f64)
}

fn rms(frames: &[f32]) -> f32 {
    if frames.is_empty() {
        return 0.0;
    }
    let sum: f32 = frames.iter().map(|s| s * s).sum();
    (sum / frames.len() as f32).sqrt().clamp(0.0, 1.0)
}

/// A deterministic capture source for tests: no device, no cpal, no microphone.
#[derive(Debug)]
pub struct FakeSource {
    pub format: DeviceFormat,
    /// Samples the fake device will produce, pushed by its own thread.
    pub samples: Vec<f32>,
    /// Keep producing `samples` on a loop until the stream is dropped.
    pub repeat: bool,
}

#[derive(Debug)]
struct FakeHandle {
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StreamHandle for FakeHandle {}

impl Drop for FakeHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl CaptureSource for FakeSource {
    fn open(&mut self, mut producer: ring::Producer) -> Result<super::OpenStream, EngineError> {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let samples = self.samples.clone();
        let repeat = self.repeat;

        let thread = std::thread::Builder::new()
            .name("fake-capture-device".into())
            .spawn(move || {
                loop {
                    if thread_stop.load(Ordering::Relaxed) {
                        return;
                    }
                    for chunk in samples.chunks(256) {
                        if thread_stop.load(Ordering::Relaxed) {
                            return;
                        }
                        producer.push(chunk);
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    if !repeat {
                        // Idle until closed, mimicking a device that has gone quiet.
                        while !thread_stop.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        return;
                    }
                }
            })
            .map_err(|e| EngineError::DeviceOpen(e.to_string()))?;

        Ok(super::OpenStream {
            format: self.format,
            handle: Box::new(FakeHandle { stop, thread: Some(thread) }),
            fault: StreamFault::new(),
            device: Some("fake".into()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

    const FMT: DeviceFormat = DeviceFormat { sample_rate: 16_000, channels: 1 };

    fn fake(level: f32) -> FakeSource {
        FakeSource { format: FMT, samples: vec![level; 4_096], repeat: true }
    }

    /// A source that keeps each open's fault mailbox, counts opens, and can fail the
    /// first few.
    #[derive(Debug)]
    struct Probe {
        inner: FakeSource,
        faults: Arc<Mutex<Vec<StreamFault>>>,
        opens: Arc<AtomicUsize>,
        fail_first: usize,
    }

    impl CaptureSource for Probe {
        fn open(&mut self, producer: ring::Producer) -> Result<super::super::OpenStream, EngineError> {
            let n = self.opens.fetch_add(1, Ordering::SeqCst);
            if n < self.fail_first {
                return Err(EngineError::DeviceOpen("no mic".into()));
            }
            let opened = self.inner.open(producer)?;
            self.faults.lock().unwrap().push(opened.fault.clone());
            Ok(opened)
        }
    }

    type Faults = Arc<Mutex<Vec<StreamFault>>>;

    fn probe(level: f32, fail_first: usize) -> (AudioEngine, Faults, Arc<AtomicUsize>) {
        let faults: Faults = Arc::default();
        let opens = Arc::new(AtomicUsize::new(0));
        let source = Probe {
            inner: fake(level),
            faults: Arc::clone(&faults),
            opens: Arc::clone(&opens),
            fail_first,
        };
        let engine = AudioEngine::start(Box::new(source), Duration::from_millis(200)).unwrap();
        (engine, faults, opens)
    }

    fn wait_for_samples(e: &AudioEngine) {
        for _ in 0..200 {
            if e.shared.last_sample.load(Ordering::Relaxed) != NONE {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no samples arrived");
    }

    #[test]
    fn a_healthy_engine_maintains_to_nothing() {
        let (mut e, _faults, opens) = probe(0.3, 0);
        let end = Instant::now() + Duration::from_millis(1_600);
        while Instant::now() < end {
            assert_eq!(e.maintain(), None);
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(opens.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_idle_fault_reopens_and_the_totals_survive() {
        let (mut e, faults, _opens) = probe(0.3, 0);
        wait_for_samples(&e);
        faults.lock().unwrap()[0].report(FaultKind::DeviceLost);
        let event = e.maintain().expect("a reopen");
        assert!(matches!(event, MicEvent::Reopened { reason: ReopenReason::DeviceLost, .. }));
        let h = e.health();
        assert_eq!((h.stream_errors, h.reopens, h.last_fault), (1, 1, Some(FaultKind::DeviceLost)));
        assert_eq!(faults.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_paused_engine_never_reopens() {
        let (mut e, faults, opens) = probe(0.3, 0);
        wait_for_samples(&e);
        faults.lock().unwrap()[0].report(FaultKind::DeviceLost);
        e.pause().unwrap();
        let later = Millis(e.clock.now().0 + 60_000);
        assert_eq!(e.maintain_at(later, SystemTime::now() + Duration::from_secs(600)), None);
        assert_eq!(opens.load(Ordering::SeqCst), 1);
        assert_eq!(e.health().stream_errors, 1);
    }

    #[test]
    fn a_fault_mid_take_waits_for_the_end_then_reopens() {
        let (mut e, faults, _opens) = probe(0.3, 0);
        wait_for_samples(&e);
        e.begin(vec![]).unwrap();
        faults.lock().unwrap()[0].report(FaultKind::DeviceChanged);
        assert_eq!(e.maintain(), None);
        std::thread::sleep(Duration::from_millis(400));
        let done = e.end(Outcome::Process).unwrap();
        assert_eq!(done.fault, Some(FaultKind::DeviceChanged));
        assert_eq!(done.verdict, TakeVerdict::Ok);
        assert!(done.signal.live_samples > 0);
        assert!(matches!(
            e.maintain(),
            Some(MicEvent::Reopened { reason: ReopenReason::DeviceChanged, .. })
        ));
    }

    #[test]
    fn an_all_zero_take_is_judged_silent() {
        let (mut e, _faults, _opens) = probe(0.0, 0);
        wait_for_samples(&e);
        e.begin(vec![]).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let done = e.end(Outcome::Process).unwrap();
        assert_eq!(done.verdict, TakeVerdict::Silent);
        assert_eq!(e.health().silent_takes, 1);
    }

    #[test]
    fn a_stalled_stream_is_reopened_and_the_level_drops() {
        let faults: Faults = Arc::default();
        let source = Probe {
            inner: FakeSource { format: FMT, samples: vec![0.3; 1_024], repeat: false },
            faults: Arc::clone(&faults),
            opens: Arc::default(),
            fail_first: 0,
        };
        let policy = HealthPolicy { stall_after: Duration::from_millis(200), ..Default::default() };
        let mut e = AudioEngine::start_with(Box::new(source), Duration::from_millis(200), policy).unwrap();
        wait_for_samples(&e);
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(e.level(), 0.0);
        assert!(matches!(
            e.maintain(),
            Some(MicEvent::Reopened { reason: ReopenReason::Stalled, .. })
        ));
        assert_eq!(e.health().stalls, 1);
    }

    #[test]
    fn an_unavailable_engine_restores_on_the_retry_cadence() {
        let (mut e, _faults, opens) = probe(0.3, 1);
        assert!(!e.is_available());
        assert!(matches!(e.begin(vec![]), Err(EngineError::NoMicrophone(_))));
        // Too soon: nothing.
        assert_eq!(e.maintain(), None);
        assert_eq!(opens.load(Ordering::SeqCst), 1);
        let later = Millis(e.clock.now().0 + 1_500);
        assert!(matches!(
            e.maintain_at(later, SystemTime::now()),
            Some(MicEvent::Restored { .. })
        ));
        assert!(e.is_available());
        wait_for_samples(&e);
        e.begin(vec![]).unwrap();
        e.end(Outcome::Discard).unwrap();
    }

    #[test]
    fn deferred_events_queue_up_and_come_out_one_per_maintain() {
        let (mut e, faults, _opens) = probe(0.3, 1);
        // Restored, then (after a fault) Reopened: neither may overwrite the other.
        assert!(e.ensure_open().is_ok());
        wait_for_samples(&e);
        faults.lock().unwrap().last().unwrap().report(FaultKind::DeviceLost);
        assert!(e.ensure_open().is_ok());
        assert!(matches!(e.maintain(), Some(MicEvent::Restored { .. })));
        assert!(matches!(
            e.maintain(),
            Some(MicEvent::Reopened { reason: ReopenReason::DeviceLost, .. })
        ));
        assert_eq!(e.maintain(), None);
    }

    #[test]
    fn a_sleep_during_a_take_is_still_noticed_after_it() {
        let (mut e, _faults, opens) = probe(0.3, 0);
        wait_for_samples(&e);
        let base = SystemTime::now();
        assert_eq!(e.maintain_at(e.clock.now(), base), None);

        e.begin(vec![]).unwrap();
        assert_eq!(e.maintain_at(e.clock.now(), base + Duration::from_secs(600)), None);
        e.end(Outcome::Discard).unwrap();

        // Only one second of wall time has passed since the last check, but the machine
        // slept for ten minutes while the take was running.
        let event = e.maintain_at(e.clock.now(), base + Duration::from_secs(601));
        assert!(matches!(
            event,
            Some(MicEvent::Reopened { reason: ReopenReason::Resumed, .. })
        ), "got {event:?}");
        assert_eq!(opens.load(Ordering::SeqCst), 2);
        // Consumed: it does not fire twice.
        assert_eq!(e.maintain_at(e.clock.now(), base + Duration::from_secs(602)), None);
    }

    #[test]
    fn ensure_open_retries_at_once_and_reports_failure() {
        let (mut e, _faults, _opens) = probe(0.3, 2);
        assert!(matches!(e.ensure_open(), Err(EngineError::NoMicrophone(_))));
        assert!(e.ensure_open().is_ok());
        assert!(e.is_available());
        assert!(matches!(e.maintain(), Some(MicEvent::Restored { .. })));
    }
}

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

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use super::sink::{FrameSink, Outcome, SinkError};
use super::{CaptureSource, DeviceFormat, PreRoll, StreamHandle, ring};

/// How long the consumer thread sleeps when the ring is empty.
///
/// Short enough that it is a small fraction of the latency budget, long enough that an
/// idle engine is not a busy-wait. The ring absorbs jitter well beyond this.
const IDLE_POLL: Duration = Duration::from_millis(2);

/// How many samples the consumer moves out of the ring per iteration.
const DRAIN_CHUNK: usize = 4096;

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
}

/// Ring capacity in samples.
///
/// It only has to cover the consumer thread's scheduling jitter, and it costs one
/// allocation per device open. Two seconds at 48 kHz stereo is well under a megabyte.
const RING_CAPACITY: usize = 48_000 * 2 * 2;

/// Owns the capture source, the capture stream, and the single consumer thread.
#[derive(Debug)]
pub struct AudioEngine {
    tx: Sender<Command>,
    thread: Option<JoinHandle<()>>,
    /// The source is retained, not just the stream: [`AudioEngine::resume`] has to reopen
    /// the device after a pause, and doing that by rebuilding the whole engine would
    /// throw away the consumer thread, the pre-roll, and the level handle.
    source: Box<dyn CaptureSource>,
    /// `None` while paused. Dropping the handle closes the device.
    stream: Option<Box<dyn StreamHandle>>,
    format: DeviceFormat,
    level: Arc<AtomicU32>,
    recording: bool,
}

impl AudioEngine {
    /// Open the device and start the consumer thread.
    ///
    /// Invariant 2: this happens at application start, not on hotkey press. From this
    /// moment the pre-roll buffer is filling continuously.
    pub fn start(
        mut source: Box<dyn CaptureSource>,
        preroll_window: Duration,
    ) -> Result<Self, EngineError> {
        let (producer, consumer) = ring::ring(RING_CAPACITY);
        let opened = source.open(producer)?;
        let format = opened.format;

        let level = Arc::new(AtomicU32::new(0));
        let (tx, rx) = channel();

        let thread_level = Arc::clone(&level);
        let thread = std::thread::Builder::new()
            .name("capture-audio-consumer".into())
            .spawn(move || consumer_loop(consumer, rx, format, preroll_window, thread_level))
            .map_err(|e| EngineError::DeviceOpen(e.to_string()))?;

        Ok(Self {
            tx,
            thread: Some(thread),
            source,
            stream: Some(opened.handle),
            format,
            level,
            recording: false,
        })
    }

    #[must_use]
    pub fn format(&self) -> DeviceFormat {
        self.format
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
        if self.is_paused() {
            // There is no open microphone to record from. The PTT machine already refuses
            // the hotkey while paused; this is the engine refusing independently, so a
            // caller that skips the state machine cannot start a silent recording.
            return Err(EngineError::Paused);
        }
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
        replies.recv().map_err(|_| EngineError::ThreadGone)
    }

    #[must_use]
    pub fn is_recording(&self) -> bool {
        self.recording
    }

    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.stream.is_none()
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
    pub fn pause(&mut self) -> Result<(), EngineError> {
        if self.is_paused() {
            return Ok(());
        }
        // Order matters: close the device first so no further samples are produced, then
        // tell the consumer to drop what it still holds.
        self.stream = None;
        self.recording = false;
        self.tx.send(Command::Pause).map_err(|_| EngineError::ThreadGone)
    }

    /// Resume listening: reopen the device and start filling the pre-roll again.
    /// Performs [`crate::ptt::Action::OpenAudioStream`]. Idempotent.
    ///
    /// The device is re-queried rather than assumed: the default input may have changed
    /// while paused, so the format is read from the newly opened stream and the pre-roll
    /// is resized to match it.
    pub fn resume(&mut self) -> Result<(), EngineError> {
        if !self.is_paused() {
            return Ok(());
        }
        let (producer, consumer) = ring::ring(RING_CAPACITY);
        let opened = self.source.open(producer)?;
        self.format = opened.format;
        self.stream = Some(opened.handle);
        self.tx
            .send(Command::Rebind { consumer, format: self.format })
            .map_err(|_| EngineError::ThreadGone)
    }

    /// Stop the consumer thread and close the device. Idempotent.
    pub fn shutdown(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        // Dropping the stream handle closes the device.
        self.stream = None;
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

    fn finish(mut self, outcome: Outcome, dropped_now: u64) -> FinishedRecording {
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
        }
    }
}

fn consumer_loop(
    mut consumer: ring::Consumer,
    rx: Receiver<Command>,
    initial_format: DeviceFormat,
    preroll_window: Duration,
    level: Arc<AtomicU32>,
) {
    let mut format = initial_format;
    let mut preroll = PreRoll::for_format(format.sample_rate, format.channels, preroll_window);
    let mut scratch = vec![0.0f32; DRAIN_CHUNK];
    let mut active: Option<Active> = None;

    loop {
        // Drain the ring first, so that a Begin arriving now sees a pre-roll that is as
        // current as possible.
        let moved = drain(&mut consumer, &mut scratch, &mut preroll, &mut active, &level);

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
                let mut a =
                    Active { sinks, errors, samples: 0, dropped_before: consumer.dropped() };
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
                drain(&mut consumer, &mut scratch, &mut preroll, &mut active, &level);
                if let Some(a) = active.take() {
                    let _ = reply.send(a.finish(outcome, consumer.dropped()));
                }
            }
            Ok(Command::Pause) => {
                // A recording in flight when the microphone closes is discarded, never
                // half-processed: the audio stops mid-utterance and injecting a truncated
                // sentence is worse than injecting nothing.
                if let Some(a) = active.take() {
                    let _ = a.finish(Outcome::Discard, consumer.dropped());
                }
                level.store(0.0f32.to_bits(), Ordering::Relaxed);
                // Resuming must not be able to splice in audio from before the pause.
                preroll.clear();
            }
            Ok(Command::Rebind { consumer: next, format: next_format }) => {
                consumer = next;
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
                    let _ = a.finish(Outcome::Discard, consumer.dropped());
                }
                return;
            }
            Err(TryRecvError::Empty) => {
                if moved == 0 {
                    std::thread::sleep(IDLE_POLL);
                }
            }
            Err(TryRecvError::Disconnected) => {
                if let Some(a) = active.take() {
                    let _ = a.finish(Outcome::Discard, consumer.dropped());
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
    level: &AtomicU32,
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
        }
        level.store(rms(frames).to_bits(), Ordering::Relaxed);
        moved += n;
        if n < scratch.len() {
            return moved;
        }
    }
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
        })
    }
}

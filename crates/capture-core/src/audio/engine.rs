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
use super::{CaptureSource, DeviceFormat, PreRoll, StreamHandle, preroll, ring};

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
}

enum Command {
    Begin { sinks: Vec<Box<dyn FrameSink>> },
    End { outcome: Outcome, reply: Sender<FinishedRecording> },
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
    pub outcome: Outcome,
}

/// Owns the capture stream and the single consumer thread.
#[derive(Debug)]
pub struct AudioEngine {
    tx: Sender<Command>,
    thread: Option<JoinHandle<()>>,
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
        source: &mut dyn CaptureSource,
        preroll_window: Duration,
    ) -> Result<Self, EngineError> {
        // Size the ring generously: it only has to cover the consumer's scheduling
        // jitter, and its cost is one allocation at startup. Two seconds at 48 kHz
        // stereo is well under a megabyte.
        let (producer, consumer) = ring::ring(48_000 * 2 * 2);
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

    fn finish(mut self, outcome: Outcome) -> FinishedRecording {
        for sink in &mut self.sinks {
            if let Err(e) = sink.finish(outcome) {
                self.errors.push(e);
            }
        }
        FinishedRecording {
            sinks: self.sinks,
            errors: self.errors,
            samples: self.samples,
            outcome,
        }
    }
}

fn consumer_loop(
    mut consumer: ring::Consumer,
    rx: Receiver<Command>,
    format: DeviceFormat,
    preroll_window: Duration,
    level: Arc<AtomicU32>,
) {
    let mut preroll = PreRoll::for_format(format.sample_rate, format.channels, preroll_window);
    let mut scratch = vec![0.0f32; DRAIN_CHUNK];
    let mut active: Option<Active> = None;

    loop {
        // Drain the ring first, so that a Begin arriving now sees a pre-roll that is as
        // current as possible.
        let mut moved = 0usize;
        loop {
            let n = consumer.pop(&mut scratch);
            if n == 0 {
                break;
            }
            let frames = &scratch[..n];
            preroll.write(frames);
            if let Some(a) = active.as_mut() {
                a.feed(frames);
            }
            level.store(rms(frames).to_bits(), Ordering::Relaxed);
            moved += n;
            if n < scratch.len() {
                break;
            }
        }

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
                let mut a = Active { sinks, errors, samples: 0 };
                // The recording starts inside audio that already exists (§5.2).
                let pre = preroll.snapshot();
                if !pre.is_empty() {
                    a.feed(&pre);
                }
                active = Some(a);
            }
            Ok(Command::End { outcome, reply }) => {
                if let Some(a) = active.take() {
                    let _ = reply.send(a.finish(outcome));
                }
            }
            Ok(Command::Shutdown) => {
                // An in-flight recording at shutdown is discarded, never half-processed.
                if let Some(a) = active.take() {
                    let _ = a.finish(Outcome::Discard);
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
                    let _ = a.finish(Outcome::Discard);
                }
                return;
            }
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

#[allow(dead_code)]
fn _preroll_default_is_used() {
    let _ = preroll::DEFAULT_PREROLL;
}

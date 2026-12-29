//! The real capture device, via cpal.
//!
//! This is the first time charter invariant 1 meets an actual realtime callback. The
//! callback here does exactly two things: convert samples to `f32` through a fixed
//! stack buffer, and call [`ring::Producer::push`]. No `Mutex`, no `Vec`, no `reserve`,
//! no `format!`, no logging, no event emission — Whispr's `audio.rs:109` did the first
//! three and risked the buffer underruns that surface as garbled words the user blames on
//! transcription quality.
//!
//! ## Why the stream lives on its own thread
//!
//! `cpal::Stream` is not `Send`, and [`super::StreamHandle`] must be, because the engine
//! owning it can move between threads. So the stream is built and owned on a dedicated
//! thread that parks until told to close. That thread does no work — the audio callback
//! runs on cpal's own realtime thread regardless — it exists purely to give the
//! non-`Send` stream a fixed home.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use super::engine::EngineError;
use super::{CaptureSource, DeviceFormat, FaultKind, OpenStream, StreamFault, StreamHandle, ring};

/// Samples converted per iteration inside the audio callback.
///
/// A fixed stack array, so the conversion loop allocates nothing. cpal delivers buffers
/// well under this on every configuration seen so far; larger buffers simply loop.
const CONVERT_CHUNK: usize = 2048;

/// How long the caller waits for the device thread to report that the stream is playing.
const OPEN_DEADLINE: Duration = Duration::from_secs(5);

/// cpal's own limit on `build_input_stream`. Shorter than [`OPEN_DEADLINE`] so a slow
/// build normally fails with cpal's error before the caller gives up.
const BUILD_TIMEOUT: Duration = Duration::from_secs(2);

/// The system's default input device.
#[derive(Debug, Default)]
pub struct DefaultInputDevice {
    /// Requested pre-roll is not this type's business, but the device's chosen buffer
    /// size is: a smaller buffer means the pre-roll's leading edge is fresher.
    buffer_size: Option<u32>,
    /// A device thread whose open timed out and may still be blocked inside Windows.
    /// At most one: `open` refuses while it is unfinished.
    pending: Option<JoinHandle<()>>,
}

impl DefaultInputDevice {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask the device for a specific buffer size in frames.
    ///
    /// Advisory: cpal falls back to the device's default when the size is unsupported.
    #[must_use]
    pub fn with_buffer_size(mut self, frames: u32) -> Self {
        self.buffer_size = Some(frames);
        self
    }
}

impl Drop for DefaultInputDevice {
    fn drop(&mut self) {
        // Join only if it already finished. A thread still stuck in Windows must not
        // freeze shutdown; it sees the close flag whenever it comes back.
        if self.pending.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(t) = self.pending.take()
        {
            let _ = t.join();
        }
    }
}

#[derive(Debug)]
struct CpalStream {
    close: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StreamHandle for CpalStream {}

impl Drop for CpalStream {
    /// Joins the device thread, which can block while Windows stops the stream. The engine
    /// therefore drops retired handles on its reaper thread, never on the app loop.
    fn drop(&mut self) {
        self.close.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A thread that reported in time.
struct Started<T> {
    value: T,
    close: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

enum StartError {
    /// The thread could not be spawned.
    Spawn(std::io::Error),
    /// No report within the deadline. The close flag is already set; the caller keeps
    /// the handle so the thread can be joined once it comes back.
    TimedOut(JoinHandle<()>),
    /// The thread ended without reporting.
    Died,
}

/// Run `body` on a named thread and wait up to `deadline` for it to send one value.
///
/// `body` gets the close flag and the sender. If the deadline passes, the close flag is
/// set so the thread winds down as soon as it returns from whatever blocked it, and its
/// handle is given back rather than joined (joining would block as long as the thread).
fn start_with_deadline<T, F>(
    name: &str,
    deadline: Duration,
    body: F,
) -> Result<Started<T>, StartError>
where
    T: Send + 'static,
    F: FnOnce(&AtomicBool, &Sender<T>) + Send + 'static,
{
    let close = Arc::new(AtomicBool::new(false));
    let thread_close = Arc::clone(&close);
    let (tx, rx) = channel();
    let thread = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || body(&thread_close, &tx))
        .map_err(StartError::Spawn)?;
    match rx.recv_timeout(deadline) {
        Ok(value) => Ok(Started { value, close, thread }),
        Err(RecvTimeoutError::Timeout) => {
            close.store(true, Ordering::Relaxed);
            Err(StartError::TimedOut(thread))
        }
        Err(RecvTimeoutError::Disconnected) => {
            let _ = thread.join();
            Err(StartError::Died)
        }
    }
}

impl CaptureSource for DefaultInputDevice {
    fn open(&mut self, producer: ring::Producer) -> Result<OpenStream, EngineError> {
        if let Some(t) = self.pending.take() {
            if t.is_finished() {
                let _ = t.join();
            } else {
                self.pending = Some(t);
                return Err(EngineError::DeviceOpen(
                    "Windows is not responding to the microphone; restart Capture if this persists"
                        .into(),
                ));
            }
        }

        let buffer_size = self.buffer_size;
        let fault = StreamFault::new();
        let thread_fault = fault.clone();

        // Every cpal call happens on the device thread: any of them can block inside
        // Windows (device activation has no timeout of its own), and the caller must not.
        let started = start_with_deadline::<Result<(DeviceFormat, Option<String>), EngineError>, _>(
            "capture-audio-device",
            OPEN_DEADLINE,
            move |close, ready| {
                let (stream, format, name) = match open_on_thread(buffer_size, producer, thread_fault) {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                if ready.send(Ok((format, name))).is_err() {
                    return;
                }
                // Hold the non-Send stream here until the handle is dropped.
                while !close.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                drop(stream);
            },
        );

        match started {
            Ok(Started { value: Ok((format, device)), close, thread }) => Ok(OpenStream {
                format,
                handle: Box::new(CpalStream { close, thread: Some(thread) }),
                fault,
                device,
            }),
            Ok(Started { value: Err(e), thread, .. }) => {
                let _ = thread.join();
                Err(e)
            }
            Err(StartError::Spawn(e)) => Err(EngineError::DeviceOpen(e.to_string())),
            Err(StartError::TimedOut(thread)) => {
                self.pending = Some(thread);
                Err(EngineError::DeviceOpen("timed out opening the microphone".into()))
            }
            Err(StartError::Died) => Err(EngineError::DeviceOpen("device thread died".into())),
        }
    }
}

/// Everything that talks to cpal, in order. Runs on the device thread.
fn open_on_thread(
    buffer_size: Option<u32>,
    producer: ring::Producer,
    fault: StreamFault,
) -> Result<(cpal::Stream, DeviceFormat, Option<String>), EngineError> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| EngineError::DeviceOpen("no default input device".into()))?;
    let name = device.description().ok().map(|d| d.name().to_string());

    let supported = device
        .default_input_config()
        .map_err(|e| EngineError::DeviceOpen(format!("default_input_config: {e}")))?;

    // The device's own rate and channel count, not an assumed one. Everything
    // downstream — pre-roll capacity, and the resampler from Phase 2 — is sized from
    // this. Assuming 16 kHz mono when the device is 48 kHz stereo gives a pre-roll six
    // times shorter than configured (§5.2).
    let format = DeviceFormat::new(supported.sample_rate(), supported.channels());
    let sample_format = supported.sample_format();
    let mut config: cpal::StreamConfig = supported.into();
    if let Some(frames) = buffer_size {
        config.buffer_size = cpal::BufferSize::Fixed(frames);
    }

    let stream = build_stream(&device, config, sample_format, producer, fault)?;
    stream
        .play()
        .map_err(|e| EngineError::DeviceOpen(format!("play: {e}")))?;
    Ok((stream, format, name))
}

/// Map a cpal error kind to a fault. `None` means ignore it.
///
/// Called from cpal's thread: a plain `match`, nothing else.
fn fault_for(kind: cpal::ErrorKind) -> Option<FaultKind> {
    match kind {
        cpal::ErrorKind::DeviceChanged => Some(FaultKind::DeviceChanged),
        cpal::ErrorKind::DeviceNotAvailable => Some(FaultKind::DeviceLost),
        cpal::ErrorKind::StreamInvalidated => Some(FaultKind::StreamInvalidated),
        // Audio still flows; only scheduling priority was refused.
        cpal::ErrorKind::RealtimeDenied => None,
        // Overruns drop samples but the stream keeps running; real loss shows up as a Starved take.
        cpal::ErrorKind::Xrun => None,
        // `ErrorKind` is non_exhaustive.
        _ => Some(FaultKind::Other),
    }
}

fn build_stream(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    sample_format: cpal::SampleFormat,
    producer: ring::Producer,
    fault: StreamFault,
) -> Result<cpal::Stream, EngineError> {
    // Errors on the audio thread go into the stream's fault mailbox (atomics only), and
    // the engine reads it. No formatting, no logging: invariant 1 has no exception for
    // error paths. Dropping cpal's `Error` frees its message string, which is the one
    // deallocation here; it happens only on an error path, never per audio buffer.
    let on_error = move |e: cpal::Error| {
        if let Some(kind) = fault_for(e.kind()) {
            fault.report(kind);
        }
    };

    macro_rules! stream_for {
        ($sample:ty) => {{
            let mut producer = producer;
            device.build_input_stream(
                config.clone(),
                move |data: &[$sample], _: &cpal::InputCallbackInfo| {
                    push_converted(&mut producer, data);
                },
                on_error,
                Some(BUILD_TIMEOUT),
            )
        }};
    }

    let stream = match sample_format {
        cpal::SampleFormat::F32 => stream_for!(f32),
        cpal::SampleFormat::I16 => stream_for!(i16),
        cpal::SampleFormat::U16 => stream_for!(u16),
        cpal::SampleFormat::I8 => stream_for!(i8),
        cpal::SampleFormat::I32 => stream_for!(i32),
        cpal::SampleFormat::F64 => stream_for!(f64),
        other => {
            return Err(EngineError::DeviceOpen(format!(
                "unsupported sample format {other:?}"
            )));
        }
    };

    stream.map_err(|e| EngineError::DeviceOpen(format!("build_input_stream: {e}")))
}

/// Convert and forward one callback's worth of samples.
///
/// **This runs on the realtime audio thread.** It allocates nothing, takes no lock, and
/// performs no I/O. The only capability in scope is `producer.push` — invariant 1 enforced
/// by there being nothing else to reach for.
#[inline]
fn push_converted<S: cpal::Sample + cpal::SizedSample>(
    producer: &mut ring::Producer,
    data: &[S],
) where
    f32: cpal::FromSample<S>,
{
    let mut scratch = [0.0f32; CONVERT_CHUNK];
    for chunk in data.chunks(CONVERT_CHUNK) {
        for (slot, sample) in scratch.iter_mut().zip(chunk) {
            *slot = sample.to_sample::<f32>();
        }
        producer.push(&scratch[..chunk.len()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quick_body_reports_and_is_joinable() {
        let started = start_with_deadline("t-quick", Duration::from_secs(2), |close, tx| {
            let _ = tx.send(7u32);
            while !close.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let Ok(started) = started else { panic!("should have reported") };
        assert_eq!(started.value, 7);
        started.close.store(true, Ordering::Relaxed);
        started.thread.join().unwrap();
    }

    #[test]
    fn a_slow_body_times_out_sets_close_and_can_be_joined_later() {
        let (seen_close_tx, seen_close_rx) = channel();
        let started = start_with_deadline("t-slow", Duration::from_millis(50), move |close, tx| {
            std::thread::sleep(Duration::from_millis(300));
            // Reports too late: nobody is listening, and that must not panic.
            let _ = tx.send(1u32);
            let _ = seen_close_tx.send(close.load(Ordering::Relaxed));
        });
        let Err(StartError::TimedOut(handle)) = started else { panic!("expected timeout") };
        assert!(!handle.is_finished(), "the body is still sleeping");
        assert_eq!(seen_close_rx.recv_timeout(Duration::from_secs(2)), Ok(true));
        handle.join().unwrap();
    }

    #[test]
    fn a_body_that_ends_silently_is_reported_as_died() {
        let started = start_with_deadline::<u32, _>("t-died", Duration::from_secs(2), |_, _| {});
        assert!(matches!(started, Err(StartError::Died)));
    }

    #[test]
    fn error_kinds_map_to_faults() {
        assert_eq!(fault_for(cpal::ErrorKind::DeviceChanged), Some(FaultKind::DeviceChanged));
        assert_eq!(fault_for(cpal::ErrorKind::DeviceNotAvailable), Some(FaultKind::DeviceLost));
        assert_eq!(
            fault_for(cpal::ErrorKind::StreamInvalidated),
            Some(FaultKind::StreamInvalidated)
        );
        assert_eq!(fault_for(cpal::ErrorKind::RealtimeDenied), None);
        assert_eq!(fault_for(cpal::ErrorKind::Xrun), None);
    }
}

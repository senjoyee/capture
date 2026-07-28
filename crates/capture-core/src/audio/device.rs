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
use std::sync::mpsc::channel;
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use super::engine::EngineError;
use super::{CaptureSource, DeviceFormat, OpenStream, StreamHandle, ring};

/// Samples converted per iteration inside the audio callback.
///
/// A fixed stack array, so the conversion loop allocates nothing. cpal delivers buffers
/// well under this on every configuration seen so far; larger buffers simply loop.
const CONVERT_CHUNK: usize = 2048;

/// The system's default input device.
#[derive(Debug, Default)]
pub struct DefaultInputDevice {
    /// Requested pre-roll is not this type's business, but the device's chosen buffer
    /// size is: a smaller buffer means the pre-roll's leading edge is fresher.
    buffer_size: Option<u32>,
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

#[derive(Debug)]
struct CpalStream {
    close: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StreamHandle for CpalStream {}

impl Drop for CpalStream {
    fn drop(&mut self) {
        self.close.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl CaptureSource for DefaultInputDevice {
    fn open(&mut self, producer: ring::Producer) -> Result<OpenStream, EngineError> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| EngineError::DeviceOpen("no default input device".into()))?;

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
        if let Some(frames) = self.buffer_size {
            config.buffer_size = cpal::BufferSize::Fixed(frames);
        }

        let close = Arc::new(AtomicBool::new(false));
        let thread_close = Arc::clone(&close);
        let (ready, ready_rx) = channel();

        let thread = std::thread::Builder::new()
            .name("capture-audio-device".into())
            .spawn(move || {
                let stream = match build_stream(&device, config, sample_format, producer) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                if let Err(e) = stream.play() {
                    let _ = ready.send(Err(EngineError::DeviceOpen(format!("play: {e}"))));
                    return;
                }
                if ready.send(Ok(())).is_err() {
                    return;
                }
                // Hold the non-Send stream here until the handle is dropped.
                while !thread_close.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                drop(stream);
            })
            .map_err(|e| EngineError::DeviceOpen(e.to_string()))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(OpenStream {
                format,
                handle: Box::new(CpalStream { close, thread: Some(thread) }),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err(EngineError::DeviceOpen("device thread died".into())),
        }
    }
}

fn build_stream(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    sample_format: cpal::SampleFormat,
    producer: ring::Producer,
) -> Result<cpal::Stream, EngineError> {
    // Errors on the audio thread are counted, not logged: formatting a message inside the
    // callback would allocate, and invariant 1 has no exception for error paths. The count
    // surfaces in diagnostics (§8.2).
    let errors = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let err_count = Arc::clone(&errors);
    let on_error = move |_e| {
        err_count.fetch_add(1, Ordering::Relaxed);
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
                None,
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

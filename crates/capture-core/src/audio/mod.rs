//! Audio capture: ring buffer, pre-roll, and the consumer thread that feeds sinks.
//!
//! The shape, and the reasons for it:
//!
//! ```text
//!   device callback ──push──▶ [ lock-free SPSC ring ] ──pop──▶ consumer thread
//!   (invariant 1:                                                 │
//!    push and nothing else)                                       ├─▶ pre-roll (§5.2)
//!                                                                 ├─▶ sink: 16 kHz mono
//!                                                                 └─▶ sink: spool     (Phase 5)
//! ```
//!
//! Sinks convert as frames arrive, not after the key is released: [`sink::MonoAudio`]
//! resamples each batch a few milliseconds after the microphone produced it, so the work
//! is finished before G1's clock starts.
//!
//! One consumer thread exists for the lifetime of the engine. **No thread or task is
//! spawned per recording**, which is how §4.4 — Whispr leaking a 15 Hz emitter on every
//! single recording, forever — is made structurally impossible rather than merely
//! cancelled correctly.

pub mod device;
pub mod engine;
pub mod health;
pub mod preroll;
pub mod resample;
pub mod ring;
pub mod sink;
pub mod wav;

pub use device::DefaultInputDevice;
pub use engine::{AudioEngine, EngineError, FinishedRecording, MicEvent};
pub use health::{
    Decision, FaultKind, HealthPolicy, MicHealth, ReopenReason, SilenceTracker, Snapshot,
    StreamFault, TakeSignal, TakeVerdict, TakeWarning, classify_take, decide,
};
pub use preroll::{DEFAULT_PREROLL, PreRoll};
pub use resample::{Resampler, TARGET_RATE};
pub use sink::{FrameSink, MonoAudio, Outcome, SinkError};

/// The format the device actually opened with.
///
/// Read from the opened stream, never assumed. Pre-roll capacity and, from Phase 2, the
/// resampler both derive from this — assuming 16 kHz mono when the device is 48 kHz
/// stereo gives a pre-roll six times shorter than configured, which presents as the
/// first-syllable clipping G1 forbids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

impl DeviceFormat {
    #[must_use]
    pub fn new(sample_rate: u32, channels: u16) -> Self {
        Self { sample_rate, channels }
    }

    /// Samples per second across all channels.
    #[must_use]
    pub fn samples_per_second(&self) -> usize {
        self.sample_rate as usize * self.channels.max(1) as usize
    }
}

/// An opened capture stream.
///
/// Dropping the handle closes the device. The engine holds it for its whole lifetime
/// (invariant 2: the stream is open before the hotkey is pressed, not on press) and
/// drops it on pause (§7.8).
#[derive(Debug)]
pub struct OpenStream {
    pub format: DeviceFormat,
    pub handle: Box<dyn StreamHandle>,
    /// Where this stream's error callback reports faults. Fresh for every open.
    pub fault: StreamFault,
    /// The device's name, if the source knows it.
    pub device: Option<String>,
}

/// Keeps a device stream alive. Closing is by drop.
pub trait StreamHandle: Send + std::fmt::Debug {}

/// Something that can open a capture stream and feed a [`ring::Producer`].
///
/// A trait so that Phase 0's tests drive a deterministic fake and never open a real
/// device: the leak and ordering tests must not depend on there being a microphone, and
/// cpal must not appear anywhere in the Phase 0 test path.
/// `Send` because the engine may be moved between threads; `Debug` so the engine that
/// owns it can derive it.
pub trait CaptureSource: Send + std::fmt::Debug {
    fn open(&mut self, producer: ring::Producer) -> Result<OpenStream, EngineError>;
}

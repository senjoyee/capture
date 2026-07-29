//! Downmix and resample to 16 kHz mono, on the consumer thread.
//!
//! §4.1: speech recognition wants 16 kHz mono, which is roughly 6× smaller than a typical
//! 48 kHz stereo default before any compression — and the machine this was first run on
//! opens at 48 kHz with *four* channels, so the real factor there is 12×. Whispr encoded
//! and uploaded the device's native format, making its upload payload that much larger on
//! the latency path.
//!
//! Charter invariant 1 puts this work on the consumer thread, never in the capture
//! callback.
//!
//! ## Why this is hand-written rather than a resampler crate
//!
//! `rubato` is the established Rust resampler and was the intended dependency. Its 4.0
//! release restructured the API around a second crate (`audioadapter`) and replaced the
//! fixed-chunk types this code would have used. Against that, the requirement here is
//! unusually narrow: one fixed output rate, one output channel, mono speech, and an input
//! that is nearly always 48 kHz or 44.1 kHz.
//!
//! So this implements the two stages that matter, both of them testable:
//!
//! 1. **Anti-aliasing.** A windowed-sinc FIR low-pass at [`CUTOFF_HZ`], applied at the
//!    input rate. Skipping this is the classic mistake: decimating without it folds
//!    everything above 8 kHz back down into the speech band, and the damage shows up as
//!    transcription errors that look like a bad model rather than bad audio.
//! 2. **Rate conversion.** Linear interpolation at the resulting sample positions. Linear
//!    interpolation is only defensible *because* stage 1 already removed the energy near
//!    Nyquist; on a raw signal it would be poor.
//!
//! This is good enough for Phase 1 and is deliberately not claimed to be more than that.
//! §9.1's Phase 2 measurement — real accuracy on the user's own vocabulary — is what
//! decides whether it needs replacing with a polyphase implementation or a crate.

use super::DeviceFormat;

/// What speech recognition wants.
pub const TARGET_RATE: u32 = 16_000;

/// Low-pass cutoff.
///
/// Below the 8 kHz Nyquist of the 16 kHz output, leaving a transition band so the filter
/// has somewhere to roll off. Speech energy that matters for recognition sits well below
/// this.
const CUTOFF_HZ: f64 = 7_600.0;

/// FIR length. Odd, so the filter has an exact centre tap and linear phase.
///
/// 63 taps is a few million multiply-accumulates per second at 48 kHz — irrelevant next to
/// the rest of the pipeline, and enough stopband attenuation for this job.
const TAPS: usize = 63;

/// The format [`Resampler`] emits.
#[must_use]
pub fn output_format() -> DeviceFormat {
    DeviceFormat::new(TARGET_RATE, 1)
}

/// Interleaved multi-channel at the device rate in, mono 16 kHz out.
///
/// Stateful across calls: the filter's delay line and the fractional read position both
/// carry over, so a stream split into arbitrary chunks produces the same output as one
/// long call. That property is asserted in the tests, because getting it wrong produces a
/// click at every buffer boundary — audible, and bad for recognition.
#[derive(Debug)]
pub struct Resampler {
    channels: usize,
    /// Input samples consumed per output sample.
    step: f64,
    /// Read position within the current filtered chunk; may be negative, meaning the
    /// position falls between the previous chunk's last sample and this one's first.
    pos: f64,
    /// Last filtered sample of the previous chunk, for interpolation continuity.
    last: f32,
    filter: Fir,
    /// Scratch for the filtered mono signal. A member so `process` allocates nothing
    /// after the first few calls.
    filtered: Vec<f32>,
    /// Samples of an incomplete frame left over from the previous call, fewer than
    /// `channels` of them.
    ///
    /// Without this, a call ending mid-frame drops the partial frame *and* shifts every
    /// subsequent frame's channel alignment, so the downmix starts averaging across
    /// adjacent frames. It is not a corner case once resampling runs per batch:
    /// [`super::ring::Consumer::pop`] is sample-granular and lands on a frame boundary
    /// only by chance — on a 4-channel device, three calls in four end mid-frame.
    partial: Vec<f32>,
}

impl Resampler {
    #[must_use]
    pub fn new(input: DeviceFormat) -> Self {
        let channels = input.channels.max(1) as usize;
        let input_rate = f64::from(input.sample_rate.max(1));
        Self {
            channels,
            step: input_rate / f64::from(TARGET_RATE),
            pos: 0.0,
            last: 0.0,
            filter: Fir::low_pass(CUTOFF_HZ, input_rate),
            filtered: Vec::new(),
            partial: Vec::with_capacity(channels),
        }
    }

    /// Whether any conversion is actually needed.
    #[must_use]
    pub fn is_passthrough(&self) -> bool {
        self.channels == 1 && (self.step - 1.0).abs() < f64::EPSILON
    }

    /// Convert `interleaved` and append the result to `out`.
    ///
    /// `interleaved` may end mid-frame; the leftover samples are held and prepended to the
    /// next call, so splitting a stream at arbitrary points gives the same output as one
    /// long call. The tests assert that against chunk sizes coprime with the channel count.
    pub fn process(&mut self, interleaved: &[f32], out: &mut Vec<f32>) {
        self.filtered.clear();

        // Downmix first, then filter once. Filtering each channel separately and averaging
        // afterwards would cost N times as much for an identical result, the filter being
        // linear.
        let mut input = interleaved;

        // Finish the frame the previous call left hanging, if any.
        if !self.partial.is_empty() {
            let need = self.channels - self.partial.len();
            let take = need.min(input.len());
            let mut partial = std::mem::take(&mut self.partial);
            partial.extend_from_slice(&input[..take]);
            input = &input[take..];

            if partial.len() == self.channels {
                let mono = partial.iter().sum::<f32>() / self.channels as f32;
                self.filtered.push(self.filter.step(mono));
                partial.clear();
            }
            // Still short of a whole frame means `input` is now empty; keep waiting.
            self.partial = partial;
        }

        let frames = input.chunks_exact(self.channels);
        self.partial.extend_from_slice(frames.remainder());
        for frame in frames {
            let mono = frame.iter().sum::<f32>() / self.channels as f32;
            self.filtered.push(self.filter.step(mono));
        }

        let n = self.filtered.len() as f64;
        while self.pos < n {
            let base = self.pos.floor();
            let frac = (self.pos - base) as f32;
            let i = base as isize;

            // i == -1 means "between the previous chunk and this one". It cannot be less:
            // pos is reduced by exactly the chunk length below, and the loop leaves it no
            // lower than -1.
            debug_assert!(i >= -1, "interpolation reached further back than one sample");
            let a = if i < 0 { self.last } else { self.filtered[i as usize] };
            let next = (i + 1) as usize;
            let Some(&b) = self.filtered.get(next) else {
                break; // the sample we would interpolate towards is in the next chunk
            };

            out.push(a + (b - a) * frac);
            self.pos += self.step;
        }

        if let Some(&last) = self.filtered.last() {
            self.last = last;
        }
        self.pos -= n;
    }
}

/// A fixed windowed-sinc FIR, applied sample by sample over a circular delay line.
#[derive(Debug)]
struct Fir {
    taps: [f32; TAPS],
    delay: [f32; TAPS],
    next: usize,
}

impl Fir {
    /// Design a low-pass at `cutoff_hz` for a signal sampled at `rate_hz`.
    fn low_pass(cutoff_hz: f64, rate_hz: f64) -> Self {
        let mut taps = [0.0f32; TAPS];

        // Normalised cutoff, capped just under Nyquist so an input rate already at or
        // below the target does not ask for a filter that cannot exist.
        let fc = (cutoff_hz / rate_hz).min(0.499);
        let centre = (TAPS - 1) as f64 / 2.0;
        let mut sum = 0.0f64;

        for (i, tap) in taps.iter_mut().enumerate() {
            let x = i as f64 - centre;
            // Ideal low-pass impulse response.
            let sinc = if x.abs() < 1e-9 {
                2.0 * fc
            } else {
                (2.0 * std::f64::consts::PI * fc * x).sin() / (std::f64::consts::PI * x)
            };
            // Hamming window, to trade a little transition width for far better stopband
            // attenuation than the rectangular truncation would give.
            let w = 0.54
                - 0.46 * (2.0 * std::f64::consts::PI * i as f64 / (TAPS - 1) as f64).cos();
            let v = sinc * w;
            sum += v;
            *tap = v as f32;
        }

        // Normalise to unit DC gain, so the filter does not change the signal's level.
        for tap in &mut taps {
            *tap = (f64::from(*tap) / sum) as f32;
        }

        Self { taps, delay: [0.0; TAPS], next: 0 }
    }

    #[inline]
    fn step(&mut self, x: f32) -> f32 {
        self.delay[self.next] = x;
        self.next = (self.next + 1) % TAPS;

        let mut acc = 0.0f32;
        let mut idx = self.next;
        // delay[next] is the oldest sample, so walking forward pairs it with taps[last].
        for tap in self.taps.iter().rev() {
            acc += self.delay[idx] * tap;
            idx = (idx + 1) % TAPS;
        }
        acc
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn tone(freq: f64, rate: u32, channels: u16, frames: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * channels as usize);
        for i in 0..frames {
            let v = ((TAU as f64) * freq * i as f64 / f64::from(rate)).sin() as f32;
            for _ in 0..channels {
                out.push(v);
            }
        }
        out
    }

    fn rms(x: &[f32]) -> f32 {
        if x.is_empty() {
            return 0.0;
        }
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// Skip the filter's start-up transient, which is not steady-state behaviour.
    fn steady(x: &[f32]) -> &[f32] {
        if x.len() > TAPS { &x[TAPS..] } else { x }
    }

    #[test]
    fn speech_band_audio_passes_through_at_its_original_level() {
        let input = tone(1_000.0, 48_000, 1, 48_000);
        let mut r = Resampler::new(DeviceFormat::new(48_000, 1));
        let mut out = Vec::new();
        r.process(&input, &mut out);

        let level = rms(steady(&out));
        assert!(
            (level - 0.707).abs() < 0.05,
            "a 1 kHz tone must survive at roughly its RMS of 0.707, got {level}"
        );
    }

    #[test]
    fn frequencies_above_nyquist_are_rejected_rather_than_folded_back() {
        // The test this module exists for. A 12 kHz tone decimated 3:1 without
        // anti-aliasing does not disappear — it reappears at 4 kHz, right in the middle of
        // the speech band, as energy that was never spoken.
        let input = tone(12_000.0, 48_000, 1, 48_000);
        let mut r = Resampler::new(DeviceFormat::new(48_000, 1));
        let mut out = Vec::new();
        r.process(&input, &mut out);

        let level = rms(steady(&out));
        assert!(
            level < 0.02,
            "a 12 kHz tone must be attenuated, not aliased down into speech; got {level}"
        );
    }

    #[test]
    fn output_rate_is_correct() {
        let input = tone(440.0, 48_000, 2, 48_000); // one second, stereo
        let mut r = Resampler::new(DeviceFormat::new(48_000, 2));
        let mut out = Vec::new();
        r.process(&input, &mut out);

        let expected = TARGET_RATE as usize;
        let drift = (out.len() as isize - expected as isize).abs();
        assert!(drift <= 2, "one second in must be ~16,000 samples out, got {}", out.len());
    }

    #[test]
    fn handles_a_four_channel_microphone_array() {
        // Not hypothetical: the first real device this was run against opened at 48 kHz
        // with four channels. A downmix written for stereo would be wrong here.
        let input = tone(1_000.0, 48_000, 4, 48_000);
        let mut r = Resampler::new(DeviceFormat::new(48_000, 4));
        let mut out = Vec::new();
        r.process(&input, &mut out);

        assert!((out.len() as isize - TARGET_RATE as isize).abs() <= 2);
        assert!((rms(steady(&out)) - 0.707).abs() < 0.05);
    }

    #[test]
    fn chunking_the_input_does_not_change_the_output() {
        // State has to carry across calls. Get this wrong and there is a click at every
        // buffer boundary — audible, and bad for recognition.
        //
        // The chunk sizes below are chosen **coprime with the channel counts**, so that
        // most calls end mid-frame. An earlier version of this test used `chunks(2 * 511)`
        // against two channels and described it as "not a multiple of the frame size in
        // general" — 1022 is always even, so every call was frame-aligned and the property
        // that actually matters was never exercised. It passed against code that silently
        // discarded partial frames.
        //
        // This is not hypothetical once resampling moves onto the consumer thread: chunk
        // boundaries then come from `ring::Consumer::pop`, which is sample-granular and
        // has no reason to land on a frame boundary.
        for channels in [1u16, 2, 4] {
            let format = DeviceFormat::new(48_000, channels);
            let input = tone(1_000.0, 48_000, channels, 24_000);

            let mut whole = Vec::new();
            Resampler::new(format).process(&input, &mut whole);

            for size in [7usize, 13, 997] {
                let mut chunked = Vec::new();
                let mut r = Resampler::new(format);
                for chunk in input.chunks(size) {
                    r.process(chunk, &mut chunked);
                }

                assert_eq!(
                    whole.len(),
                    chunked.len(),
                    "{channels}ch in chunks of {size}: sample count changed"
                );
                for (i, (a, b)) in whole.iter().zip(&chunked).enumerate() {
                    assert!(
                        (a - b).abs() < 1e-6,
                        "{channels}ch in chunks of {size}: sample {i} differs: {a} vs {b}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_44_1_khz_device_resamples_at_a_non_integer_ratio() {
        // 44,100 / 16,000 is 2.75625 — the case an integer-decimation shortcut would break.
        let input = tone(1_000.0, 44_100, 2, 44_100);
        let mut r = Resampler::new(DeviceFormat::new(44_100, 2));
        let mut out = Vec::new();
        r.process(&input, &mut out);

        assert!(
            (out.len() as isize - TARGET_RATE as isize).abs() <= 2,
            "one second in must be ~16,000 samples out, got {}",
            out.len()
        );
        assert!((rms(steady(&out)) - 0.707).abs() < 0.05);
    }

    #[test]
    fn a_device_already_at_the_target_format_is_a_passthrough() {
        let r = Resampler::new(DeviceFormat::new(16_000, 1));
        assert!(r.is_passthrough());
        assert!(!Resampler::new(DeviceFormat::new(48_000, 1)).is_passthrough());
        assert!(!Resampler::new(DeviceFormat::new(16_000, 2)).is_passthrough());
    }

    #[test]
    fn silence_in_is_silence_out() {
        let mut r = Resampler::new(DeviceFormat::new(48_000, 2));
        let mut out = Vec::new();
        r.process(&vec![0.0; 4_800], &mut out);
        assert!(out.iter().all(|s| s.abs() < 1e-9));
    }

    #[test]
    fn empty_input_produces_no_output_and_does_not_panic() {
        let mut r = Resampler::new(DeviceFormat::new(48_000, 2));
        let mut out = Vec::new();
        r.process(&[], &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn the_filter_has_unit_gain_at_dc() {
        // A normalisation slip here would quietly change every dictation's level.
        let mut fir = Fir::low_pass(CUTOFF_HZ, 48_000.0);
        let mut last = 0.0;
        for _ in 0..(TAPS * 2) {
            last = fir.step(1.0);
        }
        assert!((last - 1.0).abs() < 1e-5, "DC gain must be 1.0, got {last}");
    }
}

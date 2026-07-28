//! Minimal WAV encoding for 16 kHz mono PCM.
//!
//! §4.1: Whispr encoded 16-bit WAV at the device's native rate and channel count, so a
//! typical 48 kHz stereo default produced ~192 KB/s of upload payload on the latency
//! path. Everything here is already downmixed and resampled by
//! [`super::resample::Resampler`], so this only has to serialise it.
//!
//! Hand-written rather than a crate: a PCM WAV header is 44 bytes of well-specified
//! layout, and this needs exactly one format.

use super::DeviceFormat;

/// Bits per sample. 16-bit PCM is what every transcription API accepts and is half the
/// size of 32-bit float for no meaningful loss on speech.
const BITS: u16 = 16;

/// Encode `samples` as a 16-bit PCM WAV file.
///
/// Samples outside -1.0..=1.0 are clamped rather than allowed to wrap, since wrapping
/// turns a loud syllable into white noise.
#[must_use]
pub fn encode_pcm16(samples: &[f32], format: DeviceFormat) -> Vec<u8> {
    let channels = format.channels.max(1);
    let rate = format.sample_rate;
    let block_align = channels * BITS / 8;
    let byte_rate = rate * u32::from(block_align);
    let data_len = samples.len() * 2;

    let mut out = Vec::with_capacity(44 + data_len);

    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");

    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&BITS.to_le_bytes());

    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt() -> DeviceFormat {
        DeviceFormat::new(16_000, 1)
    }

    #[test]
    fn the_header_is_the_expected_size_and_shape() {
        let wav = encode_pcm16(&[0.0; 100], fmt());
        assert_eq!(wav.len(), 44 + 200);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");
    }

    #[test]
    fn declared_sizes_match_the_actual_payload() {
        let wav = encode_pcm16(&[0.0; 50], fmt());
        let riff_size = u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize;
        let data_size = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(riff_size, wav.len() - 8, "RIFF size counts everything after itself");
        assert_eq!(data_size, 100);
    }

    #[test]
    fn the_format_chunk_describes_16k_mono_pcm() {
        let wav = encode_pcm16(&[0.0; 10], fmt());
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1, "PCM");
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1, "mono");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16, "bits");
        // byte rate = rate * channels * bytes-per-sample
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 32_000);
    }

    #[test]
    fn samples_round_trip_through_the_conversion() {
        let wav = encode_pcm16(&[0.0, 0.5, -0.5], fmt());
        let s0 = i16::from_le_bytes(wav[44..46].try_into().unwrap());
        let s1 = i16::from_le_bytes(wav[46..48].try_into().unwrap());
        let s2 = i16::from_le_bytes(wav[48..50].try_into().unwrap());
        assert_eq!(s0, 0);
        assert!((s1 - 16_383).abs() <= 1, "0.5 should be about half of i16::MAX, got {s1}");
        assert!((s2 + 16_383).abs() <= 1);
    }

    #[test]
    fn out_of_range_samples_clamp_rather_than_wrap() {
        // Wrapping would turn a loud syllable into white noise, which is far worse than
        // clipping it.
        let wav = encode_pcm16(&[2.0, -2.0], fmt());
        assert_eq!(i16::from_le_bytes(wav[44..46].try_into().unwrap()), i16::MAX);
        assert_eq!(i16::from_le_bytes(wav[46..48].try_into().unwrap()), -i16::MAX);
    }

    #[test]
    fn an_empty_recording_still_produces_a_valid_header() {
        let wav = encode_pcm16(&[], fmt());
        assert_eq!(wav.len(), 44);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 0);
    }
}

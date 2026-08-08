//! Speech to text, behind a trait.
//!
//! §7.5 makes STT swappable so that local and cloud are both first-class and the pipeline
//! is testable with fakes. Model identifiers, endpoints and prices live in exactly one
//! place — [`models`] — and nothing outside it may branch on a model id (invariant 7).
//!
//! ## Phase 1 is batch, not streaming
//!
//! `PRODUCT.md` §7.5 specifies an async `StreamingTranscriber` yielding `Partial` then
//! `Final`. That is Phase 2's shape, and it is what G1's budget actually depends on: §5.1
//! transcribes while the user is still speaking, so only the tail remains on release.
//!
//! Phase 1 deliberately implements the simpler [`Transcriber`] — blocking, whole-recording
//! — because Phase 1's exit criterion is G2 (text reaches the right window or does not
//! land at all), not G1. Introducing an async runtime for one HTTP POST would be
//! premature, and the decision of which runtime belongs with the streaming work that
//! actually needs it.
//!
//! The two traits are expected to coexist: retry from the spool (§5.5) explicitly "may use
//! either the streaming or a batch transcription path", so [`Transcriber`] does not become
//! dead code when Phase 2 lands.

pub mod models;

#[cfg(feature = "cloud-stt")]
mod azure;
#[cfg(feature = "cloud-stt")]
mod openai;
#[cfg(feature = "cloud-stt")]
pub(crate) mod wire;

#[cfg(feature = "cloud-stt")]
pub use azure::AzureTranscriber;
#[cfg(feature = "cloud-stt")]
pub use openai::OpenAiTranscriber;

pub use models::{
    AZURE_AUDIO_DEPLOYMENTS, AZURE_CHAT_DEPLOYMENTS, AZURE_ENDPOINT, AZURE_FOUNDRY_ENDPOINT,
    AZURE_FOUNDRY_OPENAI_V1, AzureChatDeployment, AzureDeployment, ChatRoute, LatencyClass,
    ParamStyle, SttModel, Streaming, TranscriptionSpeed, azure_audio_deployment,
    azure_chat_deployment, default_chat_deployment, live_cost_multiple, model_for,
};

use crate::audio::DeviceFormat;

/// Read an API key from the environment, tolerating how keys are usually stored.
///
/// Values copied out of a `.env` file are often still wrapped in quotes, because some
/// shells strip them on load and others do not — the same file works under bash and sends
/// `"sk-..."` under PowerShell. The provider then returns 401, which reads as a wrong key
/// rather than a quoting problem and sends you looking in the wrong place.
///
/// Trailing whitespace is stripped for the same reason: it survives a copy-paste and is
/// invisible.
pub(crate) fn key_from_env(var: &str) -> Result<String, SttError> {
    let raw = std::env::var(var).map_err(|_| SttError::MissingKey)?;
    let trimmed = raw.trim();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| trimmed.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(trimmed);

    if unquoted.is_empty() {
        return Err(SttError::MissingKey);
    }
    Ok(unquoted.to_owned())
}

#[derive(Debug, thiserror::Error)]
pub enum SttError {
    #[error(
        "no API key. Set the {} environment variable; Capture never stores it \
         (charter invariant 11)",
        models::OPENAI_KEY_ENV
    )]
    MissingKey,
    #[error("audio is {bytes} bytes, over the provider's {limit}-byte limit")]
    TooLarge { bytes: usize, limit: usize },
    #[error("network error: {0}")]
    Network(String),
    /// Deliberately carries the status and the provider's message, but never the request:
    /// the request contains the audio, and the headers contain the key.
    #[error("provider returned {status}: {message}")]
    Provider { status: u16, message: String },
    #[error("could not read the provider's response: {0}")]
    Decode(String),
}

/// Transcribe a complete recording.
///
/// `samples` are mono `f32` at `format`'s rate — in practice the output of
/// [`crate::audio::Resampler`], so 16 kHz mono.
pub trait Transcriber: Send + Sync {
    /// Stable name for diagnostics (§8.2).
    fn name(&self) -> &str;

    fn transcribe(&self, samples: &[f32], format: DeviceFormat) -> Result<String, SttError>;
}

/// A transcriber that returns a fixed string. For testing the pipeline without a network
/// or a model — the reason §7.5 puts a trait here at all.
#[derive(Debug, Clone)]
pub struct FixedTranscriber(pub String);

impl Transcriber for FixedTranscriber {
    fn name(&self) -> &str {
        "fixed"
    }

    fn transcribe(&self, _samples: &[f32], _format: DeviceFormat) -> Result<String, SttError> {
        Ok(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_missing_key_error_names_the_variable_without_revealing_anything() {
        let msg = SttError::MissingKey.to_string();
        assert!(msg.contains(models::OPENAI_KEY_ENV));
        assert!(msg.contains("never stores it"));
    }

    #[test]
    fn quotes_and_whitespace_around_a_key_are_stripped() {
        // The bug this prevents: a .env value stays quoted under PowerShell but not under
        // bash, so the same file works in one shell and returns 401 in the other.
        // SAFETY: no other test reads or writes this variable.
        unsafe { std::env::set_var("CAPTURE_TEST_KEY", "\"abc123\"") };
        assert_eq!(key_from_env("CAPTURE_TEST_KEY").unwrap(), "abc123");

        // SAFETY: no other test reads or writes this variable.
        unsafe { std::env::set_var("CAPTURE_TEST_KEY", "  abc123
") };
        assert_eq!(key_from_env("CAPTURE_TEST_KEY").unwrap(), "abc123");

        // SAFETY: no other test reads or writes this variable.
        unsafe { std::env::set_var("CAPTURE_TEST_KEY", "'abc123'") };
        assert_eq!(key_from_env("CAPTURE_TEST_KEY").unwrap(), "abc123");
    }

    #[test]
    fn an_empty_or_quote_only_key_is_treated_as_missing() {
        // SAFETY: no other test reads or writes this variable.
        unsafe { std::env::set_var("CAPTURE_TEST_EMPTY", "\"\"") };
        assert!(matches!(key_from_env("CAPTURE_TEST_EMPTY"), Err(SttError::MissingKey)));
    }

    #[test]
    fn a_fake_transcriber_satisfies_the_trait() {
        let t = FixedTranscriber("hello world".into());
        let out = t.transcribe(&[0.0; 16], DeviceFormat::new(16_000, 1)).unwrap();
        assert_eq!(out, "hello world");
    }
}

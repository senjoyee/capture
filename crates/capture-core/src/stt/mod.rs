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

pub mod live;
pub mod models;

#[cfg(feature = "cloud-stt")]
mod azure;
#[cfg(feature = "cloud-stt")]
mod openai;
#[cfg(feature = "cloud-stt")]
pub(crate) mod wire;

#[cfg(feature = "cloud-stt")]
pub use azure::{AzureTranscriber, RateObserver};
#[cfg(feature = "cloud-stt")]
pub use openai::OpenAiTranscriber;

pub use models::{
    AZURE_AUDIO_DEPLOYMENTS, AZURE_CHAT_DEPLOYMENTS, AZURE_ENDPOINT, AZURE_FOUNDRY_ENDPOINT,
    AZURE_FOUNDRY_OPENAI_V1, AzureChatDeployment, AzureDeployment, ChatRoute, LatencyClass,
    ParamStyle, SttModel, Streaming, TranscriptionSpeed, azure_audio_deployment,
    azure_chat_deployment, default_chat_deployment, live_available, live_cost_multiple, model_for,
    LIVE_POLICY, LivePolicy,
};
pub use live::{LiveTranscriber, LiveUpdate, RateSource};

use crate::audio::DeviceFormat;

/// The Credential Manager target holding the key for `var`.
///
/// One function rather than a constant per provider, because the caller already has the
/// environment variable name in hand and threading a second identifier through every
/// constructor buys nothing. Anything unrecognised gets a namespaced target rather than a
/// panic: a new provider that forgets to register here still stores its key somewhere
/// sensible instead of failing at runtime.
pub(crate) fn key_target(var: &str) -> String {
    match var {
        models::AZURE_KEY_ENV => crate::secret::AZURE_KEY_TARGET.to_owned(),
        models::OPENAI_KEY_ENV => "Capture/OpenAiApiKey".to_owned(),
        other => format!("Capture/{other}"),
    }
}

/// Resolve an API key: environment variable first, then the Windows Credential Manager.
///
/// The name is historical — it read only the environment until Capture became a
/// double-clickable binary, at which point the environment stopped being a workable source
/// (see [`crate::secret`] for why `load-env.cmd` cannot reach a process started from
/// Explorer or at login). Both sources are cleaned the same way: values copied out of a
/// `.env` file are often still wrapped in quotes, because some shells strip them on load
/// and others do not, and the provider's resulting 401 reads as a wrong key rather than a
/// quoting problem.
pub(crate) fn key_from_env(var: &str) -> Result<String, SttError> {
    crate::secret::resolve(var, &key_target(var)).ok_or(SttError::MissingKey)
}

#[derive(Debug, thiserror::Error)]
pub enum SttError {
    // The message names the *fix*, not the mechanism. This is the error a first run
    // produces, and "run capture.exe --set-key" is something the user can act on, whereas
    // the name of an environment variable sends them editing files. The credential store is
    // the supported home for the key (charter invariant 11); the environment variable stays
    // as a per-session override and is mentioned second.
    #[error(
        "no API key stored. Run `capture.exe --set-key` once to save it in Windows \
         Credential Manager, or set {} for this session only",
        models::AZURE_KEY_ENV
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

    /// One attempt, no retries, with optional preceding text to continue from.
    ///
    /// For the near-live display only (see [`live`]). A partial that fails should be
    /// dropped, not retried: the next tick supersedes it, and a retry would spend the
    /// request quota the final transcription needs. `prompt` is context for the model,
    /// never a command. The default ignores it and defers to [`Transcriber::transcribe`],
    /// so test fakes still work. Real providers must override this: the default inherits
    /// `transcribe`'s retry loop, which is exactly what this method exists to avoid.
    fn transcribe_once(
        &self,
        samples: &[f32],
        format: DeviceFormat,
        prompt: Option<&str>,
    ) -> Result<String, SttError> {
        let _ = prompt;
        self.transcribe(samples, format)
    }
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
    fn the_missing_key_error_names_the_fix_without_revealing_anything() {
        let msg = SttError::MissingKey.to_string();
        // It must tell the user what to *do*. This is the first-run error, and the previous
        // wording named an environment variable, which is no longer how a key is stored.
        assert!(msg.contains("--set-key"));
        assert!(msg.contains(models::AZURE_KEY_ENV));
        // A key must never reach an error string; there is no field that could hold one.
        assert!(!msg.contains("sk-"));
    }

    #[test]
    fn each_provider_gets_its_own_credential_target() {
        // A shared target would mean setting the Azure key silently overwrote the OpenAI
        // one, and the symptom would be a 401 from a provider nobody had touched.
        let azure = key_target(models::AZURE_KEY_ENV);
        let openai = key_target(models::OPENAI_KEY_ENV);
        assert_ne!(azure, openai);
        // Namespaced, so the entries are identifiable in Credential Manager's UI.
        assert!(azure.starts_with("Capture/"));
        assert!(openai.starts_with("Capture/"));
        assert!(key_target("SOMETHING_NEW").starts_with("Capture/"));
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

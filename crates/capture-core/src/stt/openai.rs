//! OpenAI transcription over the batch endpoint.
//!
//! Every identifier this file uses — endpoint, model, size limit, key variable — comes
//! from [`super::models`]. There are no string literals for any of them here, which is
//! what invariant 7 is asking for.
//!
//! ## Handling of the key
//!
//! The key is read from the process environment and held in memory for the life of the
//! transcriber. It is never written to disk, never logged, and never included in an error.
//! [`super::SttError::Provider`] deliberately carries only the status and the provider's
//! own message: the request headers contain the key and the request body contains the
//! user's audio, so neither is ever attached to an error value that might be displayed or
//! stored.

use std::time::Duration;

use super::models::{
    OPENAI_KEY_ENV, OPENAI_MAX_UPLOAD_BYTES, OPENAI_TRANSCRIPTIONS_URL, SttModel,
    default_stt_model,
};
use super::{SttError, Transcriber};
use super::wire;
use crate::audio::{DeviceFormat, wav};

/// How long to wait for a transcription before giving up.
///
/// Generous relative to G1's budget on purpose: a slow response is still a usable
/// dictation, and G3 says the audio survives regardless — the spool (Phase 5) makes a
/// timeout retryable rather than fatal.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Transcription via OpenAI's batch endpoint.
#[derive(Debug, Clone)]
pub struct OpenAiTranscriber {
    api_key: String,
    model: SttModel,
    /// Built once, so the connection pool survives between dictations rather than a proxy
    /// tunnel and TLS handshake being paid on every one. See [`wire::agent`].
    agent: ureq::Agent,
    /// Attempts the most recent transcription needed. See [`OpenAiTranscriber::last_attempts`].
    attempts: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

impl OpenAiTranscriber {
    /// Read the key from the environment (see [`OPENAI_KEY_ENV`]) and use the default
    /// model from the config table.
    pub fn from_env() -> Result<Self, SttError> {
        Self::from_env_with_model(default_stt_model())
    }

    pub fn from_env_with_model(model: SttModel) -> Result<Self, SttError> {
        let api_key = super::key_from_env(OPENAI_KEY_ENV)?;
        Ok(Self {
            api_key,
            model,
            agent: wire::agent(TIMEOUT),
            attempts: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)),
        })
    }

    #[must_use]
    pub fn model(&self) -> SttModel {
        self.model
    }

    /// How many attempts the most recent [`Transcriber::transcribe`] call needed. See
    /// [`super::AzureTranscriber::last_attempts`].
    #[must_use]
    pub fn last_attempts(&self) -> u32 {
        self.attempts.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Transcriber for OpenAiTranscriber {
    fn name(&self) -> &str {
        self.model.id
    }

    fn transcribe(&self, samples: &[f32], format: DeviceFormat) -> Result<String, SttError> {
        let audio = wav::encode_pcm16(samples, format);
        if audio.len() > OPENAI_MAX_UPLOAD_BYTES {
            // A held or locked recording (§7.8) has no upper bound, so this is enforced
            // rather than assumed. Phase 5's queue is where an over-long recording should
            // eventually be split instead of refused.
            return Err(SttError::TooLarge {
                bytes: audio.len(),
                limit: OPENAI_MAX_UPLOAD_BYTES,
            });
        }

        let boundary = wire::multipart_boundary();
        let body = wire::multipart_body(&boundary, self.model.id, &audio);

        wire::with_retry(&self.attempts, || {
        let response = self
            .agent
            .post(OPENAI_TRANSCRIPTIONS_URL)
            .header("Authorization", &format!("Bearer {}", self.api_key))
            .header("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
            .send(&body[..]);

        let mut response = match response {
            Ok(r) => r,
            Err(ureq::Error::StatusCode(status)) => {
                return Err(SttError::Provider {
                    status,
                    message: "request rejected".into(),
                });
            }
            Err(e) => return Err(SttError::Network(e.to_string())),
        };

        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|e| SttError::Decode(e.to_string()))?;

        if !(200..300).contains(&status) {
            return Err(SttError::Provider { status, message: wire::provider_message(&text) });
        }

        wire::parse_transcript(&text)
        })
    }

    fn transcribe_once(
        &self,
        samples: &[f32],
        format: DeviceFormat,
        prompt: Option<&str>,
    ) -> Result<String, SttError> {
        let audio = wav::encode_pcm16(samples, format);
        if audio.len() > OPENAI_MAX_UPLOAD_BYTES {
            return Err(SttError::TooLarge {
                bytes: audio.len(),
                limit: OPENAI_MAX_UPLOAD_BYTES,
            });
        }

        let boundary = wire::multipart_boundary();
        let body = wire::multipart_body_prompt(&boundary, self.model.id, &audio, prompt);

        // Deliberately not `with_retry`: see [`Transcriber::transcribe_once`].
        let mut response = match self
            .agent
            .post(OPENAI_TRANSCRIPTIONS_URL)
            .header("Authorization", &format!("Bearer {}", self.api_key))
            .header("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
            .send(&body[..])
        {
            Ok(r) => r,
            Err(ureq::Error::StatusCode(status)) => {
                return Err(SttError::Provider { status, message: "request rejected".into() });
            }
            Err(e) => return Err(SttError::Network(e.to_string())),
        };

        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|e| SttError::Decode(e.to_string()))?;
        if !(200..300).contains(&status) {
            return Err(SttError::Provider { status, message: wire::provider_message(&text) });
        }
        wire::parse_transcript(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_key_is_reported_rather_than_sent_as_empty() {
        // SAFETY: no other test reads or writes this variable.
        unsafe { std::env::remove_var(OPENAI_KEY_ENV) };
        assert!(matches!(OpenAiTranscriber::from_env(), Err(SttError::MissingKey)));
    }
}

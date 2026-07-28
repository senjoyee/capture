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
}

impl OpenAiTranscriber {
    /// Read the key from the environment (see [`OPENAI_KEY_ENV`]) and use the default
    /// model from the config table.
    pub fn from_env() -> Result<Self, SttError> {
        Self::from_env_with_model(default_stt_model())
    }

    pub fn from_env_with_model(model: SttModel) -> Result<Self, SttError> {
        let api_key = std::env::var(OPENAI_KEY_ENV)
            .ok()
            .filter(|k| !k.trim().is_empty())
            .ok_or(SttError::MissingKey)?;
        Ok(Self { api_key, model })
    }

    #[must_use]
    pub fn model(&self) -> SttModel {
        self.model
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

        let boundary = multipart_boundary();
        let body = multipart_body(&boundary, self.model.id, &audio);

        let response = ureq::post(OPENAI_TRANSCRIPTIONS_URL)
            .config()
            .timeout_global(Some(TIMEOUT))
            .build()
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
            return Err(SttError::Provider { status, message: provider_message(&text) });
        }

        parse_transcript(&text)
    }
}

/// A boundary that cannot appear in binary WAV data, since it is ASCII-only and long.
fn multipart_boundary() -> String {
    // Uniqueness only has to hold within one request. A counter plus the current time is
    // ample and avoids pulling in a random-number dependency for it.
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("----capture{t:x}{n:x}")
}

fn multipart_body(boundary: &str, model: &str, audio: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(audio.len() + 512);

    let field = |name: &str, value: &str, body: &mut Vec<u8>| {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(value.as_bytes());
        body.extend_from_slice(b"\r\n");
    };

    field("model", model, &mut body);
    // English only, per the decision of 2026-07-28. Naming the language rather than
    // letting the model detect it removes a class of error where a noisy first syllable
    // is read as another language.
    field("language", "en", &mut body);

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\n",
    );
    body.extend_from_slice(b"Content-Type: audio/wav\r\n\r\n");
    body.extend_from_slice(audio);
    body.extend_from_slice(b"\r\n");

    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

/// Pull the transcript out of the provider's JSON response.
fn parse_transcript(body: &str) -> Result<String, SttError> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| SttError::Decode(e.to_string()))?;

    value
        .get("text")
        .and_then(|t| t.as_str())
        .map(str::to_owned)
        .ok_or_else(|| SttError::Decode("response contained no `text` field".into()))
}

/// Extract the human-readable part of an error response, without echoing the whole body.
fn provider_message(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "no message".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transcript_is_read_from_the_text_field() {
        assert_eq!(parse_transcript(r#"{"text":"hello there"}"#).unwrap(), "hello there");
    }

    #[test]
    fn escapes_and_unicode_survive_parsing() {
        // The reason this is real JSON parsing rather than a substring search.
        let body = r#"{"text":"she said \"go\" — naïve, 日本語"}"#;
        assert_eq!(parse_transcript(body).unwrap(), "she said \"go\" — naïve, 日本語");
    }

    #[test]
    fn a_response_without_a_text_field_is_an_error_not_an_empty_transcript() {
        // Returning "" here would inject nothing and look like the user said nothing,
        // rather than surfacing that the call failed.
        assert!(matches!(
            parse_transcript(r#"{"error":{"message":"nope"}}"#),
            Err(SttError::Decode(_))
        ));
    }

    #[test]
    fn malformed_json_is_an_error() {
        assert!(matches!(parse_transcript("not json at all"), Err(SttError::Decode(_))));
    }

    #[test]
    fn provider_errors_are_reduced_to_their_message() {
        let body = r#"{"error":{"message":"Incorrect API key provided: sk-abc123"}}"#;
        assert_eq!(provider_message(body), "Incorrect API key provided: sk-abc123");
        assert_eq!(provider_message("<html>502</html>"), "no message");
    }

    #[test]
    fn the_multipart_body_is_well_formed() {
        let body = multipart_body("BOUND", "some-model", &[1, 2, 3]);
        let text = String::from_utf8_lossy(&body);

        assert!(text.starts_with("--BOUND\r\n"));
        assert!(text.contains("name=\"model\""));
        assert!(text.contains("some-model"));
        assert!(text.contains("name=\"file\"; filename=\"audio.wav\""));
        assert!(text.contains("Content-Type: audio/wav"));
        assert!(text.ends_with("--BOUND--\r\n"));
    }

    #[test]
    fn the_model_id_comes_from_the_config_table_not_a_literal() {
        // Guards invariant 7 from the direction it actually breaks: someone hardcoding an
        // id here because it is convenient.
        let body = multipart_body("B", default_stt_model().id, &[]);
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains(default_stt_model().id));
    }

    #[test]
    fn boundaries_are_unique_per_request() {
        assert_ne!(multipart_boundary(), multipart_boundary());
    }

    #[test]
    fn a_missing_key_is_reported_rather_than_sent_as_empty() {
        // SAFETY: single-threaded test process for this variable; no other test reads it.
        unsafe { std::env::remove_var(OPENAI_KEY_ENV) };
        assert!(matches!(OpenAiTranscriber::from_env(), Err(SttError::MissingKey)));
    }
}

//! Transcription via Azure OpenAI.
//!
//! Azure differs from OpenAI direct in three ways that matter, and in nothing else:
//!
//! 1. **URL shape.** The model is a *deployment* named on the resource, and it goes in
//!    the path rather than in the request body — `{endpoint}/openai/deployments/{name}/
//!    audio/transcriptions?api-version={version}`. A deployment name is chosen by whoever
//!    created it and need not match any published model id.
//! 2. **Auth header.** `api-key: <key>`, not `Authorization: Bearer <key>`.
//! 3. **Billing.** Charged against the Azure subscription at Azure's own rates, so the
//!    per-minute prices in [`super::models`]' OpenAI table do not apply. This is why
//!    [`AzureDeployment`] carries no price: quoting one from the wrong table would be
//!    worse than quoting none.
//!
//! The multipart body and the response shape are identical, so both providers share
//! [`super::wire`].

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use super::models::{AZURE_API_VERSION, AZURE_ENDPOINT, AZURE_KEY_ENV, AzureDeployment};
use super::wire;
use super::{SttError, Transcriber};
use crate::audio::{DeviceFormat, wav};

/// See [`super::openai`]'s note; the same reasoning applies.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Azure imposes its own request ceiling, which is lower than OpenAI's 25 MB.
///
/// At 16 kHz mono 16-bit PCM this is a little over 13 minutes, still far beyond the
/// 15-second utterance G1 is specified against.
pub const AZURE_MAX_UPLOAD_BYTES: usize = 25 * 1024 * 1024;

/// Transcription against an Azure OpenAI resource.
#[derive(Debug, Clone)]
pub struct AzureTranscriber {
    api_key: String,
    endpoint: String,
    api_version: String,
    deployment: AzureDeployment,
    /// Built once, so the connection pool survives between dictations rather than a proxy
    /// tunnel and TLS handshake being paid on every one. See [`wire::agent`].
    agent: ureq::Agent,
    /// Attempts the most recent transcription needed. See [`AzureTranscriber::last_attempts`].
    attempts: Arc<AtomicU32>,
}

impl AzureTranscriber {
    /// Read the key from [`AZURE_KEY_ENV`] and use the configured resource and default
    /// audio deployment.
    pub fn from_env() -> Result<Self, SttError> {
        Self::from_env_with_deployment(super::models::default_azure_deployment())
    }

    pub fn from_env_with_deployment(deployment: AzureDeployment) -> Result<Self, SttError> {
        let api_key = super::key_from_env(AZURE_KEY_ENV)?;
        Ok(Self {
            api_key,
            endpoint: AZURE_ENDPOINT.to_owned(),
            api_version: AZURE_API_VERSION.to_owned(),
            deployment,
            agent: wire::agent(TIMEOUT),
            attempts: Arc::new(AtomicU32::new(0)),
        })
    }

    #[must_use]
    pub fn deployment(&self) -> AzureDeployment {
        self.deployment
    }

    /// How many attempts the most recent [`Transcriber::transcribe`] call needed.
    ///
    /// 1 means it worked first time. Anything higher means a request failed and was
    /// retried, which costs the failed attempt plus at least 200 ms of backoff — invisible
    /// in the transcript and invisible in the error log, because it succeeded. §8.2 wants
    /// this in diagnostics for exactly that reason.
    #[must_use]
    pub fn last_attempts(&self) -> u32 {
        self.attempts.load(Ordering::Relaxed)
    }

    fn url(&self) -> String {
        format!(
            "{}/openai/deployments/{}/audio/transcriptions?api-version={}",
            self.endpoint.trim_end_matches('/'),
            self.deployment.name,
            self.api_version
        )
    }
}

impl Transcriber for AzureTranscriber {
    fn name(&self) -> &str {
        self.deployment.name
    }

    fn transcribe(&self, samples: &[f32], format: DeviceFormat) -> Result<String, SttError> {
        let audio = wav::encode_pcm16(samples, format);
        if audio.len() > AZURE_MAX_UPLOAD_BYTES {
            return Err(SttError::TooLarge { bytes: audio.len(), limit: AZURE_MAX_UPLOAD_BYTES });
        }

        let boundary = wire::multipart_boundary();
        // Azure takes the model from the URL path, so the body carries no `model` field.
        let body = wire::multipart_body_no_model(&boundary, &audio);

        wire::with_retry(&self.attempts, || {
        let response = self
            .agent
            .post(self.url())
            .header("api-key", &self.api_key)
            .header("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
            .send(&body[..]);

        let mut response = match response {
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
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transcriber() -> AzureTranscriber {
        AzureTranscriber {
            api_key: "not-a-real-key".into(),
            endpoint: "https://example.cognitiveservices.azure.com".into(),
            api_version: "2024-06-01".into(),
            deployment: AzureDeployment { name: "whisper", label: "Whisper" },
            agent: wire::agent(TIMEOUT),
            attempts: Arc::new(AtomicU32::new(0)),
        }
    }

    #[test]
    fn the_url_places_the_deployment_in_the_path() {
        assert_eq!(
            transcriber().url(),
            "https://example.cognitiveservices.azure.com/openai/deployments/whisper\
             /audio/transcriptions?api-version=2024-06-01"
        );
    }

    #[test]
    fn a_trailing_slash_on_the_endpoint_does_not_double_up() {
        let mut t = transcriber();
        t.endpoint = "https://example.cognitiveservices.azure.com/".into();
        assert!(!t.url().contains("azure.com//"));
    }

    #[test]
    fn the_body_carries_no_model_field() {
        // Azure would reject or ignore it; the deployment in the path is the selector.
        let body = wire::multipart_body_no_model("B", &[1, 2, 3]);
        let text = String::from_utf8_lossy(&body);
        assert!(!text.contains("name=\"model\""));
        assert!(text.contains("name=\"file\"; filename=\"audio.wav\""));
    }

    #[test]
    fn a_missing_key_is_reported_rather_than_sent_as_empty() {
        // Deliberately not `AzureTranscriber::from_env()`. That version passed only while the
        // key lived in the environment: since the key moved to Credential Manager, clearing
        // `AZURE_KEY_ENV` no longer makes the key missing, and the test failed on exactly the
        // machines where Capture had been set up properly. It tested the environment, not the
        // behaviour it is named for.
        //
        // The behaviour is: when neither source holds a key, say so, rather than sending an
        // empty `api-key` header and reporting the provider's 401 as a wrong key. Asking for
        // a provider that has no stored credential exercises that on any machine.
        const ABSENT: &str = "CAPTURE_TEST_AZURE_KEY_ABSENT";
        // SAFETY: a name used by no other test and by nothing outside this one.
        unsafe { std::env::remove_var(ABSENT) };
        assert!(matches!(crate::stt::key_from_env(ABSENT), Err(SttError::MissingKey)));
    }
}

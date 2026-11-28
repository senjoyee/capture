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

/// Response headers Azure uses to report the request-per-minute quota. Protocol names, not
/// configuration.
const HEADER_LIMIT_REQUESTS: &str = "x-ratelimit-limit-requests";
const HEADER_REMAINING_REQUESTS: &str = "x-ratelimit-remaining-requests";
/// Sent with a 429: how long Azure asks the caller to wait.
const HEADER_RETRY_AFTER_MS: &str = "retry-after-ms";

/// What Azure last told us about this deployment's request quota.
///
/// 0 means unknown: no successful response has carried the headers yet. Clones share the
/// same numbers, so a caller can keep one after the transcriber moves into a worker thread.
#[derive(Debug, Clone, Default)]
pub struct RateObserver {
    limit: Arc<AtomicU32>,
    remaining: Arc<AtomicU32>,
    retry_after_ms: Arc<AtomicU32>,
}

impl RateObserver {
    /// Requests per minute the deployment allows, or 0 if Azure has not said.
    #[must_use]
    pub fn limit(&self) -> u32 {
        self.limit.load(Ordering::Relaxed)
    }

    /// Requests left in the current window, or 0 if unknown (or genuinely none left).
    #[must_use]
    pub fn remaining(&self) -> u32 {
        self.remaining.load(Ordering::Relaxed)
    }

    /// Milliseconds the last 429 asked the caller to wait, or 0 if none did.
    #[must_use]
    pub fn retry_after_ms(&self) -> u32 {
        self.retry_after_ms.load(Ordering::Relaxed)
    }

    fn record_retry_after(&self, ms: Option<u32>) {
        self.retry_after_ms.store(ms.unwrap_or(0), Ordering::Relaxed);
    }

    fn record(&self, limit: Option<u32>, remaining: Option<u32>) {
        if let Some(n) = limit {
            self.limit.store(n, Ordering::Relaxed);
        }
        if let Some(n) = remaining {
            self.remaining.store(n, Ordering::Relaxed);
        }
    }
}

impl super::live::RateSource for RateObserver {
    fn limit(&self) -> u32 {
        RateObserver::limit(self)
    }
    fn remaining(&self) -> u32 {
        RateObserver::remaining(self)
    }
    fn retry_after_ms(&self) -> u32 {
        RateObserver::retry_after_ms(self)
    }
}

/// A header value as a count. Missing, empty or non-numeric all mean "not reported".
fn parse_count(value: Option<&str>) -> Option<u32> {
    value?.trim().parse().ok()
}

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
    /// Request quota as last reported by Azure. See [`AzureTranscriber::rate_observer`].
    rate: RateObserver,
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
            rate: RateObserver::default(),
        })
    }

    /// Report quota headers into `observer` instead of the built-in one.
    #[must_use]
    pub fn with_observer(mut self, observer: RateObserver) -> Self {
        self.rate = observer;
        self
    }

    /// The observer this transcriber reports into. Always exists; clone it to keep reading
    /// after the transcriber has been moved elsewhere.
    #[must_use]
    pub fn rate_observer(&self) -> RateObserver {
        self.rate.clone()
    }

    /// A transcriber for the near-live display, with its **own** connection pool.
    ///
    /// Never a clone of the final transcriber: `Agent` clones share one pool, and a partial
    /// holding the warm connection at key release would make the final pay a fresh proxy
    /// tunnel and TLS handshake (about +170 ms, see [`wire::agent`]). The agent's timeout is
    /// the live policy's, short, because a late partial is worthless. It reports quota
    /// headers into `observer`, normally the same one the final transcriber uses, so the
    /// two see one shared view of the limit.
    pub fn for_live(
        deployment: AzureDeployment,
        observer: RateObserver,
    ) -> Result<Self, SttError> {
        let api_key = super::key_from_env(AZURE_KEY_ENV)?;
        Ok(Self {
            api_key,
            endpoint: AZURE_ENDPOINT.to_owned(),
            api_version: AZURE_API_VERSION.to_owned(),
            deployment,
            agent: wire::agent(Duration::from_secs(super::models::LIVE_POLICY.timeout_secs)),
            attempts: Arc::new(AtomicU32::new(0)),
            rate: observer,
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

        wire::with_retry(&self.attempts, || self.send_once(&boundary, &body))
    }

    fn transcribe_once(
        &self,
        samples: &[f32],
        format: DeviceFormat,
        prompt: Option<&str>,
    ) -> Result<String, SttError> {
        let audio = wav::encode_pcm16(samples, format);
        if audio.len() > AZURE_MAX_UPLOAD_BYTES {
            return Err(SttError::TooLarge { bytes: audio.len(), limit: AZURE_MAX_UPLOAD_BYTES });
        }
        let boundary = wire::multipart_boundary();
        let body = wire::multipart_body_no_model_prompt(&boundary, &audio, prompt);
        // Deliberately not `with_retry`: see [`Transcriber::transcribe_once`].
        self.attempts.store(1, Ordering::Relaxed);
        self.send_once(&boundary, &body)
    }
}

impl AzureTranscriber {
    /// One request, no retry. Records the quota headers, and on a 429 what Azure asked for.
    fn send_once(&self, boundary: &str, body: &[u8]) -> Result<String, SttError> {
        let response = self
            .agent
            .post(self.url())
            .header("api-key", &self.api_key)
            .header("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
            .send(body);

        let mut response = match response {
            Ok(r) => r,
            Err(ureq::Error::StatusCode(status)) => {
                return Err(SttError::Provider { status, message: "request rejected".into() });
            }
            Err(e) => return Err(SttError::Network(e.to_string())),
        };

        let status = response.status().as_u16();
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok());
        if (200..300).contains(&status) {
            self.rate.record(
                parse_count(header(HEADER_LIMIT_REQUESTS)),
                parse_count(header(HEADER_REMAINING_REQUESTS)),
            );
        } else if status == 429 {
            self.rate.record_retry_after(parse_count(header(HEADER_RETRY_AFTER_MS)));
        }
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

    fn transcriber() -> AzureTranscriber {
        AzureTranscriber {
            api_key: "not-a-real-key".into(),
            endpoint: "https://example.cognitiveservices.azure.com".into(),
            api_version: "2024-06-01".into(),
            deployment: AzureDeployment { name: "whisper", label: "Whisper" },
            agent: wire::agent(TIMEOUT),
            attempts: Arc::new(AtomicU32::new(0)),
            rate: RateObserver::default(),
        }
    }

    #[test]
    fn a_header_value_parses_as_a_count() {
        assert_eq!(parse_count(Some("120")), Some(120));
    }

    #[test]
    fn a_missing_header_is_not_reported() {
        assert_eq!(parse_count(None), None);
    }

    #[test]
    fn a_garbage_header_is_not_reported() {
        assert_eq!(parse_count(Some("lots")), None);
        assert_eq!(parse_count(Some("")), None);
        assert_eq!(parse_count(Some("-3")), None);
    }

    #[test]
    fn whitespace_around_a_count_is_ignored() {
        assert_eq!(parse_count(Some("  60 ")), Some(60));
    }

    #[test]
    fn the_observer_keeps_old_values_when_a_header_is_absent() {
        let o = RateObserver::default();
        o.record(Some(120), Some(119));
        o.record(None, None);
        assert_eq!((o.limit(), o.remaining()), (120, 119));
        assert_eq!(transcriber().with_observer(o.clone()).rate_observer().limit(), 120);
    }

    #[test]
    fn a_429s_retry_after_is_kept_and_cleared_when_absent() {
        let o = RateObserver::default();
        assert_eq!(o.retry_after_ms(), 0);
        o.record_retry_after(parse_count(Some("750")));
        assert_eq!(o.retry_after_ms(), 750);
        o.record_retry_after(parse_count(None));
        assert_eq!(o.retry_after_ms(), 0, "a stale wait must not outlive the next 429");
    }

    #[test]
    fn the_observer_is_usable_as_a_rate_source() {
        use crate::stt::live::RateSource;
        let o = RateObserver::default();
        o.record(Some(10_000), Some(9_999));
        let src: &dyn RateSource = &o;
        assert_eq!((src.limit(), src.remaining()), (10_000, 9_999));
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

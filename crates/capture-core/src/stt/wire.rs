//! Shared HTTP wire format for the cloud transcription providers.
//!
//! OpenAI and Azure OpenAI differ only in the URL shape and the auth header; the
//! multipart body and the response shape are the same. Keeping that in one place means a
//! fix to either applies to both.

use std::sync::atomic::{AtomicU32, Ordering};

use super::SttError;

/// Build the HTTP agent used by every cloud provider.
///
/// ## Build this once per transcriber, never per request
///
/// A `ureq::Agent` owns the connection pool. Constructing one inside the request path —
/// which both providers did until 2026-07-29 — means every dictation opens a new TCP
/// connection, tunnels a fresh `CONNECT` through the corporate proxy, and completes a full
/// TLS handshake before a byte of audio moves. Several round trips, on every utterance,
/// entirely inside G1's budget.
///
/// It is held in the transcriber instead. `Agent` is `Clone` and cheap to clone: the pool
/// is shared, so a cloned transcriber reuses connections rather than starting its own pool.
///
/// ## Two settings established empirically
///
/// Both were measured against a managed corporate machine, and both are easy to get wrong
/// in the opposite direction:
///
/// **rustls, not native-tls.** The instinct on a machine behind a TLS-inspecting proxy is
/// to switch to the OS trust store, since a private root that only exists in the Windows
/// certificate store would defeat a bundled root list. That instinct is wrong here: this
/// proxy CONNECT-tunnels rather than re-signing, so TLS is end-to-end with the real
/// certificate and the bundled roots are correct. Worse, native-tls *fails* through this
/// proxy while rustls succeeds — measured, both providers, with and without an explicit
/// proxy.
///
/// **Proxy from the environment.** Constructing a `Config` by hand drops the proxy ureq
/// would otherwise take from `HTTPS_PROXY`, and a direct connection is reset.
///
/// Both failures arrive as a bare `os error 10054` with nothing in it about TLS or
/// proxying, which is why they are documented here rather than left to be rediscovered.
pub(crate) fn agent(timeout: std::time::Duration) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .timeout_global(Some(timeout))
            .proxy(ureq::Proxy::try_from_env())
            .max_idle_age(POOL_IDLE)
            .build(),
    )
}

/// How long a pooled connection stays reusable.
///
/// ureq's default is 15 seconds, which is shorter than the gap between two dictations in
/// ordinary use. Measured on this machine: a dictation 3–4 seconds after the previous one
/// transcribed in ~560 ms, one 128 seconds later took 732 ms — the difference being a
/// fresh proxy tunnel and TLS handshake, because the pooled connection had already been
/// discarded.
///
/// 60 seconds rather than something longer: a connection the server or proxy has already
/// closed is *worse* than no pooled connection, because reusing it costs a reset plus the
/// retry backoff before a new one is opened. [`super::AzureTranscriber::last_attempts`] is
/// the instrument that would show that happening — if attempts climb above 1 on dictations
/// spaced under a minute apart, this is too long.
const POOL_IDLE: std::time::Duration = std::time::Duration::from_secs(60);

/// Attempts per transcription, including the first.
const ATTEMPTS: usize = 4;

/// Whether an error is worth trying again.
///
/// Retried: connection-level failures, 429 (rate limited), and 5xx. Not retried: 401, 400
/// and anything else in the 4xx range — a wrong key or a malformed request will fail
/// identically however many times it is sent, and retrying only delays the error the user
/// needs to see.
fn worth_retrying(e: &SttError) -> bool {
    match e {
        SttError::Network(_) => true,
        SttError::Provider { status, .. } => *status == 429 || *status >= 500,
        _ => false,
    }
}

/// Run `attempt` until it succeeds or the retries run out, recording how many tries it
/// took into `used`.
///
/// This exists because of measured behaviour, not caution. Against this machine's
/// corporate proxy, identical requests succeed roughly two times in five and otherwise
/// fail with a bare connection reset — while curl through the same proxy succeeds every
/// time. Whatever the underlying cause, a dictation tool that loses three utterances in
/// five is unusable, and the audio is already captured by the time this runs.
///
/// The backoff also covers 429, which this resource returns readily: three quick
/// dictations in a row are enough to trigger it.
///
/// ## Why the attempt count is reported rather than kept internal
///
/// Retrying is invisible from the outside: a dictation that failed once and succeeded on
/// the second try looks identical to one that worked immediately, except that it took
/// several hundred milliseconds longer. That made this the natural place for a latency
/// problem to hide, and it did — see [`agent`] on building one per request. A silent
/// recovery mechanism with no counter is a mechanism that stops anyone noticing the fault
/// it is recovering from.
pub(super) fn with_retry<T>(
    used: &AtomicU32,
    mut attempt: impl FnMut() -> Result<T, SttError>,
) -> Result<T, SttError> {
    let mut delay = std::time::Duration::from_millis(200);
    let mut last = None;

    for i in 0..ATTEMPTS {
        used.store(i as u32 + 1, Ordering::Relaxed);
        match attempt() {
            Ok(v) => return Ok(v),
            Err(e) if worth_retrying(&e) && i + 1 < ATTEMPTS => {
                last = Some(e);
                std::thread::sleep(delay);
                delay *= 3;
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.expect("the loop only exits here after a retryable failure"))
}

/// A boundary that cannot appear in binary WAV data, since it is ASCII-only and long.
pub(super) fn multipart_boundary() -> String {
    // Uniqueness only has to hold within one request; a counter plus the current time is
    // ample and avoids a random-number dependency for it.
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("----capture{t:x}{n:x}")
}

pub(super) fn multipart_body_no_model(boundary: &str, audio: &[u8]) -> Vec<u8> {
    build(boundary, None, audio, None)
}

/// As [`multipart_body_no_model`], with a `prompt` field: the text the model should treat
/// as the preceding part of the same audio.
pub(super) fn multipart_body_no_model_prompt(
    boundary: &str,
    audio: &[u8],
    prompt: Option<&str>,
) -> Vec<u8> {
    build(boundary, None, audio, prompt)
}

pub(super) fn multipart_body(boundary: &str, model: &str, audio: &[u8]) -> Vec<u8> {
    build(boundary, Some(model), audio, None)
}

/// As [`multipart_body`], with a `prompt` field.
pub(super) fn multipart_body_prompt(
    boundary: &str,
    model: &str,
    audio: &[u8],
    prompt: Option<&str>,
) -> Vec<u8> {
    build(boundary, Some(model), audio, prompt)
}

fn build(boundary: &str, model: Option<&str>, audio: &[u8], prompt: Option<&str>) -> Vec<u8> {
    let mut body = Vec::with_capacity(audio.len() + 512);

    let field = |name: &str, value: &str, body: &mut Vec<u8>| {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(value.as_bytes());
        body.extend_from_slice(b"\r\n");
    };

    if let Some(model) = model {
        field("model", model, &mut body);
    }

    // English only, per the decision of 2026-07-28. Naming the language rather than
    // letting the model detect it removes a class of error where a noisy first syllable
    // is read as another language.
    field("language", "en", &mut body);

    // Line breaks become spaces: the prompt is one run of prose, and a stray CR/LF would
    // otherwise be the first thing in the field a proxy or parser could trip over.
    if let Some(prompt) = prompt.filter(|p| !p.trim().is_empty()) {
        field("prompt", &prompt.replace(['\r', '\n'], " "), &mut body);
    }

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
pub(super) fn parse_transcript(body: &str) -> Result<String, SttError> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| SttError::Decode(e.to_string()))?;

    value
        .get("text")
        .and_then(|t| t.as_str())
        .map(str::to_owned)
        .ok_or_else(|| SttError::Decode("response contained no `text` field".into()))
}

/// Extract the human-readable part of an error response, without echoing the whole body.
pub(crate) fn provider_message(body: &str) -> String {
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
    use crate::stt::models::default_stt_model;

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
    fn a_prompt_field_is_added_only_when_given() {
        let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
        assert!(!text(multipart_body_no_model("B", &[1])).contains("name=\"prompt\""));
        assert!(!text(multipart_body_no_model_prompt("B", &[1], None)).contains("name=\"prompt\""));
        assert!(!text(multipart_body_no_model_prompt("B", &[1], Some("  "))).contains("name=\"prompt\""));
        let with = text(multipart_body_no_model_prompt("B", &[1], Some("hello there")));
        assert!(with.contains("name=\"prompt\"\r\n\r\nhello there\r\n"));
    }

    #[test]
    fn line_breaks_in_a_prompt_become_spaces() {
        let body = multipart_body_no_model_prompt("B", &[], Some("one\r\ntwo\nthree"));
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("one  two three"));
    }

    #[test]
    fn boundaries_are_unique_per_request() {
        assert_ne!(multipart_boundary(), multipart_boundary());
    }

}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_transient_failure_is_retried_and_can_succeed() {
        let calls = Cell::new(0);
        let used = AtomicU32::new(0);
        let out = with_retry(&used, || {
            calls.set(calls.get() + 1);
            if calls.get() < 3 {
                Err(SttError::Network("reset".into()))
            } else {
                Ok("transcript")
            }
        });
        assert_eq!(out.unwrap(), "transcript");
        assert_eq!(calls.get(), 3);
        assert_eq!(used.load(Ordering::Relaxed), 3, "the recovery must be visible afterwards");
    }

    #[test]
    fn a_bad_key_is_not_retried() {
        // Retrying a 401 only delays the error the user needs to see.
        let calls = Cell::new(0);
        let used = AtomicU32::new(0);
        let out: Result<(), _> = with_retry(&used, || {
            calls.set(calls.get() + 1);
            Err(SttError::Provider { status: 401, message: "unauthorised".into() })
        });
        assert!(out.is_err());
        assert_eq!(calls.get(), 1, "a permanent failure must be reported immediately");
    }

    #[test]
    fn rate_limiting_is_retried() {
        let calls = Cell::new(0);
        let used = AtomicU32::new(0);
        let out = with_retry(&used, || {
            calls.set(calls.get() + 1);
            if calls.get() < 2 {
                Err(SttError::Provider { status: 429, message: "slow down".into() })
            } else {
                Ok(())
            }
        });
        assert!(out.is_ok());
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn a_first_time_success_reports_one_attempt() {
        // The reading that matters in practice: 1 is the healthy value, and anything above
        // it is several hundred milliseconds of hidden latency.
        let used = AtomicU32::new(0);
        assert!(with_retry(&used, || Ok::<_, SttError>(())).is_ok());
        assert_eq!(used.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn retries_are_bounded_and_report_the_last_failure() {
        let calls = Cell::new(0);
        let used = AtomicU32::new(0);
        let out: Result<(), _> = with_retry(&used, || {
            calls.set(calls.get() + 1);
            Err(SttError::Network("still down".into()))
        });
        assert!(matches!(out, Err(SttError::Network(_))));
        assert_eq!(calls.get(), ATTEMPTS, "must give up rather than loop forever");
    }
}

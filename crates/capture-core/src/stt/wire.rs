//! Shared HTTP wire format for the cloud transcription providers.
//!
//! OpenAI and Azure OpenAI differ only in the URL shape and the auth header; the
//! multipart body and the response shape are the same. Keeping that in one place means a
//! fix to either applies to both.

use super::SttError;

/// Build an agent that validates certificates against the **operating system's** trust
/// store rather than a bundled root list.
///
/// This is not a preference. On a managed Windows machine a TLS-inspecting proxy — Zscaler
/// here — terminates the connection and re-signs it with a private root installed in the
/// Windows certificate store, which appears in no bundled root list. With rustls's built-in
/// roots the handshake is refused and surfaces as a bare connection reset, which reads as a
/// network fault rather than a trust decision. SChannel sees the same roots the rest of the
/// machine does.
pub(super) fn agent(timeout: std::time::Duration) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .build();
    ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .timeout_global(Some(timeout))
            .tls_config(tls)
            // Building a Config by hand drops the proxy ureq would otherwise pick up from
            // the environment, and on a managed machine that is the only route out: the
            // corporate proxy CONNECT-tunnels everything and a direct connection is reset.
            // The reset arrives as a bare io error with nothing in it about proxying,
            // which is why this cost an afternoon rather than a minute.
            .proxy(
                ureq::Proxy::try_from_env().or_else(|| {
                    std::env::var("HTTPS_PROXY")
                        .or_else(|_| std::env::var("https_proxy"))
                        .ok()
                        .and_then(|u| ureq::Proxy::new(&u).ok())
                }),
            )
            .build(),
    )
}

/// A boundary that cannot appear in binary WAV data, since it is ASCII-only and long.
pub(super) fn multipart_boundary() -> String {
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

/// Multipart body for providers that select the model in the URL rather than the body
/// (Azure OpenAI).
pub(super) fn multipart_body_no_model(boundary: &str, audio: &[u8]) -> Vec<u8> {
    build(boundary, None, audio)
}

pub(super) fn multipart_body(boundary: &str, model: &str, audio: &[u8]) -> Vec<u8> {
    build(boundary, Some(model), audio)
}

fn build(boundary: &str, model: Option<&str>, audio: &[u8]) -> Vec<u8> {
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
pub(super) fn provider_message(body: &str) -> String {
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
    fn boundaries_are_unique_per_request() {
        assert_ne!(multipart_boundary(), multipart_boundary());
    }

}

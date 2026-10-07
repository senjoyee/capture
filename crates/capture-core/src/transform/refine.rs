//! Conditional model refine — the trait and the offline implementations (`PRODUCT.md` §7.5).
//!
//! [`AzureRefiner`] lives in [`super::azure`] behind the `cloud-stt` feature: no cloud
//! transcription compiled in means no cloud refinement either. That is a stronger privacy
//! position than a separate `cloud-refine` flag, and it avoids a feature-combination matrix.
//!
//! ## Blocking is deliberate
//!
//! `refine` blocks the calling thread until the provider answers or [`REFINE_DEADLINE`]
//! expires. The deadline is the HTTP client's global timeout — a hard wall-clock cap with
//! no async runtime. **There is no retry.** Deterministic text is already valid; a second
//! attempt would double the worst case that G1 is budgeting against.
//!
//! The application runs this blocking operation on its processing worker. Esc invalidates
//! its generation immediately, preventing delivery; the in-flight HTTP request finishes
//! within its existing timeout; cancellation stops later work rather than terminating
//! a synchronous HTTP call inside the provider client.

use std::time::Duration;

use super::prompt::{PROMPT_VERSION, SYSTEM_PROMPT};

/// Hard wall-clock cap for one refine attempt.
///
/// Provisional. Step 12 replaces this with a figure measured from `refine_check`.
/// Live probe 2026-08-08: DeepSeek Foundry v1 answered in **2683 ms** on a corporate
/// proxy. Five seconds leaves headroom without pretending to be the final budget.
pub const REFINE_DEADLINE: Duration = Duration::from_secs(5);

/// Per-app tone for the prompt. Phase 6 fills this from settings; until then the harness
/// can pass [`Tone::Default`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Default,
}

/// Which cleanup signals fired. Filled by [`super::signals::detect`]; the skip rule is
/// [`super::signals::should_refine`].
///
/// An empty set still permits a direct refine call (used by `refine_check`). The pipeline
/// skips when [`super::signals::should_refine`] is false.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RefineSignals {
    pub filler: bool,
    pub self_correction: bool,
    pub enumeration: bool,
    pub unstructured: bool,
    pub tone: bool,
    pub length: bool,
}

impl RefineSignals {
    #[must_use]
    pub fn any(&self) -> bool {
        self.filler
            || self.self_correction
            || self.enumeration
            || self.unstructured
            || self.tone
            || self.length
    }
}

/// Everything the refiner needs for one call.
///
/// `text` is the **deterministic** output, not the raw STT transcript. See `DECISIONS.md`,
/// 2026-08-08. `window_title` defaults to unused — work-laptop privacy; pass `None` unless
/// the user has opted in.
#[derive(Debug, Clone)]
pub struct RefineRequest<'a> {
    pub text: &'a str,
    pub app: &'a str,
    pub window_title: Option<&'a str>,
    pub tone: Tone,
    pub signals: RefineSignals,
}

/// Why a refine call did not produce usable text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RefineError {
    #[error("no API key. Set AZURE_API_KEY; Capture never stores it (charter invariant 11)")]
    MissingKey,
    #[error("network error: {0}")]
    Network(String),
    #[error("provider returned {status}: {message}")]
    Provider { status: u16, message: String },
    #[error("could not read the provider's response: {0}")]
    Decode(String),
    #[error("provider returned an empty refinement")]
    Empty,
}

/// Cloud or local cleanup behind one seam (§7.5).
pub trait TextRefiner: Send + Sync {
    /// Stable name for diagnostics (§8.2).
    fn name(&self) -> &str;

    /// Transform one deterministic transcript. One attempt; no retry.
    fn refine(&self, req: &RefineRequest<'_>) -> Result<String, RefineError>;
}

/// Identity refiner — §7.5's raw mode and the offline fallback.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullRefiner;

impl TextRefiner for NullRefiner {
    fn name(&self) -> &str {
        "null"
    }

    fn refine(&self, req: &RefineRequest<'_>) -> Result<String, RefineError> {
        Ok(req.text.to_owned())
    }
}

/// Test double: returns a fixed string, or fails on demand.
#[derive(Debug, Clone)]
pub struct ScriptedRefiner {
    label: &'static str,
    reply: Result<String, RefineError>,
}

impl ScriptedRefiner {
    #[must_use]
    pub fn returns(text: impl Into<String>) -> Self {
        Self {
            label: "scripted",
            reply: Ok(text.into()),
        }
    }

    #[must_use]
    pub fn fails(err: RefineError) -> Self {
        Self {
            label: "scripted",
            reply: Err(err),
        }
    }
}

impl TextRefiner for ScriptedRefiner {
    fn name(&self) -> &str {
        self.label
    }

    fn refine(&self, _req: &RefineRequest<'_>) -> Result<String, RefineError> {
        self.reply.clone()
    }
}

/// Build the chat messages for a refine call: versioned system prompt, then one user turn.
#[must_use]
pub fn user_message(req: &RefineRequest<'_>) -> String {
    let mut parts = Vec::new();
    parts.push(format!("prompt_version: {PROMPT_VERSION}"));
    if !req.app.is_empty() {
        parts.push(format!("app: {}", req.app));
    }
    if let Some(title) = req.window_title.filter(|t| !t.is_empty()) {
        parts.push(format!("window_title: {title}"));
    }
    if req.tone != Tone::Default {
        parts.push(format!("tone: {:?}", req.tone));
    }
    let hints = signal_hints(&req.signals);
    if !hints.is_empty() {
        parts.push(format!("focus: {hints}"));
    }
    parts.push(String::new());
    parts.push(req.text.to_owned());
    parts.join("\n")
}

fn signal_hints(signals: &RefineSignals) -> String {
    let mut bits = Vec::new();
    if signals.filler {
        bits.push("remove filler");
    }
    if signals.self_correction {
        bits.push("resolve self-corrections");
    }
    if signals.enumeration {
        bits.push("structure the enumeration");
    }
    if signals.unstructured {
        bits.push("add light structure / punctuation");
    }
    if signals.tone {
        bits.push("match the requested tone");
    }
    if signals.length {
        bits.push("tighten long dictation");
    }
    bits.join("; ")
}

/// Expose the system prompt for the Azure body builder and for tests.
#[must_use]
pub fn system_prompt() -> &'static str {
    SYSTEM_PROMPT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req<'a>(text: &'a str) -> RefineRequest<'a> {
        RefineRequest {
            text,
            app: "notepad.exe",
            window_title: None,
            tone: Tone::Default,
            signals: RefineSignals::default(),
        }
    }

    #[test]
    fn null_refiner_returns_the_input_unchanged() {
        let out = NullRefiner.refine(&req("already fine")).unwrap();
        assert_eq!(out, "already fine");
        assert_eq!(NullRefiner.name(), "null");
    }

    #[test]
    fn scripted_refiner_returns_its_fixed_reply() {
        let r = ScriptedRefiner::returns("polished");
        assert_eq!(r.refine(&req("raw")).unwrap(), "polished");
    }

    #[test]
    fn scripted_refiner_can_fail() {
        let r = ScriptedRefiner::fails(RefineError::Empty);
        assert!(matches!(r.refine(&req("raw")), Err(RefineError::Empty)));
    }

    #[test]
    fn user_message_carries_the_deterministic_text_and_prompt_version() {
        let msg = user_message(&req("Milk\neggs."));
        assert!(msg.contains("prompt_version: 1"));
        assert!(msg.contains("app: notepad.exe"));
        assert!(msg.contains("Milk\neggs."));
        assert!(!msg.contains("window_title:"));
    }

    #[test]
    fn window_title_is_omitted_unless_provided() {
        let mut r = req("hi");
        r.window_title = Some("Secret doc.docx");
        let msg = user_message(&r);
        assert!(msg.contains("window_title: Secret doc.docx"));
    }

    #[test]
    fn signal_hints_narrow_the_user_message() {
        let mut r = req("um hello");
        r.signals.filler = true;
        let msg = user_message(&r);
        assert!(msg.contains("focus: remove filler"));
    }

    #[test]
    fn empty_signals_report_as_none() {
        assert!(!RefineSignals::default().any());
        assert!(
            RefineSignals {
                filler: true,
                ..RefineSignals::default()
            }
            .any()
        );
    }

    #[test]
    fn the_system_prompt_forbids_preamble() {
        assert!(system_prompt().contains("Return ONLY the cleaned text"));
        assert_eq!(PROMPT_VERSION, "1");
    }

    #[test]
    fn the_refine_deadline_is_positive_and_provisional() {
        assert!(REFINE_DEADLINE.as_secs() >= 2);
        assert!(REFINE_DEADLINE.as_secs() <= 30);
    }
}

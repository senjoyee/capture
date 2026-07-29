//! **The one config table.**
//!
//! Charter invariant 7: no model ID, endpoint URL, or price appears anywhere else in this
//! codebase or its documentation. Every entry here was checked against the provider's own
//! documentation on the date below — not written from recall, and not copied from a blog
//! or a search summary.
//!
//! Whispr is the cautionary case. Its README documents `gpt-4o-mini`; `store.rs:35`
//! defaults to `gpt-5.4-mini`. Its README documents `Ctrl+Alt+Space`; `lib.rs:105`
//! registers `Ctrl+Shift+W`. Drift is the default state, not an accident, and it happened
//! inside one small project.
//!
//! ## Rules for editing this file
//!
//! 1. Open the provider's current documentation and read the value. Do not write one you
//!    remember, and do not trust a search result summarising the docs.
//! 2. Update [`VERIFIED_ON`].
//! 3. Nothing outside this module may branch on a specific model ID. Code depends on
//!    [`SttModel`]'s *capabilities* — [`SttModel::streaming`], [`SttModel::price_per_minute_usd`]
//!    — never on its name.

/// The date every value in this file was last checked against provider documentation.
///
/// Surfaced in diagnostics (§8.2). A stale date is the signal to re-check, since model
/// availability and price change faster than anyone updates prose.
pub const VERIFIED_ON: &str = "2026-07-28";

/// A transcription model offered by a provider.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SttModel {
    /// The identifier sent to the API. Opaque to the rest of the codebase.
    pub id: &'static str,
    /// Human-readable name for the settings UI (§8.2).
    pub label: &'static str,
    /// USD per minute of audio.
    pub price_per_minute_usd: f64,
    /// Whether the model can return partial transcripts as audio arrives, which is what
    /// §5.1 needs to make G1's budget reachable.
    pub streaming: Streaming,
}

/// What kind of streaming a model supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Streaming {
    /// Batch only: the whole file is uploaded, then transcribed.
    None,
    /// Transcript deltas are returned while a *completed* recording is processed. Helps
    /// perceived latency but does not overlap transcription with speech.
    OverUpload,
    /// A live session that accepts audio as it is captured. This is the one §5.1 and §7.3
    /// are designed around.
    Live,
}

/// Transcription endpoint for completed recordings.
pub const OPENAI_TRANSCRIPTIONS_URL: &str = "https://api.openai.com/v1/audio/transcriptions";

/// Maximum upload accepted by the transcription endpoint.
///
/// At 16 kHz mono 16-bit PCM this is roughly 13 minutes of audio, far beyond the
/// 15-second utterance G1 is specified against — but a locked recording (§7.8) has no
/// upper bound, so the limit is enforced rather than assumed.
pub const OPENAI_MAX_UPLOAD_BYTES: usize = 25 * 1024 * 1024;

/// Environment variable Phase 1 reads the API key from.
///
/// Invariant 11: secrets never touch plaintext storage. Reading the process environment
/// is not storage — Capture never writes this value anywhere. Windows Credential Manager
/// storage arrives in Phase 6 (§7.7), and this constant is the single place that changes.
pub const OPENAI_KEY_ENV: &str = "CAPTURE_OPENAI_API_KEY";

/// Models available for transcription, in the order the settings UI should present them.
pub const OPENAI_STT_MODELS: &[SttModel] = &[
    SttModel {
        id: "gpt-transcribe",
        label: "GPT Transcribe (recommended)",
        price_per_minute_usd: 0.0045,
        streaming: Streaming::OverUpload,
    },
    SttModel {
        id: "gpt-4o-mini-transcribe",
        label: "GPT-4o mini Transcribe (cheapest)",
        price_per_minute_usd: 0.003,
        streaming: Streaming::OverUpload,
    },
    SttModel {
        id: "gpt-4o-transcribe",
        label: "GPT-4o Transcribe",
        price_per_minute_usd: 0.006,
        streaming: Streaming::OverUpload,
    },
    SttModel {
        id: "gpt-live-transcribe",
        label: "GPT Live Transcribe (real-time sessions)",
        price_per_minute_usd: 0.017,
        streaming: Streaming::Live,
    },
    SttModel {
        id: "whisper-1",
        label: "Whisper v1 (legacy)",
        price_per_minute_usd: 0.006,
        streaming: Streaming::None,
    },
];

// ---------------------------------------------------------------------------
// Azure OpenAI
// ---------------------------------------------------------------------------
//
// Values below come from the user's own resource configuration
// (`C:\GenAI\meeting-scribe\config.yaml`), which records them as verified against the
// live endpoint on 2026-07-28. Deployment names are chosen by whoever created them and
// need not match any published model id, so they cannot be inferred — they must be read
// from the resource.

/// Resource base URL. The `/openai/deployments/...` path is built in code.
pub const AZURE_ENDPOINT: &str = "https://ai-joyeesen-5297.cognitiveservices.azure.com";

/// API version pinned for the transcription endpoint.
pub const AZURE_API_VERSION: &str = "2024-06-01";

/// Environment variable the Azure key is read from.
///
/// Deliberately the same name the user's other project uses, so one already-set variable
/// serves both. Invariant 11 applies unchanged: Capture reads it and never writes it.
pub const AZURE_KEY_ENV: &str = "AZURE_API_KEY";

/// An audio model deployed on the Azure resource.
///
/// Carries no price: Azure bills against the subscription at its own rates, and quoting a
/// number from the OpenAI table would be worse than quoting none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AzureDeployment {
    /// The deployment name as created on the resource — this goes in the URL path.
    pub name: &'static str,
    pub label: &'static str,
}

/// Audio deployments present on the resource.
///
/// Read from the live resource on 2026-07-29 via
/// `GET {endpoint}/openai/deployments?api-version=2023-03-15-preview`. Note the api-version:
/// the data-plane deployments listing 404s on 2024-06-01, which is the version used for
/// transcription itself.
///
/// **There is no realtime or live transcription deployment on this resource.** Nothing in
/// the list streams audio as it is captured, so §5.1's overlap of transcription with
/// speech — the basis of G1's budget — cannot be served here as configured. See
/// [`TranscriptionSpeed::Live`].
pub const AZURE_AUDIO_DEPLOYMENTS: &[AzureDeployment] = &[
    AzureDeployment { name: "gpt-4o-mini-transcribe", label: "GPT-4o mini Transcribe" },
    AzureDeployment { name: "whisper", label: "Whisper" },
];

/// Chat deployments present on the resource, for Phase 4's conditional refine pass.
///
/// Listed from the same query. Recorded now because the listing was made now; Phase 4
/// re-verifies before depending on any of them.
pub const AZURE_CHAT_DEPLOYMENTS: &[AzureDeployment] = &[
    AzureDeployment { name: "gpt-5.4-mini", label: "GPT-5.4 mini" },
    AzureDeployment { name: "gpt-5.4-nano", label: "GPT-5.4 nano" },
    AzureDeployment { name: "gpt-5.4", label: "GPT-5.4" },
    AzureDeployment { name: "gpt-5.6-luna", label: "GPT-5.6 Luna" },
    AzureDeployment { name: "DeepSeek-V4-Flash", label: "DeepSeek V4 Flash" },
];

/// The audio deployment used unless the user picks another.
///
/// `gpt-4o-mini-transcribe`, chosen over `whisper` on transcription quality. Both are
/// deployed on the resource and both are verified working against it.
#[must_use]
pub fn default_azure_deployment() -> AzureDeployment {
    AZURE_AUDIO_DEPLOYMENTS[0]
}

/// Look up an audio deployment by the name it was created with on the resource.
///
/// The lookup lives here rather than at the call site so that invariant 7 holds in the
/// direction it actually breaks: a caller comparing against a string literal it wrote
/// itself is a second place that names a model.
#[must_use]
pub fn azure_audio_deployment(name: &str) -> Option<AzureDeployment> {
    AZURE_AUDIO_DEPLOYMENTS.iter().copied().find(|d| d.name == name)
}

/// The user-facing latency/cost choice (§8.2's Transcription tab).
///
/// Presented as a single checkbox — "transcribe while I speak" — because that is the
/// tradeoff the user actually cares about, and because §8.2 already keeps a separate
/// advanced model picker for anyone who wants to choose an exact entry from the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TranscriptionSpeed {
    /// Transcribe after the key is released. Cheaper, and the post-release wait grows
    /// with how long the user spoke — Whispr's structural problem (§4.1).
    #[default]
    Standard,
    /// Transcribe while the user is still speaking (§5.1), so only the tail remains on
    /// release. This is what makes G1's budget reachable, and it costs more per minute.
    ///
    /// **Not available on the configured Azure resource** — see [`AZURE_AUDIO_DEPLOYMENTS`].
    /// Selecting it currently only affects the OpenAI-direct path.
    Live,
}

/// The model for a given speed preference.
///
/// Selection is by *capability*, never by id: if the table changes, this keeps working,
/// and no code outside this module learns a model name (invariant 7).
#[must_use]
pub fn model_for(speed: TranscriptionSpeed) -> SttModel {
    match speed {
        TranscriptionSpeed::Standard => default_stt_model(),
        TranscriptionSpeed::Live => OPENAI_STT_MODELS
            .iter()
            .filter(|m| m.streaming == Streaming::Live)
            .min_by(|a, b| a.price_per_minute_usd.total_cmp(&b.price_per_minute_usd))
            .copied()
            // The table is asserted to contain a Live model by a test in this module, so
            // this only fires if that test was deleted along with the last such entry.
            .unwrap_or_else(default_stt_model),
    }
}

/// How much more the live path costs, for the checkbox's own label.
///
/// The settings UI should state this rather than making the user divide two numbers —
/// "about 4x the cost" is the information the choice actually turns on.
#[must_use]
pub fn live_cost_multiple() -> f64 {
    model_for(TranscriptionSpeed::Live).price_per_minute_usd
        / model_for(TranscriptionSpeed::Standard).price_per_minute_usd
}

/// The model used when the user has not chosen one.
///
/// Nothing may hardcode this id — read it from here.
#[must_use]
pub fn default_stt_model() -> SttModel {
    OPENAI_STT_MODELS[0]
}

/// Look up a model by id, for settings that persisted a choice.
#[must_use]
pub fn stt_model_by_id(id: &str) -> Option<SttModel> {
    OPENAI_STT_MODELS.iter().copied().find(|m| m.id == id)
}

impl SttModel {
    /// Cost of one dictation of `seconds`, for the diagnostics pane (§8.2).
    #[must_use]
    pub fn cost_usd(&self, seconds: f64) -> f64 {
        self.price_per_minute_usd * seconds / 60.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_model_is_in_the_table() {
        assert!(stt_model_by_id(default_stt_model().id).is_some());
    }

    #[test]
    fn model_ids_are_unique() {
        for (i, a) in OPENAI_STT_MODELS.iter().enumerate() {
            for b in &OPENAI_STT_MODELS[i + 1..] {
                assert_ne!(a.id, b.id, "duplicate model id {}", a.id);
            }
        }
    }

    #[test]
    fn every_model_has_a_plausible_price() {
        for m in OPENAI_STT_MODELS {
            assert!(
                m.price_per_minute_usd > 0.0 && m.price_per_minute_usd < 1.0,
                "{} has an implausible price of {}",
                m.id,
                m.price_per_minute_usd
            );
        }
    }

    #[test]
    fn a_live_streaming_model_exists_for_phase_2() {
        // §5.1 needs one. If a future edit to this table removes the last Live model,
        // Phase 2's design premise is gone and this should fail loudly.
        assert!(
            OPENAI_STT_MODELS.iter().any(|m| m.streaming == Streaming::Live),
            "no live-streaming model available; §5.1 and G1's budget depend on one"
        );
    }

    #[test]
    fn a_typical_dictation_costs_almost_nothing() {
        // Sanity on the units. A 15-second utterance, which is what G1 is specified
        // against, on the default model.
        let cost = default_stt_model().cost_usd(15.0);
        assert!(cost < 0.002, "15 s should cost a tenth of a cent, got ${cost}");
    }

    #[test]
    fn the_speed_toggle_picks_a_live_model_when_ticked() {
        assert_eq!(model_for(TranscriptionSpeed::Live).streaming, Streaming::Live);
    }

    #[test]
    fn the_toggle_defaults_to_the_cheaper_standard_path() {
        assert_eq!(TranscriptionSpeed::default(), TranscriptionSpeed::Standard);
        let standard = model_for(TranscriptionSpeed::Standard);
        assert_ne!(standard.streaming, Streaming::Live);
        assert!(
            standard.price_per_minute_usd < model_for(TranscriptionSpeed::Live).price_per_minute_usd,
            "the unticked default must be the cheaper of the two"
        );
    }

    #[test]
    fn the_live_model_chosen_is_the_cheapest_one_available() {
        // If a pricier live model is ever added, this must not silently start selecting it.
        let chosen = model_for(TranscriptionSpeed::Live);
        for m in OPENAI_STT_MODELS.iter().filter(|m| m.streaming == Streaming::Live) {
            assert!(chosen.price_per_minute_usd <= m.price_per_minute_usd);
        }
    }

    #[test]
    fn the_cost_multiple_is_reportable_to_the_user() {
        let x = live_cost_multiple();
        assert!(x > 1.0, "live must cost more, or the toggle has no downside to explain");
        assert!(x < 100.0, "an implausible multiple suggests a units error in the table");
    }

    #[test]
    fn a_fifteen_second_dictation_is_affordable_either_way() {
        // The numbers behind the checkbox's label.
        assert!(model_for(TranscriptionSpeed::Standard).cost_usd(15.0) < 0.002);
        assert!(model_for(TranscriptionSpeed::Live).cost_usd(15.0) < 0.006);
    }

    #[test]
    fn the_verification_date_is_present() {
        // Not a freshness check — nothing here can know today's date at compile time.
        // It exists so the constant cannot be quietly deleted when someone edits a price.
        assert_eq!(VERIFIED_ON.len(), "YYYY-MM-DD".len());
    }
}

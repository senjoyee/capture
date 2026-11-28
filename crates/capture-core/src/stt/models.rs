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
pub const VERIFIED_ON: &str = "2026-11-27";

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

/// Resource base URL for Azure OpenAI on Cognitive Services.
///
/// Used for transcription and for chat deployments on [`ChatRoute::DeploymentsChat`].
/// DeepSeek on this resource is served from [`AZURE_FOUNDRY_ENDPOINT`] instead — see
/// [`ChatRoute::FoundryV1`].
pub const AZURE_ENDPOINT: &str = "https://ai-joyeesen-5297.cognitiveservices.azure.com";

/// Azure AI Foundry resource base URL (no path).
///
/// Distinct host from [`AZURE_ENDPOINT`]. The user's Foundry snippet (2026-08-08) uses
/// `{this}/openai/v1/` as the OpenAI-client `base_url` for `DeepSeek-V4-Flash`.
pub const AZURE_FOUNDRY_ENDPOINT: &str = "https://ai-joyeesen-5297.services.ai.azure.com";

/// OpenAI-compatible Foundry base URL, including the `/openai/v1/` suffix.
///
/// Matches the Foundry "OpenAI client" example: `base_url` ends with `/openai/v1/`, and the
/// deployment name is sent as the JSON `model` field — no `api-version` query parameter.
pub const AZURE_FOUNDRY_OPENAI_V1: &str =
    "https://ai-joyeesen-5297.services.ai.azure.com/openai/v1/";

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
/// Re-listed from the live resource on 2026-08-08 via
/// `GET {endpoint}/openai/deployments?api-version=2023-03-15-preview` (same listing
/// endpoint as 2026-07-29; transcription's own `2024-06-01` still 404s there). Both
/// audio rows unchanged.
///
/// **There is no realtime or live transcription deployment on this resource.** Nothing in
/// the list streams audio as it is captured, so §5.1's overlap of transcription with
/// speech — the basis of G1's budget — cannot be served here as configured. See
/// [`TranscriptionSpeed::Live`].
pub const AZURE_AUDIO_DEPLOYMENTS: &[AzureDeployment] = &[
    AzureDeployment { name: "gpt-4o-mini-transcribe", label: "GPT-4o mini Transcribe" },
    AzureDeployment { name: "whisper", label: "Whisper" },
];

/// Tuning for the near-live transcript: repeated batch requests while the key is held,
/// shown in the overlay and never typed anywhere (invariant 4).
///
/// Every number here is a provider limit or a tunable guess, so it lives in this table
/// (invariant 7) rather than in `stt/live.rs`. The provider facts were read from Microsoft
/// Learn on 2026-11-27 (`foundry/openai/quotas-limits`, `foundry-classic/openai/how-to/quota`):
/// the *default* speech-to-text quota is only 3 requests per minute, enforced over 1- or
/// 10-second windows, failed requests count against it, and a 429 carries `retry-after-ms`.
/// The quota actually granted to this deployment is read from the response headers at run
/// time, which is why [`live_available`] takes it as an argument: it was measured at
/// 10000 requests per minute on 2026-11-27, and the feature turns itself off below
/// [`LivePolicy::min_rpm`] rather than starving the final transcription.
///
/// The tunables (silence threshold, window sizes) are guesses to be adjusted against real
/// speech, not facts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LivePolicy {
    /// Minimum gap between two looks at the audio.
    pub interval_ms: u64,
    /// Nothing is sent until this much has been recorded.
    pub min_first_audio_ms: u64,
    /// A request needs at least this much audio it has not already covered.
    pub min_new_audio_ms: u64,
    /// Below this RMS a window is treated as silence and not sent. Silence is where the
    /// model invents words.
    pub silence_rms: f32,
    /// When the uncommitted tail reaches this length it is committed and frozen.
    pub tail_window_ms: u64,
    /// The commit point is the quietest frame within this much audio before the cut.
    pub commit_search_ms: u64,
    /// Frame length used to find the quietest point.
    pub commit_frame_ms: u64,
    /// How much of the frozen text is sent as `prompt` to carry context into the next window.
    pub prompt_tail_chars: usize,
    /// Per-request timeout. Short: a partial that arrives late is worthless.
    pub timeout_secs: u64,
    /// Safety net on requests in one recording (a locked dictation has no other bound).
    pub max_requests: u32,
    /// The feature is unavailable on a deployment allowing fewer requests per minute.
    pub min_rpm: u32,
    /// Skip a tick when the quota has fewer than this many requests left.
    pub skip_below_remaining: u32,
    /// Stop partials this long after a 429 when the response gives no `retry-after-ms`.
    pub cooldown_ms: u64,
    /// Stop partials for the rest of the recording after this many failures in a row that
    /// are not a 429 (a revoked key, a dead network). Failed requests count against quota,
    /// so retrying every tick forever would only burn it.
    pub max_consecutive_failures: u32,
}

/// The near-live policy. See [`LivePolicy`].
pub const LIVE_POLICY: LivePolicy = LivePolicy {
    interval_ms: 1_500,
    min_first_audio_ms: 1_000,
    min_new_audio_ms: 500,
    silence_rms: 0.004,
    tail_window_ms: 8_000,
    commit_search_ms: 1_000,
    commit_frame_ms: 20,
    prompt_tail_chars: 200,
    timeout_secs: 5,
    max_requests: 240,
    min_rpm: 120,
    skip_below_remaining: 10,
    cooldown_ms: 30_000,
    max_consecutive_failures: 3,
};

/// Whether a deployment allowing `rpm` requests per minute can afford the near-live pass.
///
/// 0 means the limit is not known yet (no response has carried the header), which fails
/// closed: the first dictation of a session has no live text.
#[must_use]
pub fn live_available(rpm: u32) -> bool {
    rpm != 0 && rpm >= LIVE_POLICY.min_rpm
}

/// API version for Azure chat completions.
///
/// Separate from [`AZURE_API_VERSION`] (transcription). Microsoft Learn's REST examples
/// still show date-stamped query versions for
/// `/openai/deployments/{id}/chat/completions`; `2024-10-21` is the GA data-plane release
/// that documents chat completions. **Whether every row below accepts this version is
/// settled by Step 8's live `refine_check`, not by this listing.**
pub const AZURE_CHAT_API_VERSION: &str = "2024-10-21";

/// How a chat deployment wants its length / sampling fields spelled.
///
/// Provisional from Microsoft Learn's reasoning-models page (read 2026-08-08): GPT-5.x
/// reasoning deployments take `max_completion_tokens` and reject `temperature` /
/// `max_tokens`. DeepSeek is [`ParamStyle::Classic`] — the Foundry OpenAI-client example
/// uses the standard chat.completions shape; Step 8's live call still confirms acceptance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamStyle {
    /// `max_tokens` and `temperature` are accepted.
    Classic,
    /// `max_completion_tokens` only; `temperature` / `max_tokens` are rejected.
    Reasoning,
}

/// Latency/cost band for selecting a chat deployment by capability (invariant 7).
///
/// Nothing outside this module may pick a deployment by name string. The refine pass
/// defaults to [`LatencyClass::Fast`] so G1's budget is the first constraint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatencyClass {
    /// Prefer wall-clock speed. Default for the conditional refine pass.
    Fast,
    /// Mid-tier.
    Balanced,
    /// Prefer answer quality over speed.
    Quality,
}

/// Which URL shape serves this chat deployment.
///
/// - [`ChatRoute::DeploymentsChat`] — classic Cognitive Services path with `api-version`.
/// - [`ChatRoute::FoundryV1`] — Azure AI Foundry OpenAI-compatible `/openai/v1/` surface;
///   deployment name goes in the JSON `model` field. Settled for `DeepSeek-V4-Flash` by the
///   user's Foundry snippet on 2026-08-08 (host `*.services.ai.azure.com`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatRoute {
    /// `POST {AZURE_ENDPOINT}/openai/deployments/{name}/chat/completions?api-version=…`
    DeploymentsChat,
    /// `POST {AZURE_FOUNDRY_OPENAI_V1}chat/completions` with `{"model": name, …}`.
    FoundryV1,
}

/// A chat model deployed on the Azure resource, for Phase 4b's conditional refine pass.
///
/// Deliberately not [`AzureDeployment`]: audio only needs name+label, chat needs the
/// wire shape (api-version, param style, route) and a capability class for selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AzureChatDeployment {
    /// The deployment name as created on the resource — this goes in the URL path.
    pub name: &'static str,
    pub label: &'static str,
    pub api_version: &'static str,
    pub params: ParamStyle,
    pub class: LatencyClass,
    pub route: ChatRoute,
}

/// Chat deployments present on the resource that Capture is willing to call.
///
/// Re-listed 2026-08-08. GPT-5.x chat deployments exist on the same resource but are
/// **not** in this table: the user chose DeepSeek as the sole refine model (2026-08-08),
/// and unused rows would leave ParamStyle/route half-guessed. Add a row back only with a
/// Foundry or Cognitive Services snippet that settles the wire shape — same bar DeepSeek met.
pub const AZURE_CHAT_DEPLOYMENTS: &[AzureChatDeployment] = &[
    AzureChatDeployment {
        name: "DeepSeek-V4-Flash",
        label: "DeepSeek V4 Flash",
        // Foundry v1 ignores the query api-version; the field is retained so the type stays
        // uniform. Step 8 must not append `?api-version=` on [`ChatRoute::FoundryV1`].
        api_version: AZURE_CHAT_API_VERSION,
        params: ParamStyle::Classic,
        class: LatencyClass::Fast,
        route: ChatRoute::FoundryV1,
    },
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

/// The chat deployment used for refine unless the user picks another.
///
/// Selected by [`LatencyClass::Fast`], never by a hardcoded name (invariant 7). After the
/// 2026-08-08 Foundry snippet, the first Fast row is `DeepSeek-V4-Flash`.
#[must_use]
pub fn default_chat_deployment() -> AzureChatDeployment {
    AZURE_CHAT_DEPLOYMENTS
        .iter()
        .copied()
        .find(|d| d.class == LatencyClass::Fast)
        .unwrap_or(AZURE_CHAT_DEPLOYMENTS[0])
}

/// Look up a chat deployment by the name it was created with on the resource.
#[must_use]
pub fn azure_chat_deployment(name: &str) -> Option<AzureChatDeployment> {
    AZURE_CHAT_DEPLOYMENTS.iter().copied().find(|d| d.name == name)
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
    fn live_is_unavailable_when_the_limit_is_unknown_or_low() {
        assert!(!live_available(0), "unknown must fail closed");
        assert!(!live_available(3), "the documented default quota is far too low");
        assert!(!live_available(LIVE_POLICY.min_rpm - 1));
        assert!(live_available(LIVE_POLICY.min_rpm));
        assert!(live_available(10_000));
    }

    #[test]
    fn the_live_policy_is_internally_consistent() {
        let p = LIVE_POLICY;
        assert!(p.min_first_audio_ms >= p.min_new_audio_ms);
        assert!(p.commit_search_ms < p.tail_window_ms);
        assert!(p.commit_frame_ms > 0 && p.commit_frame_ms <= p.commit_search_ms);
        assert!(p.min_new_audio_ms < p.tail_window_ms);
        assert!(p.silence_rms > 0.0 && p.silence_rms < 0.1);
        assert!(p.max_requests > 0 && p.timeout_secs > 0);
        // A tick every interval for the whole tail window must stay inside one minute's
        // quota with room to spare for the final transcription.
        assert!(60_000 / p.interval_ms < u64::from(p.min_rpm));
    }

    #[test]
    fn the_verification_date_is_present() {
        // Not a freshness check — nothing here can know today's date at compile time.
        // It exists so the constant cannot be quietly deleted when someone edits a price.
        assert_eq!(VERIFIED_ON.len(), "YYYY-MM-DD".len());
    }

    #[test]
    fn the_default_chat_deployment_is_deepseek_on_foundry_v1() {
        let d = default_chat_deployment();
        assert_eq!(d.class, LatencyClass::Fast);
        assert_eq!(d.name, "DeepSeek-V4-Flash");
        assert_eq!(d.route, ChatRoute::FoundryV1);
        assert_eq!(d.params, ParamStyle::Classic);
        assert!(azure_chat_deployment(d.name).is_some());
    }

    #[test]
    fn chat_deployment_names_are_unique() {
        for (i, a) in AZURE_CHAT_DEPLOYMENTS.iter().enumerate() {
            for b in &AZURE_CHAT_DEPLOYMENTS[i + 1..] {
                assert_ne!(a.name, b.name, "duplicate chat deployment {}", a.name);
            }
        }
    }

    #[test]
    fn the_chat_table_is_deepseek_only() {
        // GPT-5.x rows were dropped 2026-08-08: unused alternatives leave wire facts
        // half-guessed. The resource may still host them; Capture does not call them.
        assert_eq!(AZURE_CHAT_DEPLOYMENTS.len(), 1);
        assert_eq!(AZURE_CHAT_DEPLOYMENTS[0].name, "DeepSeek-V4-Flash");
        assert!(
            AZURE_CHAT_DEPLOYMENTS.iter().all(|d| !d.name.starts_with("gpt-5")),
            "GPT-5 chat rows must not reappear without a settled wire snippet"
        );
    }

    #[test]
    fn deepseek_uses_the_foundry_v1_host_from_the_users_snippet() {
        let d = azure_chat_deployment("DeepSeek-V4-Flash").expect("row present after re-list");
        assert_eq!(d.route, ChatRoute::FoundryV1);
        assert_eq!(d.params, ParamStyle::Classic);
        assert_eq!(d.class, LatencyClass::Fast);
        assert!(AZURE_FOUNDRY_OPENAI_V1.starts_with(AZURE_FOUNDRY_ENDPOINT));
        assert!(AZURE_FOUNDRY_OPENAI_V1.ends_with("/openai/v1/"));
        assert_ne!(AZURE_FOUNDRY_ENDPOINT, AZURE_ENDPOINT);
    }

    #[test]
    fn a_fast_chat_deployment_exists_for_the_refine_default() {
        assert!(
            AZURE_CHAT_DEPLOYMENTS.iter().any(|d| d.class == LatencyClass::Fast),
            "refine defaults to Fast; the table must keep at least one"
        );
    }

    #[test]
    fn latency_class_and_param_style_variants_remain_available() {
        // The enums stay even with one row: settings / a future second model need them,
        // and deleting unused variants would force a wider diff when a row returns.
        let _ = [LatencyClass::Fast, LatencyClass::Balanced, LatencyClass::Quality];
        let _ = [ParamStyle::Classic, ParamStyle::Reasoning];
        let _ = [ChatRoute::DeploymentsChat, ChatRoute::FoundryV1];
    }
}

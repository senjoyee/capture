# Phase 4 (Transform) — implementation plan
_Produced by tier-opus, 2026-08-05. NOT YET APPROVED BY THE USER._

## Headline recommendation
Split Phase 4 into **4a (deterministic, no network)** and **4b (conditional model pass)**, with a
hard stop-or-continue checkpoint between them.

## Verified ground truth (read, not assumed)
1. Baseline green: `cargo test --workspace` = 199 tests. Clippy silent.
2. Latency headroom: Phase 2 exit measured p50 626 / p95 789 (DECISIONS.md 837-848); G1 is
   p50 < 800 / p95 < 1200. So **~175 ms p50 and ~410 ms p95 of headroom** before any model call.
3. **A real corpus exists.** `C:\Users\joyee.sen\AppData\Roaming\com.whispr.app\history.db`
   (40 KB, last written 2026-07-21). Schema read, contents NOT read:
   `dictations(id, ts, process_name, window_title, raw, cleaned, duration_secs)`, **53 rows**.
   Both raw and cleaned, plus app + window title. The whispr *source* directory is gone.
4. Reading the transcript text was **blocked by the sandbox classifier** — correct behaviour, it is
   private dictation history. Consequence: **every numeric threshold below is a hypothesis.**
5. `AZURE_API_KEY` is **unset** in both shells. Deployment re-verification cannot run until set.
6. Azure transcription endpoint already accepts an optional multipart `prompt` biasing field
   (Microsoft Learn reference, updated 2026-06-24). So §7.4.1 is ~5 lines of wire change.
7. `stt/wire.rs:24-41` documents rustls-over-native-tls and env proxy, both established by
   measurement. `wire::agent()` already takes a timeout — that is the deadline mechanism.
8. **Drift hazard:** `dictate.rs:655` calls `deliver()` with a raw transcript from a *second*
   site (the retry). Transform inserted only at line 289 would silently skip retried dictations.
9. `AzureDeployment` (models.rs:132-137) carries only name+label. Chat needs api-version, output
   token param name, latency class.
10. `Refining` overlay state deliberately absent — state.rs:62-65: "a variant that exists and does
    nothing is indistinguishable from a bug at the call site."
11. **Spec conflict in §7.4.3:** decides on "the deterministic output" but says the prompt receives
    "the raw transcript". Sending raw would invite the model to undo dictionary/snippet work.
    Plan sends deterministic output; record the departure.

## Rejected alternatives
- One continuous Phase 4 — puts network work and corpus build ahead of the first user-visible gain.
- Async runtime for `refine` — blocking `ureq` + `wire::agent(deadline)` gives a hard wall-clock cap
  with no runtime. **Cost, stated:** `Esc` cannot abort mid-refine. Same limitation `Transcribing`
  already documents (state.rs:88-103); the deadline bounds it.
- Inject deterministic text then replace it — breaks invariant 6's "one undo unit".

## The latency argument (strongest constraint)
- Model on <50% of dictations → p50 untouched.
- Model on <5% → p95 untouched **only if the refined set were a random sample. It is not.**
  The length trigger selects long dictations, which already had long transcription times. The
  refined set is drawn from the same tail that sets p95, so **p95 degrades below a 5% refine rate.**

Three built-in consequences:
1. Length trigger needs an **upper** bound as well as a lower one.
2. The refiner gets a hard deadline and **does not retry** (deterministic output is already valid;
   a retry doubles the worst case).
3. A fired timeout costs the full deadline and returns nothing — it bounds the worst case, it does
   not improve the expected one. Set its value from measurement (Step 12).

## "Sane" defined before measuring (one place, constants + pinning test)
| Rate | Target band | Outside means |
|---|---|---|
| LLM skip rate | 60-85% | <60 trigger too loose; >85 the pass may not earn its complexity |
| Validation rejection rate | <5% of attempts | >10% prompt or model changed — turn the pass off |
| p95 of refined subset | <1200 ms | refine is breaking G1 for what it touches |
| `meets_g1()` combined | must stay true | the honest headline |

## New dependencies: ZERO
4a needs nothing (edit distance ~30 lines hand-written, same call as the resampler,
DECISIONS.md 2026-07-28). 4b uses `ureq` + `serde_json`, already present under `cloud-stt`.

---

# Steps

## Step 0 — Extract the corpus (manual, user-gated; blocks Step 12 only)
1. User confirms they are happy for old dictation history to be read.
2. Implementer writes an extraction script: opens DB read-only, selects raw/process_name/
   window_title/duration_secs, one JSON object per line, output to scratchpad.
3. **User reviews and deletes anything they do not want in a git repo** (invariant 13's spirit;
   work laptop, `softwareone.com` git identity, CHECKPOINT.md:174).
4. Only then lands at `crates/capture-core/tests/corpus/prototype.jsonl`.
5. Also run a statistics pass — word-count distribution, hit rate of each candidate predicate —
   and paste **aggregate numbers only** into the Step 12 decision record.

**Second, durable corpus source:** add `--record-transcripts <path>` to `dictate.rs`, appending
raw transcript + app + title as one JSON line. This is how "every fixed transcription bug becomes
a permanent test case" actually happens, independent of the prototype's data.

Risk: user declines → 4a still ships on hand-written fixtures; Step 12 slips until live transcripts
accumulate. Blocks nothing before Step 12.

---

# PHASE 4a — deterministic pass

## Step 1 — Vocabulary and snippet types (~18 tests)
**Files:** new `transform/mod.rs`, `transform/vocab.rs`; edit `lib.rs` (add `pub mod transform;`,
update Phase list at line 22).

Plain structs, no serde, no I/O, no file paths: `Term`, `Vocabulary`, `Snippet`, `Snippets`,
plus `Vocabulary::parse(&str)` / `Snippets::parse(&str)` over a plain text format
(`# comment`, one term per line; `cue = expansion`).

**This answers "where does the data come from in Phase 4".** Types live in core and are what
Phase 6's settings struct will hold. *Reading* is done by the harness from a file named by an env
var, defaulting to empty. Phase 6 replaces the caller, not the type. Precedent: `dictate.rs:527-544`
hardcodes the preview app list with a comment saying it belongs in Phase 6.

Also here: `edit_distance(&str,&str) -> usize`, hand-written, with an early-exit bound.

## Step 2 — Snippet expansion (~12 tests)
**File:** new `transform/determ.rs`. Normalized fuzzy cue match (lowercase, strip punctuation,
collapse whitespace, whole-token runs). Expansion inserted **exactly**.

False-positive guards (the real hazard — a cue firing on ordinary speech silently replaces speech):
- Cues under 6 chars must match exactly; longer cues allow edit distance 1 per word.
  **As built, this gates per *word*, not per cue — `determ.rs` is authoritative, not this line.**
  Read literally, the ten-character cue `my address` would fire on the spoken words "by address",
  which is the false positive the guard exists to prevent. Identical to this line for single-word
  cues. See `word_matches` and the test named
  `a_short_word_inside_a_long_cue_still_has_to_match_exactly`.
- Token boundaries only, never inside a word.
- Return a **fired flag**. Step 5 uses it to **hard-skip the model pass** — the user asked for exact
  text and a model must not paraphrase it. Also raises the skip rate, which helps latency.

## Step 3 — Dictionary correction (~14 tests)
**File:** same `determ.rs`. Replace a token only when ALL hold:
token >= 4 chars; distance 1 for terms <=6 chars, 2 up to 10, 3 above; **exactly one** term within
that distance (a tie means guessing); the term's own casing wins ("Kubernetes", not "kubernetes").
One- and two-token terms; longer deferred.

**AS BUILT, `determ.rs` is authoritative and departs from the paragraph above in three ways.
Do not "restore" any of them.**
1. **The ladder is keyed on the shorter of the term and the span, not the term alone.** Read as
   written, the eleven-character `SoftwareOne` gets three edits and the ordinary word *software*
   is exactly three away, so "the software our team uses" is rewritten. The readings differ only
   where the span is shorter than the term — the one direction that puts a common word in reach.
   See `correction_budget` and `a_short_word_is_not_absorbed_into_a_much_longer_term`.
2. **Two words are one span only if separated by whitespace alone.** Tokens bracket the stripped
   word, so the comma in "data, lake" sits in the gap and a phrase replacement would delete it.
   See `span_text` and `punctuation_between_two_words_is_not_swallowed_by_a_phrase_correction`.
3. **A span and a term may disagree on word count, at a one-edit budget** — one space added or
   removed. This is the common real failure (`SoftwareOne` heard as "software one"); anything
   looser reaches ordinary speech. See `CORRECT_JOIN_SPLIT_BUDGET`.

Also as built: an exact match (ignoring case) wins outright rather than counting towards the tie,
so a list holding both `iPhone` and `iPhones` still corrects *iphone*. Two exact matches remain a
tie. **Step 12 must include the min-keying of the ladder in its threshold record.**

Risk: **highest quality risk in 4a.** A wrong correction is invisible until the user reads the
injected text. Tie rule + length floor mitigate; the corpus checks.

## Step 4 — Mechanical fixes, with one deliberate scope cut (~20 tests)
**File:** same `determ.rs`. In: spoken punctuation (period, full stop, comma, question mark,
exclamation mark, new line, new paragraph, colon, semicolon); whitespace; sentence capitalisation;
trailing full stop when no terminal punctuation and over a few words.

Ambiguity rule ("period" is a real word): only convert when the token stands alone between
whitespace, and for terminators only when followed by end-of-text or a capitalised word. Behind a
policy flag, default on; the corpus settles it.

**AS BUILT, `determ.rs` is authoritative and adds two guards this paragraph does not name. Both
narrow what fires; do not remove either.** See `DECISIONS.md`, 2026-08-05, "Mechanical fixes".
1. **A determiner guard.** "Stands alone between whitespace" on its own turns *"a comma splice"*
   into *"a, splice"*. A punctuation word after `a`, `the`, `my`, `one` and sixteen others is left
   as speech. See `MECHANICAL_DETERMINERS`.
2. **Capitalisation compares a term's FIRST WORD**, not the whole term. Step 3 restores `kubectl`
   and this step would capitalise it back; comparing whole terms fixes only single-word ones, so
   `git rebase` keeps the defect. See `a_two_word_term_protects_its_first_word_from_a_capital`.
3. **An abbreviation guard.** `etc.`, `e.g.`, `i.e.`, `vs.`, `approx.`, `cf.`, `al.` do not open a
   sentence. Otherwise *"apples etc. and pears"* gains a capital — a corruption, in a pass that is
   only defensible because its failures are misses. See `MECHANICAL_ABBREVIATIONS`.

**"The corpus settles it" — it did not, and the answer is not "no signal".** The extraction now
counts all nine phrases across the 52 rows and **every count is zero**. That is expected rather
than informative: nobody says "new line" to an app that does not support it. The terminator guard
is kept as written above, but it is **anti-correlated with need** — a transcriber emitting the word
*"period"* is unlikely to capitalise the next word — so **no step may claim terminators work**.
Step 6's demonstration uses `new line`, which is not a terminator and is unaffected.

**The mechanism that could settle it is unbuilt and unowned.** `--record-transcripts <path>` is
listed in **Step 0**, not here, and nothing in `dictate.rs` implements it. Do not write "we will
measure it later" into another document without giving it a step that builds the recorder.

**OUT, deliberately: number and date normalisation.** §7.4.2 lists it. Deferred because "I'll take
two" must not become "I'll take 2" — a silent corruption of meaning. **Recorded as a decision in
DECISIONS.md, 2026-08-05, not as an omission.** Done.

## Step 5 — Pipeline entry point and its report (~10 tests)
**File:** `transform/mod.rs`.
- `Pipeline { vocab, snippets, policy, refiner: Option<&dyn TextRefiner> }`
- `Pipeline::run(&self, raw, ctx) -> Outcome`
- `Outcome { text, report }`
- `Report { deterministic_changed, snippet_expanded, signals, refine }`
- `RefineOutcome { Disabled, Skipped, Accepted, Rejected(Rejection), TimedOut, Failed }`

In 4a the refiner is always `None`, outcome always `Disabled`. The enum exists now so 4b adds no
new shape. Order in `run`: snippets → dictionary → mechanical → (4b) signals → refine → validate.

**AS BUILT, `transform/mod.rs` is authoritative and is three fields smaller than the list above.
See `DECISIONS.md`, 2026-08-05, "The pipeline entry point". The order is exactly as written; the
shape is not.** Rule applied: build a type now only if 4a fully determines its contents.
1. **No `refiner` field.** `TextRefiner` is Step 8. It would also force `Pipeline<'a>`, and that
   lifetime spreads to every holder for a field always `None`. Step 8 picks the ownership.
2. **No `signals` field on `Report`.** `SignalSet`'s thresholds are Step 9's *output*; a
   placeholder now is a guess Step 9 deletes. Same for `RefineOutcome::Rejected(Rejection)`, which
   would need Step 10's `Rejection` — the other four variants are built.
3. **No `ctx` argument to `run`.** Nothing in 4a reads one, and Step 6 would have to construct one
   at both `dictate.rs` call sites — the drift hazard this plan already flags. Add it with the step
   that reads it.

**Also settled here, and Step 4's entry left it open:** the dictionary and mechanical passes **do**
reach inside a snippet expansion — recorded, not fixed, because span tracking means remapping byte
ranges through three passes. Indentation on an expansion's second line is the only visible loss. A
**finding**: the snippet format is one entry per line, so an expansion **cannot contain a line
break** — an email signature is not writable today, and that format decision belongs to Phase 6.

Two cheap-now cleanups taken here: the three per-stage functions are no longer re-exported
(`Pipeline::run` is the entry point), and a leading UTF-8 BOM is stripped in both parsers.

## Step 6 — Wire 4a into the harness at BOTH call sites
**File:** `crates/capture-app/src/main.rs` (was `capture-overlay/examples/dictate.rs`
until the app shell landed 2026-08-10).
One `polish()` helper, called from **line 289 (first attempt) and line 639 (retry)**. Two copies of
"where text becomes final" is where drift starts, and the retry path has been caught once already.

Transform runs **before** `deliver()`, not inside it — `deliver()` shows the Preview pill and
§5.4's guarantee is that previewed text and injected text are the same string.

Add `timeline.mark(Stage::Transform)` immediately after the transform, before `deliver()`.

Loading: `CAPTURE_VOCAB` / `CAPTURE_SNIPPETS` env vars naming plain text files; absent = empty;
parse failure prints and continues with empty rather than refusing to start.

**Done looks like:** a dictation containing "new line" produces a real line break in Notepad, and
the timeline summary shows a `transform` stage reading 0 ms.

---

## >>> CHECKPOINT — STOP OR CONTINUE <<<
Workspace green, ~+75 tests, product visibly better, no network call added.
Put the 4a/4b decision to the user here. CHECKPOINT.md:170 already recommends Phase 5 (durability)
before Phase 4's polish, and 4a may satisfy "polished text" well enough to make that the right order.

---

# PHASE 4b — conditional model pass

## Step 7 — Re-verify chat deployments, extend the config table (~6 tests)
**AS BUILT 2026-08-08:** live re-list confirmed all five chat rows still `succeeded`. New
`AzureChatDeployment` (+ `ParamStyle`, `LatencyClass`, `ChatRoute`, `AZURE_CHAT_API_VERSION`,
`default_chat_deployment`, `azure_chat_deployment`) in `models.rs`; 6 tests. DeepSeek
ParamStyle/route remain provisional for Step 8. Record: `DECISIONS.md` 2026-08-08.
**Files:** `stt/models.rs`, `stt/mod.rs` re-exports.

**Manual first:** user sets `AZURE_API_KEY` in the same PowerShell window everything else runs in.
Then list, taking the endpoint from `AZURE_ENDPOINT` rather than retyping, api-version
`2023-03-15-preview` (models.rs:141-144 records that transcription's `2024-06-01` 404s there):
```powershell
$ep = "<paste AZURE_ENDPOINT from models.rs>"
Invoke-RestMethod -Uri "$ep/openai/deployments?api-version=2023-03-15-preview" `
  -Headers @{ "api-key" = $env:AZURE_API_KEY } |
  Select-Object -ExpandProperty data | Select-Object id, model, status
```
Listing proves existence, **not** that the chat call works — Step 8's `refine_check` is the other half.

New struct (do not reuse `AzureDeployment`): `name`, `label`, `api_version` (chat's differs from
transcription's `2024-06-01`; a newer `v1` data-plane surface also exists), `params: ParamStyle`
(`max_tokens` vs `max_completion_tokens`, and whether `temperature` is accepted — newer reasoning
models changed this; **UNVERIFIED for these deployments**, Step 8's raw 400 settles it),
`class: LatencyClass` (so `default_chat_deployment()` selects by capability, never by name —
models.rs:18-20), possibly `route` (**`DeepSeek-V4-Flash` is not an OpenAI model and Azure AI
Foundry may serve it from a different path. UNVERIFIED.** If the probe 404s, add the field; if
unreachable, drop the row).

Add `AZURE_CHAT_API_VERSION`, `default_chat_deployment()`, `azure_chat_deployment(name)`.
Update `VERIFIED_ON`.

Risk: medium, external. A deployment may have been deleted since 2026-07-29. That is the point of
re-verifying; the fix is to delete the row.

## Step 8 — Refiner trait, null refiner, deadline (~15 tests)
**AS BUILT 2026-08-08:** `refine.rs` / `prompt.rs` / `azure.rs` + `examples/refine_check.rs`.
Live DeepSeek Foundry v1 call HTTP 200 in 2683 ms; Bearer auth; Classic params accepted.
`Pipeline::run` not yet calling a refiner. Record: `DECISIONS.md` 2026-08-08 Step 8.
**Files:** new `transform/refine.rs`, `transform/prompt.rs`, `transform/azure.rs`, new example
`crates/capture-core/examples/refine_check.rs`; small edits to `stt/wire.rs`, `stt/mod.rs`.

```rust
pub trait TextRefiner: Send + Sync {
    fn name(&self) -> &str;
    fn refine(&self, req: &RefineRequest) -> Result<String, RefineError>;
}
```
`RefineRequest { text, app, window_title, tone, signals }`. `text` is the **deterministic output**,
not the raw transcript (see spec conflict 11) — record the departure in DECISIONS.md. Passing
`signals` makes the prompt narrow ("this transcript contains filler; remove it") rather than
open-ended → less rewriting, fewer validation rejections.

Implementations: `NullRefiner` (identity — §7.5's raw mode and offline fallback),
`ScriptedRefiner` (tests), `AzureRefiner`.

**Reuse the HTTP knowledge, minimally:** promote `stt::wire::{agent, provider_message}` from
`pub(super)` to `pub(crate)`, make `mod wire` a `pub(crate) mod`. Two lines. **Do not hand-write a
second `ureq::Agent`** — wire.rs:24-41 documents settings established by measurement. Extract a
`net.rs` only if a third consumer appears.

Two properties making blocking acceptable, both enforced here:
- Agent built as `wire::agent(REFINE_DEADLINE)` → deadline is the HTTP global timeout. Hard cap.
- **Does not call `wire::with_retry`.** One attempt only. Reason in the module docs.

**Feature gating:** `AzureRefiner` under the existing `cloud-stt`, not a new `cloud-refine`.
"No cloud transcription implies no cloud refinement" is a stronger privacy position and avoids a
feature-combination matrix. Record the reasoning.

**Prompt** lives in `prompt.rs` as a constant with a `PROMPT_VERSION` — §7.4.4 says a rising
rejection rate means the prompt or the model changed, and that is only attributable if versioned.

**`refine_check.rs`** mirrors `stt_check.rs` (26 lines): one live request, printing the raw
response body on failure. Settles `ParamStyle` and the DeepSeek route. Note its wall-clock time and
use it to set `REFINE_DEADLINE` in Step 12.

## Step 9 — Trigger predicates (~22 tests)
**AS BUILT 2026-08-08:** `transform/signals.rs` — `detect` / `should_refine`, Length band
30..=90 from corpus p75/p90, snippet veto, synthetic 52-count rate in 15-40%. Tone dark until
Phase 6. 13 tests (plan's ~22 was a ceiling).
**File:** new `transform/signals.rs`. Pure functions → `Signal`; `signals(text, ctx) -> SignalSet`.
Refine when the set is non-empty **AND** no snippet expanded **AND** length within the band.

| Signal | Predicate | Note |
|---|---|---|
| `Filler` | `um`,`uh`,`erm`,`hmm`,`er` at word boundaries | deliberately excludes `like`,`basically`,`actually` — real words |
| `SelfCorrection` | `I mean`, `sorry,`, `no wait`, `scratch that`, `actually,` | comma-anchored to avoid the adverb sense |
| `Enumeration` | >=3 of `first`,`second`,`then`,`next`,`also`,`finally` | threshold a constant, set by corpus |
| `Unstructured` | no terminal punctuation and over N words | the wall of text |
| `Tone` | `tone != Tone::default()` | per-app tone is Phase 6; harness sets from a flag |
| `Length` | word count in `LOWER..=UPPER` | **note the UPPER bound** |

**GUESS, flagged:** the specific thresholds — they come from Step 0's hit-rate run. Land as named
constants with a test asserting the combined refine rate over the corpus falls in 15-40%.

## Step 10 — Validation gate (~28 tests, adversarial per §10.1)
**AS BUILT 2026-08-08:** `validate.rs` + `RefineOutcome::Rejected` + `Pipeline::run_with`.
Rejected refinements return exactly the deterministic string. Wired with Step 9 triggers.
**File:** new `transform/validate.rs`.
`validate(input, output) -> Result<(), Rejection>` with
`Rejection { LengthRatio, Preamble, Wrapped, Refusal, EntityLost }` — returning **which** check
fired is what makes the rate diagnosable rather than just alarming.

1. Length ratio outside a band (start 0.5-1.6, confirm against corpus).
2. Preamble — "Here is", "Here's", "Sure", "Certainly", "Of course", "I've", "I have", "As an AI".
3. Wrapping — quoted or fenced when input was not.
4. Refusal — "I can't", "I cannot", "I'm unable", "I'm sorry, but".
5. Entity retention — digits, capitalised mid-sentence words, ALL-CAPS tokens, URL/email shapes.
   **Digits matter most:** a model quietly changing "£4,500" or "3pm" is a real, invisible defect.

Failure is **silent and fast**: return deterministic text, set `RefineOutcome::Rejected(which)`.
The caller never sees an error (invariant 8).

Tests include: truncation, hallucinated expansion, refusal, echoed instruction, preamble+valid text,
correctly-quoted input staying quoted, a number changed, a name dropped, a URL mangled, and the
whole-pipeline property that a rejected refinement produces **exactly** the deterministic string.

## Step 11 — Counters in metrics.rs + split latency report (~14 tests)  **DONE 2026-08-08**
**AS BUILT:** `Counters` + `Latencies::record_with`; skip/rejection rates behind the same
20-sample floor as G1; report names dominant rejection; `dictate.rs` calls `run_with` with
`AzureRefiner` (soft-off without key); `REFINE_DEADLINE` = 5 s from the 2683 ms probe.
**File:** `crates/capture-core/src/metrics.rs`. Counts, not distributions, but §8.2 lists per-stage
percentiles, skip rate and rejection rate as **one** Diagnostics pane — one report string means one
place the user reads.

- `Counters { dictations, refine_attempted, refine_accepted, refine_timed_out, refine_failed,
  rejected: BTreeMap<Rejection, usize> }`, `Counters::record(&transform::Report)`.
- `skip_rate()`, `rejection_rate()` return `None` below a sample floor, mirroring `meets_g1()`'s
  existing refusal to judge from too few samples (lines 190-198).
- `report()` names the dominant rejection reason.
- Target bands as named constants with a pinning test, like
  `the_g1_thresholds_are_the_ones_product_md_states`.

**Dependency direction:** `metrics` imports from `transform`; `transform` must NEVER import
`metrics`. Transform is pure, metrics is downstream diagnostics. No cycle.

**Split the latency report:** add `Latencies::record_with(&Timeline, refined: bool)`; keep
`record()` delegating with `false`. Report grows two lines (total-when-skipped, total-when-refined)
while `meets_g1()` still judges the combined distribution — the honest headline.

## Step 12 — Measure, and write the decision record  **<< EXIT CRITERION — PARTIAL 2026-08-08**
**AS MEASURED (offline):** 52-row corpus via `corpus_measure` — skip 82.7%, attempt 17.3%,
dominant signal among attempts = length. Deadline 5 s held. **Live 20 dictations still open**
before Phase 4 closes. Step 13 authorised on the offline band.
1. Run the pipeline over the Step 0 corpus offline. Record skip rate, dominant predicate,
   deterministic-change rate.
2. Set `REFINE_DEADLINE` from `refine_check`'s **measured** round trip, not a remembered figure.
3. 20 live dictations with refine on, exactly as Phase 2's exit was measured. Record the split
   latency report, skip rate, rejection rate.
4. Decision record in the existing format (decision / reason / alternatives / tradeoff /
   applies-to) covering at minimum: deferral of number normalisation, sending deterministic output
   rather than raw transcript, the no-retry rule, the blocking-refiner choice, the feature-gating
   choice, and the measured rates against the target bands.

## Step 13 — The `Refining` overlay pill (~7 tests) — **DONE 2026-08-08**
**AS BUILT:** `OverlayState::Refining` mirrors Transcribing; harness shows it only after
`should_refine` is true (peek then `run_with`). `states` example accepts `refining`.
Mirror `Transcribing`: animated, click-through, no dwell, default size. §8.1 calls it "Brief;
skipped entirely when the LLM pass is skipped" — so **the pill must never flash for a dictation
that skipped.** Build last, and only if 4b ships on (state.rs:62-65). If 4b ships off by default,
skip entirely and leave the existing note.
Risk: cross-crate, touches two hardware-verified files. Adds no new window message, so it should
not go near the sent-vs-posted hazard; keep the diff to `state.rs` and `render.rs`.

## Step 14 — Pre-transcription biasing §7.4.1 (~8 tests) — SEQUENCE LAST
**Files:** `stt/wire.rs`, `stt/azure.rs`, `stt/openai.rs`.
Microsoft Learn confirms the transcription endpoint accepts a `prompt` multipart field, and
`wire::build()` already constructs shared multipart fields → **~5 lines of wire change.**

**The question that decides the cost, answer before writing anything:** does the hint vary per
dictation in Phase 4? §7.4.1 says "relevance selection, not the whole list", but relevance needs
per-app rules, which are Phase 6 data. If the Phase 4 hint is a single static vocabulary string it
is **constructor state, not a method parameter**:
`AzureTranscriber::from_env_with_deployment(d).with_bias(hint)` — no trait change, no churn in
`FixedTranscriber`, the two implementations, existing tests, or the harness beyond one builder call.
Only if it must vary per dictation does the trait change, and then the shape is an additive
defaulted method (`transcribe_with_bias`) plus a `supports_bias()` query — a defaulted method that
silently drops the hint is exactly the quiet no-op invariant 17 exists to prevent.

**Keep it last regardless:** a `prompt` hint can leak into the transcript, and nothing validates
transcription output the way the gate validates refiner output. Measure against the corpus before
enabling. **Strongest candidate to split out of Phase 4 entirely** — the exit criterion does not
depend on it.

---

# Risks and unknowns

**Flagged as guesses, not readings:**
- **Every numeric threshold.** Sandbox blocked reading the 53 transcripts. Step 0 converts them.
- **`ParamStyle` for the deployed chat models.** URL shape and the `v1` surface confirmed;
  `max_tokens` vs `max_completion_tokens` and `temperature` acceptance NOT confirmed.
  Step 8's example prints the raw 400 and settles it in one run.
- **Whether `DeepSeek-V4-Flash` is reachable at the OpenAI deployments path.**
- **Whether the chat deployments still exist** (listing is from 2026-07-29).
- **§7.4.1's intent** — static vs per-dictation hint. Decides whether Step 14 is 5 lines or a refactor.

**Risks in the plan itself:**
- Dictionary correction can silently corrupt correct words. Highest quality risk in 4a.
- Spoken punctuation is inherently ambiguous; behind a flag, but a false positive changes meaning.
- **A refine rate above ~5% will move p95, and by less than 5% given the tail correlation.** If
  Step 12 measures above that, the honest options are: tighten the trigger, lower the deadline, or
  record a revision to G1 with evidence — the same three put to the user in DECISIONS.md 2026-07-29.
- Sending the **window title** to the model is sanctioned by §7.4.3, but this is a work laptop.
  Default it OFF in Phase 4; let the user turn it on.
- The harness is hardware-verified code. Steps 6 and 13 touch it. Keep diffs small; re-run the
  display checks if `state.rs` or `render.rs` change.

# Verification
After every step: `cargo test --workspace` and `cargo clippy --workspace --all-targets`.
199 tests today, green, clippy silent. A step is not done until both hold.

**Expected new tests: +110 to +160 → 310-360 workspace-wide.** 4a ~+75 (vocab 18, snippets 12,
dictionary 14, mechanical 20, pipeline 10); 4b ~+90 (models 6, refiner 15, signals 22,
validation 28, metrics 14); overlay +7; biasing +8.

**Known false failure:** clippy `--all-targets` fails with `link.exe … exit code 1104` if the
harness or state walker is still running (CHECKPOINT.md:265). Not a code failure — close the
example or use `--lib`.

**End-to-end 4a:** `cargo run --release -p capture-app`, say a sentence
containing "new line" → real line break in the target window, `transform` stage in the summary at
0 ms. If `transform` is missing from the summary, the mark is in the wrong place.

**End-to-end 4b:** `cargo run --release -p capture-core --example refine_check` → round-trip time
and either refined text or the raw error body. **A 400 naming a parameter is the expected first
result** and is how `ParamStyle` gets settled. Then 20 live dictations. Pass: `meets_g1()` still
true, skip rate 60-85%, rejection rate <5%, refined-subset p95 <1200 ms.

# Put to the user, not decided by the planner
1. Do 4a and stop? (CHECKPOINT.md:170 already recommends Phase 5 before Phase 4's polish.)
2. May the prototype's dictation history be read, and may an approved subset be committed here?
3. Should the window title be sent to the model?
4. Split pre-transcription biasing out of Phase 4?
5. What if a chat deployment has been deleted — delete the row, or redeploy?
6. Confirm number/date normalisation is deferred.

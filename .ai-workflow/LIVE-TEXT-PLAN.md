# Near-live transcript in the overlay — plan (2026-11-27, awaiting approval)

Decision already made by the user: "near-live, no new setup" — repeated calls to the existing batch
Azure deployment while the key is held; display-only; the injected text still comes from the single
full pass at release. No realtime deployment, no OpenAI-direct key.

## Findings

- Baseline `cargo test --workspace` green with the uncommitted Esc changes in the tree.
- Final transcription: one long-lived worker, `sync_channel(1)` (`capture-app/src/session.rs:56-143`, :68).
  Partials must not go through it or the final queues behind them.
- `AzureTranscriber` holds one `ureq::Agent`; `Clone` shares it (`stt/azure.rs:43-45`, `stt/wire.rs:21-22`).
  A partial holding the warm connection at release costs the final ~+170 ms (`wire.rs:52-58`). Partials get their own agent.
- Finals retry 4x on 429 (`wire.rs:68`, :104-124); `wire.rs:93-94` notes 429 after three quick dictations.
- Multipart body has no `prompt` field (`wire.rs:148-179`).
- `MonoAudio` = `Arc<Mutex<Vec<f32>>>` at 16 kHz on the consumer thread (`audio/sink.rs:96`, :156-165).
  Copying from another thread never touches the audio callback; a stall would show as `dropped` (`session.rs:291`).
- Hook generation does not increment on StopAndProcess (`hotkey/hook.rs:120-128`) → a separate recording epoch is needed.
- Overlay `apply()` repositions/rebuilds on every `show()` (`overlay/src/window.rs:353-402`) → text updates need a
  lighter command via `drain_commands` (:338-351).
- `draw_dot/elapsed/hint/meter` centre on `height_dip` (`render.rs:793-892`) → must centre on a fixed status row.
- Sizes only from `size_dip()` (`state.rs:282-293`); keep guard tests at :717 and :755 holding.
- Brief mismatch: Recording pill shows a level meter, elapsed time and "Esc to cancel", not dots (`render.rs:418-448`).
- Startup shortcut passes no args → a CLI flag would not reach login launch. No settings store yet (phase 6).
- Verified against Microsoft docs 2026-11-27:
  - Default speech-to-text audio quota: **3 requests per minute**; message size 20 MB.
  - RPM enforced over 1- or 10-second windows; failed requests count; responses carry
    `x-ratelimit-limit-requests` / `x-ratelimit-remaining-requests`; 429 carries `retry-after-ms`.
  - REST 2024-10-21: `prompt` can "continue a previous audio segment".
- Side findings (out of scope): `AZURE_MAX_UPLOAD_BYTES` is 25 MB (`azure.rs:34`) vs documented 20 MB;
  `Transcribing` doc comment (`state.rs:94-98`) still says Esc cannot cancel.

## Step 0 and step 1 results (2026-11-27)

- Step 0 done: Esc work committed as `4ceeb7e`.
- Step 1 done (uncommitted in tree): `RateObserver` in `stt/azure.rs`, readout in `examples/stt_check.rs`,
  `rpm N` on the session summary line. Measured on the `gpt-4o-mini-transcribe` deployment:
  **limit 10000 requests/min, 9999 remaining**. Gate (≥120) passes by a wide margin. Transcript of 1 s
  silence was `""`. Steps 2-14 approved to proceed.

## Approach

Committed prefix + rolling tail, on its own long-lived thread with its own connection pool, gated by the observed
rate limit. Each tick (≥1.5 s apart) sends only audio since the last commit point. When the tail reaches 8 s, the end
snaps to the quietest 20 ms frame in the last 1 s; that text freezes and the next request starts there with the frozen
text's tail as `prompt`. Display = frozen + latest tail. Cost flat at ~4–5x today's audio.

Rejected: whole-recording-so-far (quadratic: ~5.5x at 15 s, 20x at 60 s, 60x at 3 min); sliding window with text
stitching (seam errors); capped duration (no feedback on long locked dictations; a per-recording cap kept as safety
net); partials in the existing Worker; sharing the final's Agent.

## Steps

0. Commit the verified Esc work first (exclude `status-out.txt`). Needs user go-ahead.
1. **Gate: measure the rate limit.** `stt/azure.rs`: parse rate headers on 2xx into a shared
   `RateObserver { limit, remaining: Arc<AtomicU32> }` (0 = unknown); `with_observer`, `rate_observer()`.
   `capture-core/examples/stt_check.rs` prints "N requests/min, M remaining". `session.rs` appends `rpm N` to the
   per-dictation summary. **If N < 120, stop and decide with the user** (raise the limit in the Azure portal, use the
   `whisper` deployment for partials if its limit is high, or drop the feature).
2. Config table `stt/models.rs`: `LivePolicy` / `LIVE_POLICY` — interval 1500 ms, min first audio 1000 ms, min new
   audio per tick 500 ms, silence RMS 0.004, tail window 8000 ms, commit search 1000 ms in 20 ms frames, prompt tail
   200 chars, timeout 5 s, max 240 requests/recording, `min_rpm` 120, skip tick when remaining < 10, 429 cooldown 30 s
   or `retry-after-ms`. `live_available(rpm)` false for 0 or < min_rpm. Update `VERIFIED_ON`, cite quota pages. Tests.
3. Wire: `wire.rs` `build()` takes `prompt: Option<&str>` (CR/LF → spaces). `stt/mod.rs` trait
   `transcribe_once(samples, format, prompt)` defaulting to `transcribe`. `azure.rs`: single attempt, no retry;
   `AzureTranscriber::for_live(deployment, observer)` builds a **new** agent. Tests.
4. `audio/sink.rs`: `MonoAudio::copy_range(start, end)` clamped, lock held only for the copy. Tests.
5. New `stt/live.rs` pure planner: `LivePlanner::{new, next, on_reply, on_failure, display}`, `quietest_frame`, `rms`,
   `RateGate::allows`. Unit tests (nothing before 1 s, nothing on silence, commit lands in silent gap, committed text
   immutable, stale seq ignored, prompt tail at word boundary, request cap) + seeded property test (window invariants,
   total audio sent ≤ 6x recording).
6. Same file, `LiveTranscriber`: one `capture-live` thread for app lifetime; `Begin{epoch,audio}`, `End`, `Shutdown`;
   shared `current: AtomicU64` set to 0 synchronously in `end()`; deliver `LiveUpdate{epoch,text}` only if current ==
   epoch else count `dropped_stale`; 429 → cooldown, stop partials for this recording; `Drop` joins. Tests with a
   blocking fake; `tests/leaks.rs` 500 begin/end cycles, thread count flat.
7. `metrics.rs`: `LiveStats` + `cost_multiple()`; `record_with(&t, refined, live)`; report splits live-on/off. Tests.
8. Overlay `state.rs`: `Recording{since,locked,live:Option<Arc<str>>}`, `Transcribing{since,live}`; `None` = today's
   380×64 pill. `LIVE_WIDTH_DIP=560`, `LIVE_HEIGHT_DIP=116` fixed from key-down. `live_text_area()`,
   `with_live_text()`, `tail_for_display(text,150)` char-safe with leading "…". Tests; `Refining` unchanged.
9. `render.rs`: `STATUS_ROW_DIP`; status widgets centre on it. Live text format 14 DIP, wrap, far paragraph alignment,
   clip. Recording full white, Transcribing alpha 0.55, empty → dim "…".
10. `window.rs`: `Command::LiveText(Arc<str>)` → replace state + `redraw` only (no apply/reposition/rebuild).
    `lib.rs`: `Overlay::set_live_text`.
11. `examples/states.rs`: `recording-live`, `recording-live-empty`, `transcribing-live` parks. Check at 100%/150%
    and across monitors.
12. `tray.rs`: checkable "Show words while speaking (uses more Azure)", `TrayCommand::LiveText(bool)`,
    `Tray::set_live(enabled, available)`, greyed with "unavailable — Azure allows N requests/min" when too low.
    `LIVE_TEXT_DEFAULT: bool = true` in `main.rs`, moves to phase 6 Settings (invariant 14). Session-only until then.
13. Wiring `main.rs` + `session.rs`: one `RateObserver`; final transcriber `.with_observer`, second `for_live`.
    Begin on StartCapture when enabled and available; carry on Locked; `end()` **before** `engine.end` on
    StopAndProcess and show `Transcribing{live: last}`; `end()` on Discard, CloseAudioStream, Quit, replaced path;
    Recovery/Retry `live: None`; drain updates next to `set_level`, accept only matching epoch while recording.
    Comment: no partial reaches `present`, `land` or the queue. `cargo test --workspace` green.
14. Docs: DECISIONS.md entry; PRODUCT.md §5.1 (near-live is not §5.1; G1 stays 800/1200) and §8.1; CLAUDE.md
    structure line for `stt/live.rs`; CHECKPOINT.md deferral item superseded.

## DECISIONS.md entry outline

"2026-11-xx - Near-live partial transcript from the batch deployment; display-only". Decision, reason (feedback
that you are heard, no new setup), partially reverses the 2026-07-29 deferral (display half only) and the 2026-07-30
reduced-Transcribing note, does not revise G1 or satisfy §5.1. Alternatives as above. Tradeoff: ~4–5x audio sent,
words ~1.5–3 s behind, tail text may change, needs ≥120 RPM. Measured A/B numbers recorded here.

## Risks

1. Rate limit (highest) — 3 RPM default documented; actual value measured in step 1.
2. Partial and final share the limit window; a 429 on the final costs ≥200 ms. A/B check proves it doesn't happen.
3. Corporate proxy resets — partials don't retry; `LiveStats.failed` shows the rate.
4. Unverified: `prompt` behaviour on `gpt-4o-mini-transcribe` at api-version 2024-06-01; billing minimum per request;
   minimum audio length; exact price.
5. Silence threshold and commit point are tunable guesses; hallucination on near-silence reduced, not eliminated.
6. In-flight partial can't be aborted (blocking ureq), bounded by 5 s timeout; result dropped by epoch.
7. DirectWrite far-alignment clipping not yet seen on screen; `tail_for_display` bounds it regardless.
8. First dictation per session has no live text (limit unknown until first response) — fail-closed.
9. Partial text is raw; vocabulary/snippets apply only to the final.

## Verification

1. `cargo test --workspace` green incl. new tests and `tests/leaks.rs`.
2. `cargo clippy --workspace --all-targets` no new warnings.
3. Step 1 gate: summary shows `rpm N`, N ≥ 120.
4. Visual: three `states` parks at 100%/150%, two monitors.
5. Live, one check per message: speak 10 s (words within 2–3 s); Esc mid-sentence (nothing typed later); release
   (typed text is the final); lock + 60 s (cost ≤5x); tray toggle off (today's pill).
6. G1 A/B: 20 dictations off, 20 on. Pass: live-on p50 < 800 ms, p95 < 1.2 s; transcribe p50 within +50 ms;
   no extra retries; `rate_limited` = 0; `dropped` = 0.

Sources: learn.microsoft.com/en-us/azure/foundry/openai/quotas-limits ;
learn.microsoft.com/en-us/azure/foundry-classic/openai/how-to/quota ; learn.microsoft.com/en-us/azure/foundry/openai/reference

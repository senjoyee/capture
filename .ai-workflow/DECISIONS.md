# Decisions

Dated architectural decisions with reasoning, alternatives, and tradeoffs. Format carried
forward from the Whispr repo, which had no git history and for which this file was the only
design record.

---

### 2026-07-28 - Rebuild as Capture; Whispr is evidence, not a starting point

Decision:
Build a new product, Capture, at `C:\GenAI\capture`. Treat the Whispr prototype at
`C:\GenAI\whispr` as requirements evidence and a defect catalogue. Carry forward no code except
the push-to-talk state machine in `hotkey.rs`, which is ported with a `Cancel` state added.

Reason:
Whispr's feature list is right and its architecture is wrong in ways that are structural rather
than incremental. The pipeline is entirely serial and starts only after the user stops speaking,
so post-release latency scales with utterance length. Focus is captured after release and never
re-verified before injection. There is no abort path. A task is leaked on every recording. The
API key is stored in plaintext. None of these are fixed by refactoring; the first three require
a different pipeline shape and the product competes primarily on exactly those axes.

Alternatives Considered:
- Refactor Whispr in place: the serial-pipeline and focus-verification problems reach into every
  module; the result would be a rewrite wearing the old repo's structure.
- Keep the Rust backend, replace only the pipeline: closer, but the audio layer violates realtime
  discipline (locks and allocation in the cpal callback) and the store layer needs replacing for
  secrets anyway. Little survives.

Tradeoff:
Discards working code, including a competent Win32 overlay implementation and a complete React
settings UI (~1,150 lines) that is genuinely good reference material. Phase 6 should read it
rather than reinvent the form layouts.

Applies To:
- All work in `C:\GenAI\capture`
- The status of `C:\GenAI\whispr` (reference only, not maintained)

---

### 2026-07-28 - Rust core, native Win32 overlay, Tauri for settings only

Decision:
Split into `capture-core` (Rust library, no UI dependency), a native Win32 layered-window
overlay, and a Tauri 2 + React settings window created lazily on first open.

Reason:
Nothing on the latency-critical path benefits from a webview — audio capture, keyboard hooking,
HWND work and `SendInput` are all Win32 and better expressed directly in Rust. Whispr renders a
280×48 status pill as a full WebView2 instance, which puts a browser engine on the critical path
and makes WebView2 a hard dependency for the latency-sensitive UI. The settings window is forms
and tables, is not on any hot path, and has a working React reference implementation; rewriting
it in an immediate-mode GUI would cost productivity for no user-visible gain.

Alternatives Considered:
- Tauri for everything (Whispr's shape): see above.
- Fully native, including settings in egui or raw Win32: removes the WebView2 dependency entirely
  and yields one small binary. Rejected on settings-UI productivity. Revisit if WebView2 turns
  out to be a real deployment blocker in the target environment.
- .NET 8 + WinUI 3: best-in-class UI Automation and DPAPI bindings and a faster settings UI in
  C#. Rejected because GC pauses in a realtime audio capture path are a poor fit and it discards
  the good Rust audio and PTT work.
- Electron: wrong on every axis for a latency-critical tray utility.

Tradeoff:
A hand-rolled layered window means owning per-monitor DPI awareness, scaling, redraw and
invalidation, font rendering, and theme changes — all of which WebView2 currently provides
correctly, for free, across a display-configuration matrix (mixed-DPI multi-monitor, hotplug,
RDP) that is genuinely awkward on Windows. This is a deliberate cost, not a free win. Budget
real time for Phase 3.

Applies To:
- Repository and crate layout
- Phase 3 (overlay) and Phase 6 (settings UI)

---

### 2026-07-28 - No model IDs outside a single verified config table

Decision:
No model identifier, endpoint URL, or price appears anywhere in the codebase or documentation
except one config table, populated by checking current provider documentation at the time it is
written. STT and text refinement sit behind traits; no code path may depend on a specific model.

Reason:
Whispr already demonstrates the failure mode. Its README documents `gpt-4o-mini` and
`Ctrl+Alt+Space`; the code defaults to `gpt-5.4-mini` (`store.rs:35`) and registers
`Ctrl+Shift+W` (`lib.rs:105`). Model IDs, streaming support and pricing change faster than
documentation gets updated, and faster than any model's training data. Writing them from recall
guarantees they are wrong at some point and makes it unclear when.

Alternatives Considered:
- Document current models inline and keep them updated: this is what Whispr attempted; it drifted
  within a single project.

Tradeoff:
One extra indirection when adding a provider, and a hard requirement to check documentation
before implementation rather than writing plausible-looking identifiers immediately.

Applies To:
- `capture-core::stt`, `capture-core::transform`
- `PRODUCT.md` §7.5, `CLAUDE.md` invariant 7

---

### 2026-07-28 - Local-first transcription is a supported path, not a fallback

Decision:
On-device speech-to-text is a first-class path with cloud as an opt-in accuracy upgrade, rather
than cloud-only with no local option.

Reason:
Whispr's README targets corporate laptops while sending every dictated word to a third-party API
and storing the key in plaintext. That combination is not defensible in the environment it
claims to serve. A local path also removes per-dictation cost, works offline, and for short
utterances is likely to beat a network round trip on latency, which serves the primary
competitive axis.

Alternatives Considered:
- Cloud-only (Whispr's approach): simpler, better accuracy ceiling, unacceptable privacy posture
  for the stated target user.
- Local-only: removes the accuracy ceiling that cloud models provide for difficult audio and
  unusual vocabulary.

Tradeoff:
Model files to ship or download, hardware variability to handle, and an accuracy floor below the
best cloud models. Engine selection is deferred to implementation and must be decided on measured
latency and accuracy on the user's own vocabulary and hardware, not reputation.

Applies To:
- Phase 1 and Phase 2
- `PRODUCT.md` §5.6, §9.1

---

### 2026-07-17 - iOS as separate keyboard product (not Tauri mobile)

*Carried forward from the Whispr repo. Still current, still deferred.*

Decision:
Ship phone "dictate into other apps" as a new iOS custom-keyboard product inspired by Whispr. Do
not enable iOS/mobile targets in the existing Tauri Windows app.

Reason:
Whispr's Windows value is system-wide hotkey + inject into the focused app. iOS cannot mirror
that via Tauri; the closest legal UX is a keyboard extension that inserts text into the current
field. Keeping a separate product avoids fighting the platform and keeps the desktop app focused.

Alternatives Considered:
- Tauri mobile / wrap existing app: does not provide global hotkey or cross-app inject; wrong
  abstraction.
- Standalone iOS dictation app (copy/paste only): simpler, but farther from "type into
  Slack/Notes for me."
- PWA: cannot be a system keyboard or insert into other apps.

Tradeoff:
Requires a separate Swift codebase, Mac + Apple Developer account, Full Access + mic permissions,
and one-time user keyboard setup. Shared reuse is concepts (cleanup, dictionary, snippets), not
the Tauri binary.

Applies To:
- Future iOS / mobile work
- Scope of the Capture desktop repo (remains desktop-only)
- MVP path: keyboard insert first; cleanup / dictionary later

Status as of 2026-07-28:
Deferred, not cancelled. Capture's architecture should neither assume nor preclude it. The
deterministic transform layer (`PRODUCT.md` §7.4.2) is the piece most reusable across products,
since it is pure logic with no platform dependency.

---

### 2026-07-28 - The PTT state machine is pure; Esc is a query, not an event

Decision:
Port Whispr's `hotkey.rs` as a pure state machine: `Ptt::handle(Event, Millis) -> Actions`, with
no mutex, no async, no audio recorder and no app handle. Time enters as `Millis(u64)` rather than
`Instant`. `Cancelled` is a real state. Whether `Esc` is swallowed is exposed as a separate query,
`Ptt::consumes_escape()`, rather than being an event the machine handles.

Reason:
Whispr's version is correct, but its correctness lives in a `tokio::Mutex` and a generation counter
that only a running async runtime exercises, so none of it is testable. Three consequences follow
from making it pure:

- `Instant` cannot be constructed at an arbitrary value, only offset from the clock. §10.1 requires
  property tests over random press/release sequences including the timing-dependent double-tap
  window; those need synthesised timelines. With `Millis`, ten simulated minutes of transitions cost
  under a millisecond of wall clock and nothing sleeps.
- `Cancelled` has to be a state rather than a return to `Idle`, because after `Esc` the dictate key
  is still physically down and keyboard auto-repeat delivers further `KeyDown` events. From `Idle`
  the next one starts a fresh recording the user did not ask for. `Cancelled` waits for the release.
- §7.8 requires `Esc` to be intercepted *only* while the dictate key is held — in locked mode the
  user's hands are free and they need `Esc` for dialogs, menus and vim. Modelling it as an ordinary
  event leaves the keyboard hook no way to decide pass-through, so the requirement would break
  silently with every test still passing. As a query the hook asks first, then swallows or forwards.

The generation counter carries over unchanged in spirit: the caller echoes the token back on
`TapTimerFired`, and the machine drops the event if it is stale. Same guard, made explicit.

Alternatives Considered:
- Port it as-is with the mutex: keeps the async ergonomics, keeps it untestable. §10.1 names this as
  one of the two components most worth testing.
- `Esc` as an ordinary event: simpler surface, silently violates §7.8.
- Pause as a side channel rather than a transition: it can arrive mid-recording, so it races.

Tradeoff:
The caller now owns the timer, the clock conversion, and performing the returned actions — roughly
40 lines of glue in the hook layer that Whispr did not need. In exchange every transition, including
the double-tap race, is a unit test.

Applies To:
- `capture-core::ptt`, `capture-core::time`
- `PRODUCT.md` §7.8, §10.1; `CLAUDE.md` invariant 6

---

### 2026-07-28 - One consumer thread for the engine's lifetime; zero per recording

Decision:
`AudioEngine` owns exactly one consumer thread, started when the device opens and joined on
shutdown. A recording is a `begin`/`end` pair carrying a list of sinks — it spawns no thread and no
task. Level metering is computed on that same thread. Sinks are an unordered list, each fed the same
frames independently; one returning an error is dropped and recorded while the others carry on.

Reason:
§4.4 is the archetype the charter calls out: Whispr spawned a 15 Hz level-meter task per recording
with no shutdown path, so every dictation left one behind forever, emitting IPC on the same runtime
that services the latency-critical path. Invariant 3 requires every spawned task to own a
cancellation path. Spawning nothing is strictly stronger than cancelling correctly — there is no
path to get wrong, and the leak test passes trivially rather than by vigilance.

The sink list is a list rather than a tee because §5.5 requires the disk spool to be independent of
the STT session "existing, succeeding, or having been opened at all". Building the consumer with
only the STT sink attached and hanging a spool off it in Phase 5 is the mistake that paragraph
exists to prevent; with a list, Phase 2 adds the spool by registration rather than surgery.

Alternatives Considered:
- A task per recording with a cancellation token: satisfies invariant 3 literally, but keeps a class
  of bug alive that structure can eliminate outright.
- Spool as a tee off the STT sink: fewer moving parts, and exactly the coupling G3 forbids.
- Sinks in a fixed struct rather than a list: type-safe, but makes adding the Phase 2 spool an edit
  to the consumer loop instead of a call site.

Tradeoff:
The consumer thread polls the ring on a 2 ms idle timer rather than being woken by the producer,
which costs a negligible amount of idle CPU and bounds the sink-feed latency. A condvar would remove
the poll but reintroduce a blocking primitive adjacent to the audio path. Revisit if the 2 ms shows
up in the Phase 2 latency instrumentation.

Applies To:
- `capture-core::audio`
- `PRODUCT.md` §4.4, §5.5, §7.3; `CLAUDE.md` invariants 1 and 3
- Phase 2 (streaming STT sink) and Phase 5 (spool sink)

---

### 2026-07-28 - English-only dictation; §9.8 resolved, local/cloud stays a single global setting

Decision:
Capture targets English dictation only. The local-versus-cloud transcription choice is therefore a
single global setting, not a per-language routing decision, and language auto-detect is not needed
to drive engine selection.

Reason:
`PRODUCT.md` §9.8 held this open as the one place where §5.6's local-first recommendation could make
the product *worse* than the prototype: Whispr inherited broad multilingual support for free from
cloud Whisper, local engines generally do not match it, and a bilingual user routed to a local
engine would silently lose their second language. The user dictates in English only, so the failure
mode does not exist and the machinery to avoid it — per-language engine routing, auto-detect
reliable enough to drive it — is not needed.

This also strengthens the local-first decision of 2026-07-28: English is the language local engines
are strongest in, so the accuracy gap that decision names as its tradeoff is at its narrowest here.

Alternatives Considered:
- Build per-language routing anyway, in case a second language is added later: speculative
  complexity on the latency path, and §9.8 asks for a decision now rather than a mechanism.
- Keep multilingual support because cloud Whisper offers it free: it is not free once local is a
  first-class path, and it is not being used.

Tradeoff:
Adding a second dictation language later reopens §9.8 rather than being a settings change. Engine
selection in Phase 1 may legitimately pick an English-only engine, which would make that reopening
an engine swap. Language coverage stops being a criterion in the Phase 1 evaluation, which is a
narrowing of scope, deliberately taken.

Applies To:
- Phase 1 (engine selection), Phase 2
- `PRODUCT.md` §5.6, §9.1, §9.8; supersedes the §3 multilingual row's "treat as a constraint on
  §5.6"

---

### 2026-07-28 - Local by default, cloud behind the traits; build option 2's structure, ship option 3's defaults

Decision:
Local on-device STT is the default and only enabled transcription path. Cloud STT and a cloud text
refiner are implemented behind the `StreamingTranscriber` and `TextRefiner` traits (§7.5) as opt-in
upgrades, both off by default. The conditional LLM pass (§7.4.3) stays off for short clean text, so
day-to-day operation sends nothing off the machine.

Reason:
Three things decided this.

First, measurement of the actual constraint. The LLM pass is the only stage that threatens G1's
p50 (600 ms when this was written; revised to 800 ms on 2026-07-29 — the reasoning below is
unaffected, only the number), and that is true whether it runs locally or in the cloud: cloud
costs a network round
trip, and local costs inference on a machine with no CUDA. §7.4.4 requires the *complete* output
before the validation gate, so it cannot be streamed into the injector to hide the latency. Going
local does not buy latency here; it buys privacy and predictability, at the cost of resident memory
in a tray utility. So the latency answer is not local-versus-cloud at all — it is §5.7's, that the
deterministic pass does the work and the LLM pass is rare.

Second, the target hardware. Intel Core Ultra 7 258V (Lunar Lake), Arc 140V iGPU plus NPU, 32 GB
RAM, no CUDA. That is a good chip for local STT and an awkward one for a resident local LLM, which
makes cloud the more sensible home for the rare refine pass while local remains right for
transcription.

Third, and the reason for keeping cloud in at all: a trait with one implementation is an untested
abstraction. §7.5 is the seam the entire local-first story rests on, and the cheapest time to find
out it is shaped wrong is while there are two implementations exercising it, not in a later phase
when a provider has to be added under pressure.

Alternatives Considered:
- Fully local, no cloud path (option 3): G4 becomes a fact rather than a policy, since no egress
  path exists, and there is no credential to store. Rejected because §5.9's follow-up edit — "make
  that shorter", "more formal" — cannot be done deterministically, and §5.9 is what converts
  dictation from transcription into drafting. Most other cleanup is deterministic or nearly so:
  filler removal is a word list, and punctuation, numbers, dates and whitespace are already
  invariant 9's territory.
- Cloud LLM only, no cloud STT (option 1): the lightest option that still has a cleanup ceiling.
  Rejected only because it leaves `StreamingTranscriber` with a single implementation, and because
  it gives Phase 2 no baseline against which to test §5.6's claim that local beats the network for
  short utterances.
- Cloud-first, as Whispr did: rejected by the local-first decision of 2026-07-28 and by G4.

Tradeoff:
One credential to store in Phase 6, which is invariant 11 work — Windows Credential Manager or DPAPI
— that would be wanted regardless but is now unavoidable. Two provider implementations to maintain
per trait rather than one. §9.2 (which cloud providers genuinely stream, at what latency and price)
becomes a live question for Phase 2 rather than a deferred one, and every model ID and endpoint it
produces goes in the single verified config table per invariant 7.

Applies To:
- `capture-core::stt`, `capture-core::transform`
- Phase 1 (local STT), Phase 2 (streaming, cloud STT), Phase 4 (refiner), Phase 6 (credentials)
- `PRODUCT.md` §5.6, §5.7, §5.9, §7.4.3, §7.5, §9.1, §9.2

---

### 2026-07-28 - Hand-written downmix and resampler rather than a resampler crate

Decision:
Implement downmix-to-mono and rate conversion to 16 kHz in `capture-core::audio::resample`
as a windowed-sinc FIR anti-aliasing filter followed by linear interpolation, rather than
depending on `rubato`. Revisit in Phase 2 against measured recognition accuracy.

Reason:
`rubato` was the intended dependency and is the established Rust resampler. Its 4.0 release
restructured the API around a second crate (`audioadapter`), replaced the fixed-chunk types this
code would have used, and moved to capability traits and an `Indexing` parameter. That is a larger
integration than the problem warrants: the requirement here is one fixed output rate, one output
channel, mono speech, and an input that is nearly always 48 kHz or 44.1 kHz.

Against that narrowness, the part that genuinely needs care is anti-aliasing, and it is directly
testable. Decimating 48 kHz to 16 kHz without a low-pass does not discard the energy above 8 kHz —
it folds it back into the speech band, so a 12 kHz component reappears at 4 kHz as sound that was
never spoken. That damage presents as transcription errors and gets misattributed to the model. The
test suite asserts the rejection directly (a 12 kHz tone attenuated below 0.02 RMS), asserts unit
gain in the speech band, asserts DC gain of exactly 1.0, and asserts that chunking the input does
not change the output — the last because state that fails to carry across calls produces a click at
every buffer boundary.

Linear interpolation for the rate conversion is only defensible *because* the anti-aliasing stage
has already removed the energy near Nyquist. On a raw signal it would be poor, and that dependency
between the two stages is why they are documented together.

Alternatives Considered:
- `rubato` 4.0: correct DSP by people who do this properly, at the cost of two dependencies on the
  latency path and an API learned from scratch. Still the right answer if measurement says the
  hand-written version costs accuracy.
- Pin `rubato` 3.x for its simpler planar API: works, but pinning to a superseded major version to
  avoid learning the current one is a poor reason to carry a dependency.
- Integer decimation only (48 kHz / 3): simpler, and wrong for 44.1 kHz, whose ratio to 16 kHz is
  2.75625.
- No resampling, letting the STT engine handle it: leaves the spool holding native-format audio,
  which §5.5 needs to be re-transcribable, and leaves §4.1's 6-12x upload size unaddressed for the
  cloud path.

Tradeoff:
This is a competent implementation, not a specialist one. Its stopband attenuation and passband
ripple have not been measured against a reference, and its quality claim rests on the tests above
rather than on a filter-design tool. §9.1's Phase 2 evaluation — real accuracy on the user's own
vocabulary, on target hardware — is what decides whether it stays. If it is replaced, the seam is
one struct with a two-method surface.

Applies To:
- `capture-core::audio::resample`
- `PRODUCT.md` §4.1, §9.1; Phase 2

---

### 2026-07-28 - Cloud transcription from Phase 1; supersedes local-by-default

Decision:
Cloud speech-to-text is the default and the path built first. Local on-device STT moves behind the
same `StreamingTranscriber` trait as the opt-in alternative, to be implemented in a later phase.
This reverses the ordering — not the architecture — of the local-first decision of 2026-07-28.

Reason:
The user's call, on their own cost and privacy judgement: usage is expected to be light, and at
$0.0045 per minute of audio the running cost is cents per month. §10 already names cloud as the
faster path to stand up for Phase 1, so this also removes a model download, a several-hundred-
megabyte install decision, and an engine-selection measurement (§9.1) from the critical path to a
working product.

What does not change: the trait seam stays exactly as designed, and local remains in scope. G4
requires that "a fully local mode exists and is a first-class path, not a degraded one", and that
is now a debt to be paid in a later phase rather than a property of the first working build. If
local is ever dropped entirely, G4 has to be restated, and that would be a separate decision.

Alternatives Considered:
- Local first as previously decided: better privacy posture out of the gate and no key to manage,
  at the cost of a model download, engine selection, and slower time to a working product. The
  reason it was chosen originally — that English-only makes local engines strongest — still holds
  and still argues for building it.
- Cloud only, dropping local: would leave `StreamingTranscriber` with one implementation, which the
  decision of 2026-07-28 argues is an untested abstraction, and would contradict G4 as written.

Tradeoff:
Dictated audio leaves the machine by default, which makes §5.2's disclosure, §7.7's per-app history
exclusion, and the eventual local path more important rather than less. An API key must be handled
from Phase 1, so invariant 11 applies immediately: Phase 1 reads the key from the process
environment and never writes it anywhere, with Windows Credential Manager storage landing in
Phase 6 as planned. The 25 MB request limit caps a single dictation at roughly 13 minutes of
16 kHz mono PCM, which is far beyond the 15-second utterance G1 is specified against.

Applies To:
- `capture-core::stt`, Phase 1 and Phase 2
- Supersedes the ordering in "Local-first transcription is a supported path, not a fallback"
  (2026-07-28) and in "Local by default, cloud behind the traits" (2026-07-28)
- `PRODUCT.md` §5.6, §9.1, §9.2, §9.3

---

### 2026-07-29 - Live transcription deferred; batch is the Phase 1 and Phase 2 baseline

Decision:
Ship batch transcription against the Azure `whisper` deployment. Live transcription — audio sent
while the user is still speaking — is deferred to a later phase and kept as a feature, not dropped.

Reason:
Queried directly, the Azure resource has exactly two audio deployments, `whisper` and
`gpt-4o-mini-transcribe`. Neither accepts audio as it is captured; both take a completed recording.
So §5.1's overlap of transcription with speech cannot be served by this resource as configured, and
G1's budget rests on that overlap.

Deferring rather than dropping, because the seam already exists: `TranscriptionSpeed` selects by
capability and `StreamingTranscriber` is specified. The work is a provider implementation, not a
redesign.

Alternatives Considered:
- Deploy a realtime audio model on the Azure resource: depends on subscription and region, and is
  the user's call rather than a code change.
- Use OpenAI direct for the live path only: the provider abstraction supports it and this is the
  case it was built for. Needs a second credential.
- Restate G1's budget now: premature. Nothing has been measured yet, and §10 puts the measurement
  in Phase 2. Restating a target before measuring it would be guessing in the other direction.

Tradeoff:
Post-release wait scales with utterance length — Whispr's §4.1 problem, knowingly carried for now.
Acceptable while Phase 1 proves G2, and it is the first thing Phase 2 has to confront. Phase 2's
latency instrumentation becomes more important, not less: it is what turns "this feels slow" into a
number that justifies one of the three options above.

Applies To:
- Phase 1, Phase 2
- `PRODUCT.md` §5.1, §7.3, G1

---

### 2026-07-29 - Clipboard paste is the default injection method, not SendInput

Decision:
Inject text by clipboard paste. `SendInput` Unicode typing remains implemented and remains the
right default in principle, but is not used until §9.4's testing establishes where it works.

Reason:
Measured failure, twice, on the first host tried. A 98-character dictation arrived in Notepad as its
first fourteen characters followed by garbage. Reducing the batch from 512 events to 32 with a 2 ms
pause changed the shape of the corruption rather than removing it: the next attempt produced
`This eeeeeeeeeeeerything` from a correct 92-character transcript — most characters dropped, one
repeated. Dropped characters and a stuck repeat are not a pacing problem, so further tuning was
guesswork.

One paste is a single operation regardless of length. It is also a single undo unit, which §5.3
requires and which `SendInput` cannot guarantee — the tension recorded in `inject/mod.rs` when the
injector was first written. Choosing the clipboard resolves that tension in §5.3's favour.

Capture is unusually bad at synthetic typing for a structural reason worth recording: its own
`WH_KEYBOARD_LL` hook sits in the path of every synthetic keystroke it sends. The hook rejects
injected input immediately, but that is still a round trip per event, and a dictation is hundreds of
events.

Alternatives Considered:
- Keep tuning `SendInput` batch size and pacing: two attempts moved the failure around rather than
  fixing it, and the symptom does not match a rate limit.
- UI Automation `TextPattern` (§7.6's second method): the cleanest insertion available and still
  unbuilt. §9.5 has to establish how often it is actually exposed before it is worth the work. It
  remains the best candidate for displacing the clipboard.

Tradeoff:
This inverts §7.6's stated preference order, and the reason that order exists is real: every
dictation now passes through the system clipboard, so any installed clipboard manager retains a
permanent copy. §4.6 calls that out as a genuine privacy leak that is invisible to the user. The
mitigations §7.6 demands are all implemented — all formats saved and restored, completion detected
by `GetClipboardSequenceNumber` rather than a fixed sleep, no unbounded wait, and the method
reported so the user can be told — but the leak to a third-party clipboard manager is inherent to
the method and cannot be mitigated, only disclosed.

Revisit when §9.4 has real data on which hosts accept synthesised typing, and when §9.5 says whether
UI Automation is broadly available. Per-app method override is already a planned Phase 6 setting
(§8.2), which is the mechanism for using the best method per host rather than one default.

Applies To:
- `capture-core::inject`
- `PRODUCT.md` §5.3, §7.6, §9.4, §9.5; Phase 6's per-app rules

---

### 2026-07-29 - Phase 1 exit criterion verified

Status note, not a decision. `PRODUCT.md` §10's exit for Phase 1 is "G2 holds. Speech reaches the
right window or does not land at all." Both halves are now confirmed against the real system rather
than only in tests:

- Speech reaching the intended window: a full dictation transcribed and pasted into Notepad,
  reported by the user as fast and accurate.
- Speech **not** reaching a different window: switching focus mid-dictation produced
  `BLOCKED — notepad.exe is no longer focused (claude.exe is)`, with the text held and shown rather
  than injected. This is the case Whispr got wrong (§4.2, `injector.rs:62`) and the one that
  motivated invariant 4.

Worth recording that the second half is the half that cannot be unit-tested. `tests/inject.rs`
asserts the gate refuses, but it deliberately never injects anything, so only a live run
demonstrates that the accepting path and the refusing path are both reachable and correctly
distinguished.

Known carried into Phase 2:
- G3 is only partly honoured: a transcription failure loses the audio, because the spool is Phase 5.
- G1 is not addressed at all: transcription cannot start until the user stops speaking.
- Latency instrumentation is still missing, against the standing rule to instrument from Phase 0.

---

### 2026-07-29 - Resampling moves into a sink, converting during the recording

Decision: `MonoAudio` (in `audio/sink.rs`) is a `FrameSink` that owns a `Resampler` and converts
each batch to 16 kHz mono as the consumer thread drains it. `examples/dictate.rs` no longer keeps
native-format samples and resamples them after key release.

Reason: G1's clock starts at key release, so anything done after that point is latency the user
experiences. A 24-second dictation on this machine's 48 kHz 4-channel device is 4.6 million
samples to filter and decimate, all of it inside the budget. Done per batch, each conversion
happens a few milliseconds after the microphone produced the audio, and by key release there is
nothing left to do. Measured at 457 ms in a debug build before the change; the release profile
would have cut that, but not to zero, and zero is available for free.

Two consequences beyond latency. Memory: only the 16 kHz mono result is retained, a twelfth of
the native audio on this device. Streaming: PRODUCT.md §5.1's transcription-while-speaking needs
16 kHz frames as they arrive rather than a buffer at the end, so this is the shape it plugs into
whichever way the Azure realtime question is settled.

Alternatives considered:
- **Leave it and rely on `--release`.** Cheaper, and it would have got the number small. But the
  work stays on the wrong side of key release, and the streaming path would need this sink anyway.
- **Resample inside the engine rather than in a sink.** Rejected: §5.5 requires the spool to be
  independent of the STT path, and the spool wants native or near-native audio. Making the engine
  resample would force one format on every sink.
- **Also move WAV encoding.** Deferred. `Transcriber::transcribe` takes `&[f32]`, so incremental
  encoding means changing that trait boundary, and the streaming work will rewrite it. Once, later.

Tradeoff: the pre-roll burst is now filtered inside the `Begin` arm of the consumer loop, so a
recording starts with up to 750 ms of audio to convert in one go. That is before key release and
therefore off the budget, but it briefly stalls the drain loop; `Producer::dropped()` is the
canary if it ever matters.

Applies To:
- `capture-core::audio::sink::MonoAudio`, `capture-core::audio::resample`
- `PRODUCT.md` §5.1, §5.5, §7.1; Phase 2 and Phase 5

---

### 2026-07-29 - Three latency and correctness fixes found while moving resampling

Status note. All three were found by review before the sink was written, not by running it.

1. **`Resampler::process` discarded partial frames.** `chunks_exact` drops its remainder and
   nothing carried it into the next call, so any call ending mid-frame lost those samples *and*
   shifted the channel alignment of everything after it. Dormant while `dictate.rs` called
   `process` once on a whole recording; fatal per batch, because `ring::Consumer::pop` is
   sample-granular and on a 4-channel device three pops in four end mid-frame. Measured against
   a 2-channel stream in chunks of 7: 6,857 output samples where 8,000 were expected.

   The chunk-invariance test passed against this. It used `chunks(2 * 511)` with two channels —
   1,022 is always even, so every call was frame-aligned and the property was never exercised.
   The test now sweeps channel counts 1/2/4 against chunk sizes 7/13/997, all coprime with the
   frame sizes.

2. **`PreRoll::snapshot` could start mid-frame.** Once the ring wraps, its oldest retained sample
   sits at an arbitrary offset. Capacity is a whole number of frames, so the fix is to advance
   the start to the next frame boundary and return whole frames only — costing up to 21
   microseconds at 48 kHz, against a channel-rotated downmix of the entire pre-roll, which is
   precisely the first syllable §5.2 exists to protect.

3. **The consumer loop truncated every recording's tail.** `End` finished the recording using
   only what the previous drain had moved, so audio delivered between that drain and the command
   arriving was dropped — up to one cpal buffer period. Usually trailing silence, but not always,
   and G3 does not have a "usually" clause. `End` now drains once more before finishing.

The general lesson, and the reason this is recorded rather than just committed: all three were
invisible under the single call pattern the code happened to use, and (1) had a test that
asserted the right property with inputs that could not violate it. A test whose inputs cannot
express the failure is not evidence.

Applies To:
- `capture-core::audio::{resample, preroll, engine}`
- The standing rule "tests come with the logic": inputs have to be able to fail

---

### 2026-07-29 - The HTTP agent is built once per transcriber, and the pool is kept warm for 60s

Decision: `AzureTranscriber` and `OpenAiTranscriber` each hold a `ureq::Agent` built in
`from_env`, rather than constructing one inside the request path. `wire::agent` sets
`max_idle_age` to 60 seconds, against ureq's default of 15.

Reason, measured rather than reasoned. Before the change, transcription was flat against audio
length — 1752 ms for 3.2 s of audio and 1827 ms for 38.9 s, so twelve times the payload for 75 ms
more. A cost that does not scale with the work is not the work. An `Agent` owns the connection
pool, so building one per request meant a new TCP connection, a fresh `CONNECT` tunnel through
the corporate proxy, and a full TLS handshake before any audio moved.

After the change, four dictations in one session:

| # | gap since previous | transcribe |
|---|--------------------|-----------|
| 1 | first of run       | 774 ms    |
| 2 | 3 s                | 542 ms    |
| 3 | 4 s                | 583 ms    |
| 4 | 128 s              | 732 ms    |

Two things fall out. Reuse is worth roughly 190 ms — the cold/warm delta. And ureq's 15-second
`max_idle_age` is shorter than the gap between two dictations in ordinary use, which is why #4
was cold again; hence 60 seconds.

Not 5 minutes: a connection the server or proxy has already closed is *worse* than none, because
reusing it costs a reset plus 200 ms of retry backoff before a new one opens. `last_attempts()`
is the instrument that would show that, and 60 s is a value it can falsify.

**What this does not yet explain.** The cold/warm delta is ~190 ms, but the change removed
roughly a second. The leading hypothesis is that per-request agents were *causing* the connection
resets this file already documents ("identical requests succeed roughly two times in five and
otherwise fail with a bare connection reset — while curl through the same proxy succeeds every
time"; curl reuses connections, that code did not). Each reset costs a failed attempt plus at
least 200 ms of backoff, and `with_retry` recovered silently. That is inference, not measurement,
which is why `last_attempts()` now exists and why this paragraph says hypothesis.

Alternatives considered:
- **Keep-alive pings on a timer.** Rejected for now: it needs a long-lived thread with a
  cancellation path (invariant 3), and `max_idle_age` is one line and testable first.
- **Pre-warm the connection at recording start**, so the handshake happens while the user is
  still speaking and therefore off G1's clock. This is the same principle that moved resampling
  and it is probably right, but it needs the same worker thread, and it is premature until the
  cheap changes are measured. Deferred deliberately, not forgotten.

Applies To:
- `capture-core::stt::{wire, azure, openai}`
- `PRODUCT.md` §8.2's diagnostics; G1

---

### 2026-07-29 - Retry attempts are counted and surfaced

Decision: `wire::with_retry` records how many attempts a call used, and each transcriber exposes
it as `last_attempts()`. The harness prints it whenever it is above 1.

Reason: a retried request that eventually succeeds is indistinguishable from one that worked
first time, except that it took several hundred milliseconds longer. That made the retry path the
natural hiding place for a latency fault, and it was — see the decision above. A silent recovery
mechanism with no counter is a mechanism that stops anyone noticing the fault it is recovering
from.

Tradeoff: one atomic store per attempt, which is nothing, against a public method on both
transcribers that exists purely for diagnostics. §8.2 wants exactly this in the diagnostics pane,
so it is not carried solely for debugging.

Applies To:
- `capture-core::stt::{wire, azure, openai}`
- `PRODUCT.md` §8.2

---

### 2026-07-29 - PASTE_SETTLE reduced from 120 ms to 60 ms

Decision: the clipboard is restored 60 ms after the paste keystroke rather than 120 ms.

Reason: 120 ms was a guess made when injection sat behind a 2.6-second transcription and nothing
about it mattered. Once resampling moved off the latency path and the connection was pooled,
injection was ~140 ms of a ~700 ms budget — the second largest cost in the pipeline, and almost
all of it this constant. A responsive local application services `WM_PASTE` within a message-loop
iteration; 60 ms is still an order of magnitude more than that.

Tradeoff, and it is a real one: the failure mode is not slowness but wrong text. If a host takes
longer than the settle, the paste picks up the restored clipboard instead of the dictation. Only
Notepad has been tested and Notepad is the easy case, so this value is provisional until §9.4's
application matrix exists. If a host needs longer, the answer is a per-app override (§8.2) rather
than a larger global default every application pays for.

Applies To:
- `capture-core::inject::clipboard`
- `PRODUCT.md` §7.6, §9.4; Phase 6's per-app rules

---

### 2026-07-29 - Phase 2 measured: G1 is not met with batch transcription, and cannot be

Status note, and the finding Phase 2 existed to produce. Twenty dictations in one session, on
the target machine, release build:

```
20 dictations
  total       p50 682ms  p95 883ms
  capture     p50 0ms    p95 2ms
  resample    p50 0ms    p95 0ms
  transcribe  p50 606ms  p95 808ms
  inject      p50 75ms   p95 80ms
  G1: NOT met
```

Against G1's "p50 under 600 ms, p95 under 1.2 s, from key release to text on screen":

- **p95 is met**, 883 ms against 1.2 s, with margin.
- **p50 is not**, 682 ms against 600 ms.

The decisive number is not the 82 ms gap. It is that **transcription alone, at 606 ms p50,
exceeds the entire 600 ms budget.** Capture, resample, verify and inject could all be zero and
p50 would still miss. No further local optimisation can reach G1 while transcription begins at
key release.

`PRODUCT.md` §2 said so before any of this was built: the targets "are achievable only if
transcription overlaps with speaking rather than starting after it." Phase 2 has now measured
what the document predicted, which is the most useful thing an exit criterion can do.

For the record, today's progression on the same machine, all release builds:

| | p50 total | dominant cost |
|---|---|---|
| start of Phase 2 | 4639 ms | resample 457, transcribe 2655, inject 1524 |
| after the injection and release-profile fixes | ~2800 ms | transcribe |
| after resampling moved into a sink | — | transcribe |
| after the HTTP agent was pooled | 682 ms | transcribe 606 |

6.8x, and every remaining millisecond that is not transcription totals 76 ms.

The Azure resource was re-listed today and carries no realtime or streaming audio deployment —
only `whisper` and `gpt-4o-mini-transcribe`, both batch. So §5.1's overlap cannot be served as
the resource stands. Three options, for the user to decide:

1. **Deploy a realtime model** on the resource. What §5.1 assumes; the only path that meets G1
   as written.
2. **OpenAI-direct for the streaming path.** `OpenAiTranscriber` exists and the config table
   already carries a `Streaming::Live` entry; it needs a separate key.
3. **Restate G1.** A deliberate revision recorded here is a legitimate outcome, and the charter
   says invariants may be changed deliberately rather than softened silently.

Recorded now rather than after the decision, so that the measurement stands on its own.

Applies To:
- `PRODUCT.md` §2 (G1), §5.1, §10's Phase 2 exit criterion

---

### 2026-07-29 - G1's p50 is revised from 600 ms to 800 ms

Decision: `PRODUCT.md` §2's latency guarantee becomes **p50 under 800 ms, p95 under 1.2 s**, from
key release to text on screen. The p95 is unchanged. The sub-clause — the first syllable is never
lost — is unchanged. Decided by the user after the measurement above was put to them with three
options.

Reason: the 600 ms figure was written before anything was built or measured, and §2 itself
recorded the assumption it rested on — reachable "only if transcription overlaps with speaking
rather than starting after it." That assumption is now known to be false as the system is
configured. Twenty dictations on the target machine gave p50 682 ms, of which transcription alone
is 606 ms. Every other stage totals 76 ms. Zeroing all of them would still miss 600 ms, so the
gap is not implementation quality — it is that batch transcription starts when the user stops
speaking, and the Azure resource carries no realtime audio deployment.

Why 800 rather than 700 or 682: a target must be reachable and must still bite. 800 ms sits about
120 ms above the measured median, which covers ordinary network variance without leaving enough
slack for a real regression to hide in. Setting it at the measured value would make the check
fail on noise; setting it at 1 s would stop it detecting anything.

Alternatives considered, both offered to the user and declined:
- **Deploy a realtime model on the Azure resource.** The only path that meets 600 ms as written.
  Declined for now: it adds per-minute cost and a deployment to maintain, to close a gap the user
  will not perceive.
- **OpenAI-direct for the streaming path.** `OpenAiTranscriber` exists and the config table
  already carries a `Streaming::Live` entry. Declined: it needs a second API key and a second
  billing relationship for the same reason.

Tradeoff, stated rather than hidden: this is a guarantee being relaxed to match what was built,
which is the exact move `CLAUDE.md` warns against — "do not delete or soften the invariants to
match what got built." What makes it legitimate rather than that is the direction of the
evidence. The number moved because measurement contradicted an assumption the document had
already written down as load-bearing, not because the code was hard to optimise. The
optimisation happened first: 4639 ms to 682 ms, 6.8x, over the course of Phase 2.

**600 ms is not abandoned.** It remains the target under streaming, §5.1 remains the mechanism,
and §2 says the section reverts rather than being re-argued when a streaming path exists. Nothing
should be built assuming 800 ms is permanent.

Enforcement: `metrics::G1_P50` and `G1_P95` are the single source in code, and a test pins them
to the values §2 states — so lowering a target to make a build pass requires editing a test that
names the document.

Applies To:
- `PRODUCT.md` §2 (G1), §5.1
- `CLAUDE.md`'s latency standing rule
- `capture-core::metrics`

---

### 2026-07-29 - Phase 2 exit criterion verified

Status note. `PRODUCT.md` §10's exit for Phase 2 is "G1's budget measured and met on the target
machine." Twenty dictations, release build, real microphone, real network:

```
20 dictations
  total       p50 626ms  p95 789ms
  capture     p50 0ms    p95 2ms
  resample    p50 0ms    p95 0ms
  transcribe  p50 549ms  p95 705ms
  inject      p50 77ms   p95 81ms
  G1: met (p50 < 800ms, p95 < 1200ms)
```

Both targets met with margin — 174 ms under on the median, 411 ms under on the tail.

Two observations worth carrying forward rather than leaving in a terminal buffer.

**The revised target is the right one, for a reason this run shows.** p50 came in at 626 ms, only
26 ms above the 600 ms that was abandoned this morning — close enough to invite a second guess.
It should not be second-guessed. This session's utterances were 1.1–1.5 s; the previous session's
were 1.5–2.8 s and gave transcribe p50 606 ms against this one's 549 ms. Transcription is mostly
fixed cost but not entirely, so the median moves with how long the user speaks. 600 ms would pass
on short test phrases and fail on real sentences. 800 ms holds across both, which is what a target
is for.

**Transcription accuracy on isolated phrases is poor, and this is not a latency problem.** Of
twenty utterances of the form "sample nineteen", roughly six came back wrong: `Stampelnein`,
`Stampol 11`, `Sample A` for eight, `Sample 50` for fifteen, `Sample 70` for seventeen, `sample
it` for eighteen. Numbers spoken in isolation with no surrounding language are close to the
worst case for a speech model — there is no context to disambiguate against, which is precisely
what these test phrases removed. Ordinary dictation is much easier.

It is still evidence, and it belongs to §9.1's accuracy measurement and Phase 4 rather than here:
the deterministic transform pass (§5.7) and the user dictionary are the mechanisms, and this is
the first real corpus of failure cases the project has. Recorded now because the numbers exist
now and would otherwise be lost.

Carried into Phase 3, unchanged from Phase 1's exit note:
- G3 is only partly honoured: a transcription failure still loses the audio; the spool is Phase 5.
- §9.4's injection matrix is untested beyond Notepad, which is what makes `PASTE_SETTLE`'s 60 ms
  provisional.

Applies To:
- `PRODUCT.md` §2 (G1), §10 Phase 2; §9.1 and Phase 4 for the accuracy observation

---

### 2026-07-29 - Phase 3 begins: native overlay, WIC render target, per-state click-through

Decision: `capture-overlay` is a new crate. It renders `OverlayState::Recording` — level meter,
elapsed time, lock indicator, "Esc to cancel" — as a `WS_EX_LAYERED` popup window, drawn with
Direct2D onto a WIC bitmap and pushed via `UpdateLayeredWindow`. It has its own thread, its own
message loop, and its own shutdown path (invariant 3), matching `hotkey`'s shape.

Three choices worth recording because they were not forced by §8.1 and each has a wrong answer
that compiles and looks right on a single monitor at 100% scaling:

**Render via a WIC bitmap render target, not `ID2D1DCRenderTarget::BindDC`.** BindDC is the
obvious route — draw Direct2D straight onto a GDI DC, no copy. Rejected: its alpha handling once
the result reaches `UpdateLayeredWindow` is genuinely awkward, and the failure mode is a pill with
a black box around it, which reads as a compositing bug and sends debugging in the wrong
direction. The WIC path states every stage's pixel format explicitly (32bpp PBGRA throughout) and
costs one ~100 KB copy per frame at 33 Hz, which is nothing against this workload.

**The monitor is chosen from the foreground window with `MONITOR_DEFAULTTONEAREST`, not
`MONITOR_DEFAULTTOPRIMARY`.** Whispr's `overlay_win.rs:45` used the primary-monitor default,
which parks the overlay on display 1 regardless of which screen the user is actually looking at —
invisible on a single-monitor laptop, wrong on every multi-monitor desk. §9.6 is where this gets
exercised for real; the fix is one enum variant and is taken now rather than discovered then.

**Click-through is a property of the state, not a fixed window style.** §8.1 says the overlay is
click-through, and Whispr's implementation, and every state built so far, agrees. But `Preview`
(§5.4: accept/discard/edit) and `Blocked` (paste-anyway) both need clicks, and `WS_EX_TRANSPARENT`
is a window-level style. Deciding this now — `OverlayState::click_through()`, toggled in
`window::apply` — costs one method. Discovering it after building those two states as
permanently click-through would cost a window rewrite, which is exactly the kind of decision
`PRODUCT.md` §7.2 already flagged as a real cost of this crate rather than a free one.

**DPI awareness is process-wide and is set in `main`, before the hotkey hook creates its own
window** — not inside the overlay's own init. Getting this backwards produces a correctly-scaled
overlay and a silently wrong everything-else, because the first window created fixes the process's
awareness for good. A manifest is the more robust mechanism for a shipped binary (Phase 7); an
`example` target has no manifest, so `capture_overlay::set_process_dpi_aware()` is what exists.

**What is deliberately not built**, and why each is absence rather than a stub:
- `Transcribing`'s rolling partial transcript needs streaming STT (§5.1), which no deployment on
  the configured Azure resource offers (see the G1 revision entries above). The harness hides the
  overlay at key-up rather than showing a state that would report nothing.
- `Preview` and `Blocked` need the click-through decision above to already exist, which it now
  does, but still need their own controls built.
- `Refining` belongs to Phase 4, which has no transform pass yet.

`OverlayState` lives in `capture-overlay`, not `capture-core`, despite both front ends eventually
consuming it — see that module's own docs for the invariant-15 reasoning. The core's outputs
(`ptt::Action`, `Injection`, `SttError`, `metrics::Timeline`) are what happens; mapping them onto
§8.1's display rows is this crate's job, not the core's.

One core change fell out of wiring this up: `ptt::Action` gained a `Locked` variant, emitted on
the `PendingLock -> Locked` transition. It was a real gap, not overlay-specific — the state
machine could latch into `Locked` with nothing outside it able to observe that the key no longer
needed to be held. Purely informational (capture is already running), asserted so in the property
test: `Action::Locked` may only fire while a capture is active.

Applies To:
- `capture-overlay` (new crate); `PRODUCT.md` §7.2, §8.1, §9.6
- `capture-core::ptt::Action::Locked`
- `CLAUDE.md`'s Structure section

---

### 2026-07-30 - Recording-state overlay verified on real hardware; Phase 3 not yet closed

Decision: none — this is a record of what got exercised, and a note that it stops short of §10's
Phase 3 exit criterion, so the gap doesn't get papered over the next time this file is read.

10 real dictations against the harness, `Ctrl+C`-free session, second monitor in use for part of
it. Confirmed, by eye, everything the previous entry's decisions were betting on: the pill appears
on the correct monitor (the `MONITOR_DEFAULTTONEAREST`-from-foreground-window choice holds, not
just on paper); `Esc` while held hides it immediately, with the console showing `✗ cancelled`
and no `■ captured` line, i.e. the state machine drops the recording before it reaches the audio
consumer; double-tap latches the lock indicator (amber dot, ring) and the elapsed counter keeps
running rather than resetting, confirming `since` really does carry over across the
`Action::Locked` transition (`dictate.rs`'s `overlay.show` call for that arm); the level meter
visibly tracks loud vs. quiet speech.

Latency with the overlay running, 9 successful dictations (one discard, one empty transcript, not
counted): p50 750 ms, p95 1127 ms. Both under the revised G1 budget (800 ms / 1200 ms). Recorded
as "consistent with the budget holding," not as "G1 re-verified" — the Phase 2 entry that set the
budget used 20 dictations specifically so a single unlucky tail sample couldn't be mistaken for
the distribution; 9 is better than the 2 an earlier pass in this session had, but it is not that
bar, and this file should not quietly lower it.

What this does *not* cover, so the next reader doesn't assume it does: mixed-DPI (same monitor,
different scale factor), display hotplug, and RDP — the three specific cases §9.6 names, none of
which a single-session desk test exercises. Nor does it touch any state besides `Recording`:
`Transcribing`, `Preview`, `Blocked`, and `Refining` remain absent, per the previous entry. Phase
3's exit criterion in `PRODUCT.md` §10 is the full matrix across all states, not one state
working on one desk.

Applies To:
- `crates/capture-overlay` (verification only, no code change)
- `PRODUCT.md` §9.6, §10 Phase 3 (exit criterion still open)

---

### 2026-07-30 - Inserted and a reduced Transcribing; the overlay stops vanishing mid-dictation

Decision: `OverlayState` gains `Inserted` and `Transcribing`. The overlay is now continuously
visible from key-down until it dismisses itself after insertion, rather than hiding at key-up.

**`Inserted` was the state actually wanted, and invariant 5 is why it is not cosmetic.** The
invariant's clipboard clause ends "and tell the user in the overlay that the clipboard was
touched (clipboard managers retain a permanent copy otherwise)". Clipboard is Capture's default
injection method (see the Phase 1 inversion entry above), so that disclosure is owed on
essentially every dictation — and until this state existed it was a `println!` to a console the
user is not looking at. §8.1's Inserted row ("Target app name, brief") is the surface the
invariant was written expecting, and it now carries the clipboard warning in amber rather than
in dimmed grey, because it is the one thing on the pill the user might need to act on.

**`Transcribing` was built at the same time because `Inserted` alone would have made things
worse.** The overlay hid at key-up and the next thing on screen was the injected text, a network
round trip later. Adding only `Inserted` turns that into: pill, gone, pill again, gone — a flash
around a void, which is worse than the plain void it replaces. So the void is what got fixed, and
`Inserted` sits on the end of a pill that never left.

That reverses the previous entry's "currently unbuildable rather than merely unbuilt", and the
reversal is narrower than it looks. §8.1's Transcribing row is a rolling partial transcript,
valuable for two separable reasons: proof of progress, and the chance to abort once the user can
see it went wrong. Neither the partials nor the abort is built — partials need streaming, and the
abort needs a cancellable request where the harness has a synchronous call, which is why there is
deliberately no "Esc to cancel" hint on this state. What is left makes one claim, and the claim
is true: still working. The earlier entry rejected "a spinner that reports nothing"; this reports
the one thing that is knowable without streaming. It is named `Transcribing` rather than given a
new name so that streaming enriches the variant later instead of replacing it.

Consequences worth having written down:

- **`OverlayState` is no longer `Copy`** — `Inserted` carries the target's exe name as
  `Arc<str>`. Cloned once per redraw, which is a refcount bump against a Direct2D frame.
- **A second timer.** `TIMER_DWELL` is separate from `TIMER_ANIMATE` rather than a countdown
  inside the redraw tick, because the two are uncorrelated: `Inserted` dismisses itself and does
  not animate; `Recording` animates and never dismisses itself. `apply` cancels any pending dwell
  before applying a new state, or a fast second dictation would inherit the previous one's
  countdown and hide its own recording pill partway through.
- **`dwell()` returns `None` for three different reasons** and that is deliberate: `Hidden` has
  nothing to dismiss, `Recording` and `Transcribing` are caller-driven, and `Failed`/`Blocked`
  will want to persist until acknowledged. Only §8.1's "brief" rows return `Some`. The clipboard
  variant dwells longer (2600 ms vs 1400 ms) because it carries strictly more to read, and a
  disclosure the user cannot finish reading is not a disclosure.
- **`Renderer::draw` dispatches on an exhaustive `match`,** replacing a `let ... else` that
  returned `Ok(())` for anything that was not `Recording`. That construct would have accepted a
  new §8.1 row silently and drawn an empty pill — a rendering bug that presents as a window bug.
  A missing arm is now a compile error.
- **Every error path in the harness after key-up now hides the overlay explicitly.** There are
  six, and before this change they were harmless because the overlay was already hidden. §8.1's
  `Failed` row is what they should show; it needs the retry that Phase 5's spool provides, and
  hiding is the honest placeholder rather than leaving `Transcribing` up claiming work is still
  in flight after it has failed.

Two defects found in review of this change, both fixed here and both worth recording because
neither is reachable by a unit test in this crate:

- **`KillTimer` does not drain the queue.** A `WM_TIMER` already posted when the dwell expired
  survives the `KillTimer` in `stop_dwelling`, so a dictation started in that gap would have its
  fresh `Recording` pill hidden by the *previous* dictation's expiry. The handler is now guarded
  on `win.dwelling`, which `apply` clears before any new state, so a stale message is inert
  rather than authoritative. The symptom would have been "the pill disappeared while I was
  talking" — indistinguishable from a compositing fault, and a long way from the timer.
- **The executable name overflowed its column.** `Inserted`'s text column was 176 DIP;
  `notepad.exe` fits and `msedgewebview2.exe` does not, and DirectWrite's default wrapping would
  have put it on two lines inside a 64-DIP pill. Every test in this project to date has been
  Notepad — §9.4's injection matrix being untested beyond it is already a known gap — so this
  would have surfaced as a rendering bug the first time the matrix widened. Fixed with no-wrap
  plus ellipsis trimming, a narrower hint column for the two-word clipboard disclosure, and by
  putting the name before the character count so trimming costs the count rather than the answer
  to "where did it go". The const-asserts on the layout check that a column exists, not that
  content fits it; that distinction is now stated next to them.

Alternatives considered: building `Blocked` first instead. It is the higher-stakes state — G2
refusing an injection is currently visible only in a console — but it needs real click handling
(hit testing, mouse messages, a control, and a channel back to the caller), which is its own
piece of work rather than a rider on this one. It is the next one to build.

Tradeoff: four of §8.1's eight rows now exist, and the two that remain unbuildable
(`Failed`, `Refining`) are blocked on later phases rather than on the overlay. The cost is that
`Transcribing` is a partial implementation of its row, which is a thing that can rot into being
mistaken for the finished article — hence the variant's own doc comment listing precisely what is
missing and why.

Applies To:
- `capture-overlay::state::OverlayState` (`Inserted`, `Transcribing`, `dwell`)
- `capture-overlay::render` (per-state draw dispatch), `capture-overlay::window` (`TIMER_DWELL`)
- `CLAUDE.md` invariant 5 (the clipboard disclosure now has its overlay surface)
- `PRODUCT.md` §8.1; supersedes the "unbuildable" note in the 2026-07-29 Phase 3 entry

---

### 2026-07-30 - Inserted and Transcribing verified; first non-Notepad injection

Decision: none. A verification record, and one observation that belongs to §9.4 rather than to
the overlay.

The continuity property the previous entry was built to get is confirmed on real hardware: the
pill stays on screen for the whole dictation and the Recording → Transcribing → Inserted
transitions read as one pill changing rather than as separate pills appearing. That was the
open question, because it is the only part of the reasoning that could not be settled by a test —
`state.rs` can assert every stage is visible, but not that the result looks continuous. It does.
The clipboard disclosure was legible within its 2600 ms dwell, so that number stands rather than
being provisional.

**A non-Notepad target was dictated into successfully, and rendered correctly.** This is the
first time in the project that anything other than Notepad has been on the receiving end. Two
distinct things follow, and only one of them is settled:

- The `Inserted` row's ellipsis trimming was added specifically because `notepad.exe` fits its
  column and longer executable names do not. It was reviewed into existence rather than
  discovered, so this is the first evidence it was needed. The name rendered cleanly.
- **§9.4's injection matrix is not thereby closed.** One additional application is a second data
  point, not a matrix — and the application was not recorded at the time, so this cannot even be
  entered as a row. `PASTE_SETTLE`'s 60 ms remains provisional for exactly the reason it always
  did. The matrix still needs running deliberately, with the target application named per row,
  and that is Phase 3 work only insofar as the overlay must report it; the injection side of it
  is §9.4's own exercise.

Phase 3's exit criterion in `PRODUCT.md` §10 remains open, and for the same reasons as this
morning's entry: §9.6's mixed-DPI, hotplug and RDP cases are untested, and `Blocked`, `Failed`,
`Preview` and `Refining` are unbuilt. Four of §8.1's eight rows now exist.

Applies To:
- `crates/capture-overlay` (verification only, no code change)
- `PRODUCT.md` §9.4 (one data point, matrix still open), §9.6, §10 Phase 3

---

### 2026-07-30 - Blocked: paste-anyway restores G2's condition rather than bypassing its check

Decision: §8.1's `Blocked` row is built, with a paste-anyway control and a dismiss control.
Paste-anyway calls `TargetIdentity::request_focus` and then `inject` — the same `inject`, with
the same re-verification — rather than gaining any path that injects without checking.

**This is the decision the whole feature turns on.** "Paste anyway" reads like a request to
override G2, and implementing it that way would need either a bypass flag on `inject` or a
second injection path. Both would end charter invariant 4, which is not a preference about code
structure: it is the sole structural reason a caller *cannot* reach a synthesis function without
passing the gate. The alternative used here is to change the world rather than the check —
restore focus to the intended window, then run the ordinary path and let re-verification decide
as it always does.

That framing turns the feature's biggest risk into its safety property. Windows restricts which
processes may call `SetForegroundWindow`, and the documentation is explicit that a caller "can be
denied the right... even if it meets these conditions". Under a bypass design a denial would mean
text pasted into whatever happened to be focused. Under this one a denial means `verify` finds a
mismatch a moment later and refuses again: **the worst case is the feature not working, never
text landing in the wrong window.** The click is also what earns the attempt — "the calling
process received the last input event" is one of the documented conditions — which is a reason
the affordance had to be a real control rather than a hotkey.

Consequences and the smaller calls inside this one:

- **`TargetIdentity::request_focus` lives in `capture-core`**, next to `capture` and `verify`.
  It is about the target window, not about the UI, so invariant 15 is untouched. Its doc comment
  carries the "this is not a bypass" reasoning, because that is where someone tempted to use it
  as one will be standing. It returns whether Windows *accepted* the request, which is not the
  same as focus having landed — so the caller polls `verify` for up to 400 ms rather than
  trusting the boolean.
- **A denied request must be visible.** `Blocked` carries a `retried` flag; after a refusal the
  copy changes from an offer ("Focus changed — slack.exe is no longer active") to an instruction
  ("Click slack.exe, then paste again"), and the text goes back into the held slot. A button that
  silently does nothing reads as broken software rather than as a refused request — and if the
  user does click the window themselves, it is foreground and the next press succeeds trivially.
- **`OverlayState::size_dip` — the pill is no longer one fixed size.** §8.1's own example copy
  does not fit 380 DIP before a button is added, and shrinking the copy would cost the dismiss
  control. Dismiss cannot be dropped: `Ptt::consumes_escape` is false once the key is released,
  so `Esc` belongs to the application here and a click is the only way out. `rescale` rebuilds at
  the *state's* size, not the default — sizing it from the default there would let a DPI change
  while `Blocked` is showing crop the buttons off while `hit_targets` still reported them at
  their true positions.
- **Hit geometry lives in `state.rs`, and `render` draws from it.** One definition, used by the
  renderer and the hit test. Two copies would drift and the symptom would be a control that works
  only if clicked slightly off — a genuinely confusing thing to debug. A test asserts
  `click_through()` and `hit_targets()` always disagree in the same direction: controls on a
  click-through window would be visible and unpressable.
- **`Overlay::spawn` now returns `(Overlay, Receiver<OverlayEvent>)`**, matching
  `HotkeyHook::install`'s shape. The window reports clicks and decides nothing; what
  paste-anyway *means* is the pipeline's business, and putting it in the renderer would give the
  drawing code a say in where text lands.
- **Mouse coordinates are unpacked as signed 16-bit values.** Reading them as unsigned works on a
  primary monitor and fails on one positioned to its left, where coordinates are legitimately
  negative — every click would land far outside every target and the buttons would simply stop
  working on one screen.

**A persistent pill that swallows clicks is its own defect, and `WM_NCHITTEST` is the way out.**
`Blocked` does not dismiss itself, which is right — a timer that hid it would either discard held
text or leave it unreachable, and neither is a decision to make on the user's behalf. But
"persists" plus `WS_EX_TRANSPARENT` cleared plus `WS_EX_TOPMOST` means a 560×64 strip at the
bottom of the screen where clicks silently stop working, indefinitely, for a user who may not
have noticed the pill at all. That is not a fair trade for holding text.

`WS_EX_TRANSPARENT` is all-or-nothing, so it cannot express what is actually wanted. `WM_NCHITTEST`
can: the window procedure answers per pixel, returning `HTCLIENT` over the two controls and
`HTTRANSPARENT` everywhere else, and Windows keeps looking underneath for the rest. The pill
therefore intercepts the mouse over ~142 DIP of buttons and nowhere else. The extended style
remains the coarse switch that decides whether the window is hit-tested at all; this is the fine
one inside it.

Two consequences worth recording. `WM_NCHITTEST` is **sent**, not posted, so it is the first
message this window must answer in the window procedure rather than in the message loop — the
module's "the window procedure is deliberately almost empty" note now has a stated exception. The
regions live in a thread-local rather than behind a `GWLP_USERDATA` pointer, because the window
procedure only ever runs on the thread that owns `Win`; the pointer round-trip would buy nothing
and would hand the procedure a raw pointer to state the message loop holds a `&mut` to.

Known hole, stated rather than hidden: the harness holds **one** blocked dictation, and a new
dictation replaces it with a console warning. §7.6 says "and keep it in history", which needs
Phase 5's spool. The warning is the interim, because losing a transcript the user was told was
being held is precisely the kind of loss that must not be silent.

Alternatives considered: injecting into whatever holds focus *now* instead of restoring the
original. Rejected — §7.6 has the overlay name the captured window specifically so the user is
told where their text was going, and "paste anyway" answering with a different destination than
the one named would be a different feature wearing the same label.

Applies To:
- `capture-core::target::TargetIdentity::request_focus`
- `capture-overlay::state` (`Blocked`, `size_dip`, `Rect`, `Hit`, `hit_targets`, `hit_test`)
- `capture-overlay::OverlayEvent`; `Overlay::spawn` signature
- `CLAUDE.md` invariant 4 (unchanged, and this entry is why), `PRODUCT.md` §7.6, §8.1

---

### 2026-07-30 - Blocked verified as far as the button; paste-anyway itself still unexercised

Decision: none. A verification record, written now because what was confirmed and what was not
are easy to conflate, and the gap is the interesting half.

Reproduced deliberately, using double-tap lock to widen the window in which focus can change
(a plain hold-and-release leaves roughly 600 ms, which is not a reliable manual repro — worth
remembering the next time this state needs testing). Confirmed:

- `Blocked` appears when G2 refuses an injection, and the message renders in full rather than
  being truncated. The width and copy changes made after review were the right size.
- **Clicks pass through the pill everywhere except its controls.** This is the `WM_NCHITTEST`
  work, and it is the part that could not be unit-tested — `hit_test` is exercised at two DPIs
  in `state.rs`, but whether Windows honours a per-pixel `HTTRANSPARENT` on a layered,
  `WS_EX_NOACTIVATE`, topmost window is not something a test can answer. It does. The persistent
  pill therefore does not cost the user a strip of their screen, which was the objection that
  motivated the handler.

**Not confirmed: the paste-anyway path itself.** The button was never pressed, so
`request_focus`, the `verify` poll, the second `inject`, and the `retried` copy are all still
unexercised outside the type checker. That leaves the one empirical unknown in the design exactly
where it was: whether Windows grants this process the foreground change when the click on a
`WS_EX_NOACTIVATE` window is the last input event. The design is safe either way — a denial ends
in `verify` refusing again — but "safe under both outcomes" is a property of the design, not
evidence about which outcome occurs here.

Applies To:
- `crates/capture-overlay` (verification only, no code change)
- `capture-core::target::TargetIdentity::request_focus` (still untested against a real refusal)

---

### 2026-07-30 - Preview, accept and discard only; §5.4's app list was wrong and is now verified

Decision: §8.1's `Preview` row is built with **accept and discard**. `edit` is not built.
Accept runs the ordinary `inject`, so a focus change during deliberation escalates to `Blocked`
rather than being silently worked around.

**§5.4's application list does not match what the code compares against, and copying it would
have produced a default that never fired.** The list is tested against `TargetIdentity::exe`,
which is the image name of the process that *owns the window*. §5.4 names `wt.exe` — but `wt.exe`
is a launcher stub that owns no window; enumerating window-owning processes on this machine shows
Windows Terminal's window belongs to `windowsterminal.exe`. A preview default that silently never
triggers is worse than no default at all, because the feature would appear to exist. The classic
console entries (`powershell.exe`, `cmd.exe`, `conhost.exe`, `openconsole.exe`) are included but
marked unverified: modern Windows hosts those windows through a console host process and which
one owns the HWND varies. A false positive costs a confirmation step; a false negative costs the
guarantee, so the list errs wide. The harness prints the exe on every dictation, which is the
mechanism for confirming any of them.

This is a specific instance of the charter's "verify before you write", and worth recording
because the failure would have been invisible: everything compiles, tests pass, and the feature
simply never happens.

**Accept does not restore focus, and that asymmetry with paste-anyway is deliberate.** Both end
in the same `inject`, but `Blocked`'s paste-anyway calls `request_focus` first and `Preview`'s
accept does not. Accept means "yes, send this where I said" — if the user has since moved to
another window, G2 should refuse, and the refusal escalates to `Blocked` where restoring focus is
an explicit second decision. Folding the focus restore into Accept would make one click do two
things, the second of which the user never asked for.

**Previewed dictations are excluded from the latency percentiles.** Everything after the preview
appears includes however long a human took to read and decide. Recording that in `Latencies`
would put human deliberation inside G1's distribution and make §2's budget meaningless — the
numbers would drift upward for a reason that has nothing to do with Capture's speed. The harness
abandons the timeline and says so on the console.

Two limitations, both stated in the variant's own doc comment because both weaken the reason the
feature exists:

- **`edit` is absent.** It needs the overlay to accept keyboard input, which it has never done,
  and a caret and selection with it. Accept and discard are what make the safety property work at
  all; edit is a convenience on top of it.
- **Long transcripts are truncated for display, and Accept stays pressable on text the user
  cannot fully see.** That is a real weakening in precisely the case §5.4 exists for. The
  mitigation is that truncation is never silent: the note under the box switches from the
  destination to "+N more characters not shown", in amber. The cap is 260 characters, chosen
  against the box rather than guessed, and the longest real dictation recorded during testing
  (201 characters) is pinned in a test so ordinary sentences never truncate — a count that fires
  on normal use is a count that stops being read.

The cap is applied in `truncate_for_preview` rather than left to DirectWrite. With wrapping
enabled, trimming applies to the last line and overflow is simply clipped; neither yields a count
of what was hidden, and a silent cut is the one thing this row cannot afford.

Also fixed while wiring this up: the harness read `args().nth(1)` as a deployment name and exits
the process on an unrecognised one, so `--preview` would have killed it at startup and looked
exactly like a broken flag. Flags are now stripped before the deployment is resolved.

Applies To:
- `capture-overlay::state::OverlayState::Preview`, `Hit::Accept`, `text_area`
- `capture-overlay::OverlayEvent::Accept`; `render::truncate_for_preview`, `draw_controls`
- `PRODUCT.md` §5.4, §8.1; §2's latency budget (previewed dictations excluded)
- `PREVIEW_BY_DEFAULT` in the harness — belongs in Phase 6's settings (§8.2's Apps tab)

---

### 2026-07-31 - Preview verified with --preview; the app-list defaults are still unexercised

Decision: none. A verification record, plus one process note that cost a round of testing.

Confirmed on real hardware with `--preview`: the `Preview` pill appears in place of injection,
shows the transcript, and both controls do what they claim — Accept injects, Discard drops. That
is §5.4's accept/discard path working end to end, and it is the second state to be driven by
clicks rather than by the pipeline.

Still unexercised, and worth keeping visible because each is a different kind of gap:

- **`PREVIEW_BY_DEFAULT` has never fired.** `--preview` forces preview for every application and
  so proves nothing about the list. `windowsterminal.exe` is verified only as the window-owning
  process name, not as a value that actually triggers preview; the classic-console entries remain
  guesses. Confirming this needs two dictations without the flag — one into Windows Terminal, one
  into a classic PowerShell console — reading the harness's own `▶ recording — target:` line.
- **The truncation path.** Needs a dictation over 260 characters, which is 45 seconds or so of
  speech. It is the weakest point in the design (Accept stays pressable on partly-visible text),
  so seeing it once matters more than its rarity suggests.
- **Accept after focus has moved.** Should refuse and escalate to `Blocked`. Two features
  composing, designed for and never run.
- **`Blocked`'s paste-anyway button**, still unpressed since the 2026-07-30 entry.

**Process note.** The first test round reported Preview as missing. It was not: the test message
offered four numbered checks across two nearly identical commands differing only by a trailing
`-- --preview`, and the wrong one was run. The banner already prints which mode is active, and
one glance at it would have settled the question — but only if the instructions had asked for
that one line instead of four outcomes at once. Recorded because the cost was a full round of
testing and a false defect report, and because this project's user is explicitly not a full-time
developer: batching near-identical commands is a failure of the instructions, not of the tester.
One command and one check per message.

Applies To:
- `crates/capture-overlay` (verification only, no code change)
- `PREVIEW_BY_DEFAULT`, `render::truncate_for_preview` (both still unexercised)

---

### 2026-08-03 - Sent messages are routed through wndproc; two §9.6 results were taken against dead code

Decision: `wndproc` converts `WM_DPICHANGED` and `WM_DISPLAYCHANGE` into a posted
`WM_OVERLAY_RESCALE` (a new `WM_APP + 2`), and `message_loop` matches on that instead of on the
two originals.

**`rescale()` had never run. Not once, on any machine.** `message_loop`'s `match msg.message`
sees only messages *posted* to the thread queue and returned by `GetMessageW`. Both of those
messages are **sent** — Windows hands them to the window procedure from inside
`GetMessageW`/`DispatchMessageW`, and they never surface as an `MSG`. The arm was unreachable
from the day it was written. Verified against current MSDN rather than from memory:
`WM_DISPLAYCHANGE` is "sent to top-level windows" and the overlay is a null-parent `WS_POPUP`;
`WM_DPICHANGED` is documented as "Sent"; and the process does declare
`DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` (`lib.rs:126`), so the message genuinely is
delivered — just not where the code was looking.

The design was already right and the module doc already stated the posted-vs-sent rule, naming
`WM_NCHITTEST` as "the exception, because it is **sent**." Two messages were simply filed on the
wrong side of a distinction the file itself documents.

Consequence beyond the missed rescale: `win.dpi` is written in exactly two places, `create()`
and `rescale()`. With `rescale()` dead, **`win.dpi` was frozen at its creation-time value for the
life of the process** — so the pill was drawn at the launch monitor's scale on every screen.

Alternatives considered:

- **Handle it inside `wndproc` directly.** Rejected: the response needs `&mut Win`, which the
  message loop holds. Reaching it from the window procedure means a raw pointer in window user
  data, which the module's design deliberately avoids.
- **Re-post `WM_DPICHANGED` itself rather than a new id.** Rejected outright: `DispatchMessageW`
  would hand it back to `wndproc`, which would post it again, forever.
- **Adopt the suggested `RECT` in `WM_DPICHANGED`'s `lParam`,** as MSDN expects. Deliberately
  not done, and said so in the comment so it does not read as an oversight: the pill is not a
  window the user positioned, it is anchored to a monitor work area, and `position()` recomputes
  that from `GetMonitorInfoW` at the new scale. Scaling the old rectangle is the right answer
  only when the window is already where it belongs.

Tradeoff: a hotplug sends several of these, so several `WM_OVERLAY_RESCALE` posts can queue.
`rebuild_if_needed` no-ops once the renderer matches, so the repeats are cheap. No coalescing
flag and no delayed-reposition timer — `KillTimer` semantics already bit this codebase once.

**The more interesting repeat is self-triggered, and it is the mechanism by which the withdrawn
"correct size on each monitor" result now gets satisfied.** `apply()` does not refresh `win.dpi`,
so a cross-monitor show rebuilds the renderer at the *previous* monitor's scale, and then
`position()`'s `SetWindowPos` moves the pill across — which is itself what makes Windows send
`WM_DPICHANGED` to a PMv2 window. The posted `WM_OVERLAY_RESCALE` then corrects the size after
`apply()` has already returned. So the correction is **asynchronous**, and a brief wrong-sized
frame on a cross-monitor show is structurally expected rather than a compositor artifact. It
converges: the second `SetWindowPos` is same-monitor, so no further `WM_DPICHANGED` follows and
there is no oscillation. Whether to refresh the DPI inside `apply()` and settle in one step is
left open until the flash is observed on hardware — it is a judgement call, not a defect.

Division of labour worth stating, because the two calls look contradictory: `position()` passes
`SWP_NOSIZE` and only moves the window; the resize happens in `redraw()`, because
`UpdateLayeredWindow` takes the new size as its `psize` argument and applies it. Neither call is
missing anything.

**Why it survived testing, and what changed.** The unit test
`a_stale_scale_makes_a_control_unclickable` calls the arithmetic directly, so it passed
throughout. A test for a function is not a test for its wiring. The new test
`a_sent_display_message_is_reposted_to_the_loop` asserts the half that was broken: it sends the
real messages to a throwaway message-only window whose class points at the real `wndproc`, then
`PeekMessageW`s for `WM_OVERLAY_RESCALE`. It was confirmed to fail with the fix disabled and pass
with it enabled, and it needs no monitor, no scaling change and no hardware.

**Two recorded §9.6 results were taken against the dead path and are withdrawn.** Neither is a
new defect; both were vacuous measurements:

- **`a620de1` "DPI change, single monitor" — does not discriminate.** With `rescale()` dead,
  `win.dpi`, the renderer, `HIT_REGIONS` and the window's physical geometry all stayed mutually
  consistent at the *old* value, so the click landed. The test passes identically whether the
  fix works or the code path is dead. Do not cite it as evidence.
- **`889cad9` "correct size on each monitor" — withdrawn.** `win.dpi` was frozen, so the pill was
  drawn at the creation-time scale on every screen. The *other* half of that entry stands: the
  pill appearing on the correct monitor goes through `apply()`, reached by a posted
  `WM_OVERLAY_COMMAND`, which always worked.

Two observations previously explained away are predicted exactly by the frozen DPI and should not
be re-rationalised: the 125%→100% change that "was not visually obvious" (it never resized), and
the pill looking physically small on the laptop panel.

`db472a1`'s code fix — republishing hit regions in `rescale()` — is correct, but its hardware
verification was vacuous for the same reason. The stale-hit-region defect becomes reachable for
the first time now, with its fix already in place.

**`position()`'s null-foreground fallback is kept, with its rationale corrected.** It was written
while a display-hotplug failure was attributed to `MonitorFromWindow(NULL, …)` returning the
primary monitor. That attribution was wrong: `position()` was never reached during a display
change at all. The guard is still right and becomes load-bearing now that `position()` runs
mid-transition for the first time, so the comment now says that plainly rather than asserting a
cause that was never observed. Leaving the original wording would have been exactly the drifted
documentation the charter exists to prevent.

**Hardware confirmation (2026-08-03)**, on a 125% laptop primary and a 100% external secondary.
Geometry, so the traces can be read without re-measuring: primary work `(0,0)-(1920,1140)` at dpi
120, secondary work `(1920,0)-(3840,1032)` at dpi 96. The overlay window is created at `(0,0)`
with zero size, so `GetDpiForWindow` at creation always resolves to the **primary** — 120 on this
machine, wherever the terminal is. **Any `[position]` line reporting a dpi other than 120
therefore proves `rescale()` ran.** That is what makes these traces discriminating, and it is the
reasoning not to re-derive.

Run 1, the pill shown on the secondary:

```
[position] dpi 96  pill 560x64px -> (2600,920)  work (1920,0)-(3840,1032)  anchor foreground
```

`win.dpi` at 96 with a 560x64 px pill (560x64 DIP x 1.0), against 700x80 px on the primary
(x 1.25) — the renderer genuinely rebuilt. Position arithmetic checks:
`1920 + (1920-560)/2 = 2600`, `1032 - 48 - 64 = 920`, the same 48-DIP bottom margin that scales
to 60 px on the primary. **This is what re-earns the size claim withdrawn from `889cad9`** — as a
new result from a new run, not a rehabilitation of the old one.

Run 2, the secondary's scaling changed 100% → 125% with the pill sitting untouched. This is the
case a window *move* does not cover, a move across monitors being itself what makes Windows send
`WM_DPICHANGED` to a PMv2 window:

```
[position] dpi 96  pill 560x64px -> (2600,920)  work (1920,0)-(3840,1032)  anchor foreground
[position] dpi 96  pill 560x64px -> (680,1028)  work (0,0)-(1920,1140)     anchor foreground
[position] dpi 120 pill 700x80px -> (610,1000)  work (0,0)-(1920,1140)     anchor foreground
```

Line 1 is `apply()`; lines 2 and 3 are `rescale()`. `96 → 120` and `560x64 → 700x80` prove the
rescale path fires from an in-place scaling change and not merely from a move.

`Paste anyway` was then clicked on the resulting pill and the harness printed
`← overlay event: PasteAnyway`. The chain therefore runs end to end on hardware: sent message →
posted `WM_OVERLAY_RESCALE` → `rescale` → renderer rebuilt at the new scale → hit regions
republished → `WM_NCHITTEST` answers `HTCLIENT` → `on_click` → event. It also re-runs `a620de1`'s
click-after-scaling check against live code; `a620de1`'s own result stays withdrawn, because what
was wrong with it was the run, not the intent.

**How far that click discriminates — stated precisely rather than claimed clean.** It is evidence
for `db472a1`'s republish, but it is not airtight at this scale pair. `Blocked`'s `Paste anyway`
is `{400,17,508,47}` in DIPs, drawn at 120 dpi across px `[500,635) x [21,59)`. Under a stale 96
the raw pixel is compared against the DIP rect, so a click in the band `x ∈ [514,548)`,
`y ∈ [21,47)` — about 17% of the button, at its left edge — falls inside **`Dismiss`'s** DIP rect;
`nc_hit_test` would answer `HTCLIENT` anyway, and `on_click`, which reads the fresh `win.dpi`,
would then reach the right control. A centre click, which is where a user aims, misses under a
stale cache and so does discriminate. `a_stale_scale_makes_a_control_unclickable` now pins the
125% case alongside 150% for exactly this reason: **the miss gets less certain as the scale change
gets smaller**, and 150% alone does not imply 125%.

**A finding this trace surfaced, recorded and deliberately not fixed: `position()` can settle on a
transient work area.** The full run went to 18 `[position]` lines as the shell rebuilt,
alternating between `work (0,0)-(1920,1140)` and `work (0,0)-(1920,1200)` — the latter being the
screen with no taskbar reservation. The **last** message won, and it was a 1200 reading:

```
[position] dpi 120 pill 700x80px -> (610,1060)  work (0,0)-(1920,1200)  anchor foreground
```

`1200 - 60 - 80 = 1060`, so the pill came to rest with its bottom edge at 1140 — flush against the
taskbar's top edge, with none of its 48-DIP margin. Cosmetic in itself, and the next show corrects
it.

The mechanism is what matters, because it turns the open hotplug question into a specific
hypothesis: **`position()` reads the work area at whichever instant a display message happens to
arrive, and nothing re-reads it once the shell settles.** A transient read that costs 60 px during
a scaling change can, during a hotplug, name coordinates on a monitor that has just left — and
`Blocked`, `Preview` and `Failed` never dismiss themselves, so that is the unreachable-pill
failure arrived at from a third direction. Not fixed here because the obvious remedy is a delayed
reposition and `KillTimer` semantics already bit this codebase once; the hotplug walk should now
be run against this hypothesis rather than as a fresh observation.

Applies To:
- `capture-overlay::window` — `WM_OVERLAY_RESCALE`, `wndproc`, `message_loop`, `position`
- `PRODUCT.md` §9 open question 6 (mixed-DPI multi-monitor, hotplug, RDP)
- Withdraws the verification claims in commits `a620de1` and `889cad9`
- Records new hardware results for both, taken against the fixed code
- Open, unfixed: `position()`'s transient work-area read, above
- The standing rule this cost: before adding a message to `message_loop`'s match, check MSDN
  for the word "sent"

---

### 2026-08-03 - `position()` takes its anchor as a parameter; a rescale no longer follows focus

Decision: `position()` gains an `Anchor` parameter. `apply()` passes `Anchor::Foreground` and
keeps the behaviour it has always had. `rescale()` passes `Anchor::Overlay`, so a scaling or
display change places the pill on the monitor it is already on rather than on whichever window
happens to hold focus at that instant.

**Observed on hardware, and it is not what anyone would predict:** changing the **secondary**
monitor's scaling moved the pill to the **primary**. From the trace recorded in the previous
entry, lines 2 and 3 both compute `work (0,0)-(1920,1140)` — the primary — while the walker's
terminal was on the secondary.

Cause, established without any message-ordering assumptions: `position()` derived the monitor
from `GetForegroundWindow()` **every time it ran**, including when reached from `rescale()`.
During a Settings-driven scaling change the foreground window is the Settings app, so the pill
followed Settings. Both lines report `anchor foreground` and neither names the terminal's
monitor. That is the whole proof, and *which* application held focus does not need establishing
for it to hold.

**The one alternative explanation is ruled out from the code, not by argument.** `WM_DPICHANGED`
hands the application a suggested `RECT` in `lParam`, so an application that adopted it would be
a second candidate mover. `wndproc` deliberately ignores the suggestion and recomputes from
`GetMonitorInfoW`, which leaves `position()` as the only thing that can move the pill.

**The case for changing it is self-consistency, which is checkable, not "should the pill follow
the user's attention", which is taste and would lose.** `rescale()` sets `win.dpi` from the
overlay's **own** monitor (`GetDpiForWindow(win.hwnd)`) and then called `position()`, which
could place the window on a monitor with a different DPI. Line 2 of that trace is exactly that
— sized at 96 and placed on a 120 screen — which guarantees a wrong-sized frame and forces the
corrective third pass. Anchoring to `win.hwnd` on the rescale path makes the size and the
destination agree by construction, and removes one of the two round trips.

`apply()` keeps foreground anchoring because that is the moment it is genuinely right: the pill
is being newly shown, and the foreground window is approximately the injection target G2 bound
at record start. Whispr's `MONITOR_DEFAULTTOPRIMARY` defect (`overlay_win.rs:45`) is what that
path exists to avoid, and it stays hardware-verified and untouched.

Alternatives considered:

- **Split `position()` into two functions, one per anchor.** Rejected: they would share every
  line of the work-area and centring arithmetic, and a second copy of layout arithmetic is
  precisely where the drawn control and the clickable control start to drift — the reason
  `centred_row()` is shared by `Blocked` and `Failed`.
- **Store the anchor on `Win` and let `position()` read it.** Rejected: action at a distance.
  The caller knows which situation it is in; a field would let the two paths get out of step
  with no compiler error.
- **Reposition on focus change as well, so the pill always tracks the user.** Rejected as out of
  scope and probably wrong: a pill that migrates while the user is reading it is worse than one
  that stays where it appeared, and §8.1 does not ask for it.

Tradeoff, stated because this fix is narrower than it may read: a state shown while monitor A
was foreground **still stays on A** if the user then moves focus to monitor B. Nothing
repositions the pill on a focus change, and this decision does not add anything that does. What
it removes is *rescales* re-anchoring, which was strictly worse than the focus-change case — it
re-decided the destination at a moment when the user had not asked for anything to move.

Verification: `anchor_window()` is split out so the choice can be tested with no window, no
monitor and no scaling change. `a_rescale_anchors_to_the_overlay_and_a_show_anchors_to_the_foreground`
was **confirmed to fail with the old rule restored** and pass with the new one. It covers the
decision but not the wiring — that `rescale` actually passes `Anchor::Overlay` — because this
file has already been bitten once by mistaking a test for a function for a test of its wiring.
The wiring is observable instead in the trace: `CAPTURE_OVERLAY_DEBUG_POSITION` now prints
`overlay (rescale)` rather than `foreground` on that path. The old label said only `foreground`
for every case, which is a large part of why the re-anchoring took a hardware session to spot.

**This settles the anchor question for `WM_DPICHANGED` and only partly for `WM_DISPLAYCHANGE`.
Do not read it as having settled both.** `rescale()` runs on either. On a scaling change the
self-consistency argument above is complete: the window has not moved, so `win.hwnd`'s rect is
current and anchoring to it is exactly right. On a **display change** — the undock case —
`win.hwnd`'s rect is whatever Windows left it at mid-transition, which is precisely the moment
the previous entry's 18-line trace shows the layout is unsettled. The rule this replaced had an
accidental virtue there that is worth naming: the foreground window is a *live* window the shell
has already relocated onto a surviving monitor, whereas the overlay's own rect may be stale.

Not changed back, for two reasons. `MONITOR_DEFAULTTONEAREST` on a rect that is partly off the
desktop still returns a real monitor, so the failure mode degrades to "wrong monitor" rather
than "pill nowhere" — and the foreground rule's failure mode on that path is a null handle
resolving to the primary, which on an undock is often the display that just left. Both are worse
than the other in different conditions, and choosing between them on reasoning alone is how the
last two misdiagnoses in this file happened.

So: **the hotplug walk now tests the anchor choice and the transient work-area read together,
and it is the experiment that decides this.** Run it with `CAPTURE_OVERLAY_DEBUG_POSITION=1` and
read the `anchor` label, which now names the path.

Applies To:
- `capture-overlay::window` — `Anchor`, `anchor_window`, `position`, `apply`, `rescale`
- `PRODUCT.md` §9 open question 6; subsumes the walk item "focus on monitor A while a state is
  shown with monitor B foreground", which turned out to understate the problem
- Unchanged and still open: `position()`'s transient work-area read, recorded in the previous
  entry — and now entangled with this decision on the `WM_DISPLAYCHANGE` path, see above

---

### 2026-08-04 - The anchor fix is confirmed on hardware, for `WM_DPICHANGED` only

Verification, not a decision: `a799a7a` behaves on this machine. The previous entry argued
`Anchor::Overlay` from the code and left the hardware check outstanding. This is that check.

Setup, stated because it is what makes the result discriminating: walker on the **secondary** at
100%, `blocked` shown there, then **Settings dragged fully onto the primary** and used to change
the *secondary's* scaling to 150%. Settings on the primary is the whole point — with it on the
same screen as the pill, `Anchor::Foreground` and `Anchor::Overlay` resolve identically and the
test collapses into trusting a printed label.

Baseline was 2 `[position]` lines, reproducing the previous entry's digit for digit. Only lines
beyond it are evidence; the second baseline line is the fresh-launch trap in person, an
`anchor overlay (rescale)` produced with Settings never opened. The two lines the scaling change
then produced:

```
[position] dpi  96 pill 560x64px -> (2600,896)  work (1920,0)-(3840,1008)  anchor overlay (rescale)
[position] dpi 144 pill 840x96px -> (2460,840)  work (1920,0)-(3840,1008)  anchor overlay (rescale)
```

**The work-area origin stayed `1920` on every line.** That is the discriminating half: under the
old rule these read `work (0,0)-(1920,1140)` and the pill visibly changed screens, because
Settings was foreground and Settings was on the primary. x landed at 2460, which is
`1920 + (1920−840)/2` — cleaner evidence than y because it does not depend on the taskbar. The
arithmetic holds throughout: `1008 − 48 − 64 = 896`, then `1008 − 72 − 96 = 840`, the 48-DIP
bottom margin scaling to 72 px at 150%. The work area's bottom moving 1032 → 1008 is that same
taskbar reserving 72 px instead of 48 — expected, not drift. The first line is the documented
two-step settle seen from a new angle: the *new* work area read with the *old* scale still cached.

**Scope, stated narrowly on purpose.** This is an in-place scaling change — the `WM_DPICHANGED`
path, which `fea653d` already identified as the one where the self-consistency argument is
complete. It says **nothing** about `WM_DISPLAYCHANGE`. The undock case, where `win.hwnd`'s rect
is whatever Windows left it at mid-transition, is exactly what this setup cannot reach, and the
hotplug walk remains the experiment that decides it. `fea653d` exists because an earlier commit
overclaimed; this entry is written to not repeat that.

Two observations recorded alongside, neither of them a pass criterion:

- **Two lines followed the baseline, not the eighteen** the previous entry's trace produced. The
  shell settled in one step. Nothing is concluded from this — it is recorded so that a future
  eighteen-line trace is recognised as variable rather than as a regression.
- **The transient work-area read did not bite this transition.** The resting line is
  arithmetically correct and the pill kept its full 48-DIP margin, where the previous entry's run
  came to rest against a no-taskbar 1200 reading. **The finding is not retired.** A different
  transition behaving is not evidence about the one that misbehaved, and the mechanism — nothing
  re-reads the work area once the shell settles — is unchanged in the code.

Verification: hardware, this machine, 2026-08-04. Binary timestamp 2026-08-03 12:29:38 checked
against the three commits of that day (latest 11:43:24) before the run, so the fixes under test
were genuinely present; a stale binary does not error, it silently answers the old question.
The external monitor was returned to 100% afterwards.

**Deliberately not claimed: the `Paste anyway` click at 150%.** It was the next step and was not
run — the session ended and the monitor went back to 100%, which cannot be undone without
rebuilding the whole setup. It is a `db472a1` question (does hit geometry follow a scale change),
not an `a799a7a` question (which monitor is chosen), so it is not a gap in what this entry
claims. It remains outstanding and is recorded as such rather than absorbed into "the walk
completed": the 1.25x click already on record is only ~83% discriminating, and 1.5x would be the
clean one.

Applies To:
- `capture-overlay::window` — `Anchor`, `anchor_window`, `position`, `rescale`
- Confirms `a799a7a` on hardware; `PRODUCT.md` §9 open question 6, mixed-DPI multi-monitor
- Does **not** touch `WM_DISPLAYCHANGE` / hotplug, still open
- Outstanding against `db472a1`: the 1.5x `Paste anyway` click
- `.claude/context/` is committed alongside this entry, see the commit message

---

### 2026-08-05 - Display hotplug verified: the pill migrates, renders, and stays clickable

Verification, not a decision. This is the experiment the previous entry named as outstanding and
that `fea653d` said would decide `Anchor::Overlay` on `WM_DISPLAYCHANGE`. It passes, and it closes
`db472a1`'s outstanding click as a free by-product.

Setup: walker on the **external** at 100%, `blocked` shown there, then the external disconnected
via `Win+P` → "PC screen only". Nothing was typed into the walker at any point after `blocked` —
any re-show calls `apply()` with `Anchor::Foreground` and would have contaminated the result.
Baseline was 2 `[position]` lines. The four lines in full, the last two being the evidence:

```
[position] dpi 120 pill 700x80px -> (2530,892)  work (1920,0)-(3840,1032)  anchor foreground
[position] dpi  96 pill 560x64px -> (2600,920)  work (1920,0)-(3840,1032)  anchor overlay (rescale)
--- external disconnected ---
[position] dpi  96 pill 560x64px -> (680,1028)  work (0,0)-(1920,1140)     anchor overlay (rescale)
[position] dpi 120 pill 700x80px -> (610,1000)  work (0,0)-(1920,1140)     anchor overlay (rescale)
```

The arithmetic holds on every line: `2530 = 1920+(1920−700)/2`, `892 = 1032−60−80`;
`2600 = 1920+(1920−560)/2`, `920 = 1032−48−64`; `680 = (1920−560)/2`, `1028 = 1140−48−64`;
`610 = (1920−700)/2`, `1000 = 1140−60−80`. The 48-DIP bottom margin is honoured at both scales,
48 px at 96 and 60 px at 120. The two-step settle appears again, now in the 100%→125% direction:
the new work area read with the old scale still cached, then the corrected line.

**The pill was confirmed visible on the laptop screen.** That second observation is not optional
and is why the trace exists at all — `window.rs:664` records that a pill positioned onto a
departed monitor and a pill that failed to render are the same observation from the user's chair.
Coordinates alone would have left the renderer hypothesis open.

**Then the free click.** The pill was sitting at 125% having rescaled from 100% *through
`WM_DISPLAYCHANGE`*, which is the one path `db472a1` had never been exercised on — the previous
verification reached it only through `WM_DPICHANGED`. A click on the **centre** of `Paste anyway`
produced:

```
← overlay event: PasteAnyway
```

Centre, not the left edge, on purpose: under a stale 96 the button's left-edge band reads as
`Dismiss` and still fires, so only a centre click discriminates. `a_stale_scale_makes_a_control_
unclickable` pins 125% precisely so that this claim is not a judgement call — at a stale scale the
centre lands outside every control and no event is emitted at all. An event naming `PasteAnyway`
therefore proves `publish_hit_regions()` ran on the display change.

**What this settles.** `Anchor::Overlay` is correct on `WM_DISPLAYCHANGE`. `fea653d`'s reservation
— that `win.hwnd`'s rect mid-undock is whatever Windows left it at, so the self-consistency
argument is only partial there — did not materialise on this machine. The anchor rule stands as
written; do not revert it to the foreground rule on the strength of that argument.

**The prior observation is now explained rather than reproduced.** An earlier session saw the pill
**vanish** on unplug and **return** on replug. It does not reproduce against the current build.
That diagnosis was made pre-`f5453d5`, when `rescale()` had never run on any machine because the
message was sent rather than posted. Dead code, dead observation — it was a symptom of the routing
defect, not a separate bug.

Three things recorded alongside, none of them a pass criterion:

- **The renderer hypothesis was not triggered, not disproven.** `rebuild_if_needed` keeping the old
  renderer when `Renderer::new` fails mid-transition remains possible in principle; this transition
  simply did not fail. `position()` still reads `renderer.pixel_size()` for the centring maths.
- **The transient work-area read did not bite this transition either.** Both post-unplug lines read
  `1140`, the correct taskbar-reserved value, not the `1200` no-taskbar reading that the click-test
  trace came to rest on. **The finding is still not retired**, for the same reason as last time: the
  mechanism — nothing re-reads the work area once the shell settles — is unchanged in the code, and
  a transition that behaves says nothing about one that did not. Still no speculative delayed
  reposition; `KillTimer` semantics have already bitten this codebase once.
- **The binary recompiled** on launch, against a prediction that it would not. Harmless, and the
  safe direction: a fresh build from a `git status`-clean tree is stronger currency evidence than
  the timestamp check it replaced. The hazard is always the opposite one — a stale binary does not
  error, it silently answers the old question.

**RDP is explicitly untested.** It is the third limb of `PRODUCT.md` §9's open question 6 and
cannot be exercised on this hardware. Recorded here as untested rather than left to fall off the
list silently, which is how the level meter was once lost. Closing Phase 3 does not close this.

**Unreviewed, stated rather than hidden.** The advisor tool was overloaded on all five attempts
across 2026-08-05 — three against this walk's design, two against its execution and conclusion.
Both the design and this entry are therefore unreviewed. The design's reasoning is on the record
in the checkpoint (clean 100% hotplug first, so a failure would have one candidate cause rather
than two) and survived contact with the hardware, but it did not get a second opinion.

**The 1.5x `Paste anyway` click, outstanding since the previous entry, is retired as redundant.**
The 1.25x centre click above answers the same `db472a1` question and answers it through the harder
path. What 1.5x uniquely adds is that even an *off-centre* click misses under a stale scale; since
the click actually taken was centre-aimed and the unit test pins 125%, that margin buys nothing.
Rebuilding the 150% setup for it is not justified.

Verification: hardware, this machine, 2026-08-05. External returned to "Extend" afterwards; its
scaling was never altered, so nothing else needed restoring.

Applies To:
- `capture-overlay::window` — `Anchor`, `anchor_window`, `position`, `rescale`, `publish_hit_regions`
- Confirms `a799a7a` for `WM_DISPLAYCHANGE`, completing what `625bd69` claimed for `WM_DPICHANGED`
- Confirms `db472a1` through the `WM_DISPLAYCHANGE` path; retires the outstanding 1.5x click
- Explains, and closes, the "pill vanishes on unplug" observation as a `f5453d5` artifact
- `PRODUCT.md` §9 open question 6: mixed-DPI and hotplug now verified, **RDP untested**
- Does **not** retire the transient work-area read, which stays open and unfixed

---

### 2026-08-05 - Phase 4 splits into a deterministic half and a model half; the corpus says the model half has almost nothing to do

Decision: Phase 4 is built as **4a — deterministic pass** (snippet expansion, dictionary
correction, mechanical fixes; no network, no new dependency) and **4b — conditional model pass**
(trigger predicates, refiner, validation gate, counters), with a **stop-or-continue checkpoint
between them**. 4a is authorised and starts now. 4b is not authorised, and the measurement below is
the reason the checkpoint is real rather than ceremonial.

**The measurement.** The prototype's source tree is gone, but its history database survived at
`%APPDATA%\com.whispr.app\history.db` — 53 rows of `dictations(id, ts, process_name, window_title,
raw, cleaned, duration_secs)`, last written 2026-07-21. The user authorised reading it on
2026-08-05. It was extracted read-only by a script that prints **aggregates only** and never echoes
transcript text, so no dictation of theirs entered a chat transcript or a subagent's context.
52 rows have non-empty `raw`; one is empty.

Word count per dictation: min 2, p25 **4**, median **15**, p75 29, p90 54, max 130. Distribution by
application: `chrome.exe` 39, `notepad.exe` 7, `olk.exe` 5, `claude.exe` 1. **The median dictation
is a fifteen-word chat message**, which is §7.4.3's "short clean sentence into a chat box" as the
*typical* case rather than the exception invariant 10 anticipated.

Hit rate of each §7.4.3 candidate trigger, as the plan's Step 9 defines them:

| Trigger | Hits | Share |
|---|---|---|
| `Filler` (`um`, `uh`, `erm`, `hmm`, `er` at word boundaries) | **0 / 52** | 0% |
| `SelfCorrection` (`I mean`, `sorry,`, `no wait`, `scratch that`, `actually,`) | **0 / 52** | 0% |
| `Enumeration` (three or more of `first`/`second`/`then`/`next`/`also`/`finally`) | **0 / 52** | 0% |
| `Unstructured` (no terminal punctuation) | 9 / 52 | 17% |
| **Any** — i.e. the model pass would run | **9 / 52** | **17%** |

**Three of the four fire at zero, and the fourth is not a language-model job.** "No full stop at the
end" is fixed by appending a full stop, which is Step 4's mechanical fix in the deterministic half.
So against real data from this user, **every trigger except `Length` is either dead or
deterministically fixable**, and the conditional pass's own justification — remove filler, resolve
self-corrections, structure enumerations — has no instances to act on.

The likeliest explanation for the three zeroes is that the transcription model strips disfluency at
source; modern speech models do not emit `um`. **This is not verified and is not treated as
settled**: the prototype's source is gone, so `raw` cannot be confirmed to be the verbatim STT
response rather than something already processed. It is not chased, because the durable answer is
already in the plan — `--record-transcripts` on the harness makes Capture's own transcriber settle
it against Capture's own data. Stated honestly, the claim is "whatever the prototype's transcriber
did, filler never reached the stored text", not "filler does not occur".

**One constant is now measured rather than guessed.** Step 4 appends a trailing full stop only when
the text is "over a few words". The nine unstructured rows have lengths
`[2, 3, 3, 9, 14, 22, 54, 71, 93]` — **three of nine are five words or fewer**, and for those a full
stop is wrong English, not a fix. There is a clean gap between 3 and 9, so the floor is set at
**6 words**: `[2,3,3]` excluded, everything from 9 up included, with no row sitting on the boundary.
This is exactly the defect the rule would otherwise have introduced on the most common dictation
shape in the data — 39 of 52 are in a browser.

Alternatives considered:

- **One continuous Phase 4.** Rejected. It puts the network work, the invariant-7 re-verification
  and the corpus build ahead of the first user-visible improvement, and the user's stated goal
  (`CHECKPOINT.md`) is to stop building and start using Capture.
- **Skip 4a, go straight to the model pass**, on the theory that a model fixes everything the
  deterministic pass does. Rejected on invariant 9 before the measurement, and now rejected on
  evidence as well: the deterministic pass covers 100% of what actually fires.
- **Add a deterministic filler stripper instead**, inferring from `filler: 0%` that the work simply
  moved. Rejected. 0/52 means there is nothing to strip, and a stripper risks eating `er` inside a
  real word or a surname. 4a stays at the planned scope.
- **Commit `window_title` alongside `raw`.** Rejected. Nothing in 4a needs it — the predicates key
  on process name — and it is the field most likely to carry a document name or an email subject
  into a git repository on a work laptop with a `softwareone.com` identity. The extraction omits it.

Tradeoff: the sample is 52 dictations from one user through a different application, which is small
and not necessarily representative of how they will dictate once Capture is the daily driver. A 0%
hit rate over 52 rows does not establish 0% in general. Accepted, because the decision it informs is
not "delete 4b" but "do not build 4b before re-checking against Capture's own data" — and the cost
of being wrong is a deferred feature, not a defect. The trailing-stop floor of 6 is the one place a
number is being frozen from this sample, and it sits in a gap wide enough (3 to 9) that a modest
shift in the data does not move it.

**The latency argument that motivated the split is unchanged and independent of this.** Phase 2 exit
measured p50 626 ms / p95 789 ms against G1's p50 < 800 / p95 < 1200, leaving ~175 ms and ~410 ms.
A model round trip does not fit. Worse, the refined set is not a random sample: the length trigger
selects long dictations, which already had long transcription times, so the refined set is drawn
from the same tail that sets p95 and p95 degrades at a refine rate **below** 5%. A measured 17%
trigger rate is more than three times that — which on its own would have forced the trigger to be
tightened, before the zero hit rates made the question moot.

Reviewed: the advisor was reached this time, after five consecutive overloads on 2026-08-05. It
caught the trailing-full-stop over-read (that the 17% includes short chat fragments where no stop
belongs), which is why the floor above is measured rather than assumed, and required the
`window_title` exclusion.

Applies To:
- `capture-core::transform` — the whole module, not yet written; 4a is Steps 1-6 of the plan
- `PRODUCT.md` §7.4.2 — the trailing-stop rule's "over a few words" is now **6 words**, measured
- `PRODUCT.md` §7.4.3 — three of its four named signals do not occur in the available real data
- `PRODUCT.md` §10 Phase 4 — its exit criterion (skip and rejection rates measurable) belongs to
  4b, so **4a alone does not close Phase 4** and must not be recorded as doing so
- Does **not** authorise 4b, the refiner, any chat deployment, or any change to `stt/models.rs`
- Supersedes nothing; the 2026-07-29 G1 options (tighten, lower the deadline, revise G1 with
  evidence) remain the three honest responses if 4b is ever built and misses

---

### 2026-08-05 - Mechanical fixes: spoken punctuation ships behind two guards the plan does not name, and number normalisation does not ship at all

Decision: `transform::determ::mechanical_fixes` is built with four passes — spoken punctuation,
whitespace, sentence capitals, trailing full stop — and **four departures from `PHASE4-PLAN.md`
Step 4**, all of them narrowing:

1. **A determiner guard.** A spoken punctuation word immediately after `a`, `the`, `my`, `one` and
   sixteen others (`MECHANICAL_DETERMINERS`) is left as speech. The plan's only ambiguity rule is
   "stands alone between whitespace", which converts *"a comma splice"* into *"a, splice"*.
2. **Capitalisation compares the first word of a vocabulary term, not the whole term.** A word
   spelled exactly like a term's first word is never capitalised.
3. **An abbreviation guard.** A full stop directly after `etc`, `e.g`, `i.e`, `vs`, `approx`, `cf`
   or `al` does not open a sentence. Without it *"apples etc. and pears"* becomes *"apples etc.
   And pears"* — a **corruption**, in a pass that is only defensible because its failures are
   misses. The corpus counter added for this reports **0 / 52 rows affected**; the guard was
   still built, because it is a closed list of seven words and it moves the failure to the
   harmless direction. Contrast `colon` below, which is pinned rather than guarded precisely
   because no cheap guard exists for it. Cheap guard plus wrong-direction failure means build it.
4. **Number and date normalisation is not built**, as the plan itself instructs — recorded here so
   it is a deferral rather than an omission. *"I'll take two"* must not become *"I'll take 2"*.

Departure 2 exists because of a constraint carried forward from Step 3: dictionary correction
restores `kubectl`, and a sentence-start capital would turn it into `Kubectl`, so the user's word
list silently loses the moment the two passes run together. Comparing against the whole term text
would have fixed only single-word terms — with `git rebase` in the list the word at the sentence
start is `git`, which never equals `"git rebase"`, and the defect survives. Pinned by
`a_two_word_term_protects_its_first_word_from_a_capital`.

**The terminator guard is kept as the plan writes it, and its cost is stated rather than hidden.**
A spoken `period`, `full stop`, `question mark` or `exclamation mark` converts only at the end of
the text or before a capitalised word. That rule is **anti-correlated with need**: a transcriber
that writes out the literal word *"period"* is very likely not capitalising the next word either,
so the guard blocks in the case the conversion is wanted. It is kept because the failure is a miss
and the alternative failure is a corruption, which is the right way round on this charter — but
**nothing measured so far shows that terminators work**, and no later step may record that they do.

The corpus was extended to settle this and could not. `extract_corpus.py` now counts every
occurrence of the nine phrases across the prototype's 52 dictations, and whether each is at end of
text, followed by a capital, or after a determiner. **All counts are zero: none of the nine phrases
occurs at all.** Unlike the filler measurement, that is *not* evidence the feature is unwanted —
nobody says "new line" to an application that does not support it, so this feature creates its own
usage and the absence is expected.

**The mechanism that could settle it is not built, and this entry does not promise that it will
be.** `--record-transcripts <path>` appears in the plan's **Step 0**, not Step 6, nothing in
`dictate.rs` implements it, and none of 4a's remaining steps owns it. So the honest position is:
the guard is unmeasurable today, it stays because its failure direction is right, and whoever
wants it settled has to build the recorder first. Named as an open item rather than left as a
promise, because an unowned "we'll measure it later" is how the prototype's documentation drifted.

Alternatives considered:

- **Drop the terminator guard and convert `period` unconditionally.** Rejected. It makes the
  feature work in the common case and corrupts *"the period was long"* silently, in text that has
  already landed in the user's document. Invariant 8's logic — fail closed, fast and quietly — is
  the house rule for exactly this shape of choice.
- **A `Rewrite` that carries the spans it rewrote**, so the capital pass knows which words came
  from the vocabulary. Rejected as too wide for this step; it is the same widening Step 3 declined.
  Comparing against the term list directly costs one `Vec<&str>` per call and needs no new type.
- **Three policy flags** (spoken punctuation, capitals, trailing stop). Rejected: Step 5 owns
  `Policy` and would have to absorb the churn, and only the spoken conversion can replace a word
  the user actually said. One flag, `MechanicalPolicy::spoken_punctuation`.
- **Aliases `exclamation point` and `semi colon`.** Rejected without evidence. Both are real, and
  each addition silently widens what can fire on ordinary speech. The plan names nine phrases; nine
  are built.
- **Trimming trailing line breaks with the trailing spaces.** Rejected. A break is there because
  the user asked for one out loud, and deleting an explicit command is worse than an unwanted blank
  line. The trailing full stop is inserted *before* them instead.

Tradeoff: `colon` is also a body part, and the determiner guard does not cover *"colon cancer"*,
which becomes *": cancer"*. Separating the noun from the command needs to know what the sentence is
about, which is a model's job. Accepted, pinned by
`a_punctuation_word_used_as_a_noun_can_still_convert_which_is_known_and_accepted`, and the policy
switch exists for the user this bites. Second tradeoff: whitespace-only tidying deliberately does
**not** set `changed`, so a transcript whose sole defect was a double space reports no change. The
flag feeds Step 5's report, and a flag that is true on nearly every dictation carries no
information; the snippet hard-skip rides on a separate flag and is unaffected.

Reviewed: the advisor required the measurement above before any of this was written, caught that
the capitalisation guard as designed failed on multi-word lowercase terms (departure 2), and
required that the determiner guard be recorded here rather than left as an undocumented deviation.

**One consequence for Step 5, filed here because it is not visible from either function.** The
pipeline order is snippets → dictionary → mechanical, so this pass now runs over text that
`expand_snippets` inserted — and that function's own documentation promises the expansion lands
"exactly as the user wrote it… nothing here re-cases or re-punctuates it". Mechanical fixes will
capitalise its first word at a sentence start, collapse a double space inside it, and convert a
`comma` or `colon` within it. **This is the same class as the correction-inside-an-expansion
constraint Step 3 carried forward, and it is wider**, because whitespace and capitals touch every
expansion rather than only ones near a vocabulary term. Step 5 decides both together: protect
expanded spans, or record that the deterministic pass may re-case the user's pinned wording.

Applies To:
- `capture-core::transform::determ` — `mechanical_fixes`, `MechanicalPolicy`, and the seven
  `MECHANICAL_*` / `SPOKEN_PUNCTUATION` constants; 29 tests, workspace at 302
- `PHASE4-PLAN.md` Step 4 — carries a pointer to this entry, as Steps 2 and 3 already do
- `PRODUCT.md` §7.4.2 — "number and date normalization" is **deferred, not delivered**
- Does **not** authorise 4b, and does not close Phase 4
- Supersedes nothing

---

### 2026-08-05 - The pipeline entry point ships without the three 4b-shaped fields the plan gives it, and the later passes are allowed to reach inside a snippet expansion

Decision: `transform::Pipeline` is built as `PHASE4-PLAN.md` Step 5 describes it, minus three
things, and with the open question Step 4 filed for it answered as "record it, do not protect it".

**Three fields the plan specifies are deliberately not built.** The rule applied: build a type now
only if 4a fully determines its contents.

1. **`refiner: Option<&dyn TextRefiner>` is absent.** `TextRefiner` is Step 8, which is not
   authorised. The borrow is the larger objection: the field makes the struct `Pipeline<'a>`, and
   that lifetime spreads to everything that holds one — paid in full, in 4a, for a field that would
   always be `None`. Step 8 chooses between `&dyn`, `Box` and `Arc` when there is an implementation
   to hold, which is when the choice can be made on evidence.
2. **`signals` is absent from `Report`.** `SignalSet`'s thresholds are the *output* of Step 9's
   measurement over the corpus. A placeholder written now is a guess that Step 9 deletes.
3. **`ctx` is absent from `run`.** Nothing in 4a reads one, and constructing one would have to
   happen at both `dictate.rs` call sites — the exact place the plan flags as this phase's drift
   hazard. The argument arrives with the step that reads it.

**`RefineOutcome` is built, and is the deliberate exception**, because 4a does settle it: the answer
in 4a is always `Disabled`. Having the field present means 4b widens an enum rather than changing
the shape of every report after the harness has started reading it. Its `Rejected(Rejection)`
variant is left out for reason 2 above — `Rejection`'s variants are Step 10's output. Adding a
variant later costs a match arm inside this crate; guessing its payload now costs a migration.

**The open question from the Step 4 entry above is answered: the deterministic passes may re-case
and re-punctuate a snippet expansion, and this is recorded rather than fixed.** `expand_snippets`
hands on a plain string with no record of which span it inserted, so the two stages after it treat
an expansion like any other words. A lowercase expansion at a sentence start gains a capital
(`the_mechanical_pass_reaches_inside_a_snippet_expansion`), and a word inside one that is within
the correction budget of a vocabulary term is rewritten
(`the_dictionary_reaches_inside_a_snippet_expansion`) — which also discharges the second constraint
Step 3 carried forward, in the same direction.

Protecting the spans means carrying byte ranges through three rewriting passes and remapping them
in each, changing four functions that 29 tests currently pin. The harm bought by that is small and
was measured against the code rather than assumed:

- The capital pass already leaves alone any word holding a capital **anywhere**, so a deliberately
  cased expansion survives untouched (`a_deliberately_cased_expansion_survives`).
- A paragraph break inside an expansion survives (`a_paragraph_break_inside_an_expansion_survives`).
- Collapsing a double space is invisible.
- **Indentation on an expansion's second line is dropped** — the one visible loss, pinned by
  `indentation_inside_an_expansion_is_flattened_which_is_known_and_accepted`.

**And the case that motivated the worry is not reachable at all today.** Writing the test found it:
the snippet file format is one `cue = expansion` per line, so **an expansion cannot contain a line
break**, and the canonical multi-line snippet — an email signature — is not writable. Pinned by
`an_expansion_cannot_contain_a_line_break_which_is_a_format_limit`. The two multi-line tests
therefore build their `Snippets` directly rather than parsing, so that what the pipeline will do to
a signature is known before Phase 6 makes one expressible, instead of being discovered by the user
whose signature arrives flattened. **An escape sequence or block syntax is a format decision that
belongs with Phase 6's settings store**; inventing one here would leave two formats to migrate.

**Two smaller decisions, both taken now because they are cheap now and awkward after Step 6.**

- **The three per-stage functions are no longer public.** `expand_snippets`, `correct_terms`,
  `mechanical_fixes` and `Rewrite` are dropped from `transform/mod.rs`'s re-exports; `mod determ` is
  private, so they become crate-internal without any edit to `determ.rs`. `Pipeline::run` is the
  entry point, and the order of the three stages is not a caller's choice. `MechanicalPolicy` stays
  public because `Policy` exposes it.
- **A leading UTF-8 byte order mark is now stripped in `Vocabulary::parse` and `Snippets::parse`.**
  U+FEFF has not counted as whitespace since Unicode 4.0.1, so it survives `str::trim` and welds
  itself to the first term of the file — usually its most important — which then matches nothing
  with no visible cause. Notepad's "UTF-8 with BOM" is the editor this user will most likely save a
  word list from. Fixed in `parse` rather than in the caller so that Phase 6's settings store
  inherits it instead of having to rediscover it.

Alternatives considered:

- **Build `signals` and `Rejection` as placeholders so Step 5 matches the plan exactly.** Rejected.
  The plan's value is its sequencing, not its literal type signatures, and a type whose contents are
  produced by an unrun measurement step is a guess. A missing type is honest; a wrong one gets built
  on. This repo's own history is the argument: the prototype's documented model ID and its actual
  default drifted apart inside one project.
- **Track expanded byte ranges and protect them.** Rejected on cost against measured harm, above.
  Revisit if Phase 6 makes multi-line expansions writable *and* a user reports the flattening.
- **Give `Report` and `RefineOutcome` a `Default`.** Rejected. A report nobody produced would still
  claim, plausibly and wrongly, that nothing changed and refining was disabled. `Report` is
  constructed in exactly one place and should stay that way.
- **Leave the BOM to Step 6's file loader.** Rejected — every future caller, including Phase 6,
  would have to re-remember it.

Tradeoff: `Pipeline` owns its `Vocabulary` and `Snippets`, so a caller holding large word lists for
several pipelines clones them. There is one pipeline and the lists are a few hundred lines; the
lifetime this avoids would have been permanent. Second tradeoff: dropping `ctx` and `refiner` means
Step 8 changes `run`'s signature and `Pipeline`'s fields rather than only filling them in — accepted,
because both call sites are in one `polish()` helper by then, which is Step 6's whole point.

Reviewed: the advisor was called before any code was written and set the shape above — it identified
that the plan's Step 5 cannot compile as written, gave the "only if 4a determines its contents" rule
for deciding what to build, and required the `normalise_whitespace` newline check before the
record-versus-protect decision could honestly be called. Writing the tests then found the format
limit that the reasoning on both sides had assumed away.

Applies To:
- `capture-core::transform` — `Pipeline`, `Policy`, `Outcome`, `Report`, `RefineOutcome`; 18 tests
- `capture-core::transform::vocab` — `without_bom`; 3 tests. Workspace **302 → 323**
- `PHASE4-PLAN.md` Step 5 — carries a pointer to this entry, as Steps 2, 3 and 4 already do
- **Answers** the open question left for Step 5 by the "Mechanical fixes" entry above, and the
  correction-inside-an-expansion constraint carried forward from Step 3
- Does **not** authorise 4b, and does not close Phase 4

### 2026-08-08 - Phase 4b authorised; chat deployments re-listed and given their own config type

Decision: **4b is authorised.** After 4a shipped (pipeline wired into the harness, plus the
spoken-punctuation shapes Azure actually wrote), the user chose to continue into the conditional
model pass rather than deferring it. Step 7 ran first: the live deployments listing was repeated
and the chat rows were widened into a dedicated type.

**The re-list (2026-08-08).** Same query as 2026-07-29 —
`GET {AZURE_ENDPOINT}/openai/deployments?api-version=2023-03-15-preview`. Chat rows still present
and `succeeded`: `gpt-5.4-nano`, `gpt-5.4-mini`, `gpt-5.4`, `gpt-5.6-luna`, `DeepSeek-V4-Flash`.
Audio rows unchanged. Embedding deployments exist on the resource and are deliberately omitted
from Capture's tables.

**The type.** Chat does not reuse `AzureDeployment` (name+label only). New
`AzureChatDeployment` carries `api_version`, `ParamStyle`, `LatencyClass`, and `ChatRoute`.
`default_chat_deployment()` selects by `LatencyClass::Fast`, never by a name string (invariant 7).
Today that resolves to `gpt-5.4-nano`.

**Provisional wire facts, owned by Step 8.** `AZURE_CHAT_API_VERSION = 2024-10-21` (GA
data-plane that documents chat completions; separate from transcription's `2024-06-01`). GPT-5.x
rows are `ParamStyle::Reasoning` from Microsoft Learn's reasoning page (max_completion_tokens;
temperature unsupported). DeepSeek is `ParamStyle::Classic` on `ChatRoute::DeploymentsChat`
until `refine_check` proves or disproves that — the listing cannot.

Reason: invariant 7 forbids depending on a chat model until the table is current; the July listing
was stale relative to 4b starting. Splitting the struct now means Step 8 reads capabilities from
the table instead of inventing them at the call site.

Alternatives considered:
- **Skip the re-list and trust July.** Rejected — the plan names deletion as the failure mode a
  re-list exists to catch.
- **Reuse `AzureDeployment` and stuff chat fields into comments.** Rejected — Step 8 would then
  hardcode api-version and param style outside the table.
- **Drop DeepSeek until the route is proven.** Rejected — keep the row, mark the uncertainty,
  let Step 8 delete or reroute with evidence.

Tradeoff: ParamStyle and ChatRoute for DeepSeek may be wrong for one commit. The cost of being
wrong is a 400/404 in `refine_check`, which is exactly the probe that corrects the table. The cost
of guessing a Foundry-specific path without a probe is a second place that invents URLs.

Applies To:
- `capture-core::stt::models` — `AzureChatDeployment`, `ParamStyle`, `LatencyClass`, `ChatRoute`,
  `AZURE_CHAT_API_VERSION`, `default_chat_deployment`, `azure_chat_deployment`; 6 new tests
- Authorises Phase 4b work from Step 7 onward
- Does **not** settle ParamStyle/route for DeepSeek, and does not close Phase 4

### 2026-08-08 - DeepSeek-V4-Flash is the refine default, on Foundry v1

Decision: the conditional refine pass defaults to **`DeepSeek-V4-Flash`**, reached via Azure AI
Foundry's OpenAI-compatible **`/openai/v1/`** surface — not the Cognitive Services
`/openai/deployments/{name}/chat/completions?api-version=` path.

**Evidence.** The user supplied their Foundry snippet on 2026-08-08:

- host `https://ai-joyeesen-5297.services.ai.azure.com` (different from `AZURE_ENDPOINT`'s
  `*.cognitiveservices.azure.com`)
- `base_url` = `{host}/openai/v1/`
- `model` = deployment name `DeepSeek-V4-Flash`
- no `api-version` query parameter

That settles the Step 7 open question that Foundry might need a different route. New
[`ChatRoute::FoundryV1`], constants `AZURE_FOUNDRY_ENDPOINT` / `AZURE_FOUNDRY_OPENAI_V1`,
DeepSeek moved to first Fast row so `default_chat_deployment()` selects it by capability
order. GPT-5 rows stay on [`ChatRoute::DeploymentsChat`] until someone produces the same
kind of evidence for them.

Reason: user choice of model, plus a concrete wire shape that inventing from the July listing
would have gotten wrong (same host, wrong path).

Alternatives considered:
- **Keep nano as default, add DeepSeek as an option.** Rejected — user said go with DeepSeek.
- **Point all chat rows at Foundry v1.** Rejected — only DeepSeek has a Foundry snippet;
  GPT-5 may still be on the classic path.
- **Wait for Step 8's refine_check before recording the route.** Rejected for the route
  itself — the snippet is stronger evidence than a probe we have not run. Step 8 still
  confirms the call works and settles Classic param acceptance with a live 200/400.

Tradeoff: two Azure hosts in the config table. Transcription stays on Cognitive Services;
refine's default leaves that host. A single `AZURE_ENDPOINT` can no longer describe both.

Applies To:
- `capture-core::stt::models` — `ChatRoute::FoundryV1`, Foundry endpoint constants, DeepSeek
  as first Fast row / default
- Step 8's `AzureRefiner` must branch on `route` and must not append `api-version` on FoundryV1
- Updates the provisional DeepSeek note in the 4b-authorisation entry above

### 2026-08-08 - GPT-5 chat rows dropped; DeepSeek is the only refine model in the table

Decision: remove `gpt-5.4`, `gpt-5.4-mini`, `gpt-5.4-nano`, and `gpt-5.6-luna` from
`AZURE_CHAT_DEPLOYMENTS`. They remain on the Azure resource; Capture simply does not call them.
`ParamStyle::Reasoning`, `LatencyClass::{Balanced,Quality}`, and `ChatRoute::DeploymentsChat`
stay in the type system so a future row can return without a schema change.

Reason: unused alternatives leave wire facts half-guessed (api-version, reasoning vs classic,
Cognitive vs Foundry host). The user asked why GPT-5 was needed; it was not. One settled row
beats four provisional ones.

Alternatives considered:
- **Keep them as dormant options for a settings picker.** Rejected — Phase 6 can add a picker
  when there is a second settled snippet to put behind it.
- **Delete the unused enum variants too.** Rejected — wider churn for no runtime win.

Tradeoff: switching refine to a GPT-5 deployment later means a deliberate table edit plus a
wire snippet, not flipping a name in settings. That is the invariant-7 cost of honesty.

Applies To:
- `capture-core::stt::models` — `AZURE_CHAT_DEPLOYMENTS` is DeepSeek-only
- Does not delete the deployments on Azure; only Capture's willingness to name them

### 2026-08-08 - Step 8: refine trait on Foundry v1; deterministic text in, one attempt, cloud-stt gated

Decision: ship `TextRefiner` / `NullRefiner` / `ScriptedRefiner` / `AzureRefiner` under
`transform`, with a versioned prompt (`PROMPT_VERSION = "1"`). `AzureRefiner` reuses
`stt::wire::agent`, does **not** call `with_retry`, and is gated on the existing `cloud-stt`
feature. The prompt is fed the **deterministic** transcript, not the raw STT string — a
deliberate departure from §7.4.3's wording (spec conflict 11 in `PHASE4-PLAN.md`).

**Live probe (2026-08-08).** `cargo run -p capture-core --example refine_check` against
`DeepSeek-V4-Flash` on Foundry v1 returned HTTP 200 in **2683 ms**. Auth is `Authorization:
Bearer` (matching the Foundry OpenAI-client snippet). `ParamStyle::Classic` (`max_tokens` +
`temperature: 0`) was accepted. Input
`um I mean the deploy finished at three pm thanks` →
`The deploy finished at 3 PM. Thanks.` — route and params are settled; entity/number
rewrites are Step 10's problem.

`REFINE_DEADLINE` stays at 8 s provisionally; Step 12 replaces it from measured round trips.

Reason: Step 8's job is a working refiner seam and a proven wire shape before triggers
(Step 9) decide when to call it. `Pipeline::run` still does not invoke a refiner.

Alternatives considered:
- **Separate `cloud-refine` feature.** Rejected — "no cloud STT implies no cloud refine" is
  the stronger privacy cut and avoids a matrix.
- **Retry on refine failure.** Rejected — doubles the worst case; deterministic text is valid.
- **Send raw STT to the model.** Rejected — would invite undoing dictionary/snippet work.

Tradeoff: blocking refine cannot honour `Esc` mid-call (same as `Transcribing`). The deadline
bounds it.

Applies To:
- `capture-core::transform::{refine,prompt,azure}`, example `refine_check`
- Settles DeepSeek Foundry v1 auth + Classic params from the live 200
- Does not wire refine into `Pipeline` or the harness yet (Steps 9+)

### 2026-08-08 - Step 9: refine triggers; Length band 30..=90 from corpus quartiles

Decision: land `detect` / `should_refine` in `transform/signals.rs`. Refine runs only when a
signal fired, no snippet expanded, and word count is in **30..=90**. Length lower bound sits
just above corpus p75 (29); upper bound covers p90 (54) with headroom and excludes the
extreme tail that sets G1's p95.

Filler / self-correction / enumeration predicates are implemented as specified even though
they hit 0/52 on the stored prototype text — they exist for Capture's own future transcripts
(`--record-transcripts` is still unbuilt). Unstructured uses the same 6-word floor as the
mechanical trailing stop.

Reason: the plan's skip rule and the latency argument both need an upper length bound, not
only a lower one. Constants are named and pinned by tests so Step 12 moves them deliberately.

Alternatives considered:
- **Unstructured alone as the main trigger.** Rejected for the deterministic path — Step 4
  already appends a full stop, so unstructured on polished text is mostly dark.
- **No upper bound.** Rejected — length selects the p95 tail.

Tradeoff: a 25-word messy dictation with filler will not refine (below LENGTH_LOWER). That is
the cost of protecting G1; local cleanup still ran.

Applies To:
- `capture-core::transform::signals`
- Does not yet call Azure from `Pipeline`

### 2026-08-08 - Steps 9-10: triggers, validation gate, Pipeline::run_with

Decision: ship signal detection (`30..=90` word gate, snippet veto), the §7.4.4 validation
gate (`Rejection` + `validate`), and `Pipeline::run_with(raw, ctx, refiner)`. `run()` stays
deterministic-only for the harness until it opts in. A rejected or failed refine returns
**exactly** the deterministic string (invariant 8).

Reason: Step 8 proved the wire; Steps 9-10 decide when to call and when to discard. Keeping
`run()` unchanged avoids forcing the overlay harness onto Azure mid-slice.

Tradeoff: dictate.rs still calls `run()` / `polish` without a refiner — live 4b in the app is
a harness edit still ahead (with Step 11 counters / Step 13 pill).

Applies To:
- `transform::{signals,validate}`, `Pipeline::run_with`, `RefineOutcome::Rejected`

### 2026-08-08 - Step 11: refine counters, split latency report, harness wired to AzureRefiner

Decision: land `Counters` in `metrics.rs` (skip / attempt / accept / timeout / fail /
rejection map), `Latencies::record_with(timeline, refined)`, and wire `dictate.rs` to
`AzureRefiner::from_env` + `Pipeline::run_with`. Soft-fail when the key is missing: refine
off, deterministic path still works. `REFINE_DEADLINE` drops from the provisional 8 s to
**5 s**, based on the Step 8 live probe of 2683 ms on the corporate proxy — headroom without
pretending to be Step 12's final budget.

`refined` for the split latency buckets means "a refine attempt ran" (Accepted / TimedOut /
Failed / Rejected), not only Accepted: a rejected call still spent the network time G1 cares
about.

Dependency direction stays one-way: `metrics` imports `transform::Report`; `transform` never
imports `metrics`.

Reason: §8.2's diagnostics pane needs skip rate and rejection rate next to the latency
percentiles. Without harness wiring, Steps 9-10 are unmeasurable in real use. Soft-fail keeps
the Phase 4a "missing env must not refuse to start" posture.

Alternatives considered:
- **Hard-require the key when refine is compiled in.** Rejected — breaks the "empty dictionary
  still starts" habit and conflates STT availability with optional polish.
- **Count only Accepted as refined latency.** Rejected — hides the cost of failed/rejected
  attempts that still burned the deadline budget.
- **Leave deadline at 8 s until Step 12.** Rejected — 8 s was a placeholder; 2683 ms measured
  already; 5 s is still provisional and Step 12 may move it again.

Tradeoff: no `Refining` overlay pill yet (Step 13). During a refine call the pill stays on
`Transcribing` / post-STT behaviour — Esc still cannot abort mid-refine (documented on the
trait). Step 12's twenty live dictations and corpus offline pass remain the exit criterion.

Applies To:
- `capture-core::metrics::{Counters, Latencies::record_with}`
- `capture-overlay` example `dictate` (both polish call sites)
- `REFINE_DEADLINE` = 5 s (provisional until Step 12)
- Does not close Phase 4; does not ship Step 13 until measurement says 4b stays on

### 2026-08-08 - Step 12 (partial): offline corpus rates; deadline 5 s; live sample still open

Decision: keep 4b **on** in the harness. Offline measurement over the 52-row Whispr
corpus (`corpus_measure`, aggregates only) with empty vocab/snippets and `NullRefiner`:

| Metric | Value | Target |
|---|---|---|
| skip rate | **82.7%** (43/52) | 60–85% |
| attempt rate | **17.3%** (9/52) | 15–40% (`REFINE_RATE_*`) |
| deterministic_changed | 13.5% (7/52) | — |
| dominant signal among attempts | **length** (9/9) | — |
| word-count p50 / p75 / p90 / max | 14 / 29 / 54 / 130 | length gate 30..=90 |

`REFINE_DEADLINE` stays **5 s** (Step 8 live probe 2683 ms on corporate proxy). Not raised
back to 8 s; not lowered further until twenty live refined dictations exist.

**Still open before Phase 4 exits:** twenty live dictations with Azure refine on, recording
the split latency report, skip rate, and rejection rate under real STT text. Offline rates
use Whispr `raw` strings, not Capture's Azure transcription output — filler/self-correction
may fire more often live. The `Refining` pill (Step 13) is authorised because the offline
attempt rate is low enough that the pill is rare when wired correctly (never on skip).

Settled for the record (already encoded in code, restated because Step 12 owns them):

- Number normalisation stays deferred (deterministic pass does not rewrite spoken numbers).
- The model receives **deterministic** text, not raw STT.
- Refine has **no retry**; deadline is the wall clock.
- Refine is **blocking** on the caller thread.
- Cloud refine is gated by the existing **`cloud-stt`** feature.

Reason: Step 12's exit criterion is measurement, not more code. The offline pass answers
"do the triggers fire in band on the only stored corpus"; the live pass answers G1 with
refine on. Shipping Step 13 before the live sample is acceptable because a missing pill
leaves refine looking like stuck transcription — worse UX than a rare correct pill.

Alternatives considered:
- **Ship 4b off until twenty live samples.** Rejected — harness already soft-on; offline
  rates are inside the plan band; turning off would freeze learning on Capture's own STT.
- **Call Azure on all 52 corpus rows.** Rejected — cost and privacy; skip-rate calibration
  does not need the model.

Tradeoff: Phase 4 is **not closed**. Claiming G1 under refine without the live sample would
be the same mistake as judging p95 from three dictations.

Applies To:
- `.ai-workflow/corpus_review.jsonl` (private; not committed), example `corpus_measure`
- `REFINE_DEADLINE` = 5 s
- Authorises Step 13; does not authorise declaring Phase 4 done

### 2026-08-08 - Step 13: Refining pill mirrors Transcribing; shown only on attempt

Decision: add `OverlayState::Refining { since }`. Same contract as Transcribing
(animated elapsed, click-through, default size, no dwell, no Esc). The harness peeks
deterministic output + `should_refine` before `run_with`, and shows the pill **only** when
an attempt will run — never on skip (§8.1).

Reason: without it, refine latency looks like stuck transcription. Offline attempt rate
(~17%) means the pill is rare when wired correctly.

Tradeoff: peek runs deterministic stages twice on the refine path. Negligible vs the
network call.

Applies To:
- `capture-overlay::{state,render,window}`, examples `dictate` / `states`
- Does not close Phase 4 (live 20 dictations still open)




---

### 2026-08-10 - Capture becomes an application: `capture-app`, Credential Manager, tray, autostart

Decision:
Ship the app shell before Phase 5. Four changes:

1. **`crates/capture-app`**, producing `capture.exe`. `dictate.rs` was **moved** into it as
   `main.rs` — moved, not copied, the same as when it left `capture-core` in Phase 3.
2. **The API key moves to Windows Credential Manager** (`capture-core/src/secret.rs`, target
   `Capture/AzureApiKey`, `CRED_TYPE_GENERIC`, `CRED_PERSIST_LOCAL_MACHINE`). `key_from_env`
   now resolves environment-first, credential-store-second, so both Azure clients and every
   existing test are unchanged. Invariant 11 is satisfied for the first time.
3. **A notification-area icon** (`capture-app/src/tray.rs`) on its own thread, with
   Pause/Resume/Quit. Pause is routed through `HotkeyHook::post`, not a flag in the main loop.
4. **Launch at login** via `HKCU\...\Run` (`capture-app/src/startup.rs`), plus the one-time
   setup commands `--set-key`, `--forget-key`, `--install-startup`, `--uninstall-startup`,
   `--status` (`capture-app/src/cli.rs`).

Reason:
Phase 4b closed with the pipeline complete and the product unusable. Everything ran as
`cargo run --release -p capture-overlay --example dictate`, from a terminal, in a checkout,
with `load-env.cmd` first. That script sets `AZURE_API_KEY` **in the command window that runs
it**; a process started from Explorer, the Start menu, or at login inherits nothing from it. So
the environment was not merely the insecure option — it was structurally incapable of feeding a
background tray utility. Fixing the packaging and fixing invariant 11 turned out to be the same
change, which is why they land together.

The stated goal (CHECKPOINT.md) has been "stop building and start using Capture" since
2026-08-05. Nothing in Phase 5 moves that; the app shell is the whole of what stood in the way.

Alternatives Considered:
- **Phase 5 (durability) first**, as CHECKPOINT.md:170 recommends. Rejected on sequencing, not
  on merit: the spool protects dictations from a crash, and there are no daily dictations to
  protect until Capture can be launched like a program. Phase 5 becomes the next thing, and it
  now has real usage to be measured against rather than synthetic failures.
- **Keep the environment variable and ship a `.cmd` launcher** that loads `.env` and starts the
  exe. Rejected. It leaves the key in plaintext (invariant 11), makes launch-at-login launch a
  batch file, and puts a console window in the user's face at every login.
- **DPAPI-encrypted file** instead of Credential Manager. Rejected: Credential Manager *is* the
  Windows answer, and it gives the user a control-panel entry they can inspect and delete —
  worth more here than one fewer moving part, for a product whose behaviour already resembles a
  keylogger.
- **Tray icon on the hotkey hook's existing message loop.** Rejected. `capture-core::hotkey` is
  named in CLAUDE.md as *the audit surface*; adding menu handling makes the one module whose
  readability is a security property harder to read, and it is in the wrong crate anyway
  (invariant 15). A dedicated thread costs one thread and nothing else.
- **A `HWND_MESSAGE` window for the tray.** Rejected: message-only windows do not receive
  broadcasts, and `TaskbarCreated` is the broadcast that restores the icon when Explorer
  restarts. An icon that vanishes until reboot reads as a crash.
- **`#![windows_subsystem = "windows"]`** to suppress the console. Deliberately not done — see
  below.
- **A separate `capture-setup.exe`.** Rejected for now: one binary makes `--set-key` write to
  the target the dictation path reads, and `--install-startup` register the path of the
  executable that will actually launch, both by construction rather than by agreement.

Tradeoff:
**The console window stays.** A tray utility should not have one, and this one does, because
the per-stage latency summary and transform diagnostics have nowhere else to go. `PRODUCT.md`
§2 sets p50/p95 targets and CLAUDE.md requires them instrumented and visible from Phase 0;
hiding the window to look tidier would silently delete the measurement while Capture is still
being measured. Phase 7's diagnostics pane earns the right to hide it. Until then it is a known
quirk, accepted deliberately.

**Invariant 12 remains unmet.** There is still no spool: audio is held in memory, retry works
within a session, and a crash or a restart loses the recording. This is Phase 5 and is not
softened by anything here — it is called out because shipping an app that people use every day
raises the cost of that gap rather than lowering it.

**The environment variable still wins over the stored key.** A leftover `AZURE_API_KEY` in a
shell profile will shadow Credential Manager. Kept because it preserves every existing test and
gives a per-run override; an empty or whitespace-only value falls through rather than winning,
which is the case that would otherwise be baffling.

Stock application icon, no signed binary, no installer. All Phase 7.

Applies To:
- `crates/capture-app/` (new crate: `main.rs`, `tray.rs`, `startup.rs`, `cli.rs`)
- `crates/capture-core/src/secret.rs` (new), `stt/mod.rs` (`key_from_env`, `key_target`,
  `SttError::MissingKey` wording)
- `crates/capture-overlay/examples/dictate.rs` (removed; now `capture-app/src/main.rs`)
- Workspace `Cargo.toml` members
- Invariants 11 (now met), 12 (still deferred), 15, 17




---

### 2026-08-10 - A microphone icon of its own, and a setup guide for a second machine

Decision:
Two changes, both about Capture being something a person installs rather than something a
developer runs.

1. **Real icons, generated from a committed script.** `crates/capture-app/assets/make-icons.ps1`
   draws a microphone with GDI+ and writes `capture.ico` and `capture-paused.ico`, each holding
   eight sizes (16/20/24/32/48/64/128/256) as PNG-compressed entries. `assets/capture.rc` and a
   new `build.rs` compile them into the binary via `embed-resource` 3.0.11. `tray.rs` loads them
   with `LoadImageW` at `SM_CXSMICON`, and swaps to the grey one on pause — the plumbing for
   which already existed, because `WM_TRAY_PAUSED` rebuilt the icon entry to change the tooltip.
2. **`README.md`**, written for someone setting up a machine that has never had a compiler on
   it: the C++ build tools first, then Rust, build, `--set-key`, the microphone privacy toggle,
   `--install-startup`.

Reason:
The stock application icon was left as a Phase 7 item and is the single most visible thing about
a program whose entire user interface is one 16-pixel square. It is also the only way to tell
running from paused at a glance, and pausing before typing a password is a behaviour the product
actively asks for. The grey icon makes that state visible without hovering.

The guide exists because "portable to another machine" was not true: the key lives in Credential
Manager, which is per-user and per-machine and deliberately does not travel, and the startup
entry records an absolute path. Both are correct and both mean a second machine needs steps that
nothing in the repo described.

Alternatives considered:
- **Draw the icon at runtime** with `CreateIconIndirect` and no build step. Rejected. It buys
  nothing — the shapes are static — and it hands us an icon we must `DestroyIcon`, in a repo
  that keeps a dedicated `tests/leaks.rs` because the prototype leaked. Resources are also what
  gives `capture.exe` its Explorer icon; runtime drawing cannot.
- **`LoadIconW`**, as before. Rejected: it always yields the 32-pixel image and lets the shell
  downscale it, which is the usual cause of a soft tray icon. `LoadImageW` at the small-icon
  metric picks the right size out of the .ico.
- **`LR_SHARED`**, which would avoid the cleanup entirely. Rejected: it is documented as unsafe
  for non-default sizes, and explicit ownership is cheap here. `Icons.owned` records whether the
  handles came from our resources or from the stock fallback, so teardown cannot guess wrong.
- **Ship the `.ico` next to the exe and load it from disk.** Rejected: `capture.exe` alone would
  stop being the program, and a copy without its icon file shows a blank gap in the tray — where
  the only way to quit Capture lives.
- **Hand-author the `.ico` in an image editor.** Rejected: a binary asset nobody can diff, in a
  repo whose charter opens by warning about drift. A script makes "rounder" a one-line change.
- **Put the setup steps in `PRODUCT.md` or `CLAUDE.md`.** Rejected: both are written for whoever
  builds Capture. This one is written for whoever uses it, and mixing the audiences is how the
  prototype's README came to disagree with its own code.
- **A third icon for recording.** Deferred, not rejected. It needs a new message from the main
  loop into the tray, and the overlay already signals recording prominently.

Tradeoff:
**A build dependency and a build script where there were none.** `embed-resource` pulls in eight
crates and makes the resource compiler a build requirement. `build.rs` uses `manifest_required()`,
so a machine without it fails the build loudly rather than producing an iconless binary — the
same reasoning as invariant 17, and the reason the C++ build tools are step 1a of the README
rather than a footnote.

**Invariant 7 constrains the README.** It names no endpoint, no deployment and no price; it
points at `--help` and `--status` instead, and sends a different Azure account to
`stt/models.rs`. The charter's own evidence for that rule is the prototype's README disagreeing
with its code about the hotkey — the hotkey is the one thing this guide does state outright, and
it states it once.

**Only the two states.** Recording is not shown in the tray.

Applies To:
- `crates/capture-app/assets/` (new: `make-icons.ps1`, `capture.rc`, both `.ico` files)
- `crates/capture-app/build.rs` (new), `Cargo.toml` (`embed-resource` build dependency)
- `crates/capture-app/src/tray.rs` (`Icons`, `load_icons`, `load_small_icon`, `destroy_icons`;
  one new test)
- `README.md` (new)
- Invariants 7, 17




---

### 2026-08-10 - `setup.ps1`: a guided installer, and what it refuses to do

Decision:
Add `setup.ps1` at the repo root. It installs the C++ build tools, Rust and Git through `winget`,
builds, drives `--set-key`, opens the microphone privacy page, offers `--install-startup`, and
finishes with `--status`. `-CheckOnly` reports without changing anything and needs no elevation.
`README.md` is restructured: the script is the primary route, and the seven manual steps survive
below it as "Doing it by hand" rather than as a peer.

Reason:
The user asked whether a guided script could replace the manual steps and chose the fullest of
three offered scopes. The gain is not saved typing; it is that **every step verifies its own
result before the next one starts**. The archetype failure is the Visual Studio installer
reporting success with the C++ workload absent: nothing notices until `cargo build` dies at the
link step minutes later with an error naming neither Visual Studio nor the workload. `winget`
returning 0 is not treated as proof anywhere in this script.

Alternatives considered:
- **A checker that installs nothing** (recommended at the time, and declined). It would have
  avoided elevation and the `winget` dependency entirely. The user wanted the installs.
- **Checking Add/Remove Programs for "Visual Studio Build Tools"** to decide whether the compiler
  is present. Rejected: that is exactly the check that passes while the C++ workload is missing.
  `vswhere -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64` asks about the component
  that actually carries the linker.
- **A tiny throwaway `cargo new` + build** as the compiler proof. Rejected in favour of `vswhere`:
  same information, seconds instead of a minute, and a far more specific failure message.
- **Writing the microphone privacy setting.** Rejected on principle. A setup script silently
  granting microphone access to a program that installs a low-level keyboard hook is precisely
  the act that should require a human. It opens `ms-settings:privacy-microphone` and waits.
- **Accepting the API key as a parameter** so the run is unattended. Rejected: that writes the key
  into PowerShell history, which is what `--set-key`'s echo suppression exists to prevent. The
  script shells out to `--set-key` and never sees the value.
- **Installing Git and cloning from within the script.** Impossible by construction - the script
  lives in the repository. Those two steps stay manual and the README says so.
- **Keeping the README's manual steps as an equal second route.** Rejected: two descriptions of
  one install is the drift this charter opens by warning about. Demoted to a fallback.

Tradeoff:
**A second description of the install now exists.** The fallback steps can drift from the script.
Mitigated by demoting rather than duplicating them, and by both ending at the same `--status`
check, but it is a real cost accepted knowingly.

**Elevation and a `winget` dependency.** The script refuses to run without administrator rights
rather than failing halfway, and stops with instructions if `winget` is absent. `-CheckOnly`
exists partly so there is a useful thing to run when neither is available.

**`Update-PathInThisProcess` is load-bearing.** Installers write `PATH` to the registry for *new*
processes. Without re-reading it, `cargo` is installed and unfindable for the rest of the run,
which looks identical to a failed install.

**Verified, not recalled:** all three `winget` ids were confirmed with `winget search --exact`
before being written (`Microsoft.VisualStudio.2022.BuildTools`, `Rustlang.Rustup`, `Git.Git`).
The file is pure ASCII: Windows PowerShell 5.1 reads a BOM-less UTF-8 script as ANSI, and one
typographic dash in a comment is a parser error - which cost a cycle earlier the same day.

Applies To:
- `C:\GenAI\capture\setup.ps1` (new)
- `README.md` (restructured: script first, manual steps demoted)
- Invariant 11 (the key still never reaches a script argument or a file)

---

### 2026-08-15 - Silent at login: a GUI subsystem, a Startup-folder shortcut, and one copy

Decision:
Three changes, driven by one complaint. The user rebooted, met a console window announcing that
they could hold a key and speak, and asked for what Meeting Scribe does: an icon in the tray and
nothing else.

1. **`capture.exe` becomes a GUI-subsystem binary.** `#![windows_subsystem = "windows"]` is on,
   and a new `capture-app/src/console.rs` acquires a console for the runs that need one: attach
   to the parent's when a terminal launched us, allocate our own when text is needed and there is
   no parent, allocate our own *even when there is a parent* for `--set-key`. `--console` forces
   one onto the dictation run. `cli::dispatch` splits into `cli::parse` + `cli::execute`, because
   what a run needs from a terminal has to be known before anything prints.
2. **Launch at login moves from the registry's `Run` key to a Startup-folder shortcut.**
   `startup.rs` is rewritten around `IShellLinkW` + `IPersistFile`; the registry code survives for
   *removal only*. `current()` returns a `Registration` rather than an `Option<String>`.
3. **One Capture per logon session**, via a named mutex in `capture-app/src/single.rs`. A second
   copy prints one line and exits 0.

Reason:
**(1)** The console was a recorded, deliberate choice: `PRODUCT.md` §2 sets a latency budget and
this charter requires it instrumented and visible from Phase 0, so the summary needed somewhere to
go. That reasoning was sound while Capture was started by hand from a checkout. Launch-at-login
changed the terms - the window now appears over whatever the user is doing, every morning, and a
tray utility that does that gets switched off. The instrumentation is not dropped: started from a
terminal Capture still attaches to it and prints exactly as before, so `cargo run --release -p
capture-app` is unchanged and every development run still measures. Only the login path is silent,
and that is decided by circumstance - no parent console to attach to - rather than by a flag.

**(2)** Evidence, not preference. The `Capture` value disappeared from `HKCU\...\Run` twice, days
after being written, having launched Capture successfully in between. Nothing in Capture removes
it; `StartupApproved` carried no entry, so it was not a Task Manager toggle. Meanwhile another
application's Startup-folder shortcut on the same machine survived untouched - **and so did
another application's `Run` value**, which rules out the obvious "unsigned exe under `C:\GenAI`
gets swept" theory the fifteenth session had proposed. The honest position is that we do not know
what removes it, and the folder demonstrably survives where the value did not. The original
rejection of the folder ("a `.lnk`, which means COM and `IShellLink` for no gain") priced the cost
correctly and the gain at zero; the gain turned out to be the feature working.

**(3)** This became necessary the moment (2) started working. Two copies means two keyboard hooks
and every dictation injected twice - a G2-shaped failure produced by process bookkeeping.

Alternatives considered:
- **Keeping the console subsystem and hiding the window at startup** (`ShowWindow(SW_HIDE)` behind
  a `--background` flag on the Run command). Smallest diff, and rejected: the console is created by
  the loader *before* `main` runs, so a window still flashes at every login. The complaint was
  about a window appearing.
- **`AttachConsole(ATTACH_PARENT_PROCESS)` for `--set-key` as well**, for consistency. Rejected on
  a race: a GUI-subsystem process hands the shell its prompt back immediately, so the shell is
  reading the keyboard at the same moment we are. Two readers on one console while an API key is
  pasted is a coin toss that ends with the key in PowerShell history - the exact outcome echo
  suppression exists to prevent. `--set-key` gets a console nobody else holds.
- **A second binary** (`capture-tray.exe` GUI, `capture.exe` console). Rejected: it re-opens the
  drift the one-binary decision of 2026-08-10 closed, where `--set-key` writes the target the
  dictation path reads and `--install-startup` registers the path that will actually launch.
- **A scheduled task with a logon trigger.** Reconsidered and rejected again. It permits a delayed
  or elevated start, neither of which Capture wants, and it does **not** appear in Task Manager's
  Startup tab - which would lose the visibility property that motivated `HKCU\Run` originally and
  that the Startup folder keeps.
- **Registering both the shortcut and the `Run` value**, for belt and braces. Rejected: that is
  two launches at one login, which is precisely what (3) exists to prevent. `install` removes the
  legacy value, and only after the shortcut has been written and read back.
- **A lock file, or `FindWindow` on the tray's hidden window**, for single-instance. Rejected: a
  lock file survives a crash and needs a staleness policy; the window search races two copies
  started together. A named mutex is created atomically and released by the kernel, including on
  a kill from Task Manager - which is how someone ends a tray app they cannot find.

Tradeoff:
**A setup command's output can now land after the shell prompt has returned.** That is inherent to
a GUI-subsystem process attaching to its parent's console, and is the accepted cost of silence at
login. `setup.ps1` sidesteps it entirely with `Start-Process -Wait -RedirectStandardOutput`, which
it must now use for every `capture.exe` call: `& capture.exe --status` neither waits nor captures,
so every check reading that output would have silently seen an empty string.

**`--set-key` typed by hand now opens a second window.** Documented in `README.md` and announced by
`setup.ps1` before it happens, because an unexplained black window during a password prompt is
alarming rather than merely odd.

**Two startup mechanisms exist in the code**, one of them write-disabled. `--status` reports a
leftover `Run` value as a warning rather than cleaning it silently, so a machine mid-migration says
so. That code can be deleted once no machine has one.

**Nothing here is signed.** If the disappearance was endpoint security, this may buy time rather
than a fix. Signing remains a Phase 7 item, and `README.md`'s troubleshooting table now tells the
user what to do if it happens again instead of leaving them to notice.

**Verified, not recalled:** every Win32 and COM signature used was read out of `windows-0.62.2`'s
vendored source before being written - `AttachConsole` / `AllocConsole` / `SetStdHandle` /
`CreateFileW`, `SHGetKnownFolderPath` + `FOLDERID_Startup`, `ShellLink` + `IShellLinkW` +
`IPersistFile`, `CreateMutexW`, `MessageBoxW`. `GetLastError` is `unsafe` in this version.
`IShellLinkW::GetPath` needs the `Win32_Storage_FileSystem` feature, and `cast` needs
`windows::core::Interface` in scope. The Startup folder is asked of Windows via
`SHGetKnownFolderPath` rather than assembled from `%APPDATA%`, because folder redirection is
common on exactly the managed machines this entry is about.

**Verified on hardware:** launched through the real Startup shortcut, `capture.exe` runs, stays
alive, has no main window and spawns no `conhost.exe` child. A second launch exits and leaves one
process. `setup.ps1 -CheckOnly` runs green and reads the new `--status` output correctly. Tests
405 -> 414, clippy back to the six pre-existing warnings.

Applies To:
- `crates/capture-app/src/console.rs` (new)
- `crates/capture-app/src/single.rs` (new)
- `crates/capture-app/src/startup.rs` (rewritten around the Startup folder)
- `crates/capture-app/src/cli.rs` (`parse`/`execute` split, three-state startup status)
- `crates/capture-app/src/main.rs` (subsystem attribute, console lifecycle, dialog on fatal)
- `crates/capture-app/Cargo.toml` (Com, Storage_FileSystem, Security features)
- `setup.ps1`, `README.md`
- The 2026-08-10 "Capture becomes an application" entry: its console and `HKCU\Run` decisions are
  superseded here, not deleted. Read them for why they were right at the time.

### 2026-10-07 - Overlay Retry re-runs the failed step against the target captured at record start

Decision:
Retry in the same session reuses the `TargetIdentity` captured when recording started. Saved text
plus a target goes back to the preview (Redeliver). Saved audio without text is re-transcribed
(Retranscribe), and the result always previews. Only an item with no target (tray recovery, or a
failure before a target was bound) needs the hotkey to bind one, and its bubble has no Retry
button. The choice is a pure function, `plan_retry`, in `crates/capture-app/src/session.rs`.

Reason:
Retry only re-drew the same "press the hotkey" bubble with another Retry button, so nothing was
ever re-transcribed or injected. A user who dictated offline lost the flow. The target was already
saved with the failure and was being ignored.

Alternatives considered:
- Only reword the bubble. Honest, but the button would still do nothing.
- Capture a fresh target at click time. The foreground window at that moment is the overlay's own
  neighbour, or anything, so text could land somewhere the user never meant.

Tradeoff:
The target may be gone or changed by the time Retry is pressed. That is safe: Accept goes through
`land`, which re-verifies the target (invariant 4) and holds the text if it no longer matches.
Retry always previews, so it costs one extra click.

Applies To:
- `crates/capture-app/src/session.rs` (`plan_retry`, `start_retranscribe`, Retry and Recover arms)
- `crates/capture-overlay/src/state.rs`, `crates/capture-overlay/src/lib.rs` (wording)
- Not changed here: Esc deleting saved audio, and the silent drop of stale-generation results.

### 2026-10-07 - Clipboard save classifies each format before touching its handle

Decision:
`save_all` in `crates/capture-core/src/inject/clipboard.rs` calls `kind(format)` before
`GetClipboardData`. GDI and private-handle formats (2, 3, 9, 0x80, 0x82, 0x83, 0x8E, and
0x200..=0x2FF) are skipped and never reach `GlobalSize`/`GlobalLock`. `CF_ENHMETAFILE` (14) is
copied with `CopyEnhMetaFileW` and restored with `SetClipboardData`; the copy is deleted on drop
if it was never restored. All other formats, including `CF_DIB` and `CF_DIBV5`, use the
global-memory path as before.

Reason:
With an image on the clipboard (a Win+Shift+S snip), Accept crashed the app with heap corruption
(0xc0000374). `CF_BITMAP` and friends are GDI handles, not global memory, so `GlobalSize` on them
is invalid. It was intermittent because it depends on the handle value. A crash dump stack showed
`GlobalSize` called from `inject_cancellable`. Reproduced with an ignored test: 1 failure in 3
runs before the fix, 0 in 6 after.

Alternatives considered:
- Catch the crash. Heap corruption is not catchable.
- Skip everything not in a small allow-list. Would silently drop file lists and custom formats.
- Skip `CF_ENHMETAFILE` too. Simpler, but loses vector images; the copy API was straightforward.

Tradeoff:
Skipped GDI formats are not restored. Windows rebuilds `CF_BITMAP` from the saved `CF_DIB` on
demand, so images survive. A format that exists only as `CF_METAFILEPICT` or `CF_PALETTE` is lost.

Applies To:
- `crates/capture-core/src/inject/clipboard.rs` (`kind`, `save_all`, `restore`)
- `crates/capture-core/Cargo.toml` (adds the `Win32_Graphics_Gdi` feature)

### 2026-10-08 - Esc after release cancels but keeps the recording

Decision:
Esc pressed after the dictation key is released stops delivery and marks the queue item
`Cancelled`. The audio and any text stay on disk. The overlay says "Cancelled. Recording kept."
with Retry and Discard (or "Cancelled. Recording kept — tray › Recover." when there is no window
to retry into). Only the Discard button or the tray Recover ✕ deletes. Esc during recording still
deletes that recording's own file. The same rule applies to every cancellation route: a late
result, a preview on screen, a cancel just before paste, Pause, and being replaced by a new
recording. Functions in `crates/capture-app/src/session.rs`: `keep_cancelled`, `show_kept`,
`cancel_processing`, `release_stale`, `present`, `attempt_delivery`, `land`.

Reason:
Invariant 12 says delete only on success or explicit discard. The old code deleted on Esc, which
contradicted its own comment. The same delete-on-cancel sat in four more places. A cancelled job
whose result arrived late also left the pending slot stuck, so `release_stale` now frees it.

Alternatives considered:
- A new hook action. Touches `hotkey/hook.rs`, the audit surface.
- A new `OverlayState::Cancelled`. Bigger change for the same message.
- A new tray Discard item. Recover already picks the item and its ✕ deletes.
- Fixing only `cancel_processing`. A late Esc would still delete.

Tradeoff:
Cancelled recordings pile up until deleted, because 30-day retention (invariant 13) is not built
yet. Someone who presses Esc over something private has an encrypted (DPAPI) copy on disk until
they press Discard. The pill reuses the Failed style (red dot).

Applies To:
- `crates/capture-app/src/session.rs` (functions above, Recover and StartCapture arms, tests)
- Not changed: `hotkey/hook.rs`, `queue.rs`, `capture-overlay`.
- Resolves CHECKPOINT items 5(a) and 5(b).
- Open follow-up, NOT fixed here: the hook swallows Esc in all apps while a Preview or Blocked
  pill shows, because the work-in-progress flag is never cleared there (`hook.rs` 209-212,
  overlay `state.rs` 142-145).


### 2026-10-09 - Esc reaches the app while a Preview or Blocked pill waits

Decision:
The processing gate's `active` flag means "a job is transcribing or refining". The session clears
it with `gate.finish()` whenever delivery returns, whatever pill results (inserted, Preview,
Blocked, Failed, no bound target, Accept, Paste anyway, Retry-redeliver). Esc still cancels and
keeps the recording during Transcribing and Refining. Changes: `session.rs`; `hook.rs` comments
and tests only (no logic change on the audit surface).

Reason:
`finish()` ran only when text was inserted. After a Preview, Blocked or Failed pill the flag stayed
on and the hook swallowed Esc in every app. That contradicted the docs in `hook.rs` and `state.rs`.

Alternatives considered:
- The hook asks the overlay what is showing. Breaks invariant 15 (core would know about UI).
- Clear the flag inside `present()` / `land()`. A hidden side effect, notably on Accept.
- A generation-checked `finish()`. A new method on the audit surface to close a microsecond race.

Tradeoff:
Esc can no longer abort the short paste after Accept or Paste anyway; Dismiss is the cancel route.
Esc on a Failed pill now goes to the app instead of dropping the Retry target.

Applies To:
- `crates/capture-app/src/session.rs`
- `crates/capture-core/src/hotkey/hook.rs` (comments and tests only)
- `crates/capture-overlay/src/state.rs` (comment only)
- Closes the open follow-up in the 2026-10-08 entry.


### 2026-11-27 - Near-live partial transcript from the batch deployment; display-only

Decision:
While the key is held, the overlay shows a rolling transcript built from repeated calls to the
existing batch deployment (`gpt-4o-mini-transcribe`), at most one every 1.5 s. Each call sends only
the audio since the last commit point. Every ~8 s the end is snapped to the quietest 20 ms frame and
that text freezes; the next call starts there with the frozen text's tail as `prompt`. The text that
is typed still comes from one full pass at release. On by default, switchable from the tray ("Show
words while speaking"), and off automatically when the observed rate limit is below `min_rpm` (120)
or unknown (so the first dictation of a session uses the classic pill). Chosen by the user over a
realtime deployment or OpenAI direct, both of which need new setup.

Reason:
The user wants to see that they are being heard. The July deferral rested on the resource having no
streaming deployment; that blocks overlap with speech (§5.1), not a display built from batch calls.
Measured before building: the deployment reports `x-ratelimit-limit-requests: 10000` per minute,
against Microsoft's documented 3 RPM default for speech-to-text (quota page, checked 2026-11-27). The
plan stopped at that measurement and would not have gone further below 120.

Partially reverses:
- 2026-07-29 "Live transcription deferred" — the display half only.
- The reduced `Transcribing` row noted in Phase 3. It does NOT revise G1 and does not satisfy §5.1:
  nothing overlaps the final pass with speech.

Alternatives Considered:
- Resend the whole recording so far each tick: cost grows with the square of length (~5.5x at 15 s,
  20x at 60 s, 60x at 3 min).
- Sliding window with fuzzy text stitching: words duplicated or dropped at the seams.
- Cap at ~20 s: no feedback on long locked dictations, where it matters most. A per-recording cap
  (240 requests) is kept as a safety net.
- Run partials on the final's worker or HTTP agent: the final would queue behind a partial or lose
  its warm connection (~+170 ms).

Tradeoff:
About 4-5x the audio sent, whatever the length. Words lag speech by ~1.5-3 s, and the newest words
can change as the tail is re-transcribed. Partials are raw: vocabulary and snippets apply only to the
final, so the typed text can differ from what was shown. Soft speech below the silence gate (RMS
0.004, a guess) may show no live words. Quitting while a partial is in flight can wait up to 5 s.
After 3 consecutive non-429 failures, or any 429, partials stop for that recording.

Verification still owed:
The §9 A/B in `.ai-workflow/LIVE-TEXT-PLAN.md` (20 dictations off, 20 on): live-on p50 < 800 ms and
p95 < 1.2 s, transcribe p50 within +50 ms of live-off, `rate_limited` = 0. Record the numbers here.

Notes:
`models.rs` `VERIFIED_ON` was moved to 2026-11-27, but only the quota facts and the `prompt`
parameter were re-checked that day; the model and deployment rows were not re-verified. Rate-limit
header names live in `azure.rs` as protocol constants, not in the config table.

Applies To:
- `crates/capture-core/src/stt/{live.rs, models.rs, wire.rs, azure.rs, mod.rs}`,
  `audio/sink.rs`, `metrics.rs`, `tests/{leaks.rs, live_planner.rs}`
- `crates/capture-overlay/src/{state.rs, render.rs, window.rs, lib.rs}`, `examples/states.rs`
- `crates/capture-app/src/{session.rs, tray.rs, main.rs}`
- `PRODUCT.md` §5.1 and §8.1; `CLAUDE.md` structure block

### 2026-11-29 - Live transcription removed; the recording pill always shows and gets a new wave

Decision:
Near-live partial transcript (`a149866`, entry of 2026-11-27 above) reverted in full; the realtime
streaming probe (Azure `gpt-live-transcribe`, ElevenLabs `scribe_v3_live`) abandoned and parked in
`git stash` "realtime streaming probe + ElevenLabs plan (abandoned 2026-11-29)". In its place:
(1) the Recording pill is shown at key-down, before `queue.begin`'s disk/SQLite work; (2) a failed
start leaves the Failed pill up instead of hiding it ~25 ms later; (3) `position()` no longer passes
`SWP_NOZORDER`, so `HWND_TOPMOST` is honoured and the pill is re-raised over later topmost windows;
(4) draw, renderer-rebuild and not-visible-after-show failures go to `%LOCALAPPDATA%\Capture\overlay.log`
(max 50 lines per run, state names only, never text or app names), and `EndDraw` always runs;
(5) the wave is a pure `capture-overlay/src/meter.rs` model (dB over -50..-15 dBFS, rise 30 ms /
fall 200 ms, 20 bars scrolling every 50 ms) drawn as rounded cyan-to-violet bars with older bars
fainter, a pulsing halo behind the red dot, and a gradient + hairline pill background in every
state; redraw 30 ms -> 16 ms.

Reason:
User: "scrap it, no need for live transcription ... make sure [the wave] shows up everytime and also
that it looks more fancy." They saw the wave "sometimes, randomly" not appear, usually in Notepad
(not elevated, so the UIPI hook limit is not the likely cause). Defects 1-3 each explain a missing or
late pill; 4 makes the next one diagnosable instead of silent (invariant 17).

Alternatives Considered:
- Keep near-live behind the tray toggle: the user asked for it gone; it cost 4-5x audio.
- Waveform as a path curve: more code for little visible gain.
- Drop shadow: the layered window must grow, which moves click geometry for Preview/Blocked buttons.
  Deferred.
- Fake motion when silent: misreports whether the mic hears anything.

Tradeoff:
60 fps redraw has unmeasured CPU cost (if over ~1-2 %, `ANIMATE_MS` goes back to 30). The -50/-15 dB
range is a guess to tune live. The halo pulse ignores Windows "Animation effects" off. The real cause
of the user's missing pill is not proven; overlay.log is how the next occurrence gets explained.
Elevated foreground windows (UIPI) still block the hook - out of scope.

Applies To:
- `crates/capture-app/src/session.rs`
- `crates/capture-overlay/src/{meter.rs (new), window.rs, render.rs, lib.rs}`, `examples/states.rs`
- `CLAUDE.md` structure block; plan in `.ai-workflow/WAVE-PLAN.md`

### 2026-12-07 - The microphone follows Windows: reopen on fault, stall and resume; silent takes never reach STT

Decision:
Rely on cpal 0.18.1's own default-device routing and notifications, and stop discarding them.
(1) cpal's error callback maps each `ErrorKind` to a `FaultKind` and reports it into a per-stream
`StreamFault` (atomics only, invariant 1); `Xrun` and `RealtimeDenied` are ignored. (2) The consumer
thread publishes last-sample time, silence runs and live-take peak/sample count. (3) The app's
existing 25 ms loop calls `AudioEngine::maintain()`, which runs the pure `audio::health::decide` and
reopens the mic while idle on: a reported fault, a stall >= 1 s, a wall-clock gap >= 10 s (the PC
slept), or 3 s of idle exact silence (once per episode). Never while paused (privacy), never while
recording. (4) No openable mic -> `Unavailable`, retried every 1 s for 30 s then every 3 s; the tray
says "microphone unavailable". (5) A take is never switched to another device mid-recording; it is
judged at release: Starved (< 50% of expected samples) or a DeviceLost/StreamInvalidated fault ->
the retryable "saved with errors" path; Silent (exact digital silence) -> Failed locally, no network
call, but still a normal retryable item (Retry / ✕ discard, invariant 12 - the spool's pre-roll may
hold speech the live-sample verdict ignores); DeviceChanged or other faults alone do not fail a take. (6) The pill shows "No
sound from the mic. Is it muted?" / "Mic disconnected. Release to stop." during a take. (7) Opening
the mic runs entirely on the device thread with a 2 s cpal timeout and a 5 s caller deadline. (8)
`AudioEngine::start`, `begin` and `resume` failures are no longer fatal. (9) `%LOCALAPPDATA%\Capture\mic.log`
records device events, reopen reasons, verdicts and error totals (200 lines per run, rotated at
256 KB; never audio or text). Plan: `.ai-workflow/MIC-FOLLOW-PLAN.md`.

Reason:
After 6 days of uptime (sleep, docking) the user's dictations showed flat bars and then "empty
transcript". `device.rs` opened the default mic once; cpal's error callback bumped a counter nothing
read (invariant 17), and cpal's capture thread exits for good after a data-path error
(`wasapi/stream.rs:634`), so the stream could die silently. Tray Pause -> Resume (which reopens the
device) fixed it, confirming the diagnosis. Separately, three `?`s in `session.rs` (start, begin,
resume) made a missing mic fatal.

Alternatives Considered:
- Our own `IMMNotificationClient` in capture-core: cpal already registers one per stream and reports
  through our callback; a second adds unsafe COM for no new signal.
- Power-broadcast / `RegisterSuspendResumeNotification` hook: needs a window or callback registration;
  the stall, error and wall-clock-gap checks cover resume without new OS surface.
- A dedicated health-check thread: one more thing to cancel (invariant 3); the 25 ms loop exists.
- Switching device mid-take: two formats in one spool file.
- Failing every take that saw `DeviceChanged`: Windows usually reroutes cleanly; false failures.
- Sending silent takes to transcription anyway: costs a round trip and yields "empty transcript".

Tradeoff:
Code review of 2026-12-07 led to the noise-gate, reaper, retryable-silent and mic.log rate-limit
(per-kind 60 s, 2000 lines a run, periodic rotation) changes recorded here. Up to ~0.75 s of
pre-roll is lost right after a reopen, and a reopen can block the app loop for up to
5 s (Bluetooth can take 1-2 s), so a key press then may clip a first syllable. Thresholds (-100 dBFS,
1 s stall, 3 s idle silence, 10 s gap, 50% starvation) are guesses to tune from mic.log. ✕ on a
digitally silent take discards it, as for any Failed item. Idle-silence reopen happens only for a
stream that has never produced sound since it opened, once per episode - noise-gated mics (Krisp,
NVIDIA Broadcast) output exact zeros between words and would otherwise be reopened forever. Retired
streams are closed on one long-lived reaper thread so an unplugged WASAPI device cannot freeze the
app loop; the cost is that pause() returns before the device is fully closed (normally milliseconds;
indefinitely only if Windows itself hangs, which would otherwise have frozen the app). Polling
every 1-3 s while no mic is present. cpal follows only the eConsole default, ignores
`AUDCLNT_BUFFERFLAGS_SILENT`, and the format after a Windows reroute is unverified. The root
mechanism of the original failure (dead thread, stall or zeros) is unproven; mic.log will name it.

Applies To:
- `crates/capture-core/src/audio/{health.rs (new), engine.rs, device.rs, mod.rs}`,
  `examples/mic_check.rs`, `tests/{audio_engine.rs, leaks.rs}`
- `crates/capture-overlay/src/{state.rs, render.rs, lib.rs}`, `examples/states.rs`
- `crates/capture-app/src/{miclog.rs (new), session.rs, tray.rs, main.rs}`
- `CLAUDE.md` structure block

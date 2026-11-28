# Capture — Product Description

**Status:** design document, no code yet.
**Supersedes:** `C:\GenAI\whispr` (Tauri 2 prototype, ~1,150 lines TS + ~1,600 lines Rust).
**Relationship to Whispr:** Capture is a rebuild from first principles, not a port. Whispr's
source is the requirements evidence and the defect list. No Whispr code is assumed to carry over.

---

## 0. Assumptions

State these plainly because they were inferred, not given:

1. **The product is renamed to Capture.** The target directory is `C:\GenAI\capture`, so the
   name is taken from that. If the name should stay Whispr, only the product-name strings
   change; nothing in this document depends on it.
2. **Windows is the primary and only launch target.** Whispr's differentiating behavior
   (global hotkey, foreground-window detection, cross-app text injection) is written against
   Win32. Section 7.6 keeps the platform seam clean so macOS is possible later, but macOS is
   not a v1 deliverable.
3. **Single user, local install, no backend service.** No accounts, no sync, no team features.
4. **The user brings their own API credentials**, as in Whispr.

---

## 1. What Capture is

A Windows utility that turns speech into finished text inside whatever application already has
focus. Hold a key, talk, release. Polished text appears at the cursor in Outlook, Slack, a
browser field, a terminal, an IDE — anywhere that accepts typed input.

The job it does is **getting a thought out of your head and into a text field faster and cleaner
than typing it**. Everything else is a means to that.

That framing matters because it identifies what the product actually competes on, and it is not
the feature list. It competes on three things:

- **Speed.** If the wait after you stop talking is longer than it would have taken to type the
  sentence, the product has no reason to exist.
- **Trust.** Text is injected into live applications by simulating input. One misfire into the
  wrong window, one paste into a Slack channel you didn't mean, and the user uninstalls.
- **Accuracy on *your* words.** Names, jargon, product codes, acronyms. Generic transcription
  quality is a solved commodity; getting *your* vocabulary right is not.

Whispr has a plausible feature list and loses on all three. Sections 3–4 show where.

---

## 2. The guarantees

Capture is specified as four guarantees. Every architectural decision below derives from one of
them. A change that violates a guarantee is rejected regardless of what it buys.

### G1 — Latency budget

> **From key release to text on screen: p50 under 800 ms, p95 under 1.2 s, for utterances up to
> 15 seconds. No audible word is ever clipped from the front of a recording.**

**Revised 2026-07-29, from p50 under 600 ms.** The original figure was written before anything
was measured, and it rested on an assumption this section stated plainly: it is reachable "only
if transcription overlaps with speaking rather than starting after it." Phase 2 measured 20
dictations on the target machine and found p50 682 ms — of which **transcription alone is
606 ms**. Every other stage in the pipeline totals 76 ms, so zeroing all of them would still miss
600 ms. The constraint is not implementation quality; it is that batch transcription begins at
key release. See `.ai-workflow/DECISIONS.md`, 2026-07-29.

800 ms is chosen to sit above the measured 682 ms with enough headroom for ordinary network
variance, and close enough beneath it that a regression trips the check rather than hiding in
slack. p95 is unchanged at 1.2 s: it was met at 883 ms with margin, and it is the number that
constrains the tail users actually notice.

**600 ms remains the target under streaming**, and is not abandoned. §5.1 is the mechanism, and
when a streaming path exists this section reverts rather than being re-argued. Nothing in the
architecture should be built assuming 800 ms is permanent.

These are targets to design toward and measure against. The budget must be instrumented from day
one (§10.3) — an unmeasured latency target decays.

Sub-clause, equally binding: **the first syllable is never lost.** This is a separate failure
mode from total latency and users perceive it as a bug, not as slowness.

### G2 — Never the wrong window, always recoverable

> **Text is only injected into the window the user was looking at when they started speaking. If
> that window is no longer focused, Capture does not inject. Every dictation can be aborted
> before it lands and undone after it lands.**

Three independent mechanisms, all required:

- Target window identity is captured at record **start** and re-verified immediately before
  injection.
- `Esc` during recording or processing aborts, discards, and injects nothing.
- Injected text is a single undo unit, and the last dictation is retrievable from history if
  the host application's undo is unreliable.

### G3 — Captured audio is never lost

> **Once the microphone has captured speech, that speech survives network failure, API error,
> rate limiting, model refusal, and application crash, until the user has the text or explicitly
> discards it.**

A failed dictation must be retryable without the user speaking again. Audio is spooled to disk
before the first network call and only deleted after the text lands or the user discards it.

### G4 — Privacy posture is explicit, honest, and enforced by architecture

> **The user can see and control exactly what leaves the machine. A fully local mode exists and
> is a first-class path, not a degraded one. Secrets are never stored in plaintext.**

Whispr's README markets itself at corporate laptops while sending every dictated word to a
third-party API and storing the API key in a plaintext JSON file. That combination is not
defensible. Capture's local-first path (§7.5) is what makes the corporate claim honest.

---

## 3. What Whispr proves works

Read as validated requirements. These are the parts of the prototype that are correct in
concept and should survive the rebuild, redesigned where noted.

| Capability | Whispr implementation | Verdict |
|---|---|---|
| Push-to-talk with double-tap lock | `hotkey.rs` — 4-state machine, 250 ms tap threshold, 300 ms lock window, generation counter to void stale timers | **Keep the design.** This is the best-engineered file in the prototype. Port the state machine and its constants; add `Cancel` as a state. |
| Non-activating status overlay | `overlay_win.rs` — `WS_EX_NOACTIVATE` on the HWND, bottom-center anchored, click-through | **Keep the concept, change the implementation.** The `WS_EX_NOACTIVATE` requirement is real and non-negotiable. Rendering it as a WebView2 instance is not (§7.2). |
| Live input level meter | `audio.rs` — atomic RMS, ~15 Hz emit to the overlay | **Keep.** Cheap and it is the only feedback that the mic is actually working. |
| Foreground app detection | `foreground.rs` — `GetForegroundWindow` → PID → `QueryFullProcessImageNameW` | **Keep the mechanism, fix when it's called** (§4.2). Also capture the HWND itself, not just the name. |
| Personal dictionary | Flat `Vec<String>` injected into the LLM prompt | **Keep the feature, replace the mechanism entirely** (§7.4). |
| Voice snippets | `(cue, expansion)` pairs, expanded by asking the LLM to do it | **Keep the feature, replace the mechanism entirely** (§7.4). |
| Per-app tone | Process exe name → category + tone label in the prompt | **Keep the feature, fix the matching key** (§4.7). |
| Multilingual dictation | Pass-through of the STT model's language support (README claims 100+), optional ISO-639-1 hint, else auto-detect | **Keep, and treat as a constraint on §5.6.** Local engines have materially narrower language coverage than cloud Whisper. Recommending local-first must not silently degrade a bilingual user. See §9.8. |
| Local history | SQLite via `rusqlite`, raw + cleaned + app + duration | **Keep, add retention and full-text search** (§7.7). |
| Tray-resident, autostart | `tauri-plugin-autostart`, tray menu | **Keep.** |
| Raw mode (skip cleanup) | Boolean setting | **Keep, and promote it.** It is the fastest and most private path and deserves its own hotkey. |

---

## 4. Where Whispr breaks, and against which guarantee

Every item below was read in the source. File references are to `C:\GenAI\whispr`.

### 4.1 The pipeline is entirely serial and begins after you stop talking — **G1**

`pipeline.rs:47` — `run()` is called from the hotkey release handler and then, in strict
sequence: stops the stream, encodes the whole recording to WAV, uploads it, waits for
transcription, waits for an LLM cleanup pass, injects.

Nothing overlaps. Post-release wait time is `upload + STT + LLM`, and it scales linearly with
utterance length: a 30-second dictation uploads 30 seconds of audio *after* you finish speaking.
This is the single largest structural problem with the prototype, and it cannot be tuned away.
It requires the architecture in §7.3.

Compounding it, `audio.rs:137` encodes 16-bit WAV at the device's native rate and channel count.
A typical 48 kHz stereo default produces ~192 KB/s of upload payload. Speech recognition needs
16 kHz mono, which is roughly 6× smaller before any compression is applied.

### 4.2 Focus is captured too late and never re-verified — **G2**

Two distinct failures, needing two distinct fixes:

- `pipeline.rs:55` calls `foreground::current()` after the key is released. If the user changed
  windows while speaking, the per-app tone comes from the wrong app. *Fix: capture at record
  start.*
- `injector.rs:62` pastes into whatever holds focus at that moment, after two network round
  trips have elapsed. Nothing checks that it is still the same window. *Fix: re-verify the HWND
  immediately before injecting, and refuse if it changed.*

The second is the serious one. It is the mechanism by which a dictation intended for a private
notes app lands in a group chat.

### 4.3 There is no abort path — **G2**

Searched for and absent. Once the key is released, the text will be injected. No `Esc` handling,
no cancel in the state machine, no preview, no confirmation on long output. The overlay is
purely informational — it reports the train leaving the station.

### 4.4 A task is leaked on every single recording — **G1**

`audio.rs:61`:

```rust
tauri::async_runtime::spawn(async move {
    loop {
        tokio::time::sleep(Duration::from_millis(66)).await;
        let v = level_for_task.load(Ordering::Relaxed);
        if let Some(win) = app.get_webview_window("overlay") { let _ = win.emit(...); }
    }
});
```

No cancellation token, no shutdown channel, no exit condition. `stop()` (`audio.rs:79`) drops the
stream but has no handle on this task. Every recording adds a permanent task waking 15 times a
second and emitting an IPC event to the overlay webview forever. After a normal day's use these
accumulate into constant background IPC churn on the same runtime that has to service the
latency-critical path.

### 4.5 The audio callback allocates and takes a lock — **G1**

`audio.rs:109` runs inside the cpal realtime callback and does `samples.lock()`, then
`buf.reserve(data.len())` and per-sample `push`. Locking and heap-allocating on the audio thread
risks buffer underruns and dropouts under load, which show up as garbled words that the user
blames on transcription quality. It needs a lock-free SPSC ring buffer with a consumer thread.

### 4.6 Clipboard injection is fragile in several separate ways — **G1, G2, G4**

`injector.rs`:

- The paste is a **fixed 350 ms `thread::sleep`** (`injector.rs:87`) called from a blocking
  context inside an async pipeline, on the shared Tauri runtime. The paste itself lands before
  the sleep, so this is not added time-to-text — what it is instead is a 350 ms window in which
  the user's clipboard is clobbered, and 350 ms of a runtime thread blocked. Together with the
  leaked emitters from §4.4 on that same runtime, contention compounds with use.
- The sleep is a guess either way: too short for slow hosts (Electron apps, RDP and Citrix
  sessions, remote desktops) and needlessly long for Notepad. The correct signal is the Win32
  clipboard sequence number, polled.
- Non-text clipboard contents are destroyed. `injector.rs:54` documents this and does nothing
  about it: if you had an image or file copied, it is gone.
- Every dictation passes through the system clipboard, so any installed clipboard manager
  silently retains a permanent copy of everything the user has ever dictated. This is a real
  privacy leak and it is invisible to the user.

### 4.7 Per-app style keys on the process name alone — quality

`personalization.rs:107` matches on the lowercased exe name. `chrome.exe` is simultaneously
Gmail, Jira, a customer's support portal, and a personal forum. One tone for all of them makes
the feature approximately useless in a browser-centric workflow, which is most workflows. The
window title is already captured (`foreground.rs:39`) and stored in history but never used for
matching.

### 4.8 Personalization is delegated to the LLM and does not scale — quality, cost

`prompts.rs:51` concatenates **every** dictionary term and **every** snippet into **every**
request. Consequences:

- Token cost and latency grow with the size of the user's personalization data, on every
  dictation, whether or not any entry is relevant.
- Literal string substitution is handed to a probabilistic model. Snippet expansion is a
  deterministic operation and an LLM will sometimes paraphrase it, partially apply it, or miss
  it.
- Dictionary terms are applied *after* transcription, which is the wrong stage. A term the STT
  model has never heard is best fixed by biasing the transcription itself, not by asking a
  second model to guess what the first one meant.

### 4.9 LLM output is injected without any validation — **G2**

`openai.rs:130` extracts the first text block and returns it. `pipeline.rs:251` injects it. There
is no check that the output is plausibly a cleanup of the input. A refusal, a preamble ("Here is
the cleaned text:"), a truncation, a hallucinated addition, or an echoed instruction all go
straight into the user's document.

### 4.10 A failed dictation is lost forever — **G3**

Every error path in `pipeline.rs` calls `report_error` and returns. The WAV bytes go out of
scope. Network blip, expired key, rate limit, transient 500 — the user's speech is gone and
they must say it again, having already waited through the failure.

### 4.11 The API key is stored in plaintext — **G4**

`store.rs:77` writes it as a JSON string into `%APPDATA%\com.whispr.app\settings.json`. Readable
by any process running as that user, and swept up by backup and sync tooling. Windows provides
DPAPI and the Credential Manager for exactly this.

### 4.12 Hard dependency on one cloud provider — **G4**

`openai.rs` hardcodes both endpoint URLs. There is no provider abstraction, no local option, no
offline behavior. The README explicitly targets corporate laptops, which is the environment
least able to accept every spoken word leaving the machine.

### 4.13 A 280×48 status pill is a full browser instance — **G1**

`tauri.conf.json` declares the overlay as a WebView2 window. Structurally: an entire WebView2
instance, with its own process tree, resident to render a dot, a word, and a progress bar. It
also makes the WebView2 runtime a hard deployment dependency for the latency-critical UI, not
just the settings UI.

### 4.14 Documentation has already drifted from the code — process

The README documents `Ctrl+Alt+Space` and `gpt-4o-mini`; `lib.rs:105` registers `Ctrl+Shift+W`
and `store.rs:35` defaults to `gpt-5.4-mini`. On a prototype this size, that is evidence that
prose and code drift immediately without a rule forcing them together. It is why `CLAUDE.md`
exists as a charter (§11) rather than as a description.

### 4.15 Smaller items

- Tray "Pause dictation" is a stub — `lib.rs:141` matches the menu ID and does nothing.
- The hotkey is a hardcoded string literal and cannot be changed by the user. The
  `global-shortcut` plugin also cannot express modifier-only or hold-a-single-key bindings,
  which is the most comfortable ergonomic for push-to-talk.
- History grows without bound and has no retention policy, permanently accumulating the full
  text of everything ever dictated (**G4**). `history.rs:93` also filters with unanchored `LIKE
  %term%`, which cannot use an index.
- `store.rs` hand-marshals every field twice, by string key, in `load` and `save`. Adding a
  setting means editing two places correctly or silently losing it.
- No tests of any kind. The PTT state machine and the text-transform pipeline are pure logic and
  are the two things most worth testing.
- Non-Windows builds compile but silently no-op (`foreground.rs:78` returns `Default`), so
  per-app style fails open with no signal.

---

## 5. What Capture adds

New capability, justified by the guarantees rather than by feature parity.

### 5.1 Streaming transcription (G1)

Audio is transcribed while the user is still speaking. On release, only the tail remains. This
is the highest-value single change available, and it is what would restore §2's original
p50 of 600 ms.

**Not built, and not currently buildable here.** Phase 2 measured batch transcription at 606 ms
p50 — more than §2's original whole budget — and the configured Azure resource carries no
realtime audio deployment, only `whisper` and `gpt-4o-mini-transcribe`. §2's p50 was revised to
800 ms on 2026-07-29 as a result, and this section is the route back. It needs either a realtime
deployment on the resource or the OpenAI-direct path, which is why the decision record lists both
rather than assuming one.

**Near-live display is not this section.** Since 2026-11-27 the overlay shows words while the key
is held, from repeated calls to the same batch deployment (§8.1, `stt/live.rs`). Those calls are
display-only: the final text still comes from one full pass that starts at release, so nothing
here overlaps with speech and G1 stays at 800 / 1200 ms. 600 ms still needs real streaming.

### 5.2 Pre-roll buffer (G1)

The microphone stream is opened and continuously fills a rolling in-memory buffer holding the
last ~750 ms of audio. Pressing the hotkey marks a start position *inside audio already
captured*.

Whispr opens the device on key press. Device open plus stream start is not instant, and users
begin speaking as they press. The first syllable is structurally lost. This is not a bug that
can be fixed by tuning — the audio does not exist. The pre-roll buffer is the fix, and its cost
is an open microphone stream at idle, which must be disclosed prominently and be switchable off
(with the clipping tradeoff stated) for users who won't accept it.

### 5.3 Abort and undo (G2)

`Esc` at any point before injection cancels. Injected text forms one undo unit. A "reinsert
last" hotkey recovers from a host application that mangles undo.

### 5.4 Preview mode (G2)

Per-target-app, opt-in: instead of injecting directly, show the result in the overlay for a
beat with accept/discard/edit. Default off for speed, but the recommended setting for terminals
and any app where a wrong paste executes something. `wt.exe`, `powershell.exe`, `cmd.exe`, and
`ssh` sessions ship preview-on by default.

### 5.5 Durable capture queue (G3)

A failed dictation stays in the queue with its error and can be retried with one click, including
after a restart. Cleared on success or explicit discard.

**How this reconciles with streaming (§7.3).** G3's original phrasing — spool "before the first
network call" — assumes a batch upload. With streaming STT the first network call happens ~30 ms
after the hotkey, while the user is still speaking, so the spool cannot be a pre-upload flush.
The mechanism is instead:

- The ring buffer's **consumer thread writes the spool file continuously from the mark position**,
  as an independent sink. It does not depend on the STT session existing, succeeding, or having
  been opened at all.
- A queued item is therefore always **complete audio**, never a partial. Partial transcripts
  received before a failure are discarded rather than stitched — reassembling a broken stream's
  partials into a coherent transcript is a source of subtle corruption, and re-transcribing from
  the spool is both simpler and correct.
- Retry runs against the spool file, not the live stream. Retry may use either the streaming or a
  batch transcription path; the spool is a complete recording either way.
- The spool file is deleted only when text has landed or the user discards.

This means Phase 2 (streaming) must land the spool sink even though Phase 5 is what consumes it.
Building the consumer thread with only the STT sink attached is the mistake this paragraph
exists to prevent.

### 5.6 Local-first transcription (G4, G1)

On-device STT as a supported first-class path, with cloud as an opt-in accuracy upgrade. This
makes the corporate-laptop story honest, removes per-dictation cost, works offline, and for
short utterances is likely to beat a network round trip on latency. Model selection is
deliberately deferred to implementation (§9).

### 5.7 Deterministic transform layer (quality, G1, cost)

Snippet expansion, dictionary correction, and common formatting run as tested Rust code before
any LLM is involved. The LLM handles only what genuinely needs a language model: filler removal,
self-corrections, sentence structure, tone. Most short dictations should need no LLM call at all.

### 5.8 Context-aware cleanup (quality)

The window title is already captured. Read it into the prompt. Where UI Automation exposes it,
read the focused control's surrounding text so "reply saying I can't make it" can be a reply to
something rather than a fragment. This is the largest available quality win and also the largest
privacy escalation, so it is opt-in, per-app, and clearly labelled.

### 5.9 Follow-up edit (quality)

Immediately after a dictation, the hotkey enters edit mode: "make that shorter", "more formal",
"add that I'll send the deck tomorrow". Rewrites and replaces the just-inserted text rather than
appending. Cheap to build once §7.4 exists, and it is the feature that converts dictation from
transcription into drafting.

---

## 6. What Capture deliberately does not do

- No accounts, no cloud sync, no team-shared dictionaries. Whispr's README lists this as a
  deliberate limit and the reasoning holds: it keeps the data flow local and auditable.
- No meeting transcription, no diarization, no recording of other people. Capture records only
  the user, only while a key is held. This boundary is what keeps it out of consent and
  wiretapping territory, and it should be stated in the product copy.
- No mobile client. The Whispr `DECISIONS.md` entry of 2026-07-17 concluded that phone dictation
  should be a separate iOS keyboard-extension product rather than a mobile build of the desktop
  app. **That decision is carried forward and remains deferred.** It is recorded in
  `.ai-workflow/DECISIONS.md` so it does not vanish; nothing in Capture's architecture should
  assume or preclude it.
- No general-purpose text expander, macro system, or scripting. Snippets stay simple.
- No always-listening wake word.

---

## 7. Architecture

### 7.1 Shape

```
┌──────────────────────────────────────────────────────────────┐
│  capture-core   (Rust library crate — no UI, no Tauri)       │
│                                                              │
│   audio      ring buffer, pre-roll, VAD, resample, encode    │
│   hotkey     low-level keyboard hook, PTT state machine      │
│   target     HWND identity capture + re-verification         │
│   stt        trait StreamingTranscriber  (local | cloud)     │
│   transform  deterministic pass → optional LLM pass          │
│   inject     SendInput unicode | clipboard | UIA fallback    │
│   queue      durable spool, retry, crash recovery            │
│   store      settings (typed) + secrets (DPAPI) + history    │
│   metrics    stage-by-stage latency instrumentation          │
└──────────────────────────────────────────────────────────────┘
        │                              │
        │                              │
┌───────▼────────────┐      ┌──────────▼──────────────────────┐
│ capture-overlay    │      │ capture-settings                │
│ native Win32       │      │ Tauri 2 + React + Tailwind      │
│ layered window     │      │ lazily created, not resident    │
│ latency-critical   │      │ not on any hot path             │
└────────────────────┘      └─────────────────────────────────┘
```

`capture-core` is a plain library crate with no dependency on Tauri, on a webview, or on any UI
framework. It is testable headlessly. Both front ends are consumers.

### 7.2 Framework decision, with its costs stated

**Decision: Rust core, native Win32 layered-window overlay, Tauri 2 only for the settings
window, created lazily on first open.**

Reasoning:

- Nothing on the critical path benefits from a webview. Audio capture, keyboard hooking, HWND
  work, and `SendInput` are all Win32 and all better expressed in Rust directly.
- The settings UI is genuinely better in React. It is forms, lists, and tables; there are ~1,150
  lines of working reference implementation in Whispr; and it is not on any hot path. Rewriting
  it in an immediate-mode GUI would be a real productivity loss for no user-visible gain.
- Creating the settings window lazily means the webview is not resident during normal use.

**What this costs, honestly:** a hand-rolled layered window means owning per-monitor DPI
awareness, scaling, redraw and invalidation, font rendering, and theme changes — all of which
WebView2 currently provides for free, correctly, on a display configuration matrix (mixed-DPI
multi-monitor, display hotplug, RDP sessions) that is genuinely awkward on Windows. Budget real
time for it. The overlay is small and static enough that this is a contained cost, but it is not
free and it is not a weekend.

**Rejected alternatives:**

| Option | Why not |
|---|---|
| Tauri for everything (Whispr's shape) | Puts a browser engine on the latency path and makes WebView2 a hard dependency for a status pill (§4.13). |
| Fully native, egui or Win32 settings too | Removes the WebView2 dependency entirely and yields one small binary. Rejected because the settings UI is form-heavy, has a working React reference, and immediate-mode GUI would cost more than it saves. Revisit if the WebView2 dependency turns out to be a genuine deployment blocker. |
| .NET 8 + WinUI 3 | Best-in-class UI Automation and DPAPI bindings, and C# would speed up the settings UI. Rejected: worse control over the realtime audio path (GC pauses in a capture pipeline), heavier runtime, and it discards the good Rust audio and PTT work. |
| Electron | Wrong on every axis for a latency-critical tray utility. |

### 7.3 The critical path

Where the latency budget is won or lost.

```
      app start
          │
          ▼
  mic stream open, ring buffer filling continuously
  (750 ms rolling pre-roll — §5.2)
          │
  ┌───────┴──────────────────────────────────────────────────┐
  │ HOTKEY DOWN                                              │
  │   t+0    capture target identity: HWND, PID, exe, title  │
  │   t+0    mark buffer start = now MINUS pre-roll          │
  │   t+0    show overlay (recording)                        │
  │   t+0    consumer thread begins TWO independent sinks:   │
  │            (a) spool file on disk   ← G3, §5.5           │
  │            (b) streaming STT session                     │
  │   t+~30  STT session open, sending 16 kHz mono frames    │
  │          ── partial transcripts arrive while speaking ── │
  │ HOTKEY UP                                                │
  │   t+0    flush tail, close STT session                   │
  │   t+~X   final transcript                                │
  │   t+X    deterministic transform (sub-ms, in-process)    │
  │   t+X    LLM pass ONLY IF needed (§7.4) — else skip      │
  │   t+Y    validate output (§7.4.4)                        │
  │   t+Y    re-verify HWND matches capture-time identity    │
  │   t+Y    inject (§7.6)                                   │
  │   t+Y    overlay → done; persist history; clear queue    │
  └──────────────────────────────────────────────────────────┘

  ESC at any point above → discard, hide overlay, inject nothing
```

Key properties, each traceable to a guarantee:

- Transcription overlaps speech, so post-release wait no longer scales with utterance length
  (G1, fixes §4.1).
- Target identity is bound at the top and checked at the bottom (G2, fixes §4.2).
- The LLM pass is conditional, not mandatory (G1, fixes §4.8).
- `Esc` is handled in the state machine, not bolted on (G2, fixes §4.3).

Audio thread rules, from §4.5: the capture callback writes into a lock-free SPSC ring buffer and
does nothing else. No locks, no allocation, no logging, no IPC, no `format!`. Resampling to
16 kHz mono, level computation, VAD, and encoding all happen on a consumer thread.

The level-meter emitter (§4.4) is owned by the recording session and holds a cancellation token
that `stop()` fires. This must be covered by a test that asserts task count returns to baseline
after N recordings.

### 7.4 The transform pipeline

Replaces Whispr's single monolithic prompt. Four stages, in order.

**7.4.1 Pre-transcription biasing.** Dictionary terms relevant to the current context are passed
to the STT engine as a biasing hint before transcription, so the recognizer is more likely to
produce the right token in the first place. This is where dictionary belongs (fixes §4.8's stage
error). Relevance selection, not the whole list.

**7.4.2 Deterministic pass.** Pure Rust, pure functions, fully unit-tested, sub-millisecond:

- Snippet expansion by normalized fuzzy cue match. Deterministic string substitution, never
  delegated to a model.
- Dictionary correction as a second net for anything biasing missed, using edit distance over
  the term list.
- Mechanical fixes: spoken punctuation ("new line", "period"), number and date normalization,
  whitespace, trailing punctuation.

**7.4.3 Conditional LLM pass.** Runs only when the deterministic output shows a signal that
needs one: detected filler, a self-correction marker ("actually", "I mean", "sorry, "),
enumeration that should become a list, a non-default tone configured for the target app, or
length over a threshold. A short clean sentence into a chat box skips this entirely and saves
the whole round trip.

The prompt receives **only what is relevant**: target app category and tone, window title, the
raw transcript. Not the entire dictionary. Not the entire snippet list. Both have already been
applied deterministically upstream.

**7.4.4 Validation gate — mandatory, fixes §4.9.** LLM output never reaches the injector
unchecked. Reject and fall back to the deterministic output if any of:

- Length ratio outside a sane band relative to input (catches truncation and hallucinated
  expansion).
- Output contains meta-preamble patterns ("Here is", "Sure,", "I've cleaned", "As an AI").
- Output is wrapped in quotes or fenced when the input was not.
- Output contains a refusal.
- Named entities present in the input are absent from the output.

Falling back is silent and fast. The user gets slightly-less-polished correct text instead of
polished wrong text. Rejections are counted and surfaced in diagnostics, because a rising
rejection rate means the prompt or the model changed.

### 7.5 Provider abstraction

Both STT and cleanup sit behind traits. This is the seam that makes local-first possible, makes
providers swappable, and makes the pipeline testable with fakes.

```rust
trait StreamingTranscriber {
    async fn begin(&self, cfg: SessionConfig) -> Result<Session>;
    // Session yields Partial(String) then Final(String).
}

trait TextRefiner {
    async fn refine(&self, req: RefineRequest) -> Result<String>;
}
```

Implementations: local on-device STT, one or more cloud STT providers, and a `Null` refiner that
returns input unchanged (which is exactly raw mode, §3, and also the offline fallback).

> **Model IDs are deliberately absent from this document.** Whispr already demonstrates the
> failure: the README says one model, the code defaults to another, and neither is necessarily
> current (§4.14). Every concrete model identifier, endpoint URL, streaming capability, and price
> lives in **one** config table, populated at implementation time by checking current provider
> documentation. Nothing in the architecture may depend on a specific model ID. See the standing
> rule in `CLAUDE.md`.

Selection of the local STT engine is likewise deferred to implementation (§9), evaluated against
real latency and accuracy measurements rather than reputation.

### 7.6 Injection strategy

Ordered by preference, falling back on failure. Fixes §4.6.

1. **`SendInput` with Unicode key events.** No clipboard involvement at all, so no clipboard
   clobbering, no clipboard-manager leak, no restore race. This is the default for text under a
   threshold. Must be validated against IMEs, non-Latin scripts, and applications that filter
   synthetic input.
2. **UI Automation `TextPattern`** where the focused control exposes it. Cleanest possible
   insertion, no synthetic input at all. Not universally available.
3. **Clipboard paste**, for long text and for hosts where the above fail. When used:
   - Save and restore the full clipboard including non-text formats, not text only.
   - Detect paste completion by polling `GetClipboardSequenceNumber`, with a timeout ceiling.
     No fixed sleep.
   - Never block a runtime thread; the wait is async.
   - Tell the user, in the overlay, that this dictation touched the clipboard.

Before any of these run: re-verify the foreground HWND against the identity captured at record
start. On mismatch, do not inject. Hold the text, show it in the overlay with a "paste anyway"
affordance, and keep it in history. This is G2's enforcement point and it must not be bypassable
by a fast path.

### 7.7 Storage and secrets

| Data | Where | Why |
|---|---|---|
| API keys and tokens | Windows Credential Manager, or DPAPI-encrypted at minimum | Fixes §4.11. Never in a JSON file. |
| Settings | Single versioned, serde-derived struct in one JSON file | Fixes §4.15's hand-marshalling. One `#[derive]`, one migration function keyed on a version field. |
| Dictionary, snippets, app rules | SQLite, alongside history | They are queried by relevance now (§7.4.1), not just loaded wholesale. |
| History | SQLite with FTS5 | Fixes §4.15's unindexable `LIKE` scan. |
| Capture queue | Files on disk plus a SQLite index | G3. Must survive process death. |

History retention is a first-class setting with a **default of 30 days**, not "forever". A
dictation utility accumulates an unusually complete record of someone's working life; keeping it
indefinitely by default is the wrong choice. Offer: keep 7 / 30 / 90 days / forever, plus
"never store raw transcripts", plus per-app exclusion (nothing dictated into a password manager
or banking site is ever written to history).

### 7.8 Hotkey layer

Own the keyboard hook rather than using the global-shortcut plugin (§4.15). A `WH_KEYBOARD_LL`
hook allows: user-configurable bindings, modifier-only holds (hold `RightCtrl`), double-tap
patterns, and per-key handling that the plugin abstraction cannot express.

This is also the component most likely to be flagged by endpoint security software. Whispr's
README already acknowledges the EDR overlap; a low-level keyboard hook makes it more acute. It
must be documented honestly, isolated in one auditable module, and the binary should be signed
for any distribution beyond local builds.

Bindings, all rebindable, with these defaults:

| Action | Default |
|---|---|
| Dictate (hold, or double-tap to lock) | `Ctrl+Shift+Space` |
| Raw dictate (no LLM pass) | `Ctrl+Shift+R` |
| Cancel | `Esc` — **only while the dictate key is held** (see below) |
| Cancel while locked | `Ctrl+Shift+Space` again, or the dictate key's own binding |
| Follow-up edit on last dictation (§5.9) | `Ctrl+Shift+E` |
| Reinsert last | `Ctrl+Shift+V` |
| Pause / resume listening | Tray menu, plus optional binding |

**Esc must not be swallowed globally.** During *locked* recording the user's hands are free and
they are working in the target application — hitting `Esc` to dismiss a dialog, close a menu, or
exit a vim insert mode is common, and stealing it kills their dictation instead. So: `Esc` is
intercepted only while the dictate key is physically held, where the user's intent is
unambiguous. In locked mode, cancel is the dictate binding itself (press to stop and discard is
distinguished from press-to-stop-and-insert by a modifier, or by a discard affordance on the
overlay). Never consume `Esc` when the hotkey is not held.

**Pause is a real control, not a stub.** Whispr's tray menu has a "Pause dictation" item wired to
nothing (`lib.rs:141`). Under invariant 2 the microphone stream is open at idle, which makes
"stop listening" the first control a privacy-conscious user reaches for, and its absence would
undercut the disclosure obligation in §5.2. Pause closes the audio stream entirely and the
overlay and tray icon both reflect the paused state unambiguously.

---

## 8. Interface

### 8.1 Overlay

Bottom-center, click-through, never takes focus (`WS_EX_NOACTIVATE`). States:

| State | Shows |
|---|---|
| Recording | Live level meter, elapsed time, "Esc to cancel". With "Show words while speaking" on (tray), a taller pill also shows a near-live transcript below that row |
| Locked | Same, plus a lock indicator (double-tap engaged) |
| Transcribing | Rolling partial transcript — proof of progress, and it lets the user cancel early when they can see it went wrong. Built as near-live (2026-11-27): the last partial, dimmed, while the final pass runs |
| Refining | Brief; skipped entirely when the LLM pass is skipped |
| Inserted | Target app name, brief |
| Preview | The text, with accept / discard / edit (§5.4) |
| Blocked | "Focus changed — Slack is no longer active", with paste-anyway |
| Failed | Error, plus retry. Never a dead end (G3). |

Showing partial transcripts during recording is worth calling out: it converts dead waiting time
into visible progress, which changes perceived latency independently of measured latency, and it
gives the user a reason to hit `Esc` before a bad dictation lands.

### 8.2 Settings

Whispr's tab structure is sound. Carry it forward, with additions:

- **General** — hotkeys (rebindable), microphone selection, language, autostart, pause/resume,
  pre-roll toggle with its tradeoff stated plainly.
- **Transcription** — local vs cloud, provider credentials, model selection from the verified
  config table, an offline-behavior choice.
- **Vocabulary** — dictionary, with an "import from history" flow that mines past corrections
  rather than making the user type terms in cold.
- **Snippets** — cue and expansion, with a live test box.
- **Apps** — per-app rules keyed on process **and** window-title or URL pattern (fixes §4.7),
  covering tone, preview-on-insert, injection method override, history exclusion.
- **History** — searchable via FTS, with retention settings visible on the same screen.
- **Diagnostics** — new, and the piece that makes G1 real: per-stage latency percentiles, LLM
  skip rate, validation rejection rate, injection method actually used per app, failed-queue
  contents. This is how the latency budget stays honest and how injection problems get
  diagnosed on a user's machine instead of guessed at.

---

## 9. Open questions to resolve before implementation

Deliberately unresolved here; each needs current information or measurement rather than a guess.

1. **Which local STT engine.** Evaluate current on-device options against real p50/p95 latency
   and accuracy on the user's own vocabulary, on target hardware, with and without a GPU.
2. **Which cloud STT providers offer true streaming**, at what latency, at what price. Check
   current provider documentation; do not rely on recall.
3. **Concrete model IDs for every provider.** Single config table, verified at implementation
   time (§7.5).
4. **`SendInput` Unicode coverage.** Needs empirical testing across Electron apps, Office,
   browsers, terminals, RDP and Citrix sessions, and IME input. The fallback order in §7.6 is a
   hypothesis until measured.
5. **UI Automation `TextPattern` availability** in practice, which determines whether §5.8's
   context reading is broadly useful or a niche path.
6. **Layered-window overlay under mixed-DPI multi-monitor**, display hotplug, and RDP. The
   known-hard part of §7.2's tradeoff.
7. **Whether an always-open microphone stream (§5.2) is acceptable** to the target user, and
   whether it trips endpoint security or corporate policy. If not, the alternative is a shorter
   pre-roll opened on first modifier-down, which recovers part of the benefit.
8. **Language coverage of the chosen local engine**, measured against the languages this user
   actually dictates in. Whispr inherited broad multilingual support for free from cloud Whisper;
   local engines generally do not match it, and some are English-only or English-strong. If
   coverage is narrower, decide whether the local/cloud choice is **per-language** rather than a
   single global setting — cloud for the user's second language, local for their first — and
   whether auto-detect can drive that routing reliably enough to be automatic. This is the one
   place where §5.6's recommendation could make the product *worse* than the prototype for a
   bilingual user, so it is settled before Phase 1 picks an engine, not after.

---

## 10. Build order

Each phase ends at something usable, and each phase's exit criterion is a guarantee being
provably met rather than code being written.

**Phase 0 — Core skeleton.** `capture-core` crate. Ring buffer, pre-roll, PTT state machine
ported from `hotkey.rs` with a `Cancel` state added, HWND identity capture. Headless. Tests
first. *Exit: PTT state machine and ring buffer pass tests; no task leak after 1,000 simulated
recordings.*

**Phase 1 — Shortest path to text.** Local or cloud STT (whichever is faster to stand up),
`Null` refiner, `SendInput` injection, HWND re-verification, `Esc` cancel. Console-only
feedback. *Exit: G2 holds. Speech reaches the right window or does not land at all.*

**Phase 2 — Latency.** Streaming STT, partial transcripts, resample and encode on the consumer
thread, metrics instrumentation. *Exit: G1's budget measured and met on the target machine.*

**Phase 3 — Overlay.** Native layered window, all states from §8.1, live level meter, partials.
*Exit: the display-configuration matrix in §9.6 behaves.*

**Phase 4 — Transform.** Deterministic pass, conditional LLM pass, validation gate. Full test
suite over a corpus of real transcripts. *Exit: LLM skip rate and validation rejection rate are
measurable and sane.*

**Phase 5 — Durability.** Capture queue, retry, crash recovery. *Exit: G3 holds under forced
network failure and forced process kill.*

**Phase 6 — Personalization and settings UI.** Tauri settings window, dictionary, snippets,
per-app rules, history with FTS and retention, diagnostics. *Exit: G4 holds; nothing is in
plaintext; retention defaults are enforced.*

**Phase 7 — Polish.** Follow-up edit, preview mode, import-from-history, installer, signing,
updater.

### 10.1 Testing

The prototype has none, and the two most important components are pure logic that is trivially
testable:

- **PTT state machine** — every transition, including the timing-dependent double-tap window and
  the generation-counter race that `hotkey.rs` correctly guards against. Property tests over
  random press/release sequences.
- **Transform pipeline** — golden-file tests over a corpus of real raw transcripts. Every fixed
  transcription bug becomes a permanent test case.
- **Validation gate** — adversarial cases: refusals, preambles, truncations, hallucinated
  content, echoed instructions.
- **Injection** — integration tests against a set of real applications, per §9.4. Cannot be
  unit-tested; must be exercised for real.
- **Task and resource leaks** — assert steady state after N recordings. §4.4 is exactly the class
  of bug this catches.

---

## 11. Documents

- `PRODUCT.md` — this file. What Capture is and why.
- `CLAUDE.md` — the engineering charter. Invariants that must not be violated, standing rules,
  and where code goes. Written to survive past this document.
- `.ai-workflow/DECISIONS.md` — dated architectural decisions with reasoning, alternatives, and
  tradeoffs. Carries forward the Whispr iOS-keyboard decision of 2026-07-17 and records the
  framework decision of §7.2.

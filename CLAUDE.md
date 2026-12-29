# CLAUDE.md — Capture

Engineering charter. Read `PRODUCT.md` first for what Capture is and why.

This file is not a description of the codebase. It is the set of rules the codebase must be
built to, written before the first line so that the rules outlive the design conversation that
produced them. Do not delete or soften the invariants below to match what got built. If an
invariant turns out to be wrong, change it deliberately and record why in
`.ai-workflow/DECISIONS.md`.

---

## Structure

Phases 0 through 3 (overlay in progress). Phases are `PRODUCT.md` §10.

```
Cargo.toml                      workspace; capture-settings joins at phase 6
crates/capture-app/             the shipped binary — produces `capture.exe`
  src/main.rs                   was capture-overlay/examples/dictate.rs. Moved, not copied,
                                for the same reason it left capture-core at phase 3. An
                                example only runs under cargo, in a checkout, in a terminal;
                                a tray utility has to survive a double-click and a login.
                                GUI subsystem since 2026-08-15 — no console at login. See
                                console.rs; the reversal is recorded in DECISIONS.md.
  src/console.rs                whether this run has a terminal, and getting one when it
                                needs one. Attach the parent's, or allocate; --set-key
                                always allocates its own, because a shell reading the same
                                keyboard while a key is pasted is a race, not a tidiness
                                question. Fatal errors reach a dialog when there is no
                                console — at a login there is nowhere else to say it.
  src/tray.rs                   notification-area icon, own thread + message loop. NOT on
                                the hook's loop: that module is the audit surface, and this
                                is UI. Window is hidden but not HWND_MESSAGE — message-only
                                windows miss the TaskbarCreated broadcast.
  src/startup.rs                launch at login, a Startup-folder shortcut (IShellLinkW).
                                Was the HKCU Run key until the value twice vanished on a
                                managed machine while another app's shortcut survived; read
                                the module docs before "simplifying" it back. The registry
                                code is kept for REMOVAL only — two registrations means two
                                copies at one login.
  src/single.rs                 one Capture per logon session, a named mutex. Two copies
                                means two keyboard hooks and every dictation injected twice.
  src/cli.rs                    --set-key, --install-startup, --status. parse() decides what
                                the run needs from a terminal; execute() does the work. Run
                                and exit, before anything opens a mic or hooks the keyboard.
  src/miclog.rs                 %LOCALAPPDATA%\Capture\mic.log: device events, reopen reasons,
                                take verdicts, error totals. Never audio or text. Repeats
                                rate-limited per kind; 2000 lines a run; rotated at 256 KB.
crates/capture-core/            the headless core — invariant 15, no UI dependency
  src/time.rs                   Millis + Clock. The state machine takes Millis so property
                                tests synthesise timelines without sleeping.
  src/ptt.rs                    PTT state machine. Pure: handle(Event, Millis) -> Actions.
                                Cancelled is a real state; consumes_escape() is a query.
  src/target.rs                 TargetIdentity: capture at record start, verify before
                                injection. HWND crosses the boundary as isize.
  src/audio/ring.rs             lock-free SPSC. The audio callback's only capability.
  src/audio/preroll.rs          rolling pre-roll, sized from the device format.
  src/audio/sink.rs             FrameSink. Independent sinks, not a tee (§5.5). MonoAudio
                                resamples per batch, during the recording — so the work is
                                done before G1's clock starts at key release.
  src/audio/engine.rs           the one consumer thread + FakeSource for tests. Mic is Open,
                                Paused or Unavailable. maintain() is called from the app loop
                                and reopens; no thread of its own. See DECISIONS 2026-12-07.
  src/audio/device.rs           the real cpal capture source. Opens Windows' virtual default
                                mic; every cpal error is reported to the engine as a fault;
                                all cpal calls on its own thread, opens time-bounded (5 s).
  src/audio/health.rs           mic health, pure: StreamFault (atomics, set from cpal's error
                                callback), the reopen decision, silence and starvation
                                verdicts. Paused never reopens; recording never switches
                                device. Thresholds are guesses — tune from mic.log.
  src/audio/resample.rs         downmix + 16 kHz, anti-aliased. Hand-written; see DECISIONS.
                                Chunk-invariant: batch boundaries come from a sample-granular
                                ring, so partial frames carry across calls.
  src/audio/wav.rs              16-bit PCM WAV for upload.
  src/secret.rs                 the API key, in Windows Credential Manager (invariant 11).
                                The only place that knows how a secret is persisted.
                                Resolves env-first, store-second — see module docs for why
                                that ordering is not a weakening.
  src/metrics.rs                per-stage Timeline + percentile Latencies. G1 is a
                                distribution, so a mean would hide the tail p95 constrains.
  src/hotkey/                   WH_KEYBOARD_LL. The audit surface — read its module docs.
  src/inject/                   G2's enforcement point. inject() is the only entry and
                                always re-verifies. Clipboard is the default method.
  src/stt/models.rs             THE config table (invariant 7). Nothing else names a model.
  src/stt/                      Transcriber trait + Azure and OpenAI implementations.
  tests/ptt.rs                  transitions, the double-tap race, property tests.
  tests/audio_engine.rs         pre-roll inclusion, sink independence, ordering.
  tests/leaks.rs                the §4.4 guard. Own binary: it counts process threads.
crates/capture-overlay/         native Win32 layered window (§8.1, invariant 16). No webview.
  src/window.rs                 the window, its own thread + message loop, WM_DPICHANGED.
                                Monitor chosen from the foreground window, not the primary
                                (Whispr's overlay_win.rs bug) — see module docs.
  src/render.rs                 Direct2D onto a WIC bitmap, copied into a DIB for
                                UpdateLayeredWindow. Not ID2D1DCRenderTarget — see module
                                docs for why BindDC's alpha handling was rejected.
  src/state.rs                  OverlayState: a *display* taxonomy, deliberately not in
                                capture-core (invariant 15) — see module docs. click_through()
                                is per-state because Preview/Blocked will need clicks.
                                Recording carries an optional mic notice (no sound / mic
                                stopped), drawn in place of the wave.
  src/meter.rs                  the recording wave's model, pure: dB-scaled level, rise 30 ms /
                                fall 200 ms smoothing, 20-bar scrolling history. No Win32, so
                                the look's behaviour is unit-tested; window.rs ticks it,
                                render.rs only draws bars().
  examples/dictate.rs           the end-to-end harness, moved here from capture-core when
                                showing the overlay meant depending on this crate.
  examples/states.rs            parks any state on screen for §9.6's display matrix. Its
                                own example, not a flag on dictate: that one demands an API
                                key, hooks the keyboard and holds the mic open, none of
                                which belongs in a monitor-unplugging session.
```

Where the next things go: `transform` (phase 4), `queue` (phase 5), `store` (phase 6) — all
under `crates/capture-core/src/`, per `PRODUCT.md` §7.1.

---

## The product in one line

A Windows tray utility: hold a key, speak, and polished text appears at the cursor in whatever
application already has focus.

Predecessor prototype at `C:\GenAI\whispr` (Tauri 2 + React + Rust). It is the requirements
evidence and the defect list, not a starting point. `PRODUCT.md` §4 catalogues its failures with
file and line references; every invariant below exists because the prototype violated it.

---

## Invariants

These are not preferences. A change that breaks one is wrong even if it works, is faster, or is
smaller. If one genuinely needs to break, that is a decision record, not a commit message.

### Audio

1. **Never allocate, lock, log, or perform I/O inside the audio capture callback.** It writes
   into a lock-free SPSC ring buffer and does nothing else. No `Mutex`, no `Vec::push`, no
   `reserve`, no `format!`, no event emission. Resampling, level metering, VAD, and encoding
   happen on a consumer thread.
   *Whispr violated this in `audio.rs:109` — locked and heap-allocated per callback.*

2. **The microphone stream is opened before the hotkey is pressed, not on press.** A rolling
   pre-roll buffer means recording starts inside audio that already exists. Opening the device
   on keypress structurally loses the first syllable, and no amount of tuning recovers audio
   that was never captured.
   *Whispr violated this in `audio.rs:36`.*

3. **Every spawned task owns a cancellation path.** A `loop { sleep; emit }` with no shutdown
   signal is a leak, and in a per-recording code path it is a leak that compounds with every use.
   Assert steady-state task count in tests.
   *Whispr violated this in `audio.rs:61` — one leaked 15 Hz emitter per recording, forever.*

### Injection

4. **Never inject without re-verifying the target window.** Capture the target's identity (HWND,
   PID, exe, title) when recording starts. Re-verify immediately before injecting. On mismatch,
   do not inject — hold the text and tell the user. There is no fast path that skips this.
   *Whispr violated this in `injector.rs:62` — pasted into whatever had focus after two network
   round trips, unchecked.*

5. **Prefer injection methods that do not touch the clipboard.** `SendInput` Unicode first, UI
   Automation `TextPattern` where available, clipboard only as a fallback for long text or hosts
   where the others fail. When the clipboard is used: save and restore *all* formats, detect
   completion by polling `GetClipboardSequenceNumber` rather than sleeping a fixed interval, never
   block a runtime thread, and tell the user in the overlay that the clipboard was touched
   (clipboard managers retain a permanent copy otherwise).
   *Whispr violated this in `injector.rs` — clipboard always, fixed 350 ms blocking sleep, text
   formats only.*

6. **Every dictation is cancellable before it lands and undoable after.** `Esc` is a state in the
   PTT state machine, not a feature added later. Injected text is one undo unit.
   *Whispr had no abort path at all.*

### Model interaction

7. **No model ID, endpoint URL, or price appears anywhere except one config table**, and every
   entry in that table is verified against current provider documentation at the time it is
   written. Do not write a model ID from memory. Do not let any code path depend on a specific
   model.
   *Whispr's README says `gpt-4o-mini`; `store.rs:35` defaults to `gpt-5.4-mini`; the README says
   the hotkey is `Ctrl+Alt+Space` while `lib.rs:105` registers `Ctrl+Shift+W`. Drift is the
   default state, not an accident.*

8. **LLM output never reaches the injector unvalidated.** Length ratio, preamble patterns,
   refusals, quote and fence wrapping, entity retention. Fail closed to the deterministic
   output, silently and fast. Count rejections and surface the rate in diagnostics.
   *Whispr violated this — `openai.rs:130` extracted text, `pipeline.rs:251` injected it.*

9. **Deterministic work is done deterministically.** Snippet expansion is string substitution.
   Dictionary correction is edit distance plus pre-transcription biasing. Neither is delegated to
   a language model, and neither is dumped wholesale into a prompt.
   *Whispr concatenated every dictionary term and every snippet into every request
   (`prompts.rs:51`) and asked the model to apply them.*

10. **The LLM pass is conditional.** A short clean sentence into a chat box skips it entirely.
    Calling a model unconditionally spends the latency budget on dictations that do not need it.

### Data

11. **Secrets never touch plaintext storage.** Windows Credential Manager, or DPAPI-encrypted at
    minimum. Not a JSON file in `%APPDATA%`.
    *Whispr violated this in `store.rs:77`.*

12. **Captured audio survives failure.** Spool to disk before the first network call. A failed
    dictation is retryable, including after a restart, without the user speaking again. Delete
    only on success or explicit discard.
    *Whispr dropped the WAV bytes on every error path in `pipeline.rs`.*

13. **History retention defaults to 30 days, not forever.** A dictation log is an unusually
    complete record of someone's working life. Per-app exclusion exists so that nothing dictated
    into a password manager or banking site is ever written.
    *Whispr stored everything permanently with no retention setting.*

14. **Settings are one versioned serde-derived struct with one migration function.** Adding a
    field must not require editing two hand-written marshalling paths.
    *Whispr hand-marshalled every field twice by string key in `store.rs`.*

### Structure

15. **`capture-core` has no UI dependency.** No Tauri, no webview, no window handle types in its
    public API. It must be testable headlessly. Both front ends are consumers of it.

16. **No webview on the latency path.** The overlay is a native Win32 layered window. Tauri is
    used only for the settings window, created lazily on first open.
    *See `PRODUCT.md` §7.2 for what this costs — DPI, scaling, and redraw handling become ours.
    This is a deliberate tradeoff, not a free win.*

17. **Platform-specific code fails loudly, not silently.** A non-Windows stub that returns
    `Default::default()` produces features that appear to work and do nothing.
    *Whispr violated this in `foreground.rs:78`.*

---

## Standing rules for working in this repo

**Verify before you write.** Model IDs, API shapes, streaming support, Win32 signatures, crate
APIs. The prototype's docs drifted from its code within one project; assume recall has drifted
further. Check current documentation.

**Tests come with the logic, not after.** The PTT state machine and the transform pipeline are
pure functions and are the two components most worth testing. Every transcription bug that gets
fixed becomes a permanent golden-file case.

**Instrument the latency budget from Phase 0.** `PRODUCT.md` §2 sets p50 < 800 ms and p95 < 1.2 s
post-release. An unmeasured target is not a target. Per-stage timings go in diagnostics, visible
to the user.

**Every guarantee violation is a bug of the highest severity available**, including ones that
only show up under load or after hours of use. §4.4 in `PRODUCT.md` is the archetype: invisible
in testing, degrading in real use.

**Record decisions in `.ai-workflow/DECISIONS.md`** using the existing format: decision, reason,
alternatives considered, tradeoff, applies-to. Carried forward from the Whispr repo, which had no
git history, making that file its only design record.

**Do not add features from the prototype's list without checking them against §2's guarantees.**
Whispr's feature inventory is plausible and mostly correct; it is also what a rebuild drifts back
into if the guarantees are not the organizing principle.

---

## Explicitly out of scope

Do not build these without an explicit decision to change scope:

- Accounts, cloud sync, team-shared dictionaries.
- Meeting transcription, diarization, or recording anyone other than the user. Capture records
  only the user, only while a key is held. This boundary keeps the product clear of consent and
  wiretapping concerns and should be stated in user-facing copy.
- Mobile. The Whispr decision of 2026-07-17 concluded phone dictation should be a separate iOS
  keyboard-extension product rather than a mobile build of the desktop app. Carried forward,
  still deferred. Nothing in Capture's architecture should assume or preclude it.
- A general-purpose text expander, macro system, or scripting layer.
- Always-listening wake words.

---

## Sensitivities to handle carefully

**Endpoint security.** A low-level keyboard hook, microphone capture, clipboard access, and
synthetic input are collectively the behavioral signature of a keylogger. This is inherent to
what the product does, not something to engineer around. Isolate the hook in one auditable
module, document the behavior honestly, sign the binary for any distribution beyond local builds,
and expect that some managed environments will require an IT exception rather than a build
workaround.

**An always-open microphone (invariant 2).** Necessary for the pre-roll buffer, and a real
disclosure obligation. It must be prominent in the UI, and switchable off with the first-syllable
tradeoff stated plainly rather than buried.

**Context reading (`PRODUCT.md` §5.8).** Reading surrounding text from the focused control is the
largest available quality win and the largest privacy escalation in the product. Opt-in, per-app,
clearly labelled, never a default.

---

## Environment

- Windows 11, PowerShell primary. Bash tool available for POSIX scripts; each takes its own
  syntax.
- Prototype for reference at `C:\GenAI\whispr` — read it for evidence, do not copy from it
  except the PTT state machine (`hotkey.rs`), which is sound and should be ported with a
  `Cancel` state added.
- Neither directory is under git. Initialize `capture` as a repo before writing code, so that
  design decisions have a history this time.

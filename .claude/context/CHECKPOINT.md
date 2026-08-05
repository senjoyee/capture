# Session checkpoint
_Updated: 2026-08-05 (seventh session, the prepared commit landed) — main_

_**The anchor fix `a799a7a` PASSED on hardware.** Through a 100% → 150% scaling change of the
external monitor, with Settings on the primary, the pill stayed on the external and every
`[position]` line was arithmetically correct. Recorded in `DECISIONS.md` (2026-08-04 entry) with
its scope caveat: this settles **`WM_DPICHANGED` only**, not `WM_DISPLAYCHANGE`/undock. The
monitor is back at 100%. **One item did not get run and must not be quietly dropped: the 1.5x
`Paste anyway` click, which is a `db472a1` question, not an `a799a7a` one — fold it into the
hotplug session.** Read "Next action" and the two live findings; everything above them is
compressed history whose detail now lives in `.ai-workflow/DECISIONS.md` and the commit
messages._

## Objective
Building Capture, a Windows tray dictation utility (hold key, speak, polished text appears at
cursor). See `PRODUCT.md` and `CLAUDE.md` in repo root for the full charter and invariants.
Currently in Phase 3 (native Win32 layered window, `crates/capture-overlay/`).

---

## Resolved 2026-08-03 (fifth session) — do not re-open, re-verify or re-commit

**`f5453d5` — the routing defect.** `message_loop`'s `match msg.message` sees only *posted*
messages; `WM_DPICHANGED` and `WM_DISPLAYCHANGE` are **sent**, so the arm was unreachable and
`rescale()` had never run on any machine. `wndproc` now converts both into a posted
`WM_OVERLAY_RESCALE` (`WM_APP + 2`). Hardware-confirmed, test
`a_sent_display_message_is_reposted_to_the_loop` confirmed to fail with the fix disabled, and two
vacuous §9.6 results (`a620de1`, `889cad9`) were withdrawn and re-earned. Full narrative in the
commit message and `DECISIONS.md`.

Two caveats recorded with it, worth not re-deriving:
- **The confirming click's discrimination is bounded.** At 1.25x a band of ~17% of the
  `Paste anyway` button (its left edge, px `x ∈ [514,548)`) reads under a stale 96 as a click on
  `Dismiss`, so `nc_hit_test` would have answered `HTCLIENT` regardless. The **centre** misses,
  so a centre-aimed click does discriminate. `a_stale_scale_makes_a_control_unclickable` now
  pins 125% as well as 150%, because **the miss gets less certain as the scale change shrinks**.
- The two-step settle is a mechanism, not a hazard: `apply()` does not refresh `win.dpi`, so a
  cross-monitor show rebuilds at the old scale and `position()`'s `SetWindowPos` is what triggers
  `WM_DPICHANGED`. A brief wrong-sized frame is structurally expected. It converges.

**`a799a7a` — the foreground-anchor finding.** `position()` derived its monitor from
`GetForegroundWindow()` *every* time it ran, including from `rescale()`. Changing the
**secondary** monitor's scaling moved the pill to the **primary**, because the Settings window
doing the change was the foreground window. `position()` now takes an `Anchor` parameter:
`apply()` passes `Anchor::Foreground` (unchanged, hardware-verified — this is right at show
time because the foreground window is approximately the injection target), `rescale()` passes
`Anchor::Overlay`. `anchor_window()` is split out so the choice is unit-testable with no window
and no monitor; its test was **confirmed to fail with the old rule restored**.

**`fea653d` — a scope correction on the above.** The self-consistency argument for
`Anchor::Overlay` is complete for `WM_DPICHANGED` (the window has not moved, so its rect is
current) and **only partial for `WM_DISPLAYCHANGE`**, where `win.hwnd`'s rect is whatever
Windows left it at mid-transition. The old rule had an accidental virtue there: the foreground
window is a *live* window the shell has already relocated onto a surviving monitor. Not changed
back — `MONITOR_DEFAULTTONEAREST` on a partly off-desktop rect still names a real monitor, so it
degrades to "wrong monitor" not "no pill", while the foreground rule's failure there is a null
handle resolving to the primary, which on an undock is often the display that just left. **The
hotplug walk is the experiment that decides this.**

---

## Live findings — unfixed, carry forward

### The transient work-area read (recorded in `f5453d5`, not fixed)
The click-test trace ran to **18** `[position]` lines as the shell rebuilt, alternating between
`work (0,0)-(1920,1140)` and `work (0,0)-(1920,1200)` — the latter being the primary with **no
taskbar reservation**. The **last** message won, and it was a 1200 reading:
```
[position] dpi 120 pill 700x80px -> (610,1060)  work (0,0)-(1920,1200)  anchor foreground
```
`1200 − 60 − 80 = 1060`, so the pill came to rest with its bottom edge at 1140 — **flush against
the taskbar's top edge**, with none of its 48-DIP margin. (1140 is the correct reading; see
machine geometry below.)

**Cosmetic in itself; the mechanism is the point.** `position()` reads the work area at whichever
instant a display message arrives, and **nothing re-reads it once the shell settles.** A
transient read costing 60 px during a scaling change can, during a hotplug, name coordinates on a
monitor that has just left — and `Blocked`, `Preview` and `Failed` never dismiss themselves, so
that is the unreachable-pill failure arrived at from a **third** direction.

Deliberately not fixed: the obvious remedy is a delayed reposition, and `KillTimer` semantics
already bit this codebase once (the `dwelling` guard in `message_loop`). **Do not add a
delayed-reposition timer speculatively.**

### Open questions for the user
- **RDP cannot be tested on this hardware.** Record as explicitly untested when closing Phase 3.
  Do not let it fall off the list silently, the way the level meter once did.

---

## Current state
Phases 0–2 complete and signed off. Phase 3 (Overlay) in progress. §8.1 lists eight overlay
states; **seven exist**, and every built state is hardware-verified in its steady state.

| State | Status |
|---|---|
| Recording (+ Locked, a `locked: bool` flag) | built, hardware-verified |
| Transcribing (reduced — no partials) | built, hardware-verified |
| Inserted | built, hardware-verified |
| Blocked | built, fully hardware-verified incl. paste-anyway (`a7e56e9`) |
| Preview | built, hardware-verified (accept and discard both work) |
| Failed | built, hardware-verified (`7144dfc`) |
| Refining | not built — needs Phase 4's transform pass |

**Machine geometry (do not re-measure).** Primary (laptop): work `(0,0)-(1920,1140)`, 125%,
dpi 120. Secondary (external): work `(1920,0)-(3840,1032)`, 100%, dpi 96. The overlay window is
created at `(0,0)` with zero size, so `GetDpiForWindow` at creation always resolves to the
**primary** — 120 here, wherever the terminal is.

> **Confirmed still accurate 2026-08-04, after the walk.** The external was set to 150% for
> instruction 3 and has been returned to 100%. Two independent checks agree: `AllScreens` reports
> DISPLAY2 un-virtualized at 1920x1080, and its `DpiValue` offset is back to `0`. The paragraph
> above describes the machine as it stands.

**§9.6 is open question 6 in `PRODUCT.md` §9**, not a missing subsection: "Layered-window overlay
under mixed-DPI multi-monitor, display hotplug, and RDP." Stop looking for a §9.6 heading.

**The live level meter is NOT outstanding.** It computes real RMS on the audio consumer thread
(`engine.rs`), publishes through an atomic, and `render::draw_meter` draws it every frame.

Tests: **41 in capture-overlay lib**, 196 workspace-wide. Clippy clean.

Remaining in Phase 3 after the matrix: rolling partial transcripts, blocked on the provider (no
streaming on the configured Azure deployment) and likely a formal deferral rather than work.

---

## Decisions
See `.ai-workflow/DECISIONS.md` for the running log — it is the authority, and the two entries
dated 2026-08-03 cover everything above in full. Earlier decisions from the `Failed` state work,
kept because the reasoning is not derivable from the code:

- **`Failed { reason: Arc<str>, retryable: bool }`, not a `Retry` that means two things** — the
  harness has two distinct failure sites (transcription failed: audio in hand, no text; injection
  failed: text in hand, no delivery). One `Retry` event serving both would eventually run the
  wrong operation. Only transcription failures set `retryable: true`.
- **Retry is in-session only, and says so** — audio is in process memory, so it survives a failed
  request but not a restart. Phase 5's spool closes that and changes nothing on screen.
- **`Failed` gets no `text_area()`** — `render.rs` used to pick the dismiss label via
  `text_area().is_some()`, a proxy that worked only while `Preview` was the sole state with a
  text area. Replaced with `OverlayState::dismiss_is_a_choice()`.
- **The harness `held` slot became a tagged enum `Held`** — `Failed` holds *audio*, not text.
  `on_overlay_event` matches on the `(event, held)` pair; an unmatched pairing is ignored.
- **Delivery extracted into one `deliver()`** — takes `timeline: Option<&mut Timeline>`; the
  retry passes `None`, because a retry contains a failed request and a human noticing it, so it
  is not a measurement of G1.
- **`target` is moved into `Held::Failed` rather than dropped** — not a G2 weakening: `inject`
  re-verifies unconditionally (invariant 4), so a stale target escalates to `Blocked`. Dropping
  it would make every retry land nowhere.
- **`Transcribing` is shown while a retry is in flight** — `transcribe` blocks and the Azure
  client retries with backoff. Also debounces a second Retry click.
- **Empty transcript is deliberately not retryable** — the request succeeded and returned
  silence; running it again returns silence again.
- **`HIT_REGIONS` must be republished on any DPI change** (`db472a1`) — `apply()` caches hit
  geometry *with the DPI it was computed at*. `rescale()` updated `win.dpi` but never
  republished, so `contains_px` divided by the old factor and missed; the window answered
  `HTTRANSPARENT` over its own drawn buttons and never received `WM_LBUTTONUP` at all. Hit
  exactly the three states that never self-dismiss. Now a named `publish_hit_regions()` called
  from both sites.
- **`examples/states.rs` is its own example, not a `--states` flag on `dictate.rs`** — `dictate`
  reads `AZURE_API_KEY` and exits without it, installs the keyboard hook, and holds the
  microphone open. None of that belongs in a session spent dragging windows between monitors.
- **Tray icon deferred**, and not merely on phase order — today's launchable thing is a *harness*
  printing diagnostics to a console. The tray belongs with Phase 6's settings window. **Pull it
  forward if the user says the terminal is actively slowing them down.**
- **`centred_row()` shared by Blocked and Failed** — verified to produce rects identical to
  Blocked's previous inline arithmetic. Do not re-audit.

---

## Files touched
- `C:\GenAI\capture\crates\capture-overlay\src\window.rs` — `WM_OVERLAY_RESCALE`; `wndproc`
  reposts the two sent display messages; `Anchor` enum + `anchor_window()`; `position()` takes an
  anchor and prints the `CAPTURE_OVERLAY_DEBUG_POSITION` trace; `publish_hit_regions()`; three
  tests (`a_sent_display_message_is_reposted_to_the_loop`,
  `a_rescale_anchors_to_the_overlay_and_a_show_anchors_to_the_foreground`, and the 125% pin in
  `a_stale_scale_makes_a_control_unclickable`).
- `C:\GenAI\capture\.ai-workflow\DECISIONS.md` — two long 2026-08-03 entries: the routing defect
  (with both hardware traces and the withdrawals) and the anchor parameter (with the
  `WM_DISPLAYCHANGE` scope correction).
- `C:\GenAI\capture\crates\capture-overlay\src\state.rs` — `Failed`, `Hit::Retry`,
  `dismiss_is_a_choice()`, `centred_row()`.
- `C:\GenAI\capture\crates\capture-overlay\src\render.rs` — `draw_failed()`,
  `draw_message_row()`, dismiss label from `dismiss_is_a_choice()`.
- `C:\GenAI\capture\crates\capture-overlay\examples\states.rs` — the §9.6 walker.
- `C:\GenAI\capture\crates\capture-overlay\examples\dictate.rs` — `Held`/`Delivered` enums,
  `deliver()`, `show_failure()`.

---

## Working commands
- `cargo run --example dictate -p capture-overlay` — **launch the app**. Requires `AZURE_API_KEY`
  (name from `stt/models.rs::AZURE_KEY_ENV`); missing it exits at startup. Optional: `--preview`
  forces §5.4's preview for every app; a bare deployment name (e.g. `-- whisper`) picks a
  different Azure deployment.
- `$env:CAPTURE_OVERLAY_DEBUG_POSITION=1; cargo run --example states -p capture-overlay` — **the
  §9.6 walker with the position trace on.** No API key, no hook, no microphone. Gives a `state>`
  prompt. Commands: `recording | locked | transcribing | inserted | clipboard | blocked |
  retried | preview | long | failed | fatal | again | hide | quit`. Prints the foreground
  window's DPI before each command and every overlay click event.
- `cargo test -p capture-overlay --lib` — 41 tests. **Use `--lib` while the harness is running**,
  or the example link step fails with `link.exe … exit code 1104`.
- `cargo clippy -p capture-overlay --lib` — must be silent. `--all-targets` also builds the
  examples and will hit 1104 if the walker is up.
- `cargo test --workspace` — 196 tests
- `git -C "C:/GenAI/capture" log --oneline -10` — review recent history

---

## Errors and resolutions
- `error: linking with link.exe failed: exit code: 1104` → the harness was still running and
  holding its own .exe. Use `cargo test -p capture-overlay --lib`, or close the app.
- `warning: unsafe block missing a safety comment` (clippy `undocumented_unsafe_blocks`) → the
  `// SAFETY:` comment must be on the line **immediately preceding the `unsafe` block**, not
  above the enclosing `match` or `let`. Move it inside the arm.
- `error[E0004]: non-exhaustive patterns: OverlayEvent::Retry not covered` in `dictate.rs` →
  expected; the harness match was rewritten to dispatch on the `(event, held)` pair.

---

## Constraints and gotchas
- **Sent vs posted is a live hazard in `window.rs`, not a trivium.** `message_loop`'s
  `match msg.message` sees *only posted* messages. Anything Windows **sends** must be handled in
  `wndproc` or re-posted from there. Posted and safe: `WM_TIMER`, `WM_LBUTTONUP`,
  `WM_OVERLAY_COMMAND`, `WM_OVERLAY_RESCALE`. Sent: `WM_NCHITTEST`, `WM_DPICHANGED`,
  `WM_DISPLAYCHANGE`. **Before adding any message to that match, check MSDN for the word
  "sent".**
- **A unit test that calls a handler directly proves nothing about whether Windows calls it.**
  This is how the routing defect survived. Wiring needs its own test — or, where that is not
  possible (the `Anchor` wiring), an observable trace line, which is why the debug label now
  names the *path* (`overlay (rescale)` vs `foreground`) rather than only the outcome.
- **Typing `again` in the walker republishes the hit geometry and contaminates any
  stale-geometry test.** The scale must change while the state sits untouched. **The rule is
  actually stronger than "don't type `again`": type *nothing* into the walker during a scaling
  change.** Any re-show calls `apply()` with `Anchor::Foreground`, and with Settings foreground on
  the primary that *legitimately* places the pill on the primary — in the trace and on screen,
  indistinguishable from the bug it is meant to detect. (The mirror of the fresh-launch trap.)
- **Check the built binary's timestamp against the commit times before trusting any hardware
  result.** Confirmed real this session: a walker on screen had been built at 10:27:43, before all
  three of the day's commits (11:10:40, 11:41:25, 11:43:24), so it contained none of the fixes
  under test. A stale binary does not error — it silently answers the old question.
  `Get-Item "C:\GenAI\capture\target\debug\examples\states.exe" | Select LastWriteTime` against
  `git log -3 --format="%h %cd %s" --date=format:"%H:%M:%S"`.
- **The baseline `[position]` line count is per-run and dies with the process.** Closing the
  walker voids it; only lines beyond the baseline are evidence, so a walk that spans a closed
  process must redo the baseline. Established 08-04, when the fifth session's walker was found
  gone and its recorded 2-line baseline no longer applied to anything on screen.
- **Verifying the display setup from PowerShell — which call proves what.** Checked 08-04 and
  worth not re-deriving:
  - `HKCU:\Control Panel\Desktop\PerMonitorSettings` retains a key for every monitor the machine
    has **ever** seen, so it cannot establish that a monitor is attached. Its `DpiValue` is an
    offset from that panel's *recommended* scale, not an absolute: `0` means "at recommended".
    It is fair evidence the external is **not** still at 150% (that would write a nonzero
    offset) and establishes nothing about the absolute scale.
  - `Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Screen]::AllScreens |
    Select DeviceName, Primary, Bounds` — this is the one that proves **attachment and which is
    primary**. Do not read its bounds as a re-measurement of the machine geometry: PowerShell is
    not per-monitor DPI-aware, so the primary comes back virtualized (1536x960 for the laptop's
    1920x1200 at 125%). Consistency with the recorded geometry is all it is good for.
  - The walker's own trace is what settles scale for real: a `dpi 96` line on the secondary.
- **Where the Settings window sits decides what an anchor test can prove.** If Settings is on the
  *same* monitor as the pill, `Anchor::Foreground` and `Anchor::Overlay` resolve identically, the
  work-area field reads the same under old and new code, and the test collapses to trusting the
  printed label — the deliberately weaker half. Settings must be on the **primary** with the pill
  on the **secondary**.
- **Forcing a transcription failure is not obvious.** `AzureTranscriber::from_env()?` fails at
  *startup*, and an unknown deployment name calls `std::process::exit(2)`. The only path that
  works: start the harness with the network up, then disable the network adapter **before
  releasing the key**.
- Repo follows a strict invariant list in `CLAUDE.md` — read it before touching audio, injection,
  or model-config code; violations are high-severity bugs.
- Prototype at `C:\GenAI\whispr` is defect evidence only, not a source to copy from, except the
  PTT state machine in `hotkey.rs`.
- **User preference (in memory): one test instruction per message, not batched.** This applies
  with force during the hardware walk — it is the most manual-step-heavy sequence in the project.

---

## Next action

**Confirm the anchor fix (`a799a7a`) on hardware.** One setup checks the fix *and* advances the
§9.6 matrix. **Instructions 1–3 of 4 are done and 3 PASSED. Only the click remains.**

**Environment verified 2026-08-04, before any instruction (do not re-check unless something
moves):** both monitors attached, `DISPLAY1` primary at `(0,0)` and `DISPLAY2` at `(1920,0)`
1920x1080; the external started at 100%. See the gotcha on which PowerShell call proves what.

**Done — instruction 1.** Terminal on the secondary, walker relaunched with the trace on:
`$env:CAPTURE_OVERLAY_DEBUG_POSITION=1; cargo run --example states -p capture-overlay`.
Cargo reported `Finished ... in 5.17s` with **no recompile**, and the binary's 08-03 12:29:38
timestamp postdates all three of that day's commits — so the stale-binary trap cannot have fired
here, and this run genuinely contains the fixes under test.

**Done — instruction 2 (baseline re-established).** Typed `blocked`. The walker reported
`monitor dpi: 96 (100%)`, confirming the terminal was genuinely on the secondary. **Baseline = 2
`[position]` lines, reproducing the fifth session's digit for digit:**
```
[position] dpi 120 pill 700x80px -> (2530,892)  work (1920,0)-(3840,1032)  anchor foreground
[position] dpi  96 pill 560x64px -> (2600,920)  work (1920,0)-(3840,1032)  anchor overlay (rescale)
```
Line 1 is `apply()` drawing at the laptop's 125% but already placing into the secondary's work
area (foreground = the terminal). Line 2 is the documented two-step settle, and is **the
fresh-launch trap in person: an `anchor overlay (rescale)` line produced with Settings never
opened.**

**PASSED — instruction 3 (the discriminating step).** Settings opened, dragged fully onto the
primary/laptop screen, System → Display → `2` thumbnail → Scale **150%**. Nothing typed into the
walker. Two lines followed the baseline:
```
[position] dpi  96 pill 560x64px -> (2600,896)  work (1920,0)-(3840,1008)  anchor overlay (rescale)
[position] dpi 144 pill 840x96px -> (2460,840)  work (1920,0)-(3840,1008)  anchor overlay (rescale)
```
**The work-area origin stayed `1920` on every line — the pill never went near the laptop, and
`a799a7a` is confirmed on hardware.** x landed at 2460 exactly as predicted
(`1920 + (1920−840)/2`), the label named the `rescale` path on both, and the arithmetic is right
throughout: `1008 − 48 − 64 = 896` on the first, `1008 − 72 − 96 = 840` on the second (the 48-DIP
margin scaling to 72 px at 150%). The bottom moving 1032 → 1008 is the taskbar's 48 DIP reserving
72 px instead of 48 — legitimate, not drift. Line 3 is the two-step settle again: the *new* work
area read with the *old* scale still cached.

**Two observations recorded with the pass, neither of them a pass criterion:**
- **Only 2 lines followed the baseline, not the fifth session's 18.** The shell settled in one
  step here.
- **The transient work-area read did not bite on this transition.** The resting line is
  arithmetically correct and the pill kept its full 48-DIP margin — unlike the fifth session,
  where the last line won with a no-taskbar 1200 reading. **This does not retire that finding**;
  it is a different transition, and the hotplug case is still the one that matters.

**Scope of what this settles — do not overclaim it in the commit.** This is an in-place scaling
change, i.e. the `WM_DPICHANGED` path, which is exactly the path `fea653d` says the
self-consistency argument covers completely. It says **nothing** about `WM_DISPLAYCHANGE` /
undock, where `win.hwnd`'s rect may be stale mid-transition. The hotplug walk remains the
experiment that decides that.

**NOT RUN, and deliberately not absorbed into "the walk completed" — instruction 4.** The
session ended before the click and the external went back to 100%, which cannot be undone without
rebuilding the entire setup (walker on the secondary → `blocked` → Settings on the primary →
150%). **It is not a gap in `a799a7a`'s verification**: `a799a7a` is about which *monitor* is
chosen, the click is about whether *hit geometry* follows a scale change, which is `db472a1`.
Recorded as an outstanding item against `db472a1`, not as a failure.

Why it is still worth doing rather than quietly dropping: the 1.25x click already on record is
only ~83% discriminating (a band of the button's left edge reads as `Dismiss` under a stale 96,
so `nc_hit_test` answers `HTCLIENT` either way). A 96→144 centre click is the clean one — hit
rects are stored in DIPs and divided by the cached scale, so under a stale 96 a centre click at
~px 681 from the pill's left edge is compared against a DIP rect ending at 508 and lands outside
every control. **Fold it into the hotplug session rather than rebuilding the 150% setup for it
alone.**

**Pass criteria — all four met, kept for the commit message's benefit.** Origin stayed `1920`
(the discriminating half; `0` would have meant the pill went to the laptop). x landed at `2460`,
which is cleaner evidence than y because it does not depend on the taskbar. The bottom moving
1032 → 1008 was expected and is not drift. The label read `anchor overlay (rescale)` — the wiring
check no unit test can perform. Under the old code these lines would have read `anchor foreground`
with `work (0,0)-(1920,1140)` and the pill would visibly have changed screens.

**Done — the external monitor is back at 100%**, verified two ways (see the note under machine
geometry). Nothing owed there.

**Done — the verification is recorded** in `DECISIONS.md` as the 2026-08-04 entry, with the
`WM_DPICHANGED`-only scope caveat and instruction 4 named as outstanding.

**Done — committed 2026-08-05.** The verification entry, this file, and the `.gitignore` rule
landed together. **This file is now tracked**, which answers the standing `.claude/` question:
`CHECKPOINT.md` is versioned like `DECISIONS.md`, the per-session `.watch-*.json` files stay
ignored. Note for future edits: **stage this file by path, never `.claude/` wholesale** — the same
directory holds the throwaway watch files.

### Next: the hotplug walk
It now carries three things at once: the transient work-area read (see "Live findings"), whether
`Anchor::Overlay` is right on `WM_DISPLAYCHANGE` (see `fea653d`), and the deferred 1.5x
`Paste anyway` click. RDP stays explicitly untested.

**After that, the matrix's remaining items:**
- **Hotplug during an interactive state.** Now meaningful *and* it has two specific hypotheses to
  test together: the transient work-area read, and whether `Anchor::Overlay` is right on
  `WM_DISPLAYCHANGE` (see `fea653d`). This is the experiment that decides the latter. The prior
  observation to reproduce: with the pill on the external monitor, unplugging made it vanish and
  replugging brought it back — it did not migrate to the laptop. That diagnosis was made against
  dead code, so treat it as unverified.
  - A second candidate cause never ruled out: `rebuild_if_needed` keeps the old renderer if
    `Renderer::new` fails during the transition, and `position()` reads `renderer.pixel_size()`
    for the centring maths, so stale pixel dimensions are possible. The trace distinguishes them:
    coordinates inside the surviving monitor's work area but no pill ⇒ renderer; coordinates
    outside it ⇒ monitor selection.
- **Focus on monitor A while a state is shown with monitor B foreground** — subsumed by the
  anchor fix. Now a verification of `a799a7a` rather than an open question. Note that a state
  shown on A **still stays on A** if focus moves to B: nothing repositions on focus change and
  `a799a7a` deliberately adds nothing that does.
- **RDP** — record as explicitly untested (see "Open questions").

---

## Subagent tiers (workflow, not Capture code)

Three tier agents in `C:\Users\joyee.sen\.claude\agents\` — `tier-haiku.md`, `tier-sonnet.md`,
`tier-opus.md`. **Verified working 2026-08-02**: each self-reported a distinct model, so the
`model:` frontmatter genuinely takes effect and delegating *is* the model choice. `tier-opus` has
WebSearch/WebFetch, so it can honour the charter's "verify against current docs" rule.

Two deliberate looseness points, flagged only: `tier-haiku`/`tier-sonnet` inherit every tool
including Agent, so they can spawn further subagents; `tier-opus` is told not to modify files but
has Bash. Both kept.

**Measured cost floor (do not re-derive).** A subagent answering one sentence with zero tool
calls still burned 14k–34k tokens; a real one-symbol lookup cost 27,298. That is cold-start.
Consequences:
- Delegation **increases** total tokens. It saves *money* only when the subagent's work exceeds
  ~25k tokens.
- The real win is context isolation: a wide search adds ~1k to the parent instead of 40k, and
  parent size is re-billed every turn.
- So: delegate wide searches and self-contained multi-file work; do small lookups and single-file
  edits inline.

**Keeping the tiers available is nearly free** — all three definitions measured **649 tokens**
combined. Never remove them for cost reasons; the expense is the cold start when one runs.

**Bigger cost lever than tiering: context size.** Checkpoint-and-`/clear` after each finished
piece of work saves more than tier routing does. Measured 2026-08-03: `/context` reported 393.9k
used, of which **365.9k (93%) was conversation messages**. The stop hook reported ~773k at the
same time; `/context` is the one describing the live window. **The `claude-api` skill is the
single most expensive thing invoked so far** — it dumps 100k+ tokens of reference and they stay
for the session. Invoke it deliberately, ideally in a session you intend to clear straight after.

**The context hook detects; it never clears.** By design it tells the assistant to checkpoint and
then tell the user — `/clear` stays the user's command. If it looks like "the hook isn't
working," check whether the checkpoint was written; that is its actual job.

**Effort recommendation for this repo** (Opus 5 supports low/medium/high/xhigh/max):
- `xhigh` — Win32 debugging, anything touching `unsafe`, invariant-sensitive changes. The §9.6
  walk is exactly this; a shallow misdiagnosis already cost a round trip once (`534c59f`).
- `medium` — docs, tests, following an existing pattern. `low` — lookups and config edits.
Keep Opus 5 as the parent regardless: the parent makes routing decisions and holds the re-billed
context.

**Routing is not reliable without being asked.** Name the agent explicitly for large tasks.

Pricing used for that analysis (per 1M tokens, from the `claude-api` skill): Opus 5 $5/$25,
Sonnet 5 **$2/$10 introductory only through 2026-08-31, then $3/$15**, Haiku 4.5 $1/$5. Cache
reads ~0.1x, writes ~1.25x.

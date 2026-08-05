# Session checkpoint
_Updated: 2026-08-05 (seventh session, prepared commit landed; hotplug walk started) — main_

_**The display-hotplug walk RAN on 2026-08-05 and PASSED.** Its full trace, arithmetic and
conclusions are under "THE HOTPLUG WALK" in "Next action" — that is now a **result to write up**,
not an experiment to run. **Do not re-run it.**_

_**The walk is COMPLETE and fully written up.** The bonus click passed too. `DECISIONS.md` has the
2026-08-05 entry. **§9.6 / `PRODUCT.md` §9 open question 6 is now closed except for RDP**, which is
recorded as explicitly untested and cannot be exercised on this hardware._

_Housekeeping only: **the external display may still be disconnected** — `Win+P` → "Extend"
restores it; its scaling was never altered. The walker may still be running; closing it frees the
`link.exe … 1104` lock._

_**Next real work is the "daily driver" milestone** — see "The user's goal" below. The user is
keen to stop building and start using Capture, and Phase 3's last blocking item just cleared._

_**WRITING STYLE — the user said plainly on 08-05 that the explanations were "too overwhelming".**
Their global `CLAUDE.md` already asked for plain English, short sentences, no undefined jargon,
numbered steps. This project's vocabulary (`WM_DISPLAYCHANGE`, anchors, DIPs, commit hashes) is
exactly what they were objecting to. **Talk about "the pill", "the zoom level", "the terminal" —
keep the hashes and Win32 names in this file and in `DECISIONS.md`, not in messages to them.**_

_Settled earlier and not to be re-run: **the anchor fix `a799a7a` PASSED on hardware** through a
100% → 150% scaling change with Settings on the primary. Recorded in `DECISIONS.md` (2026-08-04)
and committed as `625bd69`, with its scope caveat — this settles **`WM_DPICHANGED` only**, not
`WM_DISPLAYCHANGE`/undock. Everything above "Live findings" is compressed history whose detail
lives in `.ai-workflow/DECISIONS.md` and the commit messages._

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

Tests: **41 in capture-overlay lib**, **199 workspace-wide** (115 + 19 + 4 + 3 + 17 + 41; the
earlier "196" was a miscount, corrected against a full run on 08-05). All green. Clippy clean.

Remaining in Phase 3 after the matrix: rolling partial transcripts, blocked on the provider (no
streaming on the configured Azure deployment) and likely a formal deferral rather than work.

---

## The user's goal: production and daily use (stated 2026-08-05)

**The user is keen to stop building and start using Capture.** That reframes priorities and should
not be forgotten — it is the standing goal the next sessions serve.

**Readiness assessed 08-05 against `PRODUCT.md` §10: 3½ of 8 phases done.** Verified by reading
the tree, not from memory. Phases 0–2 complete (G1 measured p50 682 ms / p95 883 ms; G2 holds).
Phase 3 ~90%. **Phases 4–7 are not started — confirmed by `git ls-files`: no `transform/`, no
`queue/`, no `store/`, no `capture-settings` crate. Every "spool" hit in the codebase is a comment
pointing at Phase 5.**

Four things block production, in the order they were put to the user:
1. **There is no application.** No `[[bin]]`, no `main.rs`, no tray, no installer, no signing.
   The only way to run it is `cargo run --example dictate -p capture-overlay`, which needs a
   terminal open and a Rust toolchain.
2. **G3 does not hold.** No disk spool, so a crash or restart loses the recording. Retry is
   in-session only.
3. **Text is raw** — no transform pass. The product's own one-liner promises *polished* text.
4. **The API key is a plain env var** (`AZURE_API_KEY`), not Credential Manager. Invariant 11.

**Recommendation put to the user, not yet accepted or rejected — a "daily driver" milestone
smaller than any phase**, on the reasoning that daily use is what reveals what to build next:
(a) real binary + tray icon — **the checkpoint's own deferral said to pull the tray forward "if
the user says the terminal is actively slowing them down", and they have now effectively said
that**; (b) key into Credential Manager; (c) finish Phase 3's hotplug walk; (d) **then Phase 5
(durability) before Phase 4 (polish) — a deliberate inversion of the numbered build order**,
because losing speech you already said is worse than rough punctuation.

**Flagged to the user, unresolved: work-laptop privacy.** Their git identity on this machine is a
`softwareone.com` address, every dictated word goes to an Azure endpoint, there is no local STT
path (§5.6, unbuilt) and no per-app exclusion list (Phase 6). Nothing is *stored* yet — no history
DB exists — so exposure is narrower than it will become. Raised as a policy question for them to
check, deliberately not as an objection.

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

### Completed and closed — the 2026-08-04 anchor walk. Do not re-run or re-derive.

Instructions 1–3 of that walk ran and **3 PASSED**: `a799a7a` is confirmed on hardware. Full
narrative — both traces, the arithmetic, the four pass criteria, the two non-criterion
observations — is in `.ai-workflow/DECISIONS.md` (2026-08-04 entry) and commit `625bd69`. **Read
it there, not here.** The external monitor was returned to 100% afterwards and nothing is owed.

**Committed `625bd69`, 2026-08-05:** the verification entry, this file, and the `.gitignore` rule
landed together. **This file is now tracked**, which answers the standing `.claude/` question:
`CHECKPOINT.md` is versioned like `DECISIONS.md`, the per-session `.watch-*.json` files stay
ignored. For future edits: **stage this file by path, never `.claude/` wholesale** — the same
directory holds the throwaway watch files.

**The one thing from that walk kept here rather than in `DECISIONS.md`, because it is needed to
*run* the outstanding click:** hit rects are stored in DIPs and divided by the cached scale, so
under a stale 96 a **centre** click at ~px 681 from the pill's left edge is compared against a DIP
rect ending at 508 and lands outside every control. That is why a 96→144 centre click is the clean
experiment, and why the 1.25x click already on record is only ~83% discriminating — a band of the
button's left edge reads as `Dismiss` under a stale 96, so `nc_hit_test` answers `HTCLIENT` either
way. It is a `db472a1` question (does hit geometry follow a scale change), **not** an `a799a7a`
one (which monitor is chosen), so it is not a gap in what `625bd69` claims.

### THE HOTPLUG WALK — RAN 2026-08-05 (eighth session) AND **PASSED**. Not yet written up.

Instructions 1–3 ran. The binary **did recompile** (my "no recompile" prediction was wrong and
harmless — a fresh build from a `git status`-clean tree is *stronger* currency evidence than the
timestamp check, and the dangerous direction is the opposite one). Terminal on the external
reported `monitor dpi: 96 (100%)`. Baseline after `blocked` was **2** lines. `Win+P` →
"PC screen only" raised the change; nothing was typed into the walker at any point.

**The full four-line trace — this is the evidence, do not re-run to re-derive it:**
```
[position] dpi 120 pill 700x80px -> (2530,892)   work (1920,0)-(3840,1032)  anchor foreground
[position] dpi 96  pill 560x64px -> (2600,920)   work (1920,0)-(3840,1032)  anchor overlay (rescale)
--- external disconnected here; lines below are the evidence ---
[position] dpi 96  pill 560x64px -> (680,1028)   work (0,0)-(1920,1140)     anchor overlay (rescale)
[position] dpi 120 pill 700x80px -> (610,1000)   work (0,0)-(1920,1140)     anchor overlay (rescale)
```
Arithmetic checks on every line: `2530 = 1920+(1920−700)/2`, `892 = 1032−60−80`;
`2600 = 1920+(1920−560)/2`, `920 = 1032−48−64`; `680 = (1920−560)/2`, `1028 = 1140−48−64`;
`610 = (1920−700)/2`, `1000 = 1140−60−80`. The 48-DIP margin is honoured at both scales
(48 px at 96, 60 px at 120).

**User confirmed the pill was VISIBLE on the laptop screen.** Final rect x 610→1310, y 1000→1080,
fully inside `(0,0)-(1920,1140)`.

**What this settles:**
- **`Anchor::Overlay` is correct on `WM_DISPLAYCHANGE`.** `fea653d`'s worry — that `win.hwnd`'s
  rect is whatever Windows left it at mid-transition — did **not** materialise. Do not change the
  anchor rule back.
- **The renderer hypothesis is moot for this case.** Coordinates inside *and* pill visible, so
  `rebuild_if_needed` keeping a stale renderer did not occur here. Not disproven in general, just
  not triggered.
- **The prior "it vanished on unplug, came back on replug" observation is explained**: it was
  made pre-`f5453d5`, when `rescale()` had never run at all. Dead code, dead observation. It does
  not reproduce against the current build.
- **The transient work-area read did NOT bite here.** Both post-unplug lines read `1140` — the
  correct taskbar-reserved value, not the transient `1200`. The mechanism in "Live findings"
  stays recorded as unfixed and still-possible, but this walk did not hit it.
- Same two-step settle as the scaling walk, in reverse (100%→125%). Structurally expected.

**The free bonus click ALSO PASSED.** With the pill at 125% having rescaled from 100% *via
`WM_DISPLAYCHANGE`* — the one path `db472a1` had never been exercised on — a **centre** click on
`Paste anyway` produced `← overlay event: PasteAnyway`. Centre is what makes it discriminating:
under a stale 96 the centre lands outside every control and emits nothing, which is exactly what
`a_stale_scale_makes_a_control_unclickable` pins at 125%. So `publish_hit_regions()` demonstrably
ran on the display change. **This retires the outstanding 1.5x click as redundant** — see the
`DECISIONS.md` entry for why the extra margin buys nothing.

**Written up in `.ai-workflow/DECISIONS.md`, entry dated 2026-08-05**, including RDP as explicitly
untested and the five advisor overloads. That entry is the authority; do not re-derive from here.

**After that, the matrix's remaining items:**
- **Focus on monitor A while a state is shown with monitor B foreground** — subsumed by the
  anchor fix. Now a verification of `a799a7a` rather than an open question. Note that a state
  shown on A **still stays on A** if focus moves to B: nothing repositions on focus change and
  `a799a7a` deliberately adds nothing that does.
- **RDP** — explicitly untested, cannot be exercised on this hardware. Now recorded in
  `DECISIONS.md`; carry it into the Phase 3 close-out rather than letting it lapse.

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

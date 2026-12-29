# Session checkpoint
_Updated: 2026-12-07 (mic-follow fix built, under review; live checks next) — main_

_**2026-12-07 NEWEST — MIC-FOLLOW FIX APPROVED ("Yes, build it"), BUILDING.** User confirmed the
Pause/Resume workaround worked (diagnosis confirmed). tier-opus plan saved:
`.ai-workflow/MIC-FOLLOW-PLAN.md` (9 steps + 12 live checks). Build order: Steps 1, 6, 7 launched in
parallel to tier-sonnet; then 2; then 3 + 4 parallel; then 5; then 8; then main session verifies
(`cargo test --workspace`, clippy = 6 old warnings) and writes Step 9 notes (DECISIONS entry,
CLAUDE.md structure lines). Then live checks ONE PER MESSAGE. Ask before committing. If a sonnet
step fails twice -> back to tier-opus._
_Progress: Steps 1 (health.rs), 6 (pill notice, amber dot, 12 DIP text), 7 (tray TrayStatus) DONE,
tests green. Step 2 running. Notes to pass to Step 3 brief (from Step 1 author): stall measured from
last_sample_at else opened_at; reopen priority Resumed > fault > Stalled > SilentStream; rate limit
applies to Reopen only (blocked -> None) so engine must PEEK fault, not drain, until a reopen really
happens; engine sets `silence_reopened` after an idle-silence reopen and clears when sound returns;
take warnings latched via `take_warned` (NoSound may be followed by Stopped); wall_gap = wall time
since previous maintain(); decide() never emits Startup/UserResume (engine supplies). For Step 8
(from Step 7 author): Pause while NoMicrophone -> Paused; Resume sets Running even if mic still
missing — Step 8 must reassert NoMicrophone after a failed/unavailable resume. Clippy baseline:
pre-existing warnings only in capture-core transform/signals.rs + transform/validate.rs. Repo is NOT
rustfmt-clean; never run cargo fmt._
_Step 2 DONE (engine Mic enum, start lenient, NoMicrophone, non-fatal begin/resume in session.rs,
NO_MIC const; tray NoMicrophone set on failed resume; startup-with-no-mic tray stays Running until
Step 8). Steps 3 (engine.rs) + 4 (device.rs) launched in parallel._
_Step 4 DONE (device.rs; fault_for maps cpal Xrun/BackendError/DeviceBusy -> FaultKind::Other;
mic_check OK 48 kHz 4 ch 750 ms). REVIEW POINT for Step 8: an Xrun (buffer overrun, harmless) would
become a fault -> do NOT fail a take on Other/DeviceChanged; fail only on Starved or
DeviceLost/StreamInvalidated (a dead stream shows as Starved anyway). Consider also ignoring Xrun in
device.rs fault_for (one-line change) so idle Xruns don't trigger reopens._
_Step 3 DONE (engine.rs: maintain/maintain_at/ensure_open/health/live_signal, MicEvent,
FinishedRecording{signal,verdict,fault}; 8 unit tests). Notes for Step 8: ensure_open stores its
reopen/restore event and the NEXT maintain() returns it (so log it there); a `Stopped` warning alone
doesn't change verdict — Starved only if < 50% samples. Step 5 (tests) + haiku Xrun-ignore in
device.rs launched in parallel._
_Step 5 DONE (11 new tests: audio_engine mod mic_follow 9, leaks mod reopen 2; no bugs found).
Xrun now ignored in device.rs fault_for (DONE). Step 8 (miclog.rs, main.rs, session.rs) launched.
Then: main session runs `cargo test --workspace` + clippy itself, optional code-reviewer pass, Step 9
notes (DECISIONS + CLAUDE.md structure lines), then live checks one per message._
_Step 8 DONE (miclog.rs new; session.rs helpers take_branch/resolve_status/status_after_event/
notice_after_event/describe_*/sync_tray; local user_paused flag). Main session verified: tests all
green (52+359+31+4+5+17+57), clippy = 6 old warnings. Step 9 notes WRITTEN (DECISIONS 2026-12-07
entry; CLAUDE.md lines for miclog.rs, engine.rs, device.rs, health.rs, state.rs). code-reviewer
running on the diff. Release build NOT done — user's capture.exe running (PID 67140); live check 0
tells user to quit via tray first. NEXT: act on review, then live checks from MIC-FOLLOW-PLAN.md
ONE PER MESSAGE. Ask before committing (suggest one commit; exclude status-out.txt, .claude/worktrees/)._

_**2026-12-07 NEWEST — BUG REPORT, not yet fixed.** Wave committed as `a7f3663` (revert) + `b1802f4`
(wave), not pushed. User (screenshot, dictating into Claude desktop): bars stay flat "dots", then
Failed pill "empty transcript; saved audio remains available". Capture process running since
2026-12-01 14:41 (6 days, sleeps/docking likely). overlay.log empty. DIAGNOSIS (from code, not yet
confirmed live): `audio/device.rs` opens `default_input_device()` ONCE; never follows a default-mic
change, sleep/resume or device loss; stream `on_error` only bumps a counter that nothing reads
(invariant 17 gap). So it records silence. Workaround given: tray -> Pause dictation -> Resume
dictation (`engine.pause/resume` reopens the current default mic; session.rs:368-372). NEXT: user
tries workaround (one check); then tier-opus plan for a real fix (follow default device / reopen on
error or resume / tell the user when the mic is silent), show plan, then tier-sonnet._

_**2026-11-29 — USER SAID "Yes, build the new wave now."** Answer to the questions: the wave
"sometimes, randomly" did not show; app was usually **Notepad** (not admin -> UIPI finding 5 unlikely;
they did not say whether words were still typed or how many screens). **WAVE PLAN STEPS 1-8 ALL BUILT
(UNCOMMITTED).** Main session verified: `cargo test --workspace` green (40+323+19+4+3+17+56), clippy
= the 6 old warnings. Notes done: CLAUDE.md `src/meter.rs` line; DECISIONS "2026-11-29 - Live
transcription removed; the recording pill always shows and gets a new wave". Small stale comment
left: `render.rs` module docs ~line 17 still say "33 Hz" (code file -> delegate to tier-haiku).
NEXT: WAVE-PLAN live checks ONE PER MESSAGE. Check 1 PASSED 2026-12-01
(screenshot: bars scroll, blue->purple, dot pulses, bars clear of "Esc to cancel"). Checks 2 (locked hint
clear) and 3 (failed pill same look, Retry click works) PASSED. Check 4 (release build) and 5
(Notepad dictations, "looks good") PASSED 2026-12-01. User asked "make sure it is always ready on
startup": found the old HKCU Run `Capture` value back alongside the Startup shortcut (`--status`
warned); ran `capture.exe --install-startup` -> Run value removed, shortcut kept, `--status` clean,
StartupApproved has no disable entry. Whispr's Run value still exists (not running; user's call).
NEXT: ask to commit (two commits suggested). Remaining optional live checks 6-10. Then ask before committing:
suggested two commits — revert of `a149866` ("Remove near-live transcript") then the wave work.
Leave `status-out.txt`, `.claude/worktrees/` out. Nothing pushed._

_**2026-11-29 LATEST — USER SCRAPPED ALL LIVE TRANSCRIPTION. NEWEST TRUTH; everything below about
near-live, Azure realtime and ElevenLabs is now HISTORY.** User: "scrap it, no need for live
transcription. Go right back to before we started building the live transcription. I want only to be
able to dictate into any app, like before. Only, make the interface, that is the wave that shows up,
make sure it shows up everytime and also that it looks more fancy."_
1. _**Done (UNCOMMITTED):** `git revert --no-commit a149866` (near-live) in the working tree, staged.
   `DECISIONS.md` kept at HEAD (near-live entry stays as history; a "removed" entry still to write).
   `CHECKPOINT.md` kept (this file). `git diff --stat 4ceeb7e -- crates Cargo.toml Cargo.lock` is
   EMPTY = code identical to `4ceeb7e`. `LIVE-TEXT-PLAN.md`, `stt/live.rs`, `tests/live_planner.rs`
   deleted by the revert. `cargo test --workspace` = 448 pass, 0 fail (40+323+19+4+3+17+42)._
2. _**Set aside, not deleted:** `git stash` `stash@{0}` "realtime streaming probe + ElevenLabs plan
   (abandoned 2026-11-29)" holds Cargo.lock, capture-core Cargo.toml (tungstenite, rustls,
   rustls-platform-verifier, base64), `resample.rs` `to_rate`, `secret.rs` ELEVENLABS target,
   `models.rs` realtime blocks, `examples/realtime_check.rs`, `REALTIME-PLAN.md`,
   `ELEVENLABS-PLAN.md`. Backup of the pre-revert checkpoint in the scratchpad
   (`CHECKPOINT.backup.md`, temporary). Still in the cloud, user's call: Azure `gpt-live-transcribe`
   deployment; Credential Manager `Capture/ElevenLabsApiKey`._
3. _**Wave plan (tier-opus) saved: `C:\GenAI\capture\.ai-workflow\WAVE-PLAN.md`** — 8 steps. Job 1
   (shows every time): REAL defects (a) pill shown only AFTER `queue.begin` disk/SQLite work
   (`session.rs:236-247`); (b) `queue.begin` failure: Failed pill then Cancel->Discard->`hide()`
   within ~25 ms (`session.rs:249-252,272-281`); (c) `position()` passes `HWND_TOPMOST` with
   `SWP_NOZORDER` so z-order never re-raised (`window.rs:689-697`); (d) draw errors swallowed,
   `EndDraw` skipped on early `?` (`render.rs:361-391`). Plus an `overlay.log` diagnostic. Job 2:
   option A "live waveform" — new pure `capture-overlay/src/meter.rs` (dB-scaled, smoothed, 20-bar
   scrolling history), cyan->violet gradient rounded bars, pulsing dot halo, gradient + hairline
   pill background, 16 ms redraw; `states.rs` example fed fake speech level. Shadow deferred
   (window would grow, click geometry). Before/after mock shown to user in chat._
4. _**Process:** global CLAUDE.md routing followed — tier-opus planned, tier-sonnet will implement
   (main session must not edit code). Steps 1, 2, 3, 7 independent; 4->5->6 ordered; 3 and 5 both edit
   `window.rs` (sequential)._

_**OLDER 2026-11-29 — USER SWITCHED TO ELEVENLABS. Probe GATE PASS: `scribe_v3_live` commit->committed
p50 154 ms, first partial ~0.76 s (TTS clip). Details: `.ai-workflow/REALTIME-PLAN.md` top section.
OPEN QUESTION at top of "Next action".** Azure realtime question ("build anyway?") is DROPPED — user
said "use something other than azure". The `gpt-live-transcribe` Azure deployment still exists (user
may delete it in the portal; not our action)._

_**2026-11-28 REALTIME PROBE: GATE FAIL (~630 ms vs 500). OPEN QUESTION at top of "Next action".**
Near-live is COMMITTED (`a149866`). Plan + probe results: `.ai-workflow/REALTIME-PLAN.md`. Uncommitted:
probe example, resampler `to_rate`, realtime deps in capture-core Cargo.toml, PROVISIONAL realtime
block in models.rs, REALTIME-PLAN.md. This session followed the global CLAUDE.md tier routing
(tier-opus plan, tier-sonnet code); the user's CLAUDE.md counts as asking for subagents._

_**THE "2026-11-27 NEAR-LIVE TRANSCRIPT" BLOCK BELOW IS THE NEWEST TRUTH.** Everything under it is older.
The 2026-10-09 Esc work it mentions as uncommitted is now COMMITTED (`745aa9a` and `4ceeb7e`)._

_**2026-11-27 — NEAR-LIVE TRANSCRIPT IN THE PILL: BUILT, TESTED, UNCOMMITTED, NOT YET LIVE-TESTED.**_
1. _**Objective:** user asked to see the words while speaking (they described the Recording pill as
   "capturing… dots"; in code it shows a level meter, timer, "Esc to cancel"). Plan:
   `C:\GenAI\capture\.ai-workflow\LIVE-TEXT-PLAN.md` (steps 0-14, risks, verification). Decision
   record: `DECISIONS.md` "2026-11-27 - Near-live partial transcript from the batch deployment;
   display-only" (appended at end of file)._
2. _**User decisions:** (a) "Near-live, no new setup" — repeated calls to the existing batch
   `gpt-4o-mini-transcribe` deployment, NOT a realtime Azure model and NOT OpenAI-direct (both
   declined again because they need new setup). (b) "Yes, check the limit" — approved committing the
   Esc work and the rate-limit gate. (c) Plan approved to proceed after the gate passed._
3. _**Gate result:** `cargo run -p capture-core --example stt_check` printed "Azure allows 10000
   requests per minute (9999 remaining right now)." Docs say 3 RPM default; `min_rpm` is 120. Passed._
4. _**Design in one line:** worker thread `capture-live` with its OWN `ureq` agent (`for_live`), no
   retries (`transcribe_once`), every ≥1.5 s sends audio since the last commit point; every ~8 s
   commits at the quietest 20 ms frame and passes the committed tail as `prompt`; cost ~4-5x audio.
   Epoch-checked (`end()` zeroes it under the send lock; app side `LiveText::accept` checks epoch +
   `engine.is_recording()`). Partials go ONLY to `overlay.set_live_text`. Pill is 560×116 DIP when
   live (fixed from key-down), 380×64 when off. Tray item "Show words while speaking (uses more
   Azure)", default on via `LIVE_TEXT_DEFAULT` in `main.rs` (session-only until phase 6 settings).
   First dictation of a session has no live words (limit unknown until first reply) — by design._
5. _**Files (all uncommitted):** core — `stt/{live.rs NEW, models.rs, wire.rs, azure.rs, mod.rs}`,
   `audio/sink.rs`, `metrics.rs`, `examples/stt_check.rs`, `tests/{live_planner.rs NEW, leaks.rs}`;
   overlay — `src/{state.rs, render.rs, window.rs, lib.rs}`, `examples/states.rs`; app —
   `src/{session.rs, tray.rs, main.rs}`; docs — `PRODUCT.md` §5.1 + §8.1, `CLAUDE.md` structure
   line, `DECISIONS.md`, this file, `LIVE-TEXT-PLAN.md` NEW. Leave `status-out.txt` and
   `.claude/worktrees/` out of any commit (the worktree is a leftover from the overlay agent; its
   patch is saved and already applied; it can be removed)._
6. _**Verified:** `cargo test --workspace` all green after wiring (367 core lib + 53 overlay + 47 app
   + leaks 4 + live_planner 1 + others). Clippy: only the 6 pre-existing warnings. Code review
   (read-only agent): no high/medium findings._
7. _**Review fixes DONE and verified (2026-11-27):** (1) stop partials after
   `LIVE_POLICY.max_consecutive_failures` = 3 non-429 failures; (2) `LiveText::worker_died()` — app
   logs "live text stopped: worker exited" once, turns live off, greys tray; (3) epoch re-checked
   right before `transcribe_once`; (4) `openai.rs` overrides `transcribe_once` single-attempt (new
   `wire::multipart_body_prompt`). `cargo test --workspace` green (368 core lib, 48 app, 53 overlay);
   clippy = the 6 old warnings. Release exe rebuilt 2026-11-27 (`target\release\capture.exe`)._
10. _**Live checks (user, one per message):** 1 warm-up dictation, classic pill, typed OK — PASS.
   2 speak 10 s, words appear live in tall pill — PASS (last word "okay" missing from pill but typed:
   expected lag, explained). 3 Esc while holding — PASS on second try (first try they released first
   and got "Cancelled. Recording kept." = correct Esc-after-release behaviour). 4 locked 60 s — PASS,
   user noted "a bit of a lag" (unclear whether pill lag or post-release typing lag — not yet
   answered; they asked about realtime cost instead). Remaining: 5 tray toggle off → classic pill;
   6 G1 A/B 20 off / 20 on (needs `--console` run to read summary lines)._
11. _**Realtime cost answer given (Azure retail price API, US East, USD, read 2026-11-28):**
   `gpt-4o-mini-transcribe` audio in $0.003/1K tokens global (~$0.003/min ≈ $0.18/h, using OpenAI's
   per-minute figure as the token→minute conversion); near-live ≈ 4-5x partials + final ≈
   $0.80-1.00/h (estimate); `gpt-live-transcribe` streaming $1.02/h global ($1.122 DataZone);
   `gpt-realtime-whisper` $1.02/h; `gpt-transcribe` $0.27/h. Key point told to user: realtime
   streaming ≈ same cost as near-live and would REPLACE it (gives final text too, restores 600 ms G1),
   but needs a portal deployment (region permitting) + a WebSocket streaming client build. Unverified
   third-party claim: older OpenAI audio models (whisper-1, gpt-4o-transcribe) retire Jan-Feb 2027 —
   check whether `gpt-4o-mini-transcribe` on Azure is affected. Query used:
   `prices.azure.com/api/retail/prices` with `serviceName eq 'Foundry Models' and armRegionName eq
   'eastus'` (Azure pricing web pages render "$-", useless)._
8. _**Accepted, not fixed:** quitting while a partial is in flight can wait ≤5 s (Drop joins); soft
   speech under silence RMS 0.004 may show no words (check live); `VERIFIED_ON` bumped but only quota
   facts re-verified (noted in DECISIONS). Pre-existing, not fixed: mojibake "â€”" in the banner
   `println!` at `session.rs:267`; `AZURE_MAX_UPLOAD_BYTES` 25 MB vs documented 20 MB; overlay
   `Transcribing` doc comment still says Esc can't cancel._
9. _**Gotcha:** Capture running locks `target\release\capture.exe`, so release builds fail "Access is
   denied" — user must Quit from the tray first. The overlay agent's worktree was based on an older
   commit (`4dcd62c`); patches from worktree agents must be applied with
   `git apply --include='crates/<crate>/*'` and checked, not blindly._

_**OLDER: THE "2026-10-09 REBUILT, LIVE CHECKS STARTING" BLOCK, then "2026-10-08 ESC-KEEPS-AUDIO",
then "EVENING 2026-10-07", then "LATER ON 2026-10-07", then the seventeenth session block. Where any
disagrees with anything further down, the newer one wins.**_

_**2026-10-09 UPDATE: ALL 7 LIVE CHECKS PASSED (user confirmed each). Esc-after-release keeps the recording,
Retry delivers it, Discard deletes it, it survives quit+restart ("(cancelled earlier)" shown in Recover), Esc
during recording saves nothing. Committing now. NEXT: open item (a), Esc swallowed while Preview/Blocked pill
shows (ask the user for a small decision first). Items 2-5 below are historical.**_

_**2026-10-09 — ESC-KEEPS-AUDIO BUILD DONE; LIVE CHECKS STARTING.**_
1. _**User quit Capture and said go. `cargo build --release -p capture-app` succeeded (21.8 s). No
   Capture process was running afterwards. Nothing else changed this session: still UNCOMMITTED are
   `session.rs`, `DECISIONS.md`, `CHECKPOINT.md`; `status-out.txt` stays untracked; nothing pushed.**_
2. _**Step 1 of 7 was just given to the user, awaiting their reply:** start Capture with `Start-Process
   C:\GenAI\capture\target\release\capture.exe`, wait for the tray icon, then run
   `(Get-ChildItem "$env:LOCALAPPDATA\Capture\queue\*.cap").Count` and report the number (call it N).**_
3. _**NEXT ACTION: when they report N, give live checks 2-7 from the 2026-10-08 block (item 5), ONE PER
   MESSAGE. After all pass, commit `session.rs`, `DECISIONS.md`, `CHECKPOINT.md` with the
   Co-Authored-By line from the harness. Then fix open item (a): Esc swallowed while a Preview/Blocked
   pill shows (needs a small decision from the user first). Build errors seen: PowerShell shows cargo
   progress lines as red NativeCommandError text; harmless when "Finished" appears.**_

---

_**2026-10-08 — ESC KEEPS AUDIO: BUILT, TESTED, UNCOMMITTED, NOT YET LIVE-TESTED, NOT YET IN THE EXE.**_
1. _**Retry live test PASSED (user confirmed). Clipboard fix PASSED live. Both committed
   (`8c24ae1`, `78da43c`), nothing pushed.**_
2. _**Decision (user said "go", then "approve"):** Esc pressed AFTER releasing the key cancels
   processing but KEEPS the saved recording (invariant 12). Only the overlay Discard button or the
   tray Recover ✕ deletes. Esc DURING recording is unchanged (still discards that recording's own
   file). Plan by tier-opus, built by tier-sonnet, verified by main session.**_
3. _**Built in `crates/capture-app/src/session.rs` only (+ `.ai-workflow/DECISIONS.md` entry
   "2026-10-08 - Esc after release cancels but keeps the recording"):** `KEPT_*` constants,
   `keep_cancelled`, `show_kept`, `release_stale`; `cancel_processing` now returns `Option<Held>` and
   marks `Status::Cancelled` instead of `queue.remove`; same fix in late-result, `present()`,
   `attempt_delivery` (x2), `land()`, StartCapture "replaced" path, and stale-result release (also
   fixes `pending` left set after Pause/Dismiss/mid-Retry cancel = old item 5(b)). Overlay shows
   "Cancelled. Recording kept." with Retry + Discard (reuses Failed style, red dot). `hook.rs`,
   `queue.rs`, `capture-overlay` untouched. Remaining `queue.remove(` in session.rs: Dismiss arm
   (~431) and `remove(id, true)` (~825) only.**_
4. _**Verified by main session:** `cargo test --workspace` = 446 pass, 0 fail (441 + 5 new, incl.
   `esc_mid_transcription_keeps_the_recording_on_disk` which reopens the queue to simulate restart).
   Clippy: nothing in session.rs. Release build into the normal folder FAILED "Access is denied" on
   `target\release\capture.exe` because Capture (PID 12336 at the time) is running and locks it; the
   code compiled fine in a separate target dir.**_
5. _**NEXT ACTION: user must Quit Capture from the tray and say so; then run
   `cargo build --release -p capture-app` in `C:\GenAI\capture`. Then give the user the live checks ONE
   PER MESSAGE (memory rule): (1) count queue files: `(Get-ChildItem
   "$env:LOCALAPPDATA\Capture\queue\*.cap").Count` = N; (2) in Notepad dictate ~20 s, release, press Esc
   at once during "Transcribing": nothing typed, pill says "Cancelled. Recording kept." with Retry and
   Discard; (3) count = N+1; (4) Retry -> Preview -> Accept, text appears, count back to N; (5) repeat
   Esc then Discard, count stays N; (6) Esc then quit from tray, restart, tray Recover shows
   "(cancelled earlier)" and "✕ deletes it"; (7) hold key and press Esc while still holding: pill
   vanishes, count unchanged. If Esc is too quick to catch, use `--preview` and Esc on the Preview
   pill. Then commit (session.rs, DECISIONS.md, CHECKPOINT.md; leave `status-out.txt` alone).**_
6. _**Readiness answer given to user ("not 100%"). Open list, in suggested order:** (a) Esc is swallowed
   in ALL apps while a Preview/Blocked pill shows (work-in-progress flag never cleared there; contradicts
   docs at `hotkey/hook.rs` ~209-212 and `capture-overlay/src/state.rs` ~142-145) — needs its own small
   decision, fix next; (b) no log file (`fail()` reasons only go to `eprintln!`); (c) auto-restart after
   crash unbuilt (user chose option A); (d) no retention, cancelled recordings pile up, queue file ~22 MB
   per dictation; (e) vocab/snippets still env vars, invisible to double-clicked exe; (f) Step 12 latency
   measurement never done; (g) exe unsigned on a managed machine; (h) nothing pushed, GitHub push needs
   explicit yes (private repo only); (i) no settings window (phase 6); (j) old mojibake in startup
   `println!` strings ("â€”", "â†’") in session.rs, harmless, untouched.**_

---

_**Evening 2026-10-07 — Retry fix and clipboard-crash fix both COMMITTED and rebuilt. Live test in progress.**_
1. _**Commits (nothing pushed):** `8c24ae1` Retry fix (overlay Retry re-transcribes the saved
   recording); `78da43c` clipboard fix. Items 2 and 4 of the "LATER ON" block below are therefore
   DONE; item 3's planned fix is implemented exactly as planned.**_
2. _**Clipboard fix (tier-sonnet, reviewed by main session):** `inject/clipboard.rs` now has
   `Kind {Memory, EnhMetafile, Skip}` + `kind()`; `save_all` classifies BEFORE `GetClipboardData`.
   Skip = 2,3,9,0x80,0x82,0x83,0x8E,0x200..=0x2FF. Format 14 is copied with `CopyEnhMetaFileW`
   (chose copy, not skip). CF_DIB/CF_DIBV5 still saved, so images restore. `Cargo.toml` gained
   `Win32_Graphics_Gdi`. `DECISIONS.md` 2026-10-07 entry added. Known gap: a format that exists only as
   CF_METAFILEPICT or CF_PALETTE is lost on restore (recorded in DECISIONS.md)._
3. _**Verification:** pre-fix repro of ignored test crashed 1 in 3 runs (`0xc0000374`); post-fix 6 of 6
   passed. `cargo test --workspace` 441 pass, 0 fail. Clippy: nothing in clipboard.rs. Release build
   OK. Repro command: `cargo test -p capture-core --lib an_image_on_the_clipboard -- --ignored
   --test-threads=1` (overwrites the real clipboard)._
4. _**LIVE TEST, IN PROGRESS (user is at step 3 of 4):** Capture was started from
   `C:\GenAI\capture\target\release\capture.exe`; the user took a Win+Shift+S snip. Step 3: click into
   Notepad, HOLD Ctrl+Shift+W, speak one short sentence, release, press Accept in the preview; report
   "text appeared" or "Capture closed". Step 4: press Ctrl+V in Notepad and confirm the snip pastes back.
   Then finish the Retry test (offline dictation -> Retry -> preview -> Accept)._
5. _**Still open from the "LATER ON" block, user not yet asked:** (a) Esc deletes saved audio,
   contradicts invariant 12; (b) stale-generation result leaves item Ready/orphaned; (c) no log file;
   (d) auto-restart after a crash undecided (user chose option A, not B); (e) 22 MB queue file for one
   dictation; (f) possible auto-repeat restart after hands-free stop, unverified. Also uncommitted:
   `.claude/context/CHECKPOINT.md` itself, and untracked `status-out.txt` (leave alone)._

_**LIVE CLIPBOARD TEST PASSED (user confirmed): dictated with a snip on the clipboard, text appeared,
Capture did not crash, and Ctrl+V in Paint pasted the snip back. Bug 2 is closed.**_

_**NEXT ACTION: ask the user what is next. Candidates, in order: (1) finish the Retry live test
(offline dictation -> Retry -> preview -> Accept); (2) commit the checkpoint file; (3) the open items
in point 5 above, especially (a) Esc deleting saved audio, which contradicts invariant 12 and needs
its own decision; (4) Phase 5 durability follow-ups and Step 12 latency measurement.**_

---

_**Later on 2026-10-07 — manual tests, Retry fix, and a crash. Waiting on the user's choice.**_
1. _**Manual tests passed:** basic dictation, long hands-free dictation, Esc cancel, wrong-window block
   ("notepad.exe is no longer focused"), blocked text recoverable, clipboard (`APPLE`) restored, second
   launch types once, offline dictation saved with "will retry". User's hotkey is **Ctrl+Shift+W**
   (confirmed: pressing it with Capture dead closes Notepad)._
2. _**Bug 1, FIXED but UNCOMMITTED: overlay Retry never retried.** `session.rs` `OverlayEvent::Retry`
   arm only showed "focus the destination window..." with another Retry button, so it looped. Fix
   (tier-sonnet, verified by test run): `RetryPlan` + `plan_retry`, `start_retranscribe` helper
   (shared with tray recovery), Retry arm re-transcribes bound to the ORIGINAL saved target and always
   previews; tray Recover bubble no longer shows Retry. Docs: `overlay/state.rs`, `overlay/lib.rs`,
   `DECISIONS.md` 2026-10-07. **Tests 440 pass, 0 failed** (437 + 3 new). Clippy: only the six old
   warnings. Worked live: failed -> Retry -> Transcribing -> Preview._
3. _**Bug 2, NOT FIXED, HIGHEST SEVERITY: Capture crashes on Accept when the clipboard holds an
   image.** Windows event log 19:42 APPCRASH, `0xc0000374`, dump at
   `C:\Users\joyee.sen\AppData\Local\CrashDumps\capture.exe.17064.dmp`. Root cause (opus agent, from
   the dump's stored failure record: type 9 invalid argument, bad value `0xFFFFFFFFFB0533E1`, a GDI
   bitmap handle, stack `GlobalSize` <- `inject_cancellable`): `crates/capture-core/src/inject/
   clipboard.rs` `save_all` (lines ~160-184) calls `read_global` -> `GlobalSize`/`GlobalLock` on EVERY
   clipboard format, including CF_BITMAP (2), CF_PALETTE (9), 0x82/0x83/0x8E and private
   0x200-0x2FF, which are GDI handles not memory. Present since commit 599b27e (2026-07-29);
   intermittent because it depends on the handle value. NOT caused by Retry. Crash happens before the
   clipboard is emptied or Ctrl+V sent, so nothing was pasted and the clipboard was untouched._
4. _**Planned fix (agent plan, awaiting user go-ahead):** in `clipboard.rs` add `enum Kind {Memory,
   EnhMetafile, Skip}` + `fn kind(format)`; Skip = 2,3,9,0x80,0x82,0x83,0x8E,0x200..=0x2FF;
   EnhMetafile = 14 (copy with `CopyEnhMetaFileW`, restore with `SetClipboardData`, `Drop` deletes
   unused handle; needs `Win32_Graphics_Gdi` feature in `capture-core/Cargo.toml`; if it stalls, Skip
   14 and record the gap); everything else Memory. Tests: a pure `kind()` table test, plus an
   `#[ignore]` test that puts a real 4x4 bitmap on the clipboard 32 times and runs `save_all`
   (overwrites the real clipboard, so ignored by default). Add a `DECISIONS.md` entry and update the
   "What cannot be restored" comment at `clipboard.rs:29-33`. Reproduce before fixing:
   `cargo test -p capture-core an_image_on_the_clipboard -- --ignored --test-threads=1`. Commit the
   Retry fix and the clipboard fix SEPARATELY._
5. _**Other findings, not fixed, user not yet asked:** (a) **Esc deletes saved audio**:
   `cancel_processing` calls `queue.remove` (`session.rs` ~590-597) and the hook treats any Esc as
   cancel while processing is active (`hotkey/hook.rs` ~213-219), contradicting invariant 12 and the
   comment at `session.rs:256-257`. Needs its own decision. (b) A result dropped as stale-generation
   (`session.rs` ~507-509) leaves the item `Ready` and unreachable except tray Recover; the Retry arm
   can leave `pending` set if `gate.cancel()` runs mid-flight. (c) No log file exists; `fail()` reasons
   go to `eprintln!` only, lost under the GUI subsystem. (d) Auto-restart after a crash is undecided.
   (e) Queue file `...-42a8-0.cap` is 22 MB for one dictation; worth a look. (f) Possible auto-repeat
   restart after hands-free stop (`ptt.rs:296-299`, `hook.rs:187-193`), UNVERIFIED._
6. _**State right now:** `capture.exe` is NOT running (crashed 19:42). One queue item
   `...-42a8-0` is `Delivering` but was never pasted, safe to deliver via tray Recover. An older
   item from 19:17 (`...-a678-9`) is `Ready` and orphaned. The user was offered: (1) fix the clipboard
   crash now (recommended), (2) fix it plus add auto-restart, (3) something else. **Do not start
   either until they answer.** Nothing from this block is committed or pushed._

_**NEXT ACTION: get the user's choice on the clipboard crash fix. On a go-ahead, brief tier-sonnet
with plan item 4 (it must run the reproduce command first), then rebuild (quit nothing, Capture is
already dead; `cargo build --release`), restart `target\release\capture.exe`, and ask the user, one
step at a time, to: snip an image with Win+Shift+S, dictate into Notepad, then Ctrl+V to confirm the
snip pastes back. Then finish the Retry test (offline dictation -> Retry -> preview -> Accept).**_

---

_**THE SEVENTEENTH SESSION BLOCK BELOW IS STILL VALID EXCEPT WHERE THE ABOVE OVERRIDES IT.**_

_**Seventeenth session (2026-10-07). User goal: "a working dictation app as soon as possible,
without too much of a fuss." Keep scope tight; skip the long pending list.**_
1. _**Phase 5 durability was built between sessions and this checkpoint did not know.** New
   `crates/capture-core/src/queue.rs` (890 lines: encrypted DPAPI append log, SQLite index of IDs
   and states only, `CAPQUE02` magic, crash recovery marks incomplete, never uploads on open) and
   `crates/capture-app/src/session.rs` (1037 lines: the new responsive main loop; only it owns
   delivery; queue ID kept through every outcome; recovery re-binds a fresh target via the dictate
   hotkey and shows a preview). `main.rs` shrank ~950 lines because logic moved to `session.rs`.
   Also changed: `hotkey/hook.rs`, `inject/mod.rs`, `inject/clipboard.rs`, `transform/refine.rs`,
   overlay `state.rs`/`window.rs`. **No DECISIONS.md entry for queue/session was verified — check
   whether one exists before relying on it.**_
2. _**`cargo test --workspace`: 437 tests, 0 failed** (32 app + 320 core + 19 + 4 + 3 + 17 + 42
   overlay; 3 ignored). Baseline is now **437**, not 414._
3. _**Committed locally as `0a50bfd`** ("Silent login, one-instance lock, and the durable
   recording queue"). **NOT pushed** — `main` is one commit ahead of `origin/main`. 99 commits
   before it. `status-out.txt` is untracked scratch, deliberately left out._
4. _**Release build done and launched** (`target\release\capture.exe`, process was running at last
   check). `--status`: key stored, startup on via Startup-folder shortcut. **It warns an old
   registry `Run` entry is still present; `capture.exe --install-startup` removes it. Not yet
   done** — leaving it risks two copies at login (the mutex should stop the second, but clean it)._
5. _**Hotkey per README is Ctrl+Shift+W** (hold to talk, double-tap for hands-free, Esc cancels).
   **Not verified against the code** — if Notepad test does nothing, check `hotkey/binding.rs`._

_**NEXT ACTION: the user tests dictation in Notepad (hold Ctrl+Shift+W, speak, release) and reports
the result.** Then: (a) if it works, run `--install-startup` to clear the legacy Run entry and ask
whether to push; (b) if not, ask what they saw and debug from `session.rs`/`hook.rs`. Still open
from the sixteenth session: does `capture.exe --status` print visibly in an interactive
PowerShell window? Ask them in one message, one instruction at a time (memory preference)._

---

_**THE SIXTEENTH SESSION BLOCK BELOW IS STILL VALID EXCEPT WHERE THE ABOVE OVERRIDES IT.**_

_The user rebooted, met Capture's console window, and asked for a tray icon and nothing else —
"just like Meeting Scribe silently". Three things shipped, all verified on hardware:_
1. _**`capture.exe` is now a GUI-subsystem binary.** No console at login. `console.rs` acquires
   one for setup commands, for `--set-key` (its own window — a shell reading the same keyboard is
   a race), and for `--console`. Started from a terminal it still attaches and prints everything,
   so `cargo run` and the latency summary are unchanged._
2. _**Launch at login is a Startup-folder shortcut, not the `Run` key.** The `Run` value had
   vanished **again** by 08-15. Decisive new evidence: **Whispr's `Run` value survived**, which
   kills the fifteenth session's "unsigned exe under `C:\GenAI` gets swept" theory. Meeting
   Scribe's Startup-folder `.lnk` also survived. Registry code kept for removal only._
3. _**One Capture per logon session** (named mutex, `single.rs`). Necessary the moment (2)
   started working: two copies inject every dictation twice._

_**Tests 405 → 414, all green. Clippy back to the six pre-existing warnings.** Full rationale in
`DECISIONS.md`, 2026-08-15. `CLAUDE.md`'s structure map is updated. `README.md` and `setup.ps1`
both updated — `setup.ps1` **must** call the exe through `Start-Process -Wait
-RedirectStandardOutput`, because `& capture.exe --status` on a GUI-subsystem binary neither waits
nor captures and silently returns nothing._

_**The one thing not verified from here:** whether a setup command's output is *visible* when
typed by hand in an interactive terminal. Redirected capture is proven; the attach-to-parent case
writes to the console buffer, which the tool harness cannot see. Ask the user to run
`target\release\capture.exe --status` in a PowerShell window and say whether they see two lines._

---

_Everything below is the fifteenth session and earlier. Where it disagrees with the block above,
the block above wins._

_Updated: 2026-08-10 (fifteenth session — icons, README, first push) — main_

_**Capture is now a real program, and the manual test passed.** `capture.exe` stores its key in
Windows Credential Manager, has a **microphone** tray icon, and starts at login. **Working tree
clean, four commits this run:** `c19bd3b` (app shell), `8800036` (tray lifecycle test), `8ffe21e`
(checkpoint) and `5a27d53` (icons + README + test fix). **Tests 405, all green.**_

_**The fourteenth session's checklist is fully discharged.** The user ran every step: key stored,
dictation into Notepad, refine correctly rejected a bad rewrite (`EntityLost`), tray Pause/Resume
closed and reopened the microphone, Quit exited cleanly, `--install-startup` registered and read
back. **First dictation 3170 ms (cold + refine), second 897 ms with refine skipped** — invariant 10
visibly working. Their only complaint was the stock icon, which this session replaced._

_**TWO THINGS ARE OPEN AND BOTH ARE THE USER'S TO ANSWER — do not act ahead of either.**_
1. _**The icon has not been seen yet.** They were asked to run `target\release\capture.exe`, look
   for a blue microphone by the clock, and right-click → Pause to confirm it greys out. The
   automated test proves the two icons are embedded and distinct; **it cannot prove the shell draws
   them or that the user likes them.** Silence is not approval._
2. _**A private GitHub repo was proposed and is awaiting an explicit yes.** Nothing has been
   pushed. Commands are in "Next action". **Do not push without their word.**_

_**Their standing goal has been "stop building, start using it" since 2026-08-05.** The app shell
was built specifically to discharge it. Phase 5 is next but is not urgent ahead of their feedback._

_**WRITING STYLE — the user said plainly on 08-05 that explanations were "too overwhelming".**
Their global `CLAUDE.md` asks for plain English, short sentences, no undefined jargon, numbered
steps. Keep Win32 names, commit hashes and internal vocabulary in this file and `DECISIONS.md`,
never in messages to them. Talk about "the pill", "the tray icon", "the terminal"._

## Objective
Building Capture, a Windows tray dictation utility (hold key, speak, polished text appears at
cursor). `PRODUCT.md` and `CLAUDE.md` in the repo root are the charter and invariants.

---

## Current state

**Phases 0-3 complete and signed off.** G1 measured p50 626 ms / p95 789 ms (Phase 2 exit) against
a budget of p50 < 800 / p95 < 1200. G2 holds. Phase 3's §9.6 display matrix passed on hardware and
is closed. **All of it is written up in `.ai-workflow/DECISIONS.md` — read it there, do not
re-derive.**

**Phase 4 (Transform) — 4a complete, 4b built through Step 13.** Steps 1-13 are done and each
carries an "AS BUILT" pointer in `PHASE4-PLAN.md` plus a full entry in `DECISIONS.md`. **Do not
re-brief, re-write or "fix" any of them.** Step 14 (pre-transcription biasing) is deliberately
unbuilt and is the strongest candidate to split out of Phase 4 entirely. Step 12's live 20-dictation
measurement is still open — the offline corpus run gave skip 82.7% / attempt 17.3%.

**Phase 4.5 (unplanned, this session): the app shell. DONE.** Four pieces:
1. **`crates/capture-app`** → `capture.exe`. `dictate.rs` was **moved** here as `main.rs`.
2. **`capture-core/src/secret.rs`** — the API key in Windows Credential Manager. **Invariant 11 is
   met for the first time.**
3. **`capture-app/src/tray.rs`** — notification-area icon, own thread, Pause/Resume/Quit.
4. **`capture-app/src/startup.rs` + `cli.rs`** — launch at login and the one-time setup commands.

**Phase 4.7 (this session): `setup.ps1`. DONE, committed `8afd7c8`, pushed.** A guided installer:
`winget` for the C++ build tools / Rust / Git, then build, `--set-key`, the microphone privacy
page, `--install-startup`, `--status`. **`-CheckOnly` reports and changes nothing, needs no
elevation, and was run green on this machine.** Full rationale in `DECISIONS.md` (2026-08-10,
"`setup.ps1`: a guided installer, and what it refuses to do"). **`README.md` now leads with the
script; the seven manual steps survive below as a fallback, deliberately demoted rather than
duplicated.**

**Phase 4.6 (unplanned, this session): icons and the setup guide. DONE, committed `5a27d53`.**
1. **`crates/capture-app/assets/`** — `make-icons.ps1` draws a microphone with GDI+ and writes
   `capture.ico` (blue, running) and `capture-paused.ico` (grey), eight sizes each. `capture.rc` +
   a new `build.rs` compile them in via `embed-resource` 3.0.11.
2. **`tray.rs`** loads them with `LoadImageW` at `SM_CXSMICON` and swaps on pause.
3. **`README.md`** — set-up for a machine with no compiler on it. **This is the only file in the
   repo written for a *user* rather than a builder; keep the audiences separate.**
4. **One test fixed** that had been failing on any machine where the key was actually stored.

**Two Phase 3 leftovers remain, neither buildable right now:**
1. **Rolling partial transcripts** — superseded 2026-11-27: built as near-live partials from the
   batch deployment (DECISIONS.md, same date). Real streaming is still not available.
2. **RDP** — explicitly untested, cannot be exercised on this hardware. Already recorded.

The eighth §8.1 state (`Refining`) was built in Step 13, so all eight now exist.

**Tests: 405 workspace-wide** (13 + 307 + 19 + 4 + 3 + 17 + 42), 2 ignored by choice. **A test count
that has not moved is the failure signal on this repo** — a new module is not compiled until its
parent has a `mod` line, so `cargo test` returns the old count and looks like success. Write the
`mod` line in the same edit that creates the file. **Keep this number current.**

---

## Decisions — the app shell

Full record: `DECISIONS.md`, 2026-08-10, "Capture becomes an application". Short form:

- **Packaging and invariant 11 were the same problem, so they landed together.** `load-env.cmd`
  sets `AZURE_API_KEY` **in the command window that runs it**. A process started from Explorer, the
  Start menu, or at login inherits nothing from it. The environment was not merely the insecure
  option — it was structurally incapable of feeding a background tray utility.
- **`key_from_env` resolves environment-first, credential-store-second.** Backwards-looking for a
  security module, and deliberate: it keeps every existing test and `cargo run` working unchanged,
  and gives a per-run override. Invariant 11 asks for "not plaintext on disk"; an environment
  variable is not on disk. **An empty or whitespace-only env value falls through rather than
  winning** — otherwise a stale `AZURE_API_KEY=` in a shell profile masks a perfectly good stored
  key, which is the baffling case.
- **The tray gets its own thread.** Not the hook's message loop: `capture-core::hotkey` is named in
  `CLAUDE.md` as *the audit surface*, and it is the wrong crate anyway (invariant 15). Not the
  overlay's: its window is layered, click-through and topmost, and that activation story took all of
  Phase 3 to get right.
- **The tray window is hidden but NOT `HWND_MESSAGE`.** Message-only windows do not receive
  broadcasts, and `TaskbarCreated` is the broadcast that restores the icon when Explorer restarts.
  An icon that vanishes until reboot reads as a crash.
- **`tray::start()` failing is fatal.** Running on with a keyboard hook installed, no window and no
  menu would leave Task Manager as the only exit path.
- **The console window is kept, deliberately.** No `#![windows_subsystem = "windows"]`. The
  per-stage latency summary has nowhere else to go, and `CLAUDE.md` requires it visible from Phase
  0. Phase 7's diagnostics pane earns the right to hide it. **This is a known quirk the user has
  been told about, including that it will appear at every login if they enable startup.**
- **`HKCU` Run key, never `HKLM`** — per-user, no elevation, and visible in Task Manager's Startup
  tab. That visibility is the point for something holding a keyboard hook.
- **One binary, not a separate `capture-setup.exe`** — `--set-key` writes the target the dictation
  path reads and `--install-startup` registers the path that will actually launch, both by
  construction rather than by agreement.
- **Invariant 12 is still unmet and was not softened.** No spool; a crash or restart loses the
  recording. Daily use raises the cost of that gap rather than lowering it.

## Decisions — icons and the setup guide

Full record: `DECISIONS.md`, 2026-08-10, "A microphone icon of its own". Short form:

- **Icons are generated from a committed script, not hand-drawn.** A binary `.ico` is a diff nobody
  can read, in a repo whose charter opens by warning about drift. "Make it rounder" is now editing
  the `$Geometry` table at the top of `make-icons.ps1` and re-running.
- **Compiled in as a resource, not drawn at runtime and not loaded from disk.** Runtime
  `CreateIconIndirect` hands us an icon we must `DestroyIcon` (this repo keeps `tests/leaks.rs`
  because the prototype leaked), and it cannot give `capture.exe` its Explorer icon. A `.ico` beside
  the exe would mean the exe alone is not the program.
- **`LoadImageW` at `SM_CXSMICON`, not `LoadIconW`.** The latter always returns the 32-pixel image
  and lets the shell shrink it — the usual cause of a soft tray icon.
- **`LR_SHARED` rejected**; it is documented as unsafe for non-default sizes. `Icons.owned` records
  whether handles came from our resources or the stock fallback, so teardown cannot guess wrong.
- **`build.rs` uses `manifest_required()`** — a missing resource compiler fails the build loudly
  rather than shipping an iconless binary. Invariant 17's reasoning. **This is why the C++ build
  tools are step 1a of the README, not a footnote.**
- **The lowest resource id is the running icon**, because Explorer shows the lowest-numbered icon as
  the file's own. **Not yet visually confirmed — Windows caches file icons hard.**
- **No third "recording" icon.** It needs a new message from the main loop into the tray and the
  overlay already signals recording. Deferred, not rejected.
- **The README names no endpoint, deployment or price** (invariant 7). It points at `--help` and
  `--status` as the truth and sends a different Azure account to `stt/models.rs`. **The hotkey is
  the one thing it states outright, once** — the charter's own evidence for invariant 7 is the
  prototype's README disagreeing with its code about exactly that.
- **Written for "same person, second machine, same Azure account."** Anyone else needs `models.rs`
  edited first, which the guide says in its last section.

---

## Files touched — SIXTEENTH session (2026-08-15, silent at login). UNCOMMITTED.
- `crates\capture-app\src\console.rs` — **new.** `Need` (Incidental/Output/Secret) + `Console`.
  Attach parent console, or allocate; binds CONOUT$/CONIN$ by hand for streams that had no
  handle at start; `fatal()` falls back to a `MessageBoxW` when there is no console at all.
- `crates\capture-app\src\single.rs` — **new.** Named mutex `Local\Capture-<guid>`. Public
  `acquire()`; private `acquire_named()` exists **only** so tests do not fight the real running
  tray copy for the real name.
- `crates\capture-app\src\startup.rs` — **rewritten** around `IShellLinkW`/`IPersistFile` +
  `SHGetKnownFolderPath(FOLDERID_Startup)`. `current()` now returns `Registration`
  (`shortcut: Option<Shortcut>`, `legacy_run: Option<String>`) with `will_start()`. Registry
  submodule kept with `get`/`remove` and **no `set`**.
- `crates\capture-app\src\cli.rs` — `dispatch` split into `parse` (pure) + `execute`.
  `Command::Run{..,console}` and `Command::Setup(Setup)`. `console_need()` maps command → console.
  `--console` added to help. `status()` reports on/BROKEN/off plus a legacy-`Run` warning.
- `crates\capture-app\src\main.rs` — `#![cfg_attr(windows, windows_subsystem = "windows")]`;
  `main` parses → inits console → runs setup and exits, or takes the single-instance lock and
  calls `run(force_preview, deployment)`.
- `crates\capture-app\Cargo.toml` — added `Win32_System_Com`, `Win32_Storage_FileSystem`,
  `Win32_Security`.
- `setup.ps1` — new `Invoke-Capture` helper wrapping `Start-Process -Wait`; all four `& $exePath`
  call sites converted. Still pure ASCII (checked byte-by-byte).
- `README.md` — "The whole thing on one screen" table at the top; step 4 documents the separate
  key window; step 7 rewritten for the shortcut; "Seeing what it is doing" section; three new
  troubleshooting rows and a note about the setting disappearing on managed machines.
- `CLAUDE.md` — structure map updated (`console.rs`, `single.rs`, revised `main.rs`/`startup.rs`).
- `.ai-workflow\DECISIONS.md` — new entry, 2026-08-15.

## Files touched — fifteenth session and earlier
- `C:\GenAI\capture\crates\capture-app\` — **new crate.** `Cargo.toml`, `src/main.rs` (moved from
  `capture-overlay/examples/dictate.rs`), `src/tray.rs`, `src/startup.rs`, `src/cli.rs`.
- `C:\GenAI\capture\crates\capture-core\src\secret.rs` — **new.** The only place that knows how a
  secret is persisted.
- `C:\GenAI\capture\crates\capture-core\src\stt\mod.rs` — `key_from_env` now delegates to
  `secret::resolve`; new `key_target`; `SttError::MissingKey` reworded to name `--set-key`.
- `C:\GenAI\capture\crates\capture-core\src\lib.rs`, `Cargo.toml` — `pub mod secret`, plus the
  `Win32_Security_Credentials` feature.
- `C:\GenAI\capture\Cargo.toml` — `capture-app` added to members.
- `C:\GenAI\capture\CLAUDE.md` — structure map updated with the new crate and `secret.rs`.
- `C:\GenAI\capture\.ai-workflow\DECISIONS.md` — new entry, 2026-08-10.
- `C:\GenAI\capture\.ai-workflow\PHASE4-PLAN.md` — the two *runnable* commands repointed at
  `capture-app`. **Historical references to `dictate.rs` were left alone on purpose.**
- `C:\GenAI\capture\.env.example` — now says `--set-key` is the supported route.

**Fifteenth session (commit `5a27d53`):**
- `C:\GenAI\capture\README.md` — **new.** The user-facing setup guide.
- `C:\GenAI\capture\crates\capture-app\assets\` — **new.** `make-icons.ps1`, `capture.rc`,
  `capture.ico`, `capture-paused.ico`. `preview.png` is generated and **gitignored**.
- `C:\GenAI\capture\crates\capture-app\build.rs` — **new.** Compiles the `.rc`.
- `C:\GenAI\capture\crates\capture-app\Cargo.toml` — `embed-resource` build dependency.
- `C:\GenAI\capture\crates\capture-app\src\tray.rs` — `Icons`, `load_icons`, `load_small_icon`,
  `destroy_icons`; `run_message_loop` takes `Icons`; one new test.
- `C:\GenAI\capture\crates\capture-core\src\stt\azure.rs` — the missing-key test rewritten.
- `C:\GenAI\capture\.gitignore` — ignores `crates/capture-app/assets/preview.png`.
- `C:\GenAI\capture\.ai-workflow\DECISIONS.md` — second 2026-08-10 entry.

---

## Working commands
- `cargo test --workspace` — **414 tests** is the baseline to protect (405 before 2026-08-15).
- `target\release\capture.exe --console` — run with a terminal, for the latency summary. Quit the
  tray copy first, or the new one exits as a duplicate.
- `cargo test -p capture-app -- --ignored startup_round_trip` — real Startup-folder round trip.
- **Calling the exe from PowerShell**: `& capture.exe --status` returns nothing now. Use
  `Start-Process -NoNewWindow -Wait -PassThru -RedirectStandardOutput <file>`.
- **Stop the running copy before `cargo build --release`**, or the link fails with `Access is
  denied (os error 5)` on `capture.exe`. `Stop-Process -Name capture -Force`.
- `powershell -ExecutionPolicy Bypass -File crates\capture-app\assets\make-icons.ps1` — redraws both
  icons plus `preview.png` (a contact sheet: both icons, both taskbar colours, true 16-pixel size
  and magnified). **Rebuild afterwards or the change does not reach the binary.**
- `cargo clippy --workspace --all-targets` — six pre-existing warnings (`validate.rs` x3,
  `signals.rs` x3). **Anything beyond those six is new and is yours.**
- `cargo build --release -p capture-app` → `target\release\capture.exe`.
- `cargo run --release -p capture-app` — run it from a checkout. `--preview` forces preview.
- `target\release\capture.exe --status` — safe, read-only, reveals no secret. **Best first probe.**
- `target\release\capture.exe --set-key` / `--forget-key` / `--install-startup` /
  `--uninstall-startup` / `--help`.
- `echo "value" | target\release\capture.exe --set-key` — the piped path works and is how the
  key store was tested without touching the user's real key.
- `cargo test -p capture-core --lib -- --ignored round_trip` — real Credential Manager round trip.
- `cargo test -p capture-app -- --ignored startup_round_trip` — real Run-key round trip.
- `cargo test -p capture-overlay --lib` — 42 tests. **Use `--lib` while the app is running.**
- `py C:\GenAI\capture\.ai-workflow\extract_corpus.py` — regenerates the corpus extract next to the
  script (gitignored). Python 3.14.5 as `py`; there is **no `sqlite3` CLI** on this machine.

---

## Errors and resolutions

**Sixteenth session:**
- `error: failed to remove file 'target\release\capture.exe' ... Access is denied. (os error 5)`
  → the tray copy is running and holds its own exe. `Stop-Process -Name capture -Force` first.
  **This now happens on every release build**, because Capture starts at login.
- `no method named 'cast' found for struct 'IShellLinkW'` → not a missing API. `cast` comes from
  `windows::core::Interface`, which must be in scope.
- `assertion failed: first.is_some()` in `single::tests` → **the test was wrong, not the code.**
  It took the real mutex name, which the actually-running tray copy already held, so it failed on
  exactly the machines where the feature works. Fixed with a test-only name, same shape as
  `startup`'s `CaptureTestOnly`.
- `call to 'std::mem::drop' with a value that does not implement 'Drop'` (clippy) → `Instance`
  has no `Drop` on purpose; the kernel frees the mutex at process exit. Deleted the `drop()` calls
  and said so in a comment.
- **`& capture.exe --status` from PowerShell returns nothing and `$out.Count` is 0.** Not a bug:
  PowerShell neither waits for nor captures a GUI-subsystem process. Use `Start-Process
  -NoNewWindow -Wait -PassThru -RedirectStandardOutput <file>`. **This silently breaks any script
  that parses the output**, which is why `setup.ps1` grew `Invoke-Capture`.
- `Get-Content` showing `â€”` for an em dash → PowerShell reading UTF-8 as ANSI. Pass
  `-Encoding UTF8`. Not a program fault.
- A bash heredoc (`cat >> file <<'EOF'`) with a long markdown body failed with
  `unexpected EOF while looking for matching '`. Wrote the body with the `Write` tool to the
  scratchpad and `cat`-appended it instead. **Prefer that for long appends.**

**Earlier sessions:**
- `error: linking with link.exe failed: exit code: 1104` → the app or an example was still running
  and holding its own .exe. Use `--lib`, or close it. **Not a code failure.**
- `warning: unsafe block missing a safety comment` (clippy `undocumented_unsafe_blocks`) → the
  `// SAFETY:` comment must be on the line **immediately preceding** the `unsafe` block, not above
  the enclosing `match` or `let`. Move it inside the arm.
- `unused WIN32_ERROR that must be used` → `RegCloseKey` returns a status. `let _ = unsafe {...}`.
- `unresolved import windows::Win32::System::Console` → a missing **Cargo feature**, not a missing
  API. The `windows` crate gates every module; add the feature to `Cargo.toml`. Same shape for
  `Win32_Security_Credentials` and `Win32_System_Registry`.
- `assertion left == right failed: left: " from-env " right: "from-env"` → **a real bug my own test
  caught**: `clean()` trimmed *before* stripping quotes, so `" abc "` kept its inner spaces. Trim
  again after unquoting. The symptom in production would have been a 401 that looks like a wrong
  key.
- `error: pathspec '...' did not match any file(s) known to git` → a PowerShell here-string commit
  message containing **double quotes**, re-parsed when the argument reaches git. **This session used
  the Bash tool with `git commit -m "$(cat <<'EOF' ... EOF)"` and it worked cleanly — prefer that.**
- **`git commit -F <file>` reports exit code 255 while succeeding** under PowerShell (git's identity
  notice on stderr). **Confirm with `git log --oneline -1`; do not re-commit.**
- **`cargo clippy ... | Select-String "warning"` returning nothing proves nothing** — identical
  whether clippy was silent or the command failed early. Run it plain and read the output.
- **`clippy --fix` can gut a test silently.** At `window.rs:887` its suggested `dangling_mut` would
  have given two stand-in handles the *same* value, making a whole assertion vacuous. Never apply it
  blind.
- `Agent terminated early due to an API error: You've hit your session limit` → a rate limit, not a
  code fault. **Check `git status` before assuming a delegated step ran or did not run.**
- `Unexpected token 'for' in expression or statement` from a `.ps1` this repo wrote → **an encoding
  fault, not a syntax fault.** Windows PowerShell 5.1 reads a BOM-less UTF-8 script as ANSI, so an
  em dash in a comment becomes three bytes that break the parser. **Keep `.ps1` files pure ASCII**;
  `sed -i 's/\xe2\x80\x94/-/g' <file>` fixes an existing one.
- `assertion failed: matches!(AzureTranscriber::from_env(), Err(SttError::MissingKey))` in
  `stt::azure::tests::a_missing_key_is_reported_rather_than_sent_as_empty` → **not a regression; the
  test was wrong.** It cleared `AZURE_KEY_ENV` and expected a missing key, which stopped being true
  when the key moved to Credential Manager — so it failed on exactly the machines where Capture was
  set up properly. Fixed to resolve a provider with no stored credential instead.
- `target\release\capture.exe --install startup` → `unknown deployment 'startup'`. **A typo, not a
  bug**: the flag is `--install-startup`, and a bare word falls through to the deployment-name slot
  in `cli.rs`. Worth knowing because a mistyped flag reports as a model-name error.

---

## Constraints and gotchas

**Sixteenth session:**
- **`capture.exe` has no console unless it asks for one.** Any new `println!` on the dictation
  path reaches nobody at a login. That is fine for progress chatter and wrong for anything the
  user must act on — those go through `Console::fatal` (dialog) or the overlay.
- **Rust's std treats a write to an absent stdout as a successful write of zero bytes**, so a
  GUI-subsystem binary does not panic on `println!`. Confirmed by the process staying alive when
  launched from the Startup shortcut. Do not "fix" this with `windows_subsystem` removal.
- **`GetLastError` is `unsafe` in `windows` 0.62.2.**
- **`--set-key` opens its own console window** when stdin is not a pipe. Deliberate: a
  GUI-subsystem process returns the shell its prompt immediately, so attaching to the parent
  would leave two readers on one keyboard while an API key is pasted. Piped form is unchanged.
- **UNVERIFIED, and it is the open question for the user:** whether setup-command output is
  *visible* when typed by hand in an interactive terminal. Redirected capture is proven; the
  attach-to-parent case writes to the console screen buffer, which the tool harness cannot read.
  If the user reports seeing nothing, the fix is to make `Need::Output` always allocate its own
  console and pause.
- **The working tree is UNCOMMITTED.** The user was asked and has not yet said yes.

**All sessions:**
- **Repo follows a strict invariant list in `CLAUDE.md`.** Read it before touching audio, injection
  or model-config code. Violations are the highest-severity bugs available.
- **Invariant 7:** no model ID, endpoint URL or price outside `stt/models.rs`.
- **The key now lives in Windows Credential Manager under `Capture/AzureApiKey`.** `AZURE_API_KEY`
  still overrides it if set. Never write a real key into a test, a log, or this file.
- **`CredentialBlobSize` is in BYTES, not characters.** The key is stored as UTF-8 precisely so
  there is no character count to reach for by mistake.
- **Verify Win32 signatures against the vendored crate source, not from memory.** Everything this
  session was checked at
  `~/.cargo/registry/src/index.crates.io-*/windows-0.62.2/src/Windows/Win32/...`. `grep` for
  `pub unsafe fn <Name>` and `pub const <CONST>`. It caught `TPM_RETURNCMD_NONBLOCKING`, which does
  not exist.
- **Sent vs posted is a live hazard in `window.rs`.** `message_loop`'s `match msg.message` sees
  *only posted* messages. `WM_NCHITTEST`, `WM_DPICHANGED`, `WM_DISPLAYCHANGE` are **sent** and must
  be handled in `wndproc` or re-posted. **Check MSDN for the word "sent" before adding any message
  to that match.** The tray adds no new window message, so it stays clear of this.
- **A unit test that calls a handler directly proves nothing about whether Windows calls it.** This
  is how the overlay's routing defect survived. The tray's `the_tray_starts_and_shuts_down_cleanly`
  exists because three string tests would have passed with window creation completely broken.
- **`TrackPopupMenu` is the one new code path with no automated coverage.** It needs a real click.
- **The harness and overlay are hardware-verified code.** Keep diffs small; re-run the display
  checks if `state.rs` or `render.rs` change.
- **Prototype at `C:\GenAI\whispr` — the source directory is GONE.** Only its history database
  survives, at `%APPDATA%\com.whispr.app\history.db`. Do not send anyone to read its code.
- **User preference (in memory): one test instruction per message, not batched.** Reconciled with
  "no back-and-forths" this session as **one message containing a numbered list they work through
  and report on once** — not ten messages, and not five commands mashed into a paragraph.
- **The repo is on GitHub, PRIVATE, at `https://github.com/senjoyee/capture`, remote `origin`,
  `main` tracking.** Pushed 2026-08-10 after the audit below. **Visibility was confirmed by asking
  the server (`gh repo view --json visibility`), not by trusting the `--private` flag** — a public
  repo is indexed within minutes and cannot be un-indexed.
- **The history is 94+ commits, not the "six" a `git log -3` suggests.** Check `git rev-list
  --count HEAD` before telling the user what a push publishes.
- **`gh` 2.93.0, logged in as `senjoyee`** (scopes `gist, read:org, repo, workflow`).
- **`winget` ids verified 2026-08-10 and used in `setup.ps1`:**
  `Microsoft.VisualStudio.2022.BuildTools` (needs `--override` with
  `--add Microsoft.VisualStudio.Workload.VCTools`), `Rustlang.Rustup`, `Git.Git`.
  **The C++ compiler check is `vswhere -requires
  Microsoft.VisualStudio.Component.VC.Tools.x86.x64`** — checking for the *product* in Add/Remove
  Programs is the check that passes while the workload is missing.
- **Publish audit, run 2026-08-10 and clean:** `git ls-files crates/capture-core/tests/corpus/`
  returned **nothing** (no dictation transcripts are tracked), and no key-shaped string appears in
  any commit of `.env` / `.env.example` / `load-env.cmd`. **Re-run both before any first push** —
  they are cheap and unfixable after the fact.
- **What a push would still expose:** `AZURE_ENDPOINT` and `AZURE_FOUNDRY_ENDPOINT` in
  `stt/models.rs`, repeated throughout `DECISIONS.md`, name the user's live Azure resource. Not
  credentials; useless without the key. **This is why the repo must be private.**
- **Work-laptop privacy, flagged to the user and unresolved.** Their git identity here is a
  `softwareone.com` address, every dictated word goes to an Azure endpoint, there is no local STT
  path (§5.6, unbuilt) and no per-app exclusion list (Phase 6). Raised as a policy question,
  deliberately not as an objection.
- **The user owes one manual review before plan Step 12** — read the extracted dictations and
  delete anything they do not want in a git repository. Regenerate with `extract_corpus.py` →
  `corpus_review.jsonl` (gitignored). Only the reviewed subset moves to
  `crates/capture-core/tests/corpus/prototype.jsonl`, which is **not** gitignored; putting it there
  must be an explicit act.
- **A passing unit test is not an accepted feature when the acceptance criterion is visual.** The
  icon test proves two distinct handles load from the binary; it says nothing about what the shell
  draws or what the user thinks of it. Same shape as the `TrackPopupMenu` gap above.
- **The advisor tool works and has now earned its keep fourteen times.** This session it caught the
  push audit that had not been run, insisted the repo be private rather than offered as a choice,
  and spotted that the README told people to clone without ever installing git.
- **Earlier advisor catches, fourteenth session:** it identified
  the correct build order before any code was written (binary → key → tray → autostart), and then
  caught the one real gap in verification: **the tray was a fatal-on-failure path with zero executed
  lines**, tested only through two pure string helpers. That produced
  `the_tray_starts_and_shuts_down_cleanly`. Earlier catches are recorded in `DECISIONS.md`.
  **Pattern worth carrying: several of its best catches were errors in this checkpoint's own
  wording or the plan's, not in code** — a confidently-worded note is exactly what a cold session
  implements without questioning. **Call it before writing, not after.**

---

## Next action

**OPEN QUESTION TO THE USER (2026-12-07): "Have you quit Capture, or can't you find the icon?"**
(buttons: "Done, it's quit" / "Can't find it"). Live check 0 of MIC-FOLLOW-PLAN.md: they were told
to right-click the Capture tray icon (bottom-right, maybe under the ^ arrow) -> Quit.
- **If "Done, it's quit":** confirm with `tasklist /FI "IMAGENAME eq capture.exe"` (was PID 67140),
  then run `cargo build --release -p capture-app` in `C:\GenAI\capture` yourself, then tell them to
  double-click `C:\GenAI\capture\target\release\capture.exe`. Then live check 1 (Notepad, hold key,
  "testing one two three"). ONE check per message.
- **If "Can't find it":** tell them to run `Stop-Process -Name capture` in PowerShell (their action;
  ask first), or open Task Manager -> Capture -> End task.

**REVIEW FIXES DONE 2026-12-07.** Both agents finished; main session ran `cargo test --workspace`
twice green (55+362+37+4+5+17+57), clippy = 6 old warnings. DECISIONS 2026-12-07 entry + CLAUDE.md
miclog line updated for the review changes. Accepted: pause() closes the mic via the reaper (returns
before the device is closed). NEXT: live check 0 (user quits Capture PID 67140 from tray, then
release build) — ONE check per message. Description of the in-flight fixes (now done):
**REVIEW LANDED 2026-12-07; fixes in flight.** Reviewer: no data loss, no reopen while
recording/paused. Real issues sent to two tier-sonnet agents in parallel: CORE (health.rs,
engine.rs, device.rs, tests): (1) gated mics (Krisp etc.) caused endless idle-silence reopens ->
only reopen for silence if the stream never produced sound, once per episode; (2) NoSound pill
notice never cleared mid-take -> emit SoundReturned; (3) retiring an old stream joined the device
thread inline (can hang on unplugged WASAPI) -> long-lived reaper thread; (4) retry errors dropped ->
re-emit Unavailable on new error text / 60 s heartbeat; (5) `deferred` single slot -> queue;
(6) wall_gap consumed during takes -> accumulate; (7) clearer "still pending" error text. APP
(miclog.rs, session.rs): miclog 200-line cap -> per-kind 60 s rate limit + 2000 cap + periodic size
rotation; Silent take now stays a normal retryable Failed item (invariant 12) — CHANGES the plan's
"✕ deletes a silent take"; update DECISIONS 2026-12-07 Tradeoff line accordingly once done. Skipped:
finding 10 (cpal Error string dropped on realtime thread, error paths only — accepted, documented);
finding 8a (key-down reopen loses start, documented tradeoff). After both land: re-run tests,
then live checks. OLDER NOTE BELOW:
**NO OPEN QUESTION (2026-12-07).** Mic-follow fix is BUILT, UNCOMMITTED, tests green (see the
2026-12-07 blocks at the top). In flight: a `code-reviewer` subagent reviewing the uncommitted diff
(focus: session.rs loop wiring, stuck tray/locked/notice/held/gate state, silent-take audio loss,
reopen while recording/paused, thread leaks on device open timeout, alloc/lock in cpal callback).
1. When the review lands: check each finding against the code; send real bugs to tier-sonnet with
   full briefs (files, why, done = `cargo test --workspace` green + clippy only the 6 old warnings);
   re-run tests yourself.
2. Then live checks from `.ai-workflow/MIC-FOLLOW-PLAN.md` "Verification", ONE PER MESSAGE, plain
   words. Check 0 first: user quits Capture from the tray (PID 67140 was running and locks the
   exe), then `cargo build --release -p capture-app` in `C:\GenAI\capture`, then double-click
   `C:\GenAI\capture\target\release\capture.exe`. After any failing check ask them to run
   `Get-Content $env:LOCALAPPDATA\Capture\mic.log -Tail 20` and paste it.
3. Ask before committing (one commit suggested, e.g. "Microphone follows Windows and heals
   itself"); exclude `status-out.txt` and `.claude/worktrees/`. Nothing pushed.
- Also still unresolved: the Dec 7 Failed recording may still be in the queue (user may Discard).

**ANSWERED 2026-12-07 (history): "Did Pause then Resume make the wave move again?"** — yes; user then
said "happy for you to put in the comprehensive fix", saw the plan, said "Yes, build it".
(buttons: "Yes, it works" / "Still dots"). Context: flat-dot wave + "empty transcript" Failed pill;
diagnosis = `audio/device.rs` opens the default mic once and never follows changes (see the
2026-12-07 block at the top).
- **If "Yes, it works":** diagnosis confirmed. Send to tier-opus for a plan: follow the Windows
  default input device (IMMNotificationClient OnDefaultDeviceChanged, in capture-core, no UI types),
  reopen on cpal stream error and after sleep/resume, surface the dropped `errors` counter, and tell
  the user in the pill when the mic is digitally silent (invariant 17). Also note `engine.resume()?`
  in session.rs:372 may be fatal on failure. Show the plan before tier-sonnet builds it.
- **If "Still dots":** check Windows mic privacy (Settings -> Privacy -> Microphone, desktop apps),
  the mic mute/level in Sound settings, and whether another app holds the mic exclusively; then run
  `target\release\capture.exe --console` to read device/level lines. One check per message.
- Failed recording in the queue: user may Retry (probably empty again) or Discard.

**ANSWERED 2026-11-29 (history): "Build the wave fixes and new look?"** — yes; built, live-checked,
committed `a7f3663` + `b1802f4`. (buttons: "Yes,
build it" / "Change the look"). Also asked, to confirm Job 1 covers their case: (1) "When the wave
didn't show, did your words still get typed afterwards?" (yes -> display faults a/c/d; no -> key
press not seen: start failure b, or admin window / hook removed); (2) "Which app were you typing
into, and do you use more than one screen?"
- **If "Yes, build it":** hand WAVE-PLAN.md steps to tier-sonnet with full briefs (each brief: goal,
  exact files, constraints, done = `cargo test --workspace` green + clippy only the 6 old warnings).
  Run 1, 2, 7 and (3 then 4->5->6) — window.rs edits sequential. Main session verifies tests, then
  writes step 8 notes: DECISIONS entry "2026-11-29 live transcription removed" + topmost fix + dB
  meter + shadow deferred; CLAUDE.md structure line for `meter.rs`; remove the `stt/live.rs` line
  from CLAUDE.md structure map if the revert didn't (it should have — check). Then live checks from
  WAVE-PLAN.md ONE PER MESSAGE (quit Capture before `cargo build --release -p capture-app`).
- **If "Change the look":** ask what they want different; revise Job 2 only.
- **Commit:** ask before committing. Suggested: commit the revert first as its own commit ("Remove
  near-live transcript"), then wave work separately. Leave `status-out.txt`, `.claude/worktrees/`
  out. Nothing pushed.

**SUPERSEDED 2026-11-29 (user scrapped live transcription) — everything from here to the end of this
section is history.** Old question was: "Run the test once with your own voice?"** (buttons:
"Here's the output" / "Skip, start building"). Command given:
`cargo run --release -p capture-core --example realtime_check -- --provider elevenlabs --seconds 8`
(user must start talking immediately at "Speak now..."; earlier Azure mic run got truncated text
because speech started late / ran past the 6.8 s recording).
- **If output pasted:** check commit->committed ≤ 500 ms, full transcript, first partial ~1 s. If the
  transcript is cut off again, check the `rms/s` and per-channel peak lines (4-channel 48 kHz mic;
  averaging downmix could cancel channels).
- **Then / if "Skip, start building":** re-plan the build for ElevenLabs (REALTIME-PLAN.md steps were
  written for Azure: drop the 24 kHz resample need (ElevenLabs takes pcm_16000), swap protocol to
  `input_audio_chunk` + `commit:true` on last chunk, `committed_transcript`; handle ~36 s auto-commit
  → multi-segment join on long locked dictations; 15 s idle close; Zscaler → the app's TLS for this
  socket must use `rustls-platform-verifier`). Send to tier-opus for the revised plan (main session
  must not edit code), show the user, then tier-sonnet per step. Also decide with the user: company
  policy on sending audio to ElevenLabs via Zscaler (told them IT can see it); EU host option.
- Uncommitted (ask before committing): `Cargo.lock`, `crates/capture-core/Cargo.toml` (tungstenite,
  rustls, rustls-platform-verifier 0.7, base64, windows `Win32_System_Console`; webpki-roots removed),
  `src/audio/resample.rs` (`to_rate`), `src/secret.rs` (`ELEVENLABS_KEY_TARGET`), `src/stt/models.rs`
  (PROVISIONAL Azure realtime + ElevenLabs blocks), `examples/realtime_check.rs`
  (`--provider azure|elevenlabs`, `--set-elevenlabs-key`, `--model`, `--host`, `--commit`, `--sweep`,
  `--trace`, `--save-wav`, `--wav`, `--runs`, `--seconds`), `.ai-workflow/REALTIME-PLAN.md`.

**DROPPED QUESTION (2026-11-28, after the Azure probe): "Build the full real-time
feature anyway?"** (buttons: "Yes, build it" / "Keep near-live"). Context given to them: probe
GATE FAIL at 500 ms — commit->completed ~630 ms flat at every `delay` and any length; about equal to
batch for short dictations, better for long ones; live words ~1.2 s behind vs near-live ~1.5 s;
$1.02/h vs ~$0.80-1.00/h; model lives to 2028-02 vs 2027-06; still inside PRODUCT G1 p50 < 800 ms.
- **If "Yes, build it":** continue `.ai-workflow/REALTIME-PLAN.md` steps 3, 6-14 (steps 4 and 5 are
  done; step 3 is partly done as a PROVISIONAL block in `models.rs`). Delegate J steps with full
  briefs to tier-sonnet (main session must not edit code). Update the plan's G1 claim: realtime does
  NOT restore 600 ms; record the probe numbers in the DECISIONS entry. Ask before committing.
- **If "Keep near-live":** ask whether to commit the probe + resampler `to_rate` + deps anyway (useful
  evidence; harmless) or revert them; write a DECISIONS entry "realtime evaluated, not adopted" with
  the probe numbers; delete the `gpt-live-transcribe` deployment only if the user wants (their portal
  action). Then resume near-live: check 5 (tray toggle off → classic pill), then the G1 A/B.
- Also offer (either way): commit the probe changes — uncommitted now: `Cargo.lock`,
  `crates/capture-core/Cargo.toml`, `src/audio/resample.rs`, `src/stt/models.rs`,
  `examples/realtime_check.rs`, `.ai-workflow/REALTIME-PLAN.md`.

**DONE 2026-11-28 since the earlier question:** user chose realtime; near-live COMMITTED as
`a149866` (not pushed); tier-opus plan → `.ai-workflow/REALTIME-PLAN.md`; user looked at
MAI-Transcribe (1.5 deprecated 2026-12-19, can't stream; MAI-Transcribe-2-Streaming is preview,
streaming price unpublished — notes in the plan) then deployed `gpt-live-transcribe` (Global
Standard) themselves; probe built (`examples/realtime_check.rs`), fixed for multi-item + `--trace`,
`--save-wav`, per-channel peaks, rms/s; sweep run by main session on a TTS WAV → GATE FAIL.
Probe command: `cargo run --release -p capture-core --example realtime_check -- [--wav <path>]
[--sweep] [--delay minimal|low|medium] [--runs N] [--seconds N] [--trace] [--save-wav <path>]`.
Working endpoint: host `ai-joyeesen-5297.cognitiveservices.azure.com`, `/openai/v1/realtime?intent=
transcription`, `language` field. Key resolves via Credential Manager (not in shell env; `az` is
logged into a different subscription, `DEV.SAP-PermanentLab.DEV`, so `az` can't list this resource).
Unresolved: user's mic run truncated text ("When it says speak now, talk") — attributed to late
start/cut-off of the 6.8 s recording, NOT re-tested on mic; first delta 4.5 s on mic vs 1.2 s on TTS.

**PREVIOUS (near-live, paused): finish the near-live transcript.** Live checks 1-4 PASSED (see top block item 10).
1. If "Keep near-live": ask the lag question if still unclear, then check 5 (tray → untick "Show
   words while speaking" → dictate → classic small pill), ONE PER MESSAGE.
2. If "Look into realtime": send to tier-opus for a plan (WebSocket streaming client for
   `gpt-live-transcribe`, deployment availability in their region, whether it replaces near-live and
   the batch final, invariant 7 table entries, G1 back to 600 ms). Show the plan before building.
   Near-live code stays usable either way — commit it first if the user agrees.
3. Ask before committing (user approves commits per action). Commit the near-live work + docs;
   exclude `status-out.txt` and `.claude/worktrees/`.
4. G1 A/B (20 off, 20 on) via `target\release\capture.exe --console`, record numbers in the
   DECISIONS entry. Optional visual parks: `cargo run -p capture-overlay --example states`.

**OLDER (historical) — THE SINGLE NEXT STEP: wait for the user's answer to one question, then commit.**

They were asked to run `target\release\capture.exe --status` in a PowerShell window and say
whether the status lines appear on screen.
- **If yes** — nothing more to do there. Commit the sixteenth session's work (see "Files touched
  — SIXTEENTH session"; `console.rs` and `single.rs` are untracked). Nothing has been pushed.
- **If no** — the output is going somewhere nobody reads. Change `console::imp::init`'s
  `Need::Output` arm to allocate its own console instead of attaching to the parent, which makes
  every setup command open a small window that pauses on exit. `setup.ps1` is unaffected either
  way, because it redirects explicitly.

They may also want a second reboot as final proof: log out and back in, and confirm a tray icon
with no window. The Startup shortcut is installed and points at the current build.

---

**RESOLVED IN THE SIXTEENTH SESSION — see the block at the top of this file.** The finding below
was correct about the symptom and wrong about the cause: Whispr's `Run` value survived the same
period, so it was not a sweep of unsigned exes under `C:\GenAI`. Launch at login is now a
Startup-folder shortcut. Keep the text below as the evidence trail; do not act on its
instructions.

**THE (HISTORICAL) LIVE FINDING: `--install-startup` does not stick on this machine.**

The user ran `--install-startup` on 08-10 and **both they and `--status` confirmed it on**. Roughly
an hour later `HKCU\...\Run` had **no Capture value at all**. Nothing in this session removes it:
`startup::tests::startup_round_trip` is `#[ignore]` and reported ignored in every run.

**Evidence, not conclusion.** The prototype's `Whispr` value **survived** in the same key, so this
was not a blanket clear-out. The machine runs **Admin By Request** (`ABR Switchback` in the same
Run key) and is corporate-managed. A freshly built unsigned exe under `C:\GenAI\` registering for
login is a plausible target for endpoint security, and `CLAUDE.md`'s "Sensitivities" section
predicted exactly this class of friction.

**The user was asked to re-run `--install-startup` and watch whether it survives a day or two.**
Get that answer before doing anything else here. If it vanishes again:
- **Do not work around it.** Signing the binary is the real fix and is a Phase 7 item.
- **It becomes a product fact worth writing down** — launch-at-login is unreliable on managed
  machines — and belongs in `README.md`'s troubleshooting table and in `DECISIONS.md`.
- Consider whether `--status` should say "registered, but the entry is gone" rather than a bare
  "off", since silent disappearance is the whole problem.

---

**Two smaller items still waiting on the user. Neither is code.**

1. **The icon verdict.** They were asked to run `target\release\capture.exe` and confirm a blue
   microphone appears by the clock, then right-click → Pause and confirm it greys out. **If they
   want it changed, that is the `$Geometry` table or the two `Color` lines at the top of
   `make-icons.ps1`, then re-run the script and `cargo build --release`.** Do not redraw it in code.
2. **The GitHub repo, awaiting an explicit yes.** Proposed verbatim, nothing else:
   - `gh repo create capture --private --source=. --remote=origin`
   - `git push -u origin main`
   **Private is not negotiable while `models.rs` names their Azure resource.** If they decline,
   remove the "or by cloning it" hedge from README step 2 instead.
3. **Immediately after a successful push:** the README is out of step with the transport. Step 2
   currently says copy the folder and hedges about cloning, and **git is not in step 1**. Add git to
   the install step and replace step 2 with the real `git clone <url>` line. Someone following the
   guide on a clean machine otherwise hits `git: command not found`.

**THEN, in priority order:**

1. **Phase 5 — durability. The next real phase.** Invariant 12: spool audio to disk before the first
   network call, so a failed dictation survives a restart. `PRODUCT.md` §7.1 puts `queue` under
   `crates/capture-core/src/`. This is now the largest live gap, and daily use raises its cost.
2. **Plan Step 12's live measurement** — 20 dictations with refine on, recording the split latency
   report, skip rate and rejection rate. **This is now cheap**, because the user is dictating for
   real rather than staging a measurement session. Pass: `meets_g1()` still true, skip rate 60-85%,
   rejection rate <5%, refined-subset p95 <1200 ms. It is Phase 4's exit criterion.
3. ~~**The formal written deferral of rolling partial transcripts**~~ — superseded 2026-11-27:
   built as near-live partials from the batch deployment (DECISIONS.md, same date).
4. **Plan Step 14 (pre-transcription biasing)** — deliberately last, and the strongest candidate to
   split out of Phase 4 entirely. A `prompt` hint can leak into the transcript and nothing validates
   transcription output the way the gate validates refiner output.
5. **Phase 6 polish that the app shell made obvious:** vocabulary and snippets still come from
   `CAPTURE_VOCAB` / `CAPTURE_SNIPPETS` environment variables — which have **exactly the same
   "invisible to a double-clicked exe" problem the API key just had**, and the same fix shape.
   **Nobody has raised this yet; it is a genuine hole.** (The stock-icon half of this item was
   closed in `5a27d53`.)

---

## Subagent tiers (workflow, not Capture code)

Three tier agents in `C:\Users\joyee.sen\.claude\agents\` — `tier-haiku.md`, `tier-sonnet.md`,
`tier-opus.md`. **Verified working 2026-08-02**: each self-reported a distinct model, so the
`model:` frontmatter genuinely takes effect and delegating *is* the model choice.

**Measured cost floor (do not re-derive).** A subagent answering one sentence with zero tool calls
still burned 14k-34k tokens; a real one-symbol lookup cost 27,298. Consequences:
- Delegation **increases** total tokens. It saves *money* only when the subagent's work exceeds ~25k.
- The real win is context isolation: a wide search adds ~1k to the parent instead of 40k, and parent
  size is re-billed every turn.
- So: delegate wide searches and self-contained multi-file work; do small lookups and single-file
  edits inline. **The Phase 4 plan (149k in the subagent, ~4k in the parent) is the archetype of a
  good delegation.**

**NOTE: this session's harness said "do not spawn agents unless the user asks", which overrides the
global `CLAUDE.md` routing table.** The app shell was built inline and that was correct. Check the
active harness instructions before assuming the tier table applies.

**Keeping the tiers available is nearly free** — all three definitions measured **649 tokens**
combined. Never remove them for cost reasons; the expense is the cold start when one runs.

**Bigger cost lever than tiering: context size.** Checkpoint-and-`/clear` after each finished piece
of work saves more than tier routing does. Measured 2026-08-03: `/context` reported 393.9k used, of
which **365.9k (93%) was conversation messages**. **The `claude-api` skill is the single most
expensive thing invoked so far** — 100k+ tokens of reference that stay for the session. Its own SKIP
rule applies here: a grep for `openai` hits `crates/capture-core/src/stt/`, so **skip it in this
repo** rather than invoking it.

**The context hook detects; it never clears.** By design it tells the assistant to checkpoint and
then tell the user — `/clear` stays the user's command.

**Effort recommendation for this repo** (Opus 5 supports low/medium/high/xhigh/max):
`xhigh` for Win32 debugging, `unsafe`, and invariant-sensitive changes; `medium` for docs, tests and
following an existing pattern; `low` for lookups and config edits. Keep Opus 5 as the parent
regardless — the parent routes and holds the re-billed context.

Pricing (per 1M tokens): Opus 5 $5/$25, Sonnet 5 **$2/$10 introductory only through 2026-08-31,
then $3/$15**, Haiku 4.5 $1/$5. Cache reads ~0.1x, writes ~1.25x.

---
## Mechanical snapshot — 2026-12-07 13:42 UTC (auto compact)
_Auto-extracted from the transcript. Facts only, no rationale._

### Files touched
- `C:\GenAI\capture\.ai-workflow\MIC-FOLLOW-PLAN.md`
- `C:\GenAI\capture\.claude\context\CHECKPOINT.md`
- `C:\GenAI\capture\CLAUDE.md`

### Commands run
- `head -c 9000 .claude/context/CHECKPOINT.md`
- `cd /c/GenAI/capture && head -c 9000 .claude/context/CHECKPOINT.md`
- `cargo test --workspace 2>&1 | grep -E "^test result|FAILED|panicked|error(\[|:)" ; echo "---CLIPPY---"; cargo clippy --workspace --all-targets 2>&1 | grep -E "^(warning|error)" | sort | uniq -c`
- `cd /c/GenAI/capture && cargo test --workspace 2>&1 | grep -E "^test result|FAILED|panicked|error(\[|:)" ; echo "---CLIPPY---"; cargo clippy --workspace --all-targets 2>&1 | grep -E "^(warning|error)" | sort | uniq -c`
- `grep -n "^## " .ai-workflow/DECISIONS.md | tail -3 && tail -40 .ai-workflow/DECISIONS.md && echo ---- && grep -n "audio/engine.rs\|audio/device.rs\|audio/preroll\|state.rs\|src/single.rs\|src/cli.rs\|hotkey/" CLAUDE.md`
- `cd /c/GenAI/capture && grep -n "^## " .ai-workflow/DECISIONS.md | tail -3 && tail -40 .ai-workflow/DECISIONS.md && echo ---- && grep -n "audio/engine.rs\|audio/device.rs\|audio/preroll\|state.rs\|src/single.rs\|src/cli.rs\|hotkey/" CLAUDE.md`
- `cat >> .ai-workflow/DECISIONS.md <<'EOF'`
- `cd /c/GenAI/capture && cat >> .ai-workflow/DECISIONS.md <<'EOF'`
- `wc -l .claude/context/CHECKPOINT.md && grep -n "^## " .claude/context/CHECKPOINT.md && grep -n -A3 "^## Next action" .claude/context/CHECKPOINT.md`
- `cd /c/GenAI/capture && wc -l .claude/context/CHECKPOINT.md && grep -n "^## " .claude/context/CHECKPOINT.md && grep -n -A3 "^## Next action" .claude/context/CHECKPOINT.md`
- `for i in 1 2; do echo "=== run $i"; cargo test --workspace 2>&1 | grep -E "^test result|FAILED|panicked|^error" ; done; echo "---CLIPPY---"; cargo clippy --workspace --all-targets 2>&1 | grep -E "^(warning|error)" | sort | uniq -c`
- `cd /c/GenAI/capture && for i in 1 2; do echo "=== run $i"; cargo test --workspace 2>&1 | grep -E "^test result|FAILED|panicked|^error" ; done; echo "---CLIPPY---"; cargo clippy --workspace --all-targets 2>&1 | grep -E "^(warning|error)" | sort | uniq -c`
- `python - <<'EOF'`
- `cd /c/GenAI/capture && python - <<'EOF'`

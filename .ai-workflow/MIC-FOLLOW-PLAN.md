# Mic-follow fix — plan (tier-opus, 2026-12-07)

Status: PLAN ONLY, awaiting user approval. Nothing built.

## Summary (plain English)

The mic stopped working because Capture opened it once and then ignored every warning that it had
broken. The audio library (cpal) already sends those warnings (mic switched, mic gone, stream
crashed). Capture just added them to a counter nobody read.

The fix has five parts:
1. Capture listens to those warnings and reopens the microphone on its own while you are not dictating.
2. It keeps a simple "is sound still arriving?" check, which also covers waking from sleep.
3. If the mic sends pure silence or stops in the middle of a dictation, the pill says so in plain
   words. That silence is never sent off to be turned into text.
4. A missing mic at login, or a failed "Resume", no longer crashes Capture. Today both do.
5. Every mic event is written to a small log file (`%LOCALAPPDATA%\Capture\mic.log`), so the next
   failure can be explained.

No new background threads. All checking runs inside the app's existing 25 ms loop.

## What was found

- `capture-core/src/audio/device.rs:150-154`: cpal's error callback only increments an
  `Arc<AtomicU64>` that nothing else holds.
- `engine.rs:110-136, 218-229`: device opened only in `start()` and `resume()`.
- `engine.rs:390-414`: `level` only written when samples arrive; a dead stream freezes the meter.
- `capture-app/src/session.rs` fatal `?`s: line 153 `AudioEngine::start(...)?` (no mic at login
  kills the app), line 250 `engine.begin(...)?`, line 372 `engine.resume()?`. All reach
  `main.rs:124-126` -> `console.fatal` + `exit(1)`.
- `session.rs:87-89`: origin of "empty transcript; saved audio remains available" — silence reaches
  the network today.
- cpal 0.18.1 (`Cargo.lock:146-149`):
  - `wasapi/device.rs:354-359, 1333-1336`: `default_input_device()` opens Windows' virtual default
    capture device (`DEVINTERFACE_AUDIO_CAPTURE`) — Windows auto stream routing (Win10 1607+).
  - `wasapi/stream.rs:113-190`: cpal registers its own `IMMNotificationClient` per default-device
    stream; `eConsole` role only; reports `ErrorKind::DeviceChanged` through our error callback and
    keeps running (`stream.rs:701-729`).
  - `stream.rs:634-636`: any data-path error is reported once, then cpal's capture thread exits for
    good.
  - `stream.rs:711` waits `INFINITE` — a stream can stall silently.
  - `stream.rs:742-775` ignores `AUDCLNT_BUFFERFLAGS_SILENT`.
  - `device.rs:634`: `default_input_config()` activates with no timeout; `build_input_stream`'s 4th
    arg is a timeout and we pass `None`.
  - `ErrorKind` is `#[non_exhaustive]`, read via `Error::kind()`.
- Dec 7 recording was discarded; no audio left. Which mechanism hit (dead thread / stall / zeros) is
  unproven; plan covers all three.
- No `IMMNotificationClient` feature in our `windows` 0.62 features; not needed.
- `.claude/worktrees/agent-*` holds stale crate copies — edit only `C:\GenAI\capture\crates\...`.

## Approach

1. cpal error callback reports a fault kind into a fresh per-stream atomic (invariant 1 holds).
2. Consumer thread publishes last-sample time plus peak/silence stats for the current take.
3. App's 25 ms loop calls `engine.maintain()`, which runs pure `health::decide` and reopens if needed.
   - Reopen while idle on: reported fault, stall >= 1 s, wall-clock jump >= 10 s (slept), or 3 s of
     idle exact silence (once per episode).
   - Never reopen while paused (privacy). Never reopen while recording.
4. No mic openable -> `Unavailable` state; retry every 1 s for 30 s, then every 3 s.

Mic change mid-take: take finishes on whatever the stream delivers; no mid-take switch/splice (spool
is one format). Reopen after release. Take fails only if Starved (< 50% expected samples) or Silent.
A plain DeviceChanged does not fail a take.

Rejected: own IMMNotificationClient (cpal already has one); power-broadcast hook (stall + gap checks
cover resume); dedicated health thread (invariant 3 cost); mid-take device switch; failing every
DeviceChanged take; sending silent takes to STT.

## Plan

Ordering: Steps 1, 6, 7 can start together. Step 2 after Step 6 (both `session.rs`). Steps 3 and 4
parallel after Step 2. Then 5, then 8, then 9. `session.rs`: Steps 2, 6, 8 — never concurrent.
`engine.rs`: Steps 2, 3 sequential. `tests/audio_engine.rs`: Steps 2, 5 sequential.

Done for every step: `cargo test --workspace` green; `cargo clippy --workspace` no warnings beyond
the 6 existing.

1. **New pure module `capture-core/src/audio/health.rs` + `audio/mod.rs`** (`pub mod health;`,
   re-exports). No I/O, no threads.
   - `FaultKind { DeviceChanged, DeviceLost, StreamInvalidated, Other }`.
   - `StreamFault`: Arc of atomics (u8 last kind, u64 count, bool pending). `report(kind)` lock-free,
     allocation-free. `take() -> Option<FaultKind>` clears pending; `count()`. Doc: called from
     cpal's realtime thread.
   - `HealthPolicy` (Default): stall_after 1 s; sleep_gap 10 s; idle_silence_reopen 3 s;
     min_reopen_interval 500 ms; retry 1 s for 30 s then 3 s; silence_peak 1e-5 (~-100 dBFS);
     take_notice_after 1.5 s; min_judged_take 300 ms; starved_ratio 0.5. Comment: guesses, tune live.
   - `SilenceTracker`: pure peak tracker + consecutive |x| <= silence_peak count; batch-split
     invariant.
   - `TakeSignal { live_samples, expected_samples, live_peak, elapsed }`,
     `classify_take(&TakeSignal, &HealthPolicy) -> TakeVerdict { Ok, Silent, Starved }`. Starved wins
     over Silent. Takes < min_judged_take are Ok. "Live" = after key press, excluding pre-roll.
   - `Snapshot`, `decide(&Snapshot, &HealthPolicy, now: Millis) -> Decision { None,
     Reopen(ReopenReason), Retry, WarnDuringTake(TakeWarning) }`. Plain DeviceChanged during a take
     -> no warning.
   - `ReopenReason { DeviceChanged, DeviceLost, StreamError, Stalled, Resumed, SilentStream, Startup,
     UserResume }`, `TakeWarning { NoSound, Stopped }`.
   - `MicHealth` snapshot with `summary()`: stream_errors total, last fault, reopens,
     reopen_failures, stalls, silent_takes, starved_takes.
   - Unit tests: paused+fault -> None; recording+fault -> no reopen, reopen after take; idle fault ->
     Reopen; stall just under vs at threshold; wall gap -> Resumed; idle silence reopens once until
     sound returns; rate limit; retry cadence; all-zeros -> Silent; 3e-5 noise -> Ok; 30% samples ->
     Starved; short take -> Ok; batch-splitting equal; StreamFault from another thread seen exactly
     once.
   - Done: new tests pass, no other file changes.

2. **Engine state part A: `engine.rs`, `audio/mod.rs`, + call-site fixes.** After Step 1 (and 6).
   - `OpenStream` gains `fault: StreamFault` (fresh per open) and `device: Option<String>`.
   - Replace `stream: Option` with `enum Mic { Open(handle, StreamFault), Paused, Unavailable {
     attempts, next_retry, last_error } }`.
   - `start()` lenient: open failure -> Unavailable + consumer `Command::Pause`. Only thread spawn
     failure returns Err. Add `start_with(source, preroll, HealthPolicy)`.
   - `format() -> Option<DeviceFormat>`. `is_paused()` = Mic::Paused only; add `is_available()`.
   - `begin()` -> new `EngineError::NoMicrophone(String)` when unavailable; Paused stays Paused.
   - `resume()` open failure -> Unavailable (retrying), returns `Err(DeviceOpen)`; engine usable.
   - `pause()` from Unavailable -> Paused, stops retries.
   - `FakeSource`: fresh StreamFault and `device: Some("fake")` per open; pacing unchanged.
   - Call sites: `examples/mic_check.rs:13` handle None ("no microphone");
     `tests/audio_engine.rs:40, 435, 439` wrap in `Some(..)`; `session.rs:247` if `format()` None ->
     `fail(&overlay, "Microphone unavailable. Plug one in or pick one in Sound settings.", false)`,
     `start_failed = true`, `hook.post(Event::Cancel)?`, `continue`. Make `engine.begin` and
     `engine.resume` non-fatal with same message; if `begin` fails after `queue.begin`, call
     `queue.remove(&id, false)`.
   - Done: existing tests pass except the three `Some(..)` edits.

3. **Engine health part B: `engine.rs` only.** After Step 2.
   - Consumer publishes via Arc atomics: last-sample time, idle exact-silence run, live take peak +
     live sample count. On stall sets level 0. Rebind resets all.
   - `Active` tracks `began: Instant`, live samples, live peak (excluding pre-roll).
   - `FinishedRecording` gains `signal: TakeSignal`, `verdict: TakeVerdict`,
     `fault: Option<FaultKind>`.
   - `maintain() -> Option<MicEvent>` + `maintain_at(now: Millis, wall: SystemTime)`. Builds
     Snapshot, calls decide, executes. Reopen: drop old handle (joins threads), open with new ring,
     send Rebind, time it. Retry from Unavailable. During-take warnings latched once per take.
   - `ensure_open() -> Result<(), EngineError>`: runs pending fault reopen or immediate retry now
     (called at key-down).
   - `health() -> MicHealth` (totals include replaced streams).
   - `MicEvent { Reopened{reason, format, device, took}, Unavailable{reason, error},
     Restored{format, device, took}, DuringTake(TakeWarning), SoundReturned }`.
   - Done: Step 2 tests pass; healthy FakeSource `maintain()` returns None forever.

4. **Real device: `device.rs` only.** After Step 2; parallel with 3.
   - Per-open StreamFault into `build_stream`. `on_error` maps `e.kind()`: DeviceChanged ->
     DeviceChanged; DeviceNotAvailable -> DeviceLost; StreamInvalidated -> StreamInvalidated;
     RealtimeDenied ignored; else -> Other. Then `report(kind)`. No formatting/logging. Doc note:
     dropping cpal's Error frees cpal's string, error paths only.
   - Move all cpal calls onto the `capture-audio-device` thread (default_host,
     default_input_device, default_input_config, description().name(), build, play).
   - `build_input_stream` timeout `Some(Duration::from_secs(2))`.
   - Caller waits `recv_timeout(5 s)`. On timeout: set close, keep JoinHandle in
     `DefaultInputDevice.pending`, return `Err(DeviceOpen("timed out opening the microphone"))`.
     Next `open()` joins pending if finished, else refuses "previous open still pending". Small
     generic deadline helper, unit-tested with a sleeping closure. Drop joins pending only if
     finished.
   - Done: tests + clippy; `cargo run -p capture-core --example mic_check` prints a format and
     non-zero pre-roll.

5. **Headless tests: `tests/audio_engine.rs`, `tests/leaks.rs`.** After 3 and 4.
   - Test-local time-paced source; wrappers around FakeSource keeping each open's StreamFault;
     `start_with` with short policy values.
   - Cases: idle fault -> reopen, format follows new source, pre-roll new-device only; paused fault
     never calls open(); mid-take fault -> no reopen until end, `finished.fault` set, next maintain
     reopens; stalling source (repeat:false) -> Stalled reopen, level 0; all-zero -> DuringTake(NoSound)
     once, verdict Silent; 1e-4 amplitude -> Ok; source stopping mid-take -> Starved; always-failing
     source: start ok, begin NoMicrophone, then Restored and begin works; resume failure Err then heals.
   - leaks.rs: `two_hundred_reopens_leak_no_threads`, `an_unavailable_engine_retrying_leaks_nothing`
     using `exclusive()` and `thread_count()`.
   - Done: all pass, thread count back to baseline.

6. **Overlay notice: `capture-overlay/src/state.rs`, `render.rs`, `examples/states.rs`, + the two
   `Recording {..}` constructors in `session.rs` (`notice: None`).** Independent of core.
   - `Recording { since, locked, notice: Option<RecordingNotice> }`, overlay-owned
     `enum RecordingNotice { NoSound, MicStopped }` (invariant 15).
   - Copy: NoSound "No sound from the mic. Is it muted?"; MicStopped "Mic disconnected. Release to
     stop."
   - `render.rs`: notice replaces meter + hint; dot and timer stay.
   - Fit test like `the_failure_message_column_fits_a_real_provider_error` for both strings vs
     `DEFAULT_WIDTH_DIP`.
   - `states.rs`: `recording-nosound`, `recording-lost`.
   - Done: tests + clippy; `cargo run -p capture-overlay --example states -- recording-nosound`.

7. **Tray status: `capture-app/src/tray.rs` only.** Independent.
   - `enum TrayStatus { Running, Paused, NoMicrophone }`, `set_status()`; replace `WM_TRAY_PAUSED`
     with a status message. Menu label depends only on Paused. Icon = paused icon for Paused and
     NoMicrophone. Tooltip: "Capture: microphone unavailable. Plug one in." Keep `set_paused(p)` as
     wrapper. Extend tooltip tests.
   - Done: tests pass incl. `the_tray_starts_and_shuts_down_cleanly`.

8. **Wiring: new `capture-app/src/miclog.rs`, `main.rs` (`mod miclog;`), `session.rs`.** After 3,
   4, 6, 7.
   - `miclog::write(kind, detail)`: `<unix secs> mic <kind> <detail>` (style of overlay.log,
     `window.rs:782-818`), to `%LOCALAPPDATA%\Capture\mic.log` + `eprintln!`. Max 200 lines per run;
     rotate to `mic.log.old` if > 256 KB at startup. Format, reason, device name, counts only —
     never audio or text.
   - `session.rs`: startup log line (device + format or "unavailable"). Call `engine.maintain()`
     every loop iteration before `set_level`; per MicEvent: log, update tray (Paused > NoMicrophone
     > Running), if recording re-show `Recording{since: started, locked, notice}` (track `locked`
     from `Action::Locked`, reset at StartCapture; SoundReturned clears notice). No pill for idle
     reopens.
   - At StartCapture: show pill, then `engine.ensure_open()`; failure -> Step 2 non-fatal path.
   - At StopAndProcess, branch on verdict before worker:
     - fault other than plain DeviceChanged, or Starved: existing "saved with errors" branch
       (`session.rs:303-320`), reason "The mic stopped while recording. What was captured is
       saved." (retryable).
     - Silent: queue item Failed, reason "no sound from microphone"; `fail(&overlay, "No sound
       reached Capture. Check the mic isn't muted.", false)`; `held = Some(Held{accepts:false,..})`
       so ✕ deletes; `gate.finish()`. No network call.
     - Log each verdict.
   - `Action::OpenAudioStream`: resume Err -> log, tray NoMicrophone, `fail(.., "Microphone
     unavailable. Capture will keep trying.", false)`.
   - Add `engine.health().summary()` to the every-5-dictations report.
   - Done: tests + clippy; live check 1 works.

9. **Docs (main session).**
   - DECISIONS.md: "2026-12-07 - The microphone follows Windows: reopen on fault, stall and resume;
     silent takes never reach STT". Decision = Approach. Reason = 6-day bug; cpal auto-routes and
     notifies but we discarded it; dead stream permanent (`stream.rs:634`); three fatal `?`s.
     Alternatives = rejected list. Tradeoff: up to ~0.75 s pre-roll lost right after a reopen; a
     reopen can block the app loop up to 5 s; thresholds are guesses; ✕ on a silent take deletes it
     (no speech in it); polling 1-3 s while no mic; root mechanism unproven, mic.log will settle it.
     Applies to: all Step 1-8 files.
   - CLAUDE.md structure: add `src/audio/health.rs`; amend `device.rs`, `engine.rs`, `state.rs`;
     add `capture-app/src/miclog.rs`.
   - Optional: PRODUCT.md §8.1 Recording row notice.

## Risks

- Root cause unproven (dead thread / stall / zeros); all covered; mic.log will name it.
- Windows noise suppression may emit exact zeros between words -> "No sound" notice may flash at
  take start; final verdict uses whole take.
- cpal ignores `AUDCLNT_BUFFERFLAGS_SILENT`; non-zero garbage in silent packets would be missed.
- Capture format after a reroute unverified; a take spanning a default change could be garbled.
- Whether `Instant` (QPC) counts during sleep is unverified -> gap check uses SystemTime; a manual
  clock change causes one harmless reopen.
- Reopen blocks the app loop (Bluetooth 1-2 s); key press during reopen gets short pre-roll.
- "Unavailable" may mean held exclusively by another app (DAW) — copy says "unavailable".
- cpal follows only eConsole default; changing only the communications default does nothing.
- Choosing a Bluetooth headset mic forces hands-free playback mode (outside our control).
- Thresholds unmeasured; tune from mic.log.

## Verification

Automated: `cargo test --workspace`; `cargo clippy --workspace` (exactly 6 old warnings);
`cargo run -p capture-core --example mic_check`.

Live checks — ONE PER MESSAGE. After a failing step ask for:
`Get-Content $env:LOCALAPPDATA\Capture\mic.log -Tail 20`

0. Quit Capture (tray). In PowerShell in `C:\GenAI\capture`: `cargo build --release -p capture-app`.
   Double-click `C:\GenAI\capture\target\release\capture.exe`.
1. Notepad: hold key, say "testing one two three", release -> text appears.
2. Settings > System > Sound > Input, choose a different mic; dictate -> text appears.
3. Switch back; dictate -> text appears.
4. While idle, unplug the headset/USB mic in use; dictate -> text appears (built-in mic).
5. Plug back in, wait 5 s, dictate -> text appears.
6. Settings > Privacy & security > Microphone, turn off desktop apps access; hold key, speak 3 s ->
   pill says "No sound from the mic..." or "Microphone unavailable"; no "empty transcript".
7. Turn it back on, wait 5 s, dictate -> text appears.
8. Disable the mic (Sound settings > mic > Don't allow); hover tray -> "microphone unavailable".
   Re-allow -> tooltip normal within seconds.
9. Start > Power > Sleep; wake, sign in, dictate -> text appears.
10. Double-tap to lock; talk, unplug headset mic, talk 2 s more, press key -> "Mic disconnected",
    then Failed pill with Retry. Next dictation works.
11. Tray Pause then Resume; dictate -> text appears.
12. A normal working day with a sleep and a dock/undock; dictate -> text appears.

Sources: Microsoft Learn — Automatic Stream Routing; ActivateAudioInterfaceAsync;
DEVINTERFACE_XXX GUIDs. cpal 0.18.1 source in the local cargo registry.

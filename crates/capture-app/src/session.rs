//! Responsive application loop. Network work cannot inject: only this loop owns delivery.
//! A queue ID is retained through every outcome, and recovery binds a fresh target through
//! the dictate hotkey before showing an unconditional preview.
use crate::tray::{self, TrayCommand};
use crate::miclog;
use capture_core::audio::{
    AudioEngine, DEFAULT_PREROLL, DefaultInputDevice, FaultKind, MicEvent, MonoAudio, Outcome,
    Resampler, TakeSignal, TakeVerdict, TakeWarning,
};
use capture_core::hotkey::{Binding, HotkeyHook, ProcessingGate};
use capture_core::inject::{Injection, Method};
use capture_core::metrics::{Counters, Latencies, Stage, Timeline};
use capture_core::ptt::{Action, Event};
use capture_core::queue::{Queue, Status};
use capture_core::stt::{AzureTranscriber, Transcriber};
use capture_core::target::TargetIdentity;
use capture_core::transform::{
    AzureRefiner, Pipeline, RefineOutcome, SignalContext, TextRefiner, detect, should_refine,
};
use capture_overlay::{Overlay, OverlayEvent, OverlayState, RecordingNotice};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

struct Job {
    id: String,
    samples: Vec<f32>,
    generation: u64,
    timeline: Option<Timeline>,
}
enum WorkEvent {
    Refining { id: String, generation: u64 },
    Finished(ResultItem),
}
struct ResultItem {
    id: String,
    generation: u64,
    result: Result<capture_core::transform::Outcome, String>,
    timeline: Option<Timeline>,
}
struct Pending {
    id: String,
    target: Option<TargetIdentity>,
    preview: bool,
    generation: u64,
}
struct Held {
    generation: u64,
    accepts: bool,
    id: String,
    text: Option<String>,
    target: Option<TargetIdentity>,
    blocked: bool,
}

/// One bounded network thread for the lifetime of the app. Requests have finite provider
/// timeouts; cancellation prevents later stages and delivery. Drop closes the channel and
/// joins, so there are no per-dictation detached threads.
struct Worker {
    tx: Option<mpsc::SyncSender<Job>>,
    rx: mpsc::Receiver<WorkEvent>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Worker {
    fn start(
        transcriber: Box<dyn Transcriber>,
        pipeline: Pipeline,
        refiner: Option<Box<dyn TextRefiner>>,
        gate: Arc<ProcessingGate>,
    ) -> Self {
        let (tx, jobs) = mpsc::sync_channel::<Job>(1);
        let (results, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("capture-processing".into())
            .spawn(move || {
                while let Ok(mut job) = jobs.recv() {
                    let result = (|| {
                        if !gate.is_current(job.generation) {
                            return Err("cancelled before upload".into());
                        }
                        let raw = transcriber
                            .transcribe(&job.samples, MonoAudio::format())
                            .map_err(|e| e.to_string())?;
                        if let Some(t) = job.timeline.as_mut() {
                            t.mark(Stage::Transcribe);
                        }
                        if !gate.is_current(job.generation) {
                            return Err("cancelled during transcription".into());
                        }
                        if raw.trim().is_empty() {
                            return Err("empty transcript; saved audio remains available".into());
                        }
                        let peek = pipeline.run(raw.trim());
                        let signals = detect(&peek.text, &SignalContext::default());
                        if refiner.is_some()
                            && should_refine(&signals, peek.report.snippet_expanded, &peek.text)
                        {
                            let _ = results.send(WorkEvent::Refining {
                                id: job.id.clone(),
                                generation: job.generation,
                            });
                        }
                        let out = pipeline.run_with(
                            raw.trim(),
                            &SignalContext::default(),
                            refiner.as_deref(),
                        );
                        if let Some(t) = job.timeline.as_mut() {
                            t.mark(Stage::Transform);
                        }
                        Ok(out)
                    })();
                    if results
                        .send(WorkEvent::Finished(ResultItem {
                            id: job.id,
                            generation: job.generation,
                            result,
                            timeline: job.timeline,
                        }))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .expect("processing thread");
        Self {
            tx: Some(tx),
            rx,
            thread: Some(thread),
        }
    }
    fn send(&self, job: Job) -> Result<(), String> {
        self.tx.as_ref().unwrap().try_send(job).map_err(|_| {
            "previous processing request is still finishing; recording saved, retry shortly".into()
        })
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// What the pill says when there is no microphone to record from.
const NO_MIC: &str = "Microphone unavailable. Plug one in or pick one in Sound settings.";
/// Shown when Resume could not open the microphone.
const NO_MIC_RESUME: &str = "Microphone unavailable. Capture will keep trying.";
/// Why a take that lost its microphone is kept (invariant 12: it stays retryable).
const MIC_STOPPED_REASON: &str = "The mic stopped while recording. What was captured is saved.";
/// Queue reason and pill text for a take that held only silence.
const SILENT_REASON: &str = "no sound from microphone";
const SILENT_MSG: &str = "No sound reached Capture. Check the mic isn't muted.";

/// What to do with a finished take before it reaches transcription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TakeBranch {
    /// Normal processing. Includes a fault of `DeviceChanged` or `Other` alone: Windows
    /// reroutes on a default-device change, and a harmless glitch must not fail a dictation.
    Proceed,
    /// The stream died or starved. Keep the audio, retryable; no transcription now.
    MicStopped,
    /// Nothing but silence. Never sent to transcription.
    Silent,
}

/// Starved wins over Silent, and a dead stream is MicStopped even if it also read silent.
fn take_branch(verdict: TakeVerdict, fault: Option<FaultKind>) -> TakeBranch {
    if verdict == TakeVerdict::Starved
        || matches!(fault, Some(FaultKind::DeviceLost | FaultKind::StreamInvalidated))
    {
        TakeBranch::MicStopped
    } else if verdict == TakeVerdict::Silent {
        TakeBranch::Silent
    } else {
        TakeBranch::Proceed
    }
}

/// The tray status: Paused beats NoMicrophone beats Running.
fn resolve_status(paused: bool, available: bool) -> tray::TrayStatus {
    if paused {
        tray::TrayStatus::Paused
    } else if !available {
        tray::TrayStatus::NoMicrophone
    } else {
        tray::TrayStatus::Running
    }
}

/// What a microphone event does to the tray, or `None` if it does not change it.
fn status_after_event(event: &MicEvent, paused: bool) -> Option<tray::TrayStatus> {
    match event {
        MicEvent::Unavailable { .. } => Some(resolve_status(paused, false)),
        MicEvent::Reopened { .. } | MicEvent::Restored { .. } => Some(resolve_status(paused, true)),
        MicEvent::DuringTake(_) | MicEvent::SoundReturned => None,
    }
}

/// The notice the recording pill should carry after `event`.
fn notice_after_event(
    event: &MicEvent,
    current: Option<RecordingNotice>,
) -> Option<RecordingNotice> {
    match event {
        MicEvent::DuringTake(TakeWarning::NoSound) => Some(RecordingNotice::NoSound),
        MicEvent::DuringTake(TakeWarning::Stopped) => Some(RecordingNotice::MicStopped),
        MicEvent::SoundReturned => None,
        _ => current,
    }
}

fn device_text(device: &Option<String>) -> String {
    device.as_deref().map_or("unknown".into(), |d| format!("{d:?}"))
}

/// One `mic.log` line for an event: (kind, detail). Reasons, names and numbers only.
fn describe_event(event: &MicEvent) -> (&'static str, String) {
    match event {
        MicEvent::Reopened { reason, format, device, took } => (
            "reopened",
            format!(
                "reason={reason:?} device={} rate={} channels={} took_ms={}",
                device_text(device),
                format.sample_rate,
                format.channels,
                took.as_millis()
            ),
        ),
        MicEvent::Unavailable { reason, error } => {
            ("unavailable", format!("reason={reason:?} error={error}"))
        }
        MicEvent::Restored { format, device, took } => (
            "restored",
            format!(
                "device={} rate={} channels={} took_ms={}",
                device_text(device),
                format.sample_rate,
                format.channels,
                took.as_millis()
            ),
        ),
        MicEvent::DuringTake(w) => ("during-take", format!("warning={w:?}")),
        MicEvent::SoundReturned => ("sound-returned", String::new()),
    }
}

/// The `mic.log` detail for a finished take. Numbers only.
fn describe_take(verdict: TakeVerdict, fault: Option<FaultKind>, s: &TakeSignal) -> String {
    format!(
        "verdict={verdict:?} fault={fault:?} live_samples={} expected_samples={} peak={:.6} elapsed_ms={}",
        s.live_samples,
        s.expected_samples,
        s.live_peak,
        s.elapsed.as_millis()
    )
}

/// Put the tray in line with what the engine can really do right now.
fn sync_tray(tray: &tray::Tray, user_paused: bool, engine: &AudioEngine) {
    tray.set_status(resolve_status(
        user_paused || engine.is_paused(),
        engine.is_available(),
    ));
}

pub fn run(
    transcriber: AzureTranscriber,
    pipeline: Pipeline,
    refiner: Option<AzureRefiner>,
    force_preview: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    miclog::init();
    let (queue, warnings) = Queue::open(Queue::default_path()?)?;
    let recovered = queue.list()?.len();
    let mut engine = AudioEngine::start(Box::new(DefaultInputDevice::new()), DEFAULT_PREROLL)?;
    let binding = Binding::dictate_default();
    let (hook, actions) = HotkeyHook::install_tagged(binding)?;
    let gate = hook.processing_gate();
    let worker = Worker::start(
        Box::new(transcriber),
        pipeline,
        refiner.map(|r| Box::new(r) as Box<dyn TextRefiner>),
        gate.clone(),
    );
    let (overlay, events) = Overlay::spawn()?;
    let (tray, commands) = tray::start().map_err(|e| format!("tray icon: {e}"))?;
    match engine.format() {
        Some(f) => miclog::write(
            "startup",
            &format!(
                "device={} rate={} channels={}",
                device_text(&engine.device_name().map(str::to_owned)),
                f.sample_rate,
                f.channels
            ),
        ),
        None => {
            miclog::write(
                "startup",
                &format!("unavailable error={}", engine.unavailable_reason().unwrap_or("unknown")),
            );
            tray.set_status(tray::TrayStatus::NoMicrophone);
        }
    }
    println!("Capture â€” durable dictation; hold {binding} to speak");
    println!(
        "Microphone open for pre-roll. Pause in the tray to close it. Esc cancels processing; the recording is kept."
    );
    println!(
        "Tray â†’ Recover next saved recording, then focus the destination and press the dictate hotkey. Recovery always previews."
    );
    if let Some(warning) = warnings.first() {
        fail(&overlay, warning, false);
    } else if recovered > 0 {
        fail(
            &overlay,
            &format!("{recovered} saved recording(s). Recover next from the tray."),
            false,
        );
    }
    for warning in warnings {
        eprintln!("{warning}");
    }

    let mut recording: Option<String> = None;
    let mut target = None;
    let mut audio: Option<MonoAudio> = None;
    let mut started = Instant::now();
    let mut pending: Option<Pending> = None;
    let mut held: Option<Held> = None;
    let mut selected: Option<String> = None;
    let mut recovery_armed: Option<String> = None;
    let mut recovery_cursor = 0;
    let mut counters = Counters::new();
    let mut latencies = Latencies::new();
    let mut start_failed = false;
    // Pill state for the take in progress, so a re-show keeps both.
    let mut locked = false;
    let mut notice: Option<RecordingNotice> = None;
    // The user chose Pause (tray or hook). Paused beats NoMicrophone in the tray.
    let mut user_paused = false;
    loop {
        // Look after the microphone every iteration, before anything reads its level.
        // An event produced inside `ensure_open` is stored by the engine and returned by
        // the next call here, so it is logged here and only here.
        if let Some(event) = engine.maintain() {
            let (kind, detail) = describe_event(&event);
            miclog::write(kind, &detail);
            if let Some(status) = status_after_event(&event, user_paused || engine.is_paused()) {
                tray.set_status(status);
            }
            if engine.is_recording() {
                notice = notice_after_event(&event, notice);
                overlay.show(OverlayState::Recording { since: started, locked, notice });
            }
        }
        // Drain actions BEFORE accepting network completion. The hook also invalidates
        // the generation synchronously, closing the queued-Esc/result ordering race.
        if let Ok((action, action_generation)) = actions.recv_timeout(Duration::from_millis(25)) {
            match action {
                Action::StartCapture => {
                    start_failed = false;
                    if let Some(p) = pending.take()
                        && let Err(e) = queue.state(&p.id, Status::Cancelled, None, Some("Replaced by a new recording. Recording kept."))
                    {
                        eprintln!("Cannot mark recording as cancelled: {e}");
                    }
                    held = None; // queue remains authoritative, so replacement loses nothing
                    target = TargetIdentity::capture().ok();
                    if let Some(id) = selected.take() {
                        if target.is_none() {
                            fail(
                                &overlay,
                                "No destination window. Select recovery and try again.",
                                false,
                            );
                            continue;
                        }
                        let item = match queue.read(&id) {
                            Ok(item) => item,
                            Err(error) => { fail(&overlay, &format!("Cannot recover this recording: {error}. Select next or discard from tray recovery."), true);
                                held = Some(Held { generation: gate.generation(), accepts: false, id, text: None, target: None, blocked: false }); continue; }
                        };
                        if let Some(text) = item.item.text {
                            let t = target.take().unwrap();
                            present(&queue, &id, text, t, true, &overlay, &mut held, None, Some((&gate, action_generation)))?;
                        } else {
                            recovery_armed = Some(id);
                            overlay.show(OverlayState::Transcribing {
                                since: Instant::now(),
                            });
                        }
                        // The press binds the target. Release starts retry, so the PTT
                        // machine naturally returns to Idle without cancelling the job.
                        continue;
                    }
                    // Show the pill first: queue.begin does disk, encryption, fsync and SQLite
                    // work (up to a 2 s busy timeout), and the pill must appear at key-down
                    // regardless of that latency.
                    started = Instant::now();
                    locked = false;
                    notice = None;
                    overlay.show(OverlayState::Recording {
                        since: started,
                        locked,
                        notice,
                    });
                    // Then make sure there is a working microphone now (a pending reopen
                    // runs here, so the take does not start on a dead stream).
                    if let Err(e) = engine.ensure_open() {
                        miclog::write("keydown", &format!("ensure_open failed: {e}"));
                        sync_tray(&tray, user_paused, &engine);
                        fail(&overlay, NO_MIC, false);
                        start_failed = true;
                        hook.post(Event::Cancel)?;
                        continue;
                    }
                    let app = target.as_ref().map_or("unknown", |t| t.exe.as_str());
                    let Some(format) = engine.format() else {
                        sync_tray(&tray, user_paused, &engine);
                        fail(&overlay, NO_MIC, false);
                        // The Cancel below becomes a Discard with nothing pending; that
                        // path must not hide this Failed pill.
                        start_failed = true;
                        hook.post(Event::Cancel)?;
                        continue;
                    };
                    match queue.begin(format, app) {
                        Ok((id, spool)) => {
                            let a = MonoAudio::new();
                            if engine.begin(vec![spool, a.sink()]).is_err() {
                                // The microphone went away (or the engine is paused). Drop the
                                // empty recording so it is not offered for recovery.
                                if let Err(e) = queue.remove(&id, false) {
                                    eprintln!("Cannot remove empty recording: {e}");
                                }
                                sync_tray(&tray, user_paused, &engine);
                                fail(&overlay, NO_MIC, false);
                                start_failed = true;
                                hook.post(Event::Cancel)?;
                                continue;
                            }
                            recording = Some(id);
                            audio = Some(a);
                        }
                        Err(e) => {
                            fail(&overlay, &format!("Cannot save recording: {e}"), false);
                            // The Cancel below becomes a Discard with nothing pending; that
                            // path must not hide this Failed pill.
                            start_failed = true;
                            hook.post(Event::Cancel)?;
                        }
                    }
                }
                Action::Locked if engine.is_recording() => {
                    locked = true;
                    overlay.show(OverlayState::Recording { since: started, locked, notice });
                }
                Action::Discard => {
                    // Esc after release cancels but keeps the recording (invariant 12). Only the
                    // Discard button or the tray ✕ deletes. Esc during recording discards that
                    // recording's own file.
                    if engine.is_recording() {
                        let done = engine.end(Outcome::Discard)?;
                        for error in done.errors {
                            fail(&overlay, &error.to_string(), false);
                        }
                        recording = None;
                        audio = None;
                        target = None;
                    }
                    match cancel_processing(
                        &queue,
                        &mut pending,
                        &mut held,
                        &mut selected,
                        &mut recovery_armed,
                        gate.generation(),
                    ) {
                        Some(k) => held = show_kept(&overlay, k),
                        None => {
                            if !std::mem::take(&mut start_failed) {
                                overlay.hide();
                            }
                        }
                    }
                }
                Action::StopAndProcess if engine.is_recording() => {
                    let mut timeline = Timeline::start();
                    let done = engine.end(Outcome::Process)?;
                    timeline.mark(Stage::Capture);
                    let id = recording.take().unwrap();
                    let mono = audio.take().unwrap().take();
                    timeline.mark(Stage::Resample);
                    let branch = take_branch(done.verdict, done.fault);
                    if done.verdict != TakeVerdict::Ok || done.fault.is_some() {
                        miclog::write("take", &describe_take(done.verdict, done.fault, &done.signal));
                    }
                    let damaged = !done.errors.is_empty() || done.dropped > 0 || queue.summary(&id)?.incomplete;
                    if branch == TakeBranch::Silent && !damaged {
                        // Silent on live samples: no automatic network call. But the spool's
                        // pre-roll was not judged, so it may hold real speech (invariant 12).
                        // The item stays a normal retryable Failed one: Retry sends it, X
                        // discards it. Sink errors are reported first, by the branch below.
                        queue.state(&id, Status::Failed, None, Some(SILENT_REASON))?;
                        fail(&overlay, SILENT_MSG, true);
                        gate.finish();
                        held = Some(Held { generation: gate.generation(), accepts: false,
                            id,
                            text: None,
                            target: target.take(),
                            blocked: false,
                        });
                        continue;
                    }
                    if branch == TakeBranch::MicStopped || damaged {
                        let reason = if branch == TakeBranch::MicStopped {
                            MIC_STOPPED_REASON.to_string()
                        } else {
                            format!(
                                "Recording saved with errors ({} sink errors, {} dropped samples). Recover explicitly from tray.",
                                done.errors.len(),
                                done.dropped
                            )
                        };
                        queue.state(&id, Status::Failed, None, Some(&reason))?;
                        fail(&overlay, &reason, true);
                        gate.finish();
                        held = Some(Held { generation: gate.generation(), accepts: false,
                            id,
                            text: None,
                            target: target.take(),
                            blocked: false,
                        });
                        continue;
                    }
                    let generation = action_generation;
                    pending = Some(Pending {
                        id: id.clone(),
                        target: target.take(),
                        preview: force_preview,
                        generation,
                    });
                    match worker.send(Job {
                        id: id.clone(),
                        samples: mono,
                        generation,
                        timeline: Some(timeline),
                    }) {
                        Ok(()) => overlay.show(OverlayState::Transcribing { since: started }),
                        Err(e) => {
                            queue.state(&id, Status::Failed, None, Some(&e))?;
                            pending = None;
                            gate.finish();
                            fail(&overlay, &e, true);
                            held = Some(Held { generation: gate.generation(), accepts: false,
                                id,
                                text: None,
                                target: None,
                                blocked: false,
                            });
                        }
                    }
                }
                Action::StopAndProcess => {
                    if let Some(id) = recovery_armed.take() {
                        match start_retranscribe(&queue, &worker, &gate, id, target.take(), action_generation)? {
                            Ok(p) => pending = Some(p),
                            Err((id, reason)) => {
                                fail(&overlay, &reason, true);
                                held = Some(Held { generation: gate.generation(), accepts: false,
                                    id,
                                    text: None,
                                    target: None,
                                    blocked: false,
                                });
                            }
                        }
                    } else {
                        gate.finish();
                    }
                }
                Action::CloseAudioStream => {
                    engine.pause()?;
                    user_paused = true;
                    recording = None;
                    audio = None;
                }
                Action::OpenAudioStream => {
                    user_paused = false;
                    // A failed resume is not fatal: the app keeps running and the pill says why.
                    // The tray's Resume click already set Running, so reassert the real state.
                    match engine.resume() {
                        Err(e) => {
                            miclog::write("resume", &format!("failed: {e}"));
                            tray.set_status(tray::TrayStatus::NoMicrophone);
                            fail(&overlay, NO_MIC_RESUME, false);
                        }
                        Ok(()) => {
                            miclog::write("resume", "ok");
                            tray.set_status(tray::TrayStatus::Running);
                        }
                    }
                }
                _ => (),
            }
        }
        while let Ok(command) = commands.try_recv() {
            match command {
                TrayCommand::Quit => {
                    gate.cancel();
                    if engine.is_recording() {
                        engine.end(Outcome::Process)?;
                    }
                    return Ok(());
                }
                TrayCommand::Pause | TrayCommand::Resume => {
                    let paused = command == TrayCommand::Pause;
                    user_paused = paused;
                    hook.post(if paused { Event::Pause } else { Event::Resume })?;
                    tray.set_paused(paused);
                }
                TrayCommand::Recover => {
                    if engine.is_recording() || pending.is_some() {
                        fail(
                            &overlay,
                            "Finish or cancel the current recording first.",
                            false,
                        );
                        continue;
                    }
                    let items = queue.list()?;
                    if items.is_empty() {
                        fail(&overlay, "No saved recordings.", false);
                        continue;
                    }
                    let item = &items[recovery_cursor % items.len()];
                    recovery_cursor += 1;
                    selected = Some(item.id.clone());
                    held = Some(Held { generation: gate.generation(), accepts: false,
                        id: item.id.clone(),
                        text: item.text.clone(),
                        target: None,
                        blocked: false,
                    });
                    if let Some(error) = &item.error {
                        eprintln!("Saved recording warning: {error}");
                    }
                    fail(
                        &overlay,
                        &format!(
                            "Saved {} of {} for {}{}. Focus destination; press dictate hotkey. ✕ deletes it.",
                            (recovery_cursor - 1) % items.len() + 1,
                            items.len(),
                            item.app,
                            if item.status == Status::Delivering {
                                " ? may already have been inserted; check destination first"
                            } else if item.incomplete {
                                " (incomplete audio)"
                            } else if item.status == Status::Cancelled {
                                " (cancelled earlier)"
                            } else {
                                ""
                            }
                        ),
                        false,
                    );
                }
            }
        }
        while let Ok(event) = events.try_recv() {
            match event {
                OverlayEvent::Dismiss => {
                    gate.cancel();
                    if let Some(h) = held.take() {
                        queue.remove(&h.id, false)?;
                    }
                    selected = None;
                    overlay.hide();
                }
                OverlayEvent::Retry => {
                    if engine.is_recording() || pending.is_some() {
                        continue;
                    }
                    let Some(h) = held.take() else { continue };
                    match plan_retry(&h) {
                        RetryPlan::Retranscribe { id, target } => {
                            gate.begin();
                            match start_retranscribe(&queue, &worker, &gate, id, Some(target), gate.generation())? {
                                Ok(p) => {
                                    pending = Some(p);
                                    overlay.show(OverlayState::Transcribing { since: Instant::now() });
                                }
                                Err((id, reason)) => {
                                    fail(&overlay, &reason, true);
                                    held = Some(Held { generation: gate.generation(), accepts: false,
                                        id,
                                        text: None,
                                        target: h.target,
                                        blocked: false,
                                    });
                                }
                            }
                        }
                        RetryPlan::Redeliver { id, text, target } => {
                            // Always previews, so Accept goes through land(), which re-verifies.
                            held = Some(h);
                            present(&queue, &id, text, target, true, &overlay, &mut held, None, Some((&gate, gate.generation())))?;
                            gate.finish();
                        }
                        RetryPlan::NeedsBinding { id } => {
                            selected = Some(id);
                            held = Some(h);
                            fail(
                                &overlay,
                                "Saved recording. Click into the destination window and press the dictate hotkey. Press the X to delete it.",
                                false,
                            );
                        }
                    }
                }
                OverlayEvent::Accept | OverlayEvent::PasteAnyway => {
                    if let Some(h) = held.take() {
                        if !h.accepts || (event == OverlayEvent::Accept && h.blocked) || (event == OverlayEvent::PasteAnyway && !h.blocked) {
                            held = Some(h); continue;
                        }
                        if let (Some(text), Some(t)) = (h.text.as_ref(), h.target.as_ref()) {
                            if h.blocked {
                                let _ = t.request_focus();
                                let deadline = Instant::now() + Duration::from_millis(400);
                                while Instant::now() < deadline {
                                    if t.verify().is_ok_and(|v| v.is_match()) {
                                        break;
                                    }
                                    std::thread::sleep(Duration::from_millis(10));
                                }
                            }
                            land(
                                &queue,
                                &h.id,
                                text,
                                t.clone(),
                                &overlay,
                                &mut held,
                                None,
                                Some((&gate, h.generation)),
                            )?;
                            gate.finish();
                        } else {
                            held = Some(h);
                        }
                    }
                }
            }
        }
        while let Ok(event) = worker.rx.try_recv() {
            let mut result = match event {
                WorkEvent::Refining { id, generation } => {
                    if gate.is_current(generation)
                        && pending
                            .as_ref()
                            .is_some_and(|p| p.id == id && p.generation == generation)
                    {
                        overlay.show(OverlayState::Refining { since: started });
                    }
                    continue;
                }
                WorkEvent::Finished(result) => result,
            };
            // Cancellation is terminal for delivery, not for durability. A stale worker
            // cannot change the selected/held dictation or resurrect a cancelled paste.
            if !gate.is_current(result.generation) {
                if let Some(k) = release_stale(&queue, &mut pending, &result.id, result.generation, gate.generation()) {
                    held = show_kept(&overlay, k);
                }
                continue;
            }
            if !expected_result(&pending, &result.id, result.generation, &gate) {
                continue;
            }
            let p = pending.take().unwrap();
            match result.result {
                Err(reason) => {
                    gate.finish();
                    queue.state(&p.id, Status::Failed, None, Some(&reason))?;
                    fail(&overlay, &reason, true);
                    held = Some(Held { generation: gate.generation(), accepts: false,
                        id: p.id,
                        text: None,
                        target: p.target,
                        blocked: false,
                    });
                }
                Ok(out) => {
                    counters.record(&out.report);
                    // Commit transcript before the delivery boundary; all refusal/error
                    // paths leave both audio and exactly the displayed text recoverable.
                    queue.state(&p.id, Status::Preview, Some(&out.text), None)?;
                    if let Some(t) = p.target {
                        if !gate.is_current(result.generation) {
                            held = show_kept(&overlay, keep_cancelled(&queue, p.id, Some(out.text), Some(t), gate.generation()));
                            continue;
                        }
                        let inserted = present(
                            &queue,
                            &p.id,
                            out.text,
                            t,
                            p.preview,
                            &overlay,
                            &mut held,
                            result.timeline.as_mut(),
                            Some((&gate, result.generation)),
                        )?;
                        // Active means a job is in the worker. Any pill that waits on the user clears it, so Esc reaches the app (state.rs Preview/Blocked).
                        gate.finish();
                        if inserted && let Some(t) = result.timeline {
                            let refined = !matches!(
                                out.report.refine,
                                RefineOutcome::Skipped | RefineOutcome::Disabled
                            );
                            latencies.record_with(&t, refined);
                            println!("{}", t.summary());
                            if latencies.count().is_multiple_of(5) {
                                println!(
                                    "{}\n{}\n{}",
                                    latencies.report(),
                                    counters.report(),
                                    engine.health().summary()
                                );
                            }
                        }
                    } else {
                        gate.finish();
                        fail(
                            &overlay,
                            "No bound target. Recording and text saved; recover from tray.",
                            true,
                        );
                        held = Some(Held { generation: gate.generation(), accepts: false,
                            id: p.id,
                            text: Some(out.text),
                            target: None,
                            blocked: false,
                        });
                    }
                }
            }
        }
        if engine.is_recording() {
            overlay.set_level(engine.level());
        }
    }
}

/// What the overlay's Retry button should do with a held item. Pure, so it can be tested.
enum RetryPlan {
    Retranscribe { id: String, target: TargetIdentity },
    Redeliver { id: String, text: String, target: TargetIdentity },
    NeedsBinding { id: String },
}
fn plan_retry(h: &Held) -> RetryPlan {
    match (&h.text, &h.target) {
        (None, Some(target)) => RetryPlan::Retranscribe { id: h.id.clone(), target: target.clone() },
        (Some(text), Some(target)) => RetryPlan::Redeliver {
            id: h.id.clone(),
            text: text.clone(),
            target: target.clone(),
        },
        (_, None) => RetryPlan::NeedsBinding { id: h.id.clone() },
    }
}
/// Reads the saved audio and queues a transcription job. Never touches the overlay.
/// Inner Err is (id, reason); the audio stays in the queue either way.
fn start_retranscribe(
    queue: &Queue,
    worker: &Worker,
    gate: &ProcessingGate,
    id: String,
    target: Option<TargetIdentity>,
    generation: u64,
) -> Result<Result<Pending, (String, String)>, capture_core::queue::QueueError> {
    let item = match queue.recover_audio(&id) {
        Ok(item) => item,
        Err(error) => {
            gate.finish();
            return Ok(Err((id, format!("Cannot recover this recording: {error}. Discard or select next."))));
        }
    };
    let mut mono = Vec::new();
    Resampler::new(item.format).process(&item.audio, &mut mono);
    if let Err(e) = worker.send(Job {
        id: id.clone(),
        samples: mono,
        generation,
        timeline: None,
    }) {
        queue.state(&id, Status::Failed, None, Some(&e))?;
        gate.finish();
        return Ok(Err((id, e)));
    }
    Ok(Ok(Pending { id, target, preview: true, generation }))
}
fn fail(overlay: &Overlay, reason: &str, retryable: bool) {
    eprintln!("{reason}");
    overlay.show(OverlayState::Failed {
        reason: reason.into(),
        retryable,
    });
}
const KEPT_REASON: &str = "Cancelled by the user. Recording kept for retry.";
const KEPT_RETRY: &str = "Cancelled. Recording kept.";
const KEPT_TRAY: &str = "Cancelled. Recording kept — tray › Recover.";

/// Marks a cancelled item as Cancelled and keeps its audio and text (invariant 12).
/// A queue error is reported but never stops the cancel: the file is still on disk.
fn keep_cancelled(
    queue: &Queue,
    id: String,
    text: Option<String>,
    target: Option<TargetIdentity>,
    generation: u64,
) -> Held {
    if let Err(e) = queue.state(&id, Status::Cancelled, None, Some(KEPT_REASON)) {
        eprintln!("Cannot mark recording as cancelled: {e}");
    }
    Held { generation, accepts: false, id, text, target, blocked: false }
}
/// Tells the user a cancelled recording is kept. With a target, Retry and Discard are
/// offered; without one the tray is the only way back to it.
fn show_kept(overlay: &Overlay, kept: Held) -> Option<Held> {
    if kept.target.is_some() {
        fail(overlay, KEPT_RETRY, true);
        Some(kept)
    } else {
        fail(overlay, KEPT_TRAY, false);
        None
    }
}
/// Esc after release: stop delivery, keep every recording. Returns the first item marked
/// Cancelled (pending, then held, then armed). Items picked from the tray (`selected`, or a
/// held item that is not a live preview) are left alone, so a "may already be inserted"
/// warning is never relabelled.
fn cancel_processing(
    queue: &Queue,
    pending: &mut Option<Pending>,
    held: &mut Option<Held>,
    selected: &mut Option<String>,
    armed: &mut Option<String>,
    generation: u64,
) -> Option<Held> {
    let mut seen = std::collections::BTreeSet::new();
    let mut first = None;
    if let Some(p) = pending.take()
        && seen.insert(p.id.clone())
    {
        first.get_or_insert(keep_cancelled(queue, p.id, None, p.target, generation));
    }
    if let Some(h) = held.take()
        && h.accepts
        && seen.insert(h.id.clone())
    {
        first.get_or_insert(keep_cancelled(queue, h.id, h.text, h.target, generation));
    }
    selected.take();
    if let Some(id) = armed.take()
        && seen.insert(id.clone())
    {
        first.get_or_insert(keep_cancelled(queue, id, None, None, generation));
    }
    first
}
/// A result from a cancelled job arrived. If it is the job still in `pending`, release the
/// slot and keep the recording; anything else is left alone.
fn release_stale(
    queue: &Queue,
    pending: &mut Option<Pending>,
    id: &str,
    generation: u64,
    now: u64,
) -> Option<Held> {
    if pending.as_ref().is_some_and(|p| p.id == id && p.generation == generation) {
        let p = pending.take().unwrap();
        return Some(keep_cancelled(queue, p.id, None, p.target, now));
    }
    None
}

fn stage_preview(
    queue: &Queue,
    id: &str,
    text: &str,
) -> Result<(), capture_core::queue::QueueError> {
    queue.state(id, Status::Preview, Some(text), None)
}
// Explicit state and display dependencies keep delivery auditable at this boundary.
#[allow(clippy::too_many_arguments)]
fn present(
    queue: &Queue,
    id: &str,
    text: String,
    target: TargetIdentity,
    forced: bool,
    overlay: &Overlay,
    held: &mut Option<Held>,
    timeline: Option<&mut Timeline>,
    cancellation: Option<(&ProcessingGate, u64)>,
) -> Result<bool, capture_core::queue::QueueError> {
    if crate::wants_preview(&target, forced) {
        stage_preview(queue, id, &text)?;
        if cancellation.is_some_and(|(gate, generation)| !gate.is_current(generation)) {
            let generation = cancellation.map_or(0, |(_, generation)| generation);
            *held = show_kept(overlay, keep_cancelled(queue, id.into(), Some(text), Some(target), generation));
            return Ok(false);
        }
        overlay.show(OverlayState::Preview {
            text: text.as_str().into(),
            app: target.exe.as_str().into(),
        });
        *held = Some(Held { generation: cancellation.map_or(0, |(_, generation)| generation), accepts: true,
            id: id.into(),
            text: Some(text),
            target: Some(target),
            blocked: false,
        });
        Ok(false)
    } else {
        land(
            queue,
            id,
            &text,
            target,
            overlay,
            held,
            timeline,
            cancellation,
        )
    }
}
fn expected_result(
    pending: &Option<Pending>,
    id: &str,
    generation: u64,
    gate: &ProcessingGate,
) -> bool {
    gate.is_current(generation)
        && pending
            .as_ref()
            .is_some_and(|p| p.id == id && p.generation == generation)
}

enum Delivery {
    Inserted { chars: usize, method: Method },
    Blocked,
    Cancelled,
    Failed(String),
}

// This production boundary is headlessly testable. Network workers cannot reach it.
fn attempt_delivery(
    queue: &Queue,
    id: &str,
    text: &str,
    cancelled: &dyn Fn() -> bool,
    injector: impl FnOnce() -> Result<Injection, capture_core::inject::InjectError>,
) -> Result<Delivery, capture_core::queue::QueueError> {
    queue.state(id, Status::Delivering, Some(text), Some("Delivery started; may already have been inserted if interrupted. Check destination before retry."))?;
    if cancelled() {
        queue.state(id, Status::Cancelled, Some(text), Some(KEPT_REASON))?;
        return Ok(Delivery::Cancelled);
    }
    match injector() {
        Ok(Injection::Inserted { chars, method }) => {
            queue.remove(id, true)?;
            Ok(Delivery::Inserted { chars, method })
        }
        Ok(Injection::Blocked { .. }) => {
            queue.state(
                id,
                Status::Blocked,
                Some(text),
                Some("destination no longer focused"),
            )?;
            Ok(Delivery::Blocked)
        }
        Err(capture_core::inject::InjectError::Cancelled) => {
            queue.state(id, Status::Cancelled, Some(text), Some(KEPT_REASON))?;
            Ok(Delivery::Cancelled)
        }
        Err(e) => {
            let reason = format!("Injection failed: {e}. Text and audio saved.");
            queue.state(id, Status::Failed, Some(text), Some(&reason))?;
            Ok(Delivery::Failed(reason))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn land(
    queue: &Queue,
    id: &str,
    text: &str,
    target: TargetIdentity,
    overlay: &Overlay,
    held: &mut Option<Held>,
    timeline: Option<&mut Timeline>,
    cancellation: Option<(&ProcessingGate, u64)>,
) -> Result<bool, capture_core::queue::QueueError> {
    let cancelled = || cancellation.is_some_and(|(gate, generation)| !gate.is_current(generation));
    let outcome = attempt_delivery(queue, id, text, &cancelled, || {
        capture_core::inject::inject_cancellable(text, &target, Method::Clipboard, &cancelled)
    })?;
    if let Some(t) = timeline {
        t.mark(Stage::Inject);
    }
    match outcome {
        Delivery::Inserted { chars, method } => {
            overlay.show(OverlayState::Inserted {
                app: target.exe.as_str().into(),
                chars,
                clipboard: method.touches_clipboard(),
            });
            Ok(true)
        }
        Delivery::Blocked => {
            overlay.show(OverlayState::Blocked {
                intended: target.exe.as_str().into(),
                retried: false,
            });
            *held = Some(Held { generation: cancellation.map_or(0, |(_, generation)| generation), accepts: true,
                id: id.into(),
                text: Some(text.into()),
                target: Some(target),
                blocked: true,
            });
            Ok(false)
        }
        Delivery::Failed(reason) => {
            fail(overlay, &reason, true);
            *held = Some(Held { generation: cancellation.map_or(0, |(_, generation)| generation), accepts: false,
                id: id.into(),
                text: Some(text.into()),
                target: Some(target),
                blocked: false,
            });
            Ok(false)
        }
        Delivery::Cancelled => {
            // attempt_delivery already marked it Cancelled; this only shows the message.
            *held = show_kept(overlay, Held { generation: cancellation.map_or(0, |(_, generation)| generation), accepts: false,
                id: id.into(),
                text: Some(text.into()),
                target: Some(target),
                blocked: false,
            });
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use capture_core::audio::DeviceFormat;
    use capture_core::stt::{FixedTranscriber, SttError};
    use std::sync::atomic::{AtomicUsize, Ordering};
    static TEMP_ID: AtomicUsize = AtomicUsize::new(0);
    struct TempQueue {
        root: std::path::PathBuf,
        queue: Queue,
        id: String,
    }
    impl TempQueue {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "capture-delivery-test-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::SeqCst)
            ));
            let queue = Queue::open(&root).unwrap().0;
            let (id, mut sink) = queue.begin(MonoAudio::format(), "fake target").unwrap();
            sink.on_frames(&[0.2; 64]).unwrap();
            sink.finish(Outcome::Process).unwrap();
            Self { root, queue, id }
        }
    }
    impl Drop for TempQueue {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn preview_and_blocked_delivery_keep_exact_text_and_audio() {
        let t = TempQueue::new();
        stage_preview(&t.queue, &t.id, "previewed text").unwrap();
        assert_eq!(t.queue.summary(&t.id).unwrap().status, Status::Preview);
        let outcome = attempt_delivery(&t.queue, &t.id, "previewed text", &|| false, || {
            Ok(Injection::Blocked { current: None })
        })
        .unwrap();
        assert!(matches!(outcome, Delivery::Blocked));
        let r = t.queue.read(&t.id).unwrap();
        assert_eq!(r.item.status, Status::Blocked);
        assert_eq!(r.item.text.as_deref(), Some("previewed text"));
        assert_eq!(r.audio.len(), 64);
    }
    #[test]
    fn confirmed_fake_insertion_removes_queue_item() {
        let t = TempQueue::new();
        let outcome = attempt_delivery(&t.queue, &t.id, "hello", &|| false, || {
            Ok(Injection::Inserted {
                chars: 5,
                method: Method::Clipboard,
            })
        })
        .unwrap();
        assert!(matches!(outcome, Delivery::Inserted { chars: 5, .. }));
        assert!(t.queue.list().unwrap().is_empty());
        assert!(t.queue.read(&t.id).is_err());
    }
    #[test]
    fn fake_injection_error_preserves_text_and_audio() {
        let t = TempQueue::new();
        let outcome = attempt_delivery(&t.queue, &t.id, "hello", &|| false, || {
            Err(capture_core::inject::InjectError::Failed(
                "fake refusal".into(),
            ))
        })
        .unwrap();
        assert!(matches!(outcome, Delivery::Failed(_)));
        let r = t.queue.read(&t.id).unwrap();
        assert_eq!(r.item.status, Status::Failed);
        assert_eq!(r.item.text.as_deref(), Some("hello"));
        assert_eq!(r.audio.len(), 64);
    }
    #[test]
    fn cancellation_after_delivery_marker_prevents_any_injector_call() {
        let t = TempQueue::new();
        let calls = AtomicUsize::new(0);
        let outcome = attempt_delivery(
            &t.queue,
            &t.id,
            "hello",
            &|| {
                assert_eq!(t.queue.summary(&t.id).unwrap().status, Status::Delivering);
                true
            },
            || {
                calls.fetch_add(1, Ordering::SeqCst);
                panic!("cancelled request must not reach injector")
            },
        )
        .unwrap();
        assert!(matches!(outcome, Delivery::Cancelled));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let r = t.queue.read(&t.id).unwrap();
        assert_eq!(r.item.status, Status::Cancelled);
        assert_eq!(r.item.text.as_deref(), Some("hello"));
        assert_eq!(r.audio.len(), 64);
        assert_eq!(t.queue.list().unwrap().len(), 1);
    }
    #[test]
    fn injector_cancel_keeps_text_and_audio() {
        let t = TempQueue::new();
        let outcome = attempt_delivery(&t.queue, &t.id, "hello", &|| false, || {
            Err(capture_core::inject::InjectError::Cancelled)
        })
        .unwrap();
        assert!(matches!(outcome, Delivery::Cancelled));
        let r = t.queue.read(&t.id).unwrap();
        assert_eq!(r.item.status, Status::Cancelled);
        assert_eq!(r.item.text.as_deref(), Some("hello"));
        assert_eq!(r.audio.len(), 64);
    }
    #[test]
    fn stale_completion_does_not_consume_the_newer_pending_job() {
        let gate = ProcessingGate::default();
        let mut pending = Some(Pending {
            id: "new".into(),
            target: None,
            preview: true,
            generation: gate.generation(),
        });
        assert!(!expected_result(&pending, "old", gate.generation(), &gate));
        assert_eq!(pending.as_ref().unwrap().id, "new");
        if expected_result(&pending, "new", gate.generation(), &gate) {
            pending.take();
        }
        assert!(pending.is_none());
    }
    #[test]
    fn esc_on_preview_keeps_text_and_audio() {
        let t = TempQueue::new();
        stage_preview(&t.queue, &t.id, "hello").unwrap();
        let mut held = Some(Held { generation: 0, accepts: true,
            id: t.id.clone(),
            text: Some("hello".into()),
            target: None,
            blocked: false,
        });
        let mut selected = Some(t.id.clone());
        let mut armed = Some(t.id.clone());
        let mut pending = None;
        let kept = cancel_processing(&t.queue, &mut pending, &mut held, &mut selected, &mut armed, 0).unwrap();
        assert!(held.is_none() && selected.is_none() && armed.is_none() && pending.is_none());
        assert_eq!(kept.text.as_deref(), Some("hello"));
        assert!(!kept.accepts);
        let r = t.queue.read(&t.id).unwrap();
        assert_eq!(r.item.status, Status::Cancelled);
        assert_eq!(r.audio.len(), 64);
    }
    #[test]
    fn cancel_does_not_relabel_a_tray_selected_item() {
        let t = TempQueue::new();
        t.queue.state(&t.id, Status::Delivering, Some("hello"), Some("may be inserted")).unwrap();
        let mut held = Some(Held { generation: 0, accepts: false,
            id: t.id.clone(),
            text: Some("hello".into()),
            target: None,
            blocked: false,
        });
        let mut selected = Some(t.id.clone());
        let mut armed = None;
        let mut pending = None;
        assert!(cancel_processing(&t.queue, &mut pending, &mut held, &mut selected, &mut armed, 0).is_none());
        assert!(held.is_none() && selected.is_none());
        assert_eq!(t.queue.summary(&t.id).unwrap().status, Status::Delivering);
    }
    #[test]
    fn stale_result_releases_pending_and_keeps_audio() {
        let t = TempQueue::new();
        let mut pending = Some(Pending {
            id: t.id.clone(),
            target: Some(fake_target()),
            preview: true,
            generation: 3,
        });
        assert!(release_stale(&t.queue, &mut pending, "other", 3, 4).is_none());
        assert!(release_stale(&t.queue, &mut pending, &t.id, 2, 4).is_none());
        assert!(pending.is_some());
        let kept = release_stale(&t.queue, &mut pending, &t.id, 3, 4).unwrap();
        assert!(pending.is_none());
        assert_eq!(kept.id, t.id);
        let r = t.queue.read(&t.id).unwrap();
        assert_eq!(r.item.status, Status::Cancelled);
        assert_eq!(r.audio.len(), 64);
    }
    fn cap_files(root: &std::path::Path) -> usize {
        std::fs::read_dir(root)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "cap"))
            .count()
    }
    /// Cancels a job stuck in transcription, the way the hook does, and runs Esc handling.
    fn esc_mid_transcription(t: &TempQueue, gate: &Arc<ProcessingGate>) -> Held {
        gate.begin();
        let (entered, wait) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let worker = Worker::start(
            Box::new(BlockedTranscriber { entered, release: std::sync::Mutex::new(released) }),
            Pipeline::default(),
            None,
            gate.clone(),
        );
        let mut pending = Some(Pending {
            id: t.id.clone(),
            target: Some(fake_target()),
            preview: true,
            generation: gate.generation(),
        });
        worker.send(job(gate, &t.id)).unwrap();
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        gate.cancel();
        let kept = cancel_processing(&t.queue, &mut pending, &mut None, &mut None, &mut None, gate.generation()).unwrap();
        release.send(()).unwrap();
        let r = result(&worker);
        assert!(!gate.is_current(r.generation));
        assert!(pending.is_none());
        kept
    }
    #[test]
    fn esc_mid_transcription_keeps_the_recording_on_disk() {
        let t = TempQueue::new();
        let gate = Arc::new(ProcessingGate::default());
        let kept = esc_mid_transcription(&t, &gate);
        assert_eq!(kept.id, t.id);
        assert!(kept.target.is_some());
        assert_eq!(t.queue.summary(&t.id).unwrap().status, Status::Cancelled);
        assert_eq!(t.queue.read(&t.id).unwrap().audio.len(), 64);
        assert_eq!(cap_files(&t.root), 1);
        let reopened = Queue::open(&t.root).unwrap().0;
        assert_eq!(reopened.list().unwrap().len(), 1);
    }
    #[test]
    fn kept_item_can_be_retried() {
        let t = TempQueue::new();
        let gate = Arc::new(ProcessingGate::default());
        let kept = esc_mid_transcription(&t, &gate);
        gate.begin();
        let worker = Worker::start(
            Box::new(FixedTranscriber("hello world".into())),
            Pipeline::default(),
            None,
            gate.clone(),
        );
        let p = start_retranscribe(&t.queue, &worker, &gate, kept.id, kept.target, gate.generation())
            .unwrap()
            .unwrap_or_else(|(_, reason)| panic!("retry failed: {reason}"));
        assert_eq!(p.id, t.id);
        assert!(!result(&worker).result.unwrap().text.is_empty());
    }
    struct NetworkFailure;
    impl Transcriber for NetworkFailure {
        fn name(&self) -> &str {
            "fake network failure"
        }
        fn transcribe(&self, _: &[f32], _: DeviceFormat) -> Result<String, SttError> {
            Err(SttError::Network("offline".into()))
        }
    }
    struct BlockedTranscriber {
        entered: mpsc::Sender<()>,
        release: std::sync::Mutex<mpsc::Receiver<()>>,
    }
    impl Transcriber for BlockedTranscriber {
        fn name(&self) -> &str {
            "fake delayed request"
        }
        fn transcribe(&self, _: &[f32], _: DeviceFormat) -> Result<String, SttError> {
            self.entered.send(()).unwrap();
            self.release.lock().unwrap().recv().unwrap();
            Ok("hello".into())
        }
    }
    fn result(worker: &Worker) -> ResultItem {
        loop {
            if let WorkEvent::Finished(r) = worker.rx.recv_timeout(Duration::from_secs(3)).unwrap()
            {
                return r;
            }
        }
    }
    fn job(gate: &ProcessingGate, id: &str) -> Job {
        Job {
            id: id.into(),
            samples: vec![0.2; 64],
            generation: gate.generation(),
            timeline: None,
        }
    }
    #[test]
    fn cancelled_delayed_transcription_cannot_become_deliverable() {
        let gate = Arc::new(ProcessingGate::default());
        gate.begin();
        let (entered, wait) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let worker = Worker::start(
            Box::new(BlockedTranscriber {
                entered,
                release: std::sync::Mutex::new(released),
            }),
            Pipeline::default(),
            None,
            gate.clone(),
        );
        worker.send(job(&gate, "old")).unwrap();
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        gate.cancel();
        release.send(()).unwrap();
        let r = result(&worker);
        assert!(!gate.is_current(r.generation));
        assert!(r.result.is_err());
    }
    #[test]
    fn network_error_preserves_the_saved_recording_for_retry() {
        let root = std::env::temp_dir().join(format!(
            "capture-session-test-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let q = Queue::open(&root).unwrap().0;
        let (id, mut sink) = q.begin(MonoAudio::format(), "fake").unwrap();
        sink.on_frames(&[0.2; 64]).unwrap();
        sink.finish(Outcome::Process).unwrap();
        drop(sink);
        let gate = Arc::new(ProcessingGate::default());
        gate.begin();
        let worker = Worker::start(
            Box::new(NetworkFailure),
            Pipeline::default(),
            None,
            gate.clone(),
        );
        worker.send(job(&gate, &id)).unwrap();
        let r = result(&worker);
        let reason = r.result.unwrap_err();
        q.state(&id, Status::Failed, None, Some(&reason)).unwrap();
        drop(worker);
        drop(q);
        let q = Queue::open(&root).unwrap().0;
        assert_eq!(q.list().unwrap().len(), 1);
        assert_eq!(q.read(&id).unwrap().audio.len(), 64);
        assert!(q.summary(&id).unwrap().error.unwrap().contains("offline"));
        drop(q);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn stale_job_is_cancelled_before_any_transcriber_call() {
        struct Count(Arc<AtomicUsize>);
        impl Transcriber for Count {
            fn name(&self) -> &str {
                "count"
            }
            fn transcribe(&self, _: &[f32], _: DeviceFormat) -> Result<String, SttError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok("hello".into())
            }
        }
        let gate = Arc::new(ProcessingGate::default());
        let stale = job(&gate, "stale");
        gate.cancel();
        let calls = Arc::new(AtomicUsize::new(0));
        let worker = Worker::start(
            Box::new(Count(calls.clone())),
            Pipeline::default(),
            None,
            gate.clone(),
        );
        worker.send(stale).unwrap();
        assert!(result(&worker).result.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
    #[test]
    fn take_branch_fails_starved_and_dead_streams_but_not_harmless_faults() {
        use FaultKind::*;
        use TakeVerdict::*;
        assert_eq!(take_branch(Ok, None), TakeBranch::Proceed);
        assert_eq!(take_branch(Ok, Some(DeviceChanged)), TakeBranch::Proceed);
        assert_eq!(take_branch(Ok, Some(Other)), TakeBranch::Proceed);
        assert_eq!(take_branch(Ok, Some(DeviceLost)), TakeBranch::MicStopped);
        assert_eq!(take_branch(Ok, Some(StreamInvalidated)), TakeBranch::MicStopped);
        assert_eq!(take_branch(Starved, None), TakeBranch::MicStopped);
        assert_eq!(take_branch(Starved, Some(DeviceChanged)), TakeBranch::MicStopped);
        assert_eq!(take_branch(Silent, None), TakeBranch::Silent);
        assert_eq!(take_branch(Silent, Some(Other)), TakeBranch::Silent);
        // A dead stream is a stream fault, not a muted mic: keep it retryable.
        assert_eq!(take_branch(Silent, Some(DeviceLost)), TakeBranch::MicStopped);
    }
    #[test]
    fn tray_status_precedence_is_paused_then_no_microphone_then_running() {
        use tray::TrayStatus::*;
        assert_eq!(resolve_status(true, false), Paused);
        assert_eq!(resolve_status(true, true), Paused);
        assert_eq!(resolve_status(false, false), NoMicrophone);
        assert_eq!(resolve_status(false, true), Running);
    }
    fn restored() -> MicEvent {
        MicEvent::Restored {
            format: DeviceFormat::new(48_000, 2),
            device: Some("Desk Mic".into()),
            took: Duration::from_millis(40),
        }
    }
    #[test]
    fn events_move_the_tray_status_with_paused_winning() {
        use tray::TrayStatus::*;
        let lost = MicEvent::Unavailable {
            reason: capture_core::audio::ReopenReason::DeviceLost,
            error: "gone".into(),
        };
        assert_eq!(status_after_event(&lost, false), Some(NoMicrophone));
        assert_eq!(status_after_event(&lost, true), Some(Paused));
        assert_eq!(status_after_event(&restored(), false), Some(Running));
        assert_eq!(status_after_event(&restored(), true), Some(Paused));
        assert_eq!(status_after_event(&MicEvent::SoundReturned, false), None);
        assert_eq!(status_after_event(&MicEvent::DuringTake(TakeWarning::NoSound), false), None);
    }
    #[test]
    fn events_set_and_clear_the_pill_notice() {
        let none = None;
        assert_eq!(
            notice_after_event(&MicEvent::DuringTake(TakeWarning::NoSound), none),
            Some(RecordingNotice::NoSound)
        );
        assert_eq!(
            notice_after_event(&MicEvent::DuringTake(TakeWarning::Stopped), none),
            Some(RecordingNotice::MicStopped)
        );
        assert_eq!(
            notice_after_event(&MicEvent::SoundReturned, Some(RecordingNotice::NoSound)),
            None
        );
        // An unrelated event keeps whatever the pill already shows.
        assert_eq!(
            notice_after_event(&restored(), Some(RecordingNotice::NoSound)),
            Some(RecordingNotice::NoSound)
        );
    }
    #[test]
    fn log_lines_hold_reasons_and_numbers_never_audio() {
        let (kind, detail) = describe_event(&restored());
        assert_eq!(kind, "restored");
        assert_eq!(detail, "device=\"Desk Mic\" rate=48000 channels=2 took_ms=40");
        let signal = TakeSignal {
            live_samples: 100,
            expected_samples: 96_000,
            live_peak: 0.0,
            elapsed: Duration::from_millis(1_000),
        };
        assert_eq!(
            describe_take(TakeVerdict::Starved, Some(FaultKind::DeviceLost), &signal),
            "verdict=Starved fault=Some(DeviceLost) live_samples=100 expected_samples=96000 peak=0.000000 elapsed_ms=1000"
        );
    }
    fn fake_target() -> TargetIdentity {
        TargetIdentity { hwnd: 1, pid: 2, exe: "notepad.exe".into(), title: "x".into() }
    }
    fn held_with(text: Option<&str>, target: Option<TargetIdentity>) -> Held {
        Held { generation: 0, accepts: false, id: "item".into(), text: text.map(Into::into), target, blocked: false }
    }
    #[test]
    fn retry_plan_without_text_retranscribes_for_the_same_target() {
        match plan_retry(&held_with(None, Some(fake_target()))) {
            RetryPlan::Retranscribe { id, target } => {
                assert_eq!(id, "item");
                assert_eq!(target, fake_target());
            }
            _ => panic!("expected Retranscribe"),
        }
    }
    #[test]
    fn retry_plan_with_text_redelivers_and_without_target_needs_binding() {
        match plan_retry(&held_with(Some("hi"), Some(fake_target()))) {
            RetryPlan::Redeliver { id, text, target } => {
                assert_eq!((id.as_str(), text.as_str()), ("item", "hi"));
                assert_eq!(target, fake_target());
            }
            _ => panic!("expected Redeliver"),
        }
        assert!(matches!(plan_retry(&held_with(None, None)), RetryPlan::NeedsBinding { .. }));
        assert!(matches!(plan_retry(&held_with(Some("hi"), None)), RetryPlan::NeedsBinding { .. }));
    }
    #[test]
    fn retry_after_network_failure_sends_a_job_bound_to_the_original_target() {
        let t = TempQueue::new();
        t.queue.state(&t.id, Status::Failed, None, Some("offline")).unwrap();
        let gate = Arc::new(ProcessingGate::default());
        gate.begin();
        let worker = Worker::start(
            Box::new(FixedTranscriber("hello world".into())),
            Pipeline::default(),
            None,
            gate.clone(),
        );
        let p = start_retranscribe(&t.queue, &worker, &gate, t.id.clone(), Some(fake_target()), gate.generation())
            .unwrap()
            .unwrap_or_else(|(_, reason)| panic!("retry failed: {reason}"));
        assert_eq!(p.target, Some(fake_target()));
        assert!(p.preview);
        assert_eq!(p.id, t.id);
        let r = result(&worker);
        assert_eq!(r.id, t.id);
        assert!(gate.is_current(r.generation));
        assert!(!r.result.unwrap().text.is_empty());
        // Audio survives until delivery (invariant 12).
        assert!(t.queue.read(&t.id).is_ok());
    }
    #[test]
    fn fake_transcription_returns_polished_text_without_any_delivery_capability() {
        let gate = Arc::new(ProcessingGate::default());
        gate.begin();
        let worker = Worker::start(
            Box::new(FixedTranscriber("hello world".into())),
            Pipeline::default(),
            None,
            gate.clone(),
        );
        worker.send(job(&gate, "new")).unwrap();
        let r = result(&worker);
        assert_eq!(r.id, "new");
        assert!(gate.is_current(r.generation));
        assert!(!r.result.unwrap().text.is_empty());
        // Worker has no target, overlay, clipboard or injector reference: successful
        // transcription alone can never deliver text or remove a queue item.
    }
}

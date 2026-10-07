//! Responsive application loop. Network work cannot inject: only this loop owns delivery.
//! A queue ID is retained through every outcome, and recovery binds a fresh target through
//! the dictate hotkey before showing an unconditional preview.
use crate::tray::{self, TrayCommand};
use capture_core::audio::{
    AudioEngine, DEFAULT_PREROLL, DefaultInputDevice, MonoAudio, Outcome, Resampler,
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
use capture_overlay::{Overlay, OverlayEvent, OverlayState};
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

pub fn run(
    transcriber: AzureTranscriber,
    pipeline: Pipeline,
    refiner: Option<AzureRefiner>,
    force_preview: bool,
) -> Result<(), Box<dyn std::error::Error>> {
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
    println!("Capture â€” durable dictation; hold {binding} to speak");
    println!(
        "Microphone open for pre-roll. Pause in the tray to close it. Esc cancels processing."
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
    loop {
        // Drain actions BEFORE accepting network completion. The hook also invalidates
        // the generation synchronously, closing the queued-Esc/result ordering race.
        if let Ok((action, action_generation)) = actions.recv_timeout(Duration::from_millis(25)) {
            match action {
                Action::StartCapture => {
                    pending = None;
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
                    let app = target.as_ref().map_or("unknown", |t| t.exe.as_str());
                    match queue.begin(engine.format(), app) {
                        Ok((id, spool)) => {
                            let a = MonoAudio::new();
                            engine.begin(vec![spool, a.sink()])?;
                            recording = Some(id);
                            audio = Some(a);
                            started = Instant::now();
                            overlay.show(OverlayState::Recording {
                                since: started,
                                locked: false,
                            });
                        }
                        Err(e) => {
                            fail(&overlay, &format!("Cannot save recording: {e}"), false);
                            hook.post(Event::Cancel)?;
                        }
                    }
                }
                Action::Locked if engine.is_recording() => overlay.show(OverlayState::Recording {
                    since: started,
                    locked: true,
                }),
                Action::Discard => {
                    // Processing cancellation preserves retryable audio. During recording
                    // this is an explicit discard and removes its spool.
                    if engine.is_recording() {
                        let done = engine.end(Outcome::Discard)?;
                        for error in done.errors {
                            fail(&overlay, &error.to_string(), false);
                        }
                        recording = None;
                        audio = None;
                        target = None;
                    }
                    cancel_processing(
                        &queue,
                        &mut pending,
                        &mut held,
                        &mut selected,
                        &mut recovery_armed,
                    )?;
                    overlay.hide();
                }
                Action::StopAndProcess if engine.is_recording() => {
                    let mut timeline = Timeline::start();
                    let done = engine.end(Outcome::Process)?;
                    timeline.mark(Stage::Capture);
                    let id = recording.take().unwrap();
                    let mono = audio.take().unwrap().take();
                    timeline.mark(Stage::Resample);
                    if !done.errors.is_empty() || done.dropped > 0 || queue.summary(&id)?.incomplete
                    {
                        let reason = format!(
                            "Recording saved with errors ({} sink errors, {} dropped samples). Recover explicitly from tray.",
                            done.errors.len(),
                            done.dropped
                        );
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
                    recording = None;
                    audio = None;
                }
                Action::OpenAudioStream => engine.resume()?,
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
                            "Saved {} of {} for {}{}. Focus destination; press dictate hotkey. Dismiss discards.",
                            (recovery_cursor - 1) % items.len() + 1,
                            items.len(),
                            item.app,
                            if item.status == Status::Delivering {
                                " ? may already have been inserted; check destination first"
                            } else if item.incomplete {
                                " (incomplete audio)"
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
                            let inserted = land(
                                &queue,
                                &h.id,
                                text,
                                t.clone(),
                                &overlay,
                                &mut held,
                                None,
                                Some((&gate, h.generation)),
                            )?;
                            if inserted {
                                gate.finish();
                            }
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
                            queue.remove(&p.id, false)?;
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
                        if inserted {
                            gate.finish();
                        }
                        if inserted && let Some(t) = result.timeline {
                            let refined = !matches!(
                                out.report.refine,
                                RefineOutcome::Skipped | RefineOutcome::Disabled
                            );
                            latencies.record_with(&t, refined);
                            println!("{}", t.summary());
                            if latencies.count().is_multiple_of(5) {
                                println!("{}\n{}", latencies.report(), counters.report());
                            }
                        }
                    } else {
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
fn cancel_processing(queue: &Queue, pending: &mut Option<Pending>, held: &mut Option<Held>, selected: &mut Option<String>, armed: &mut Option<String>) -> Result<(), capture_core::queue::QueueError> {
    let mut ids = std::collections::BTreeSet::new();
    if let Some(p) = pending.take() { ids.insert(p.id); }
    if let Some(h) = held.take() { ids.insert(h.id); }
    if let Some(id) = selected.take() { ids.insert(id); }
    if let Some(id) = armed.take() { ids.insert(id); }
    for id in ids { queue.remove(&id, false)?; }
    Ok(())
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
            queue.remove(id, false)?; overlay.hide(); *held = None; return Ok(false);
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
        queue.remove(id, false)?;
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
            queue.remove(id, false)?;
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
            overlay.hide();
            *held = None;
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
        assert!(t.queue.read(&t.id).is_err());
        assert!(t.queue.list().unwrap().is_empty());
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
    fn cancelled_preview_discards_saved_work_and_clears_stale_acceptance_slot() {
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
        cancel_processing(&t.queue, &mut pending, &mut held, &mut selected, &mut armed).unwrap();
        assert!(held.is_none() && selected.is_none() && armed.is_none());
        assert!(t.queue.read(&t.id).is_err());
        assert!(t.queue.list().unwrap().is_empty());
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

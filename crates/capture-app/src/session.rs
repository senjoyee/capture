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
use capture_core::metrics::LiveStats;
use capture_core::stt::{
    AzureTranscriber, LiveTranscriber, LiveUpdate, Transcriber, live_available,
};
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
    /// Whether the near-live words ran for this dictation. Only for the latency split.
    live: bool,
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

/// Which recording the near-live words belong to, and the last words shown for it.
///
/// Pure bookkeeping, so the rules about stale updates can be tested without a microphone.
/// The words it holds are **display only**: they go to the overlay and nowhere else. This
/// type has no way to hand text to the injector, the queue or the transform; the typed text
/// comes only from the full transcription at key release.
struct LiveText {
    /// Whether the user wants the words shown, and a transcriber exists to make them. Applies
    /// from the next recording; one already running keeps what it started with.
    enabled: bool,
    /// Counter for epochs. Never 0, which the worker reads as "no recording".
    last_epoch: u64,
    /// The recording whose updates may be shown. `None` when no live recording is running.
    epoch: Option<u64>,
    /// The latest words accepted for that recording.
    last: Option<Arc<str>>,
    /// The worker thread exited (it panicked). Live text stays off for the session.
    dead: bool,
}
impl LiveText {
    fn new(enabled: bool) -> Self {
        Self { enabled, last_epoch: 0, epoch: None, last: None, dead: false }
    }
    /// The worker's channel closed. Turns live text off for good, including for a recording
    /// in progress (its pill drops back to the classic one). Returns `true` only the first
    /// time, so the caller logs once.
    fn worker_died(&mut self) -> bool {
        if self.dead {
            return false;
        }
        self.dead = true;
        self.enabled = false;
        self.epoch = None;
        self.last = None;
        true
    }
    /// A recording starts. Returns the epoch to give the worker, or `None` for the classic
    /// pill. Fails closed on an unknown limit: the first dictation of a session has none yet.
    fn begin(&mut self, limit: u32) -> Option<u64> {
        self.epoch = None;
        self.last = None;
        if !(self.enabled && live_available(limit)) {
            return None;
        }
        self.last_epoch += 1;
        self.epoch = Some(self.last_epoch);
        self.epoch
    }
    /// What the overlay's `live` field should hold now. `Some("")` is a live pill with no
    /// words yet, so the size is fixed from key-down.
    fn overlay_text(&self) -> Option<Arc<str>> {
        self.epoch.map(|_| self.last.clone().unwrap_or_else(|| Arc::from("")))
    }
    /// An update arrived. Returns the words to show, or `None` if it is for another
    /// recording, or nothing is recording.
    fn accept(&mut self, update: LiveUpdate, recording: bool) -> Option<Arc<str>> {
        if !recording || self.epoch != Some(update.epoch) {
            return None;
        }
        let text: Arc<str> = Arc::from(update.text);
        self.last = Some(text.clone());
        Some(text)
    }
    /// The recording is over. Returns what the "transcribing" pill should show, `None` if
    /// this recording was not live.
    fn finish(&mut self) -> Option<Arc<str>> {
        let shown = self.overlay_text();
        self.epoch = None;
        self.last = None;
        shown
    }
}
/// Stops the near-live pass for the recording in progress, if there is one. Must come
/// **before** the recording's audio is taken: the worker reads its length. After this no
/// update for the recording is sent, and any already queued are dropped by [`LiveText::accept`].
fn stop_live(worker: Option<&LiveTranscriber>, state: &mut LiveText) -> Option<Arc<str>> {
    if state.epoch.is_some()
        && let Some(w) = worker
    {
        w.end();
    }
    state.finish()
}
/// What the live pass did since `before`. The worker's totals only ever grow.
fn live_stats_since(now: &LiveStats, before: &LiveStats) -> LiveStats {
    LiveStats {
        requests: now.requests - before.requests,
        failed: now.failed - before.failed,
        rate_limited: now.rate_limited - before.rate_limited,
        dropped_stale: now.dropped_stale - before.dropped_stale,
        audio_sent_secs: now.audio_sent_secs - before.audio_sent_secs,
        audio_recorded_secs: now.audio_recorded_secs - before.audio_recorded_secs,
    }
}

pub fn run(
    transcriber: AzureTranscriber,
    pipeline: Pipeline,
    refiner: Option<AzureRefiner>,
    force_preview: bool,
    live_text: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let rate = transcriber.rate_observer();
    // The near-live worker gets its own connection pool and shares only the quota view with
    // the final transcriber. Failing to build it costs the words, never the app.
    let (live, live_rx) = match AzureTranscriber::for_live(transcriber.deployment(), rate.clone()) {
        Ok(t) => {
            let (worker, rx) = LiveTranscriber::start(Arc::new(t), Arc::new(rate.clone()));
            (Some(worker), Some(rx))
        }
        Err(e) => {
            eprintln!("Near-live words are off: {e}");
            (None, None)
        }
    };
    let mut live_text = LiveText::new(live_text && live.is_some());
    let mut live_counted = LiveStats::default();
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
    tray.set_live(live_text.enabled, rate.limit());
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
    loop {
        // Drain actions BEFORE accepting network completion. The hook also invalidates
        // the generation synchronously, closing the queued-Esc/result ordering race.
        if let Ok((action, action_generation)) = actions.recv_timeout(Duration::from_millis(25)) {
            match action {
                Action::StartCapture => {
                    stop_live(live.as_ref(), &mut live_text); // a recording being replaced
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
                                live: None,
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
                            if let (Some(epoch), Some(w)) = (live_text.begin(rate.limit()), &live) {
                                w.begin(epoch, a.clone());
                            }
                            recording = Some(id);
                            audio = Some(a);
                            started = Instant::now();
                            overlay.show(OverlayState::Recording {
                                since: started,
                                locked: false,
                                live: live_text.overlay_text(),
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
                    live: live_text.overlay_text(),
                }),
                Action::Discard => {
                    stop_live(live.as_ref(), &mut live_text);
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
                        None => overlay.hide(),
                    }
                }
                Action::StopAndProcess if engine.is_recording() => {
                    let mut timeline = Timeline::start();
                    // Before the audio is taken. The last words stay up, dimmed, while the
                    // full transcription runs.
                    let live_last = stop_live(live.as_ref(), &mut live_text);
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
                        live: live_last.is_some(),
                    });
                    match worker.send(Job {
                        id: id.clone(),
                        samples: mono,
                        generation,
                        timeline: Some(timeline),
                    }) {
                        Ok(()) => overlay.show(OverlayState::Transcribing {
                            since: started,
                            live: live_last,
                        }),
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
                    stop_live(live.as_ref(), &mut live_text);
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
                    stop_live(live.as_ref(), &mut live_text);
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
                TrayCommand::LiveText(on) => {
                    // From the next recording; one already running keeps what it started with.
                    live_text.enabled = on && live.is_some() && !live_text.dead;
                    tray.set_live(live_text.enabled, rate.limit());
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
                                    overlay.show(OverlayState::Transcribing { since: Instant::now(), live: None });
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
            let live_dictation = p.live;
            // The limit is refreshed by every response, so the tray can grey the item.
            tray.set_live(live_text.enabled, rate.limit());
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
                            latencies.record_with(&t, refined, live_dictation);
                            match rate.limit() {
                                0 => println!("{} rpm ?", t.summary()),
                                n => println!("{} rpm {n}", t.summary()),
                            }
                            if latencies.count().is_multiple_of(5) {
                                // The worker's totals are cumulative, so add only what is new.
                                if let Some(w) = &live {
                                    let now = w.stats();
                                    latencies.add_live_stats(&live_stats_since(&now, &live_counted));
                                    live_counted = now;
                                }
                                println!("{}\n{}", latencies.report(), counters.report());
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
        // Partial words go to the overlay and nowhere else: no partial reaches `present`,
        // `land`, the injector, the queue or the transform. The typed text comes only from
        // the full transcription at key release. Drained even when idle so late replies do
        // not pile up, and checked by epoch because the worker may have queued one just
        // before `end()`.
        if let Some(rx) = &live_rx {
            loop {
                match rx.try_recv() {
                    Ok(update) => {
                        if let Some(words) = live_text.accept(update, engine.is_recording()) {
                            overlay.set_live_text(words);
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        if live_text.worker_died() {
                            eprintln!("live text stopped: worker exited");
                            tray.set_live(false, rate.limit());
                        }
                        break;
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
    Ok(Ok(Pending { id, target, preview: true, generation, live: false }))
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
            live: false,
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
            live: false,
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
            live: false,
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

    // The main loop needs a microphone, a hook and a window, so it cannot run here. These
    // test the bookkeeping that decides which pill is shown and which updates are accepted.
    fn update(epoch: u64, text: &str) -> LiveUpdate {
        LiveUpdate { epoch, text: text.into() }
    }
    #[test]
    fn a_stale_epoch_update_is_ignored() {
        let mut s = LiveText::new(true);
        let first = s.begin(10_000).unwrap();
        assert!(s.accept(update(first, "one"), true).is_some());
        s.finish();
        let second = s.begin(10_000).unwrap();
        assert_ne!(first, second);
        assert_ne!(second, 0);
        // A reply from the earlier recording, queued before its `end()`.
        assert!(s.accept(update(first, "old words"), true).is_none());
        assert_eq!(s.overlay_text().as_deref(), Some(""), "the stale words must not be shown");
        assert_eq!(s.accept(update(second, "new"), true).as_deref(), Some("new"));
    }
    #[test]
    fn updates_are_dropped_when_nothing_is_recording_or_after_finish() {
        let mut s = LiveText::new(true);
        let e = s.begin(10_000).unwrap();
        assert!(s.accept(update(e, "x"), false).is_none());
        assert_eq!(s.accept(update(e, "hello"), true).as_deref(), Some("hello"));
        assert_eq!(s.finish().as_deref(), Some("hello"), "last words stay up while transcribing");
        assert!(s.accept(update(e, "late"), true).is_none());
        assert!(s.overlay_text().is_none());
    }
    #[test]
    fn toggled_off_gives_classic_pills() {
        let mut s = LiveText::new(true);
        s.enabled = false;
        assert!(s.begin(10_000).is_none());
        assert!(s.overlay_text().is_none(), "Recording and Locked get live: None");
        assert!(s.finish().is_none(), "Transcribing gets live: None");
        assert!(s.accept(update(1, "x"), true).is_none());
    }
    #[test]
    fn a_dead_worker_turns_live_text_off_and_reports_once() {
        let mut s = LiveText::new(true);
        s.begin(10_000).unwrap();
        assert!(s.worker_died(), "first report");
        assert!(!s.worker_died(), "logged only once");
        assert!(s.overlay_text().is_none(), "a running recording drops to the classic pill");
        assert!(s.begin(10_000).is_none(), "new recordings are classic too");
    }
    #[test]
    fn live_pill_with_no_words_yet_has_empty_text_not_none() {
        let mut s = LiveText::new(true);
        s.begin(10_000).unwrap();
        assert_eq!(s.overlay_text().as_deref(), Some(""));
        assert_eq!(s.finish().as_deref(), Some(""), "size stays fixed into Transcribing");
    }
    #[test]
    fn an_unknown_or_too_low_limit_fails_closed() {
        let mut s = LiveText::new(true);
        assert!(s.begin(0).is_none(), "first dictation: limit unknown");
        assert!(s.begin(3).is_none(), "the documented default quota");
        assert!(s.begin(10_000).is_some());
    }
    #[test]
    fn live_stats_since_is_the_difference() {
        let before = LiveStats { requests: 2, audio_sent_secs: 4.0, ..Default::default() };
        let now = LiveStats { requests: 5, failed: 1, audio_sent_secs: 10.0, ..Default::default() };
        let d = live_stats_since(&now, &before);
        assert_eq!((d.requests, d.failed), (3, 1));
        assert!((d.audio_sent_secs - 6.0).abs() < 1e-9);
    }
}

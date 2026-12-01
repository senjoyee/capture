//! The layered window, its thread, and its message loop.
//!
//! ## Why a layered window rather than a normal one
//!
//! `UpdateLayeredWindow` hands Windows a premultiplied-alpha bitmap and lets the desktop
//! compositor blend it. That gives a genuinely translucent, non-rectangular pill with
//! antialiased edges, over any background, with no `WM_PAINT` and no flicker. A normal
//! window would need a region or a colour key, and a colour key cannot antialias.
//!
//! The consequence is that this window never paints in the usual sense. There is no
//! `WM_PAINT` handler because there is nothing for one to do: the pixels are pushed, not
//! pulled.
//!
//! ## The extended styles, each of which is load-bearing
//!
//! - `WS_EX_LAYERED` — required by `UpdateLayeredWindow`.
//! - `WS_EX_NOACTIVATE` — the overlay must never take focus. G2 binds the target window at
//!   record start and re-verifies before injecting; an overlay that stole focus would make
//!   *itself* the foreground window and block every dictation.
//! - `WS_EX_TRANSPARENT` — clicks pass through to whatever is underneath (§8.1). Toggled
//!   per state, and it is only the coarse control: states that carry buttons clear it and
//!   then answer `WM_NCHITTEST` per pixel, so the pill intercepts the mouse over its
//!   controls and nowhere else. See `nc_hit_test`.
//! - `WS_EX_TOOLWINDOW` — keeps it out of the taskbar and out of Alt-Tab.
//! - `WS_EX_TOPMOST` — above the application being dictated into.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, GetMonitorInfoW,
    ScreenToClient,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_EXSTYLE,
    GetForegroundWindow, GetMessageW, GetWindowLongPtrW, HWND_TOPMOST, IsWindowVisible, KillTimer, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE,
    TranslateMessage, HTCLIENT, HTTRANSPARENT, IDC_ARROW, LoadCursorW, SWP_FRAMECHANGED,
    WM_APP, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONUP, WM_NCHITTEST, WM_TIMER, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::meter::Meter;
use crate::render::Renderer;
use crate::state::{Hit, Rect};
use crate::{Overlay, OverlayError, OverlayEvent, OverlayState};

/// Posted to wake the message loop when a command has been queued.
///
/// `GetMessageW` blocks until Windows has something to deliver, and a channel send is
/// invisible to it. Without this, a `show` would sit unread until some unrelated message
/// arrived.
const WM_OVERLAY_COMMAND: u32 = WM_APP + 1;

/// Posted by `wndproc` to ask the message loop to re-read the DPI and rebuild.
///
/// This exists because `WM_DPICHANGED` and `WM_DISPLAYCHANGE` are **sent**, not posted.
/// `GetMessageW` returns only posted messages — a sent message is handed straight to
/// `wndproc` from inside `GetMessageW`/`DispatchMessageW` and never appears as an `MSG`. So
/// `message_loop` matching on them directly was unreachable code, and `rescale` had never
/// run on any machine. `wndproc` converts them into this post, which *does* reach the loop,
/// where `&mut Win` is in hand and no raw pointer has to cross into the window procedure.
///
/// A distinct `WM_APP` offset rather than re-posting `WM_DPICHANGED` itself: re-posting it
/// would have `DispatchMessageW` hand it back to `wndproc`, which would post it again.
const WM_OVERLAY_RESCALE: u32 = WM_APP + 2;

/// Redraw timer id.
const TIMER_ANIMATE: usize = 1;

/// Self-dismissal timer id, for §8.1's "brief" states.
///
/// Separate from `TIMER_ANIMATE` rather than counted down inside the redraw tick, because
/// the two have unrelated lifetimes: `Inserted` dismisses itself but does not animate, and
/// `Recording` animates but never dismisses itself. Sharing one timer would couple them.
const TIMER_DWELL: usize = 2;

/// Redraw interval while something on screen is live, in milliseconds.
///
/// ~60 Hz (Windows timers round 16 ms to its tick, so in practice 15.6 ms). The scrolling
/// meter and the pulsing halo are smooth enough at this rate to read as motion rather than
/// as steps. Unmeasured: if CPU use while recording turns out above ~1-2 %, put this back
/// to 30. The timer only runs while [`OverlayState::animates`] is true, so an idle overlay
/// costs nothing at all.
const ANIMATE_MS: u32 = 16;

/// How far above the bottom of the monitor the pill sits, in DIPs.
const BOTTOM_MARGIN_DIP: f32 = 48.0;

pub(crate) enum Command {
    Show(OverlayState),
    Hide,
    Shutdown,
}

/// Everything the window thread owns. Lives for the thread's lifetime.
struct Win {
    hwnd: HWND,
    renderer: Renderer,
    state: OverlayState,
    level: Arc<AtomicU32>,
    /// Smoothed, scrolling view of `level`. Advanced only by the animation timer, only
    /// while recording.
    meter: Meter,
    /// When the meter was last advanced, so `dt` is real elapsed time and not an assumption
    /// about the timer's period.
    last_tick: Instant,
    dpi: u32,
    animating: bool,
    dwelling: bool,
    /// Where clicks on the overlay's controls are reported. The window never acts on a
    /// click itself — deciding what "paste anyway" means is the pipeline's job, not the
    /// renderer's.
    events: Sender<OverlayEvent>,
}

pub(crate) fn spawn() -> Result<(Overlay, Receiver<OverlayEvent>), OverlayError> {
    let (tx, rx) = channel();
    let (events_tx, events_rx) = channel();
    let level = Arc::new(AtomicU32::new(0));
    let hwnd_slot = Arc::new(AtomicIsize::new(0));

    // The thread reports the outcome of window creation back here, so `spawn` can fail
    // with a real error rather than returning a handle to a thread that already died.
    let (ready_tx, ready_rx) = channel::<Result<(), OverlayError>>();

    let thread_level = Arc::clone(&level);
    let thread_hwnd = Arc::clone(&hwnd_slot);
    let thread = std::thread::Builder::new()
        .name("capture-overlay".into())
        .spawn(move || thread_main(rx, events_tx, thread_level, thread_hwnd, ready_tx))
        .map_err(|e| OverlayError::Thread(e.to_string()))?;

    match ready_rx.recv() {
        Ok(Ok(())) => {
            Ok((Overlay { tx, hwnd: hwnd_slot, level, thread: Some(thread) }, events_rx))
        }
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => {
            let _ = thread.join();
            Err(OverlayError::ThreadGone)
        }
    }
}

/// Post the wake message to a window handle published by the thread.
///
/// A zero handle means the window is not up yet, or is already gone; both are ordinary and
/// neither is worth an error, because the command stays queued either way.
pub(crate) fn post_wake(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    // SAFETY: posting an application-defined message with no pointer payload. If the
    // window has since been destroyed the post fails and is ignored.
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_OVERLAY_COMMAND, WPARAM(0), LPARAM(0));
    }
}

fn thread_main(
    rx: Receiver<Command>,
    events: Sender<OverlayEvent>,
    level: Arc<AtomicU32>,
    hwnd_slot: Arc<AtomicIsize>,
    ready: Sender<Result<(), OverlayError>>,
) {
    // Direct2D and WIC are COM. Apartment-threaded is correct here: this thread owns the
    // window and every interface created on it, and nothing is shared with another thread.
    // SAFETY: called once, before any COM object is created on this thread, and balanced
    // by CoUninitialize below.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if com.is_err() {
        let _ = ready.send(Err(OverlayError::Graphics(format!("CoInitializeEx failed: {com:?}"))));
        return;
    }

    let mut win = match create(level, events) {
        Ok(w) => w,
        Err(e) => {
            let _ = ready.send(Err(e));
            // SAFETY: balances the CoInitializeEx above.
            unsafe { CoUninitialize() };
            return;
        }
    };

    hwnd_slot.store(win.hwnd.0 as isize, Ordering::Relaxed);
    let _ = ready.send(Ok(()));

    message_loop(&mut win, &rx);

    // SAFETY: the window was created on this thread and has not been destroyed yet. Both
    // timers are killed unconditionally — killing one that was never set is a no-op, and
    // leaving one running against a destroyed window is invariant 3's failure shape.
    unsafe {
        let _ = KillTimer(Some(win.hwnd), TIMER_ANIMATE);
        let _ = KillTimer(Some(win.hwnd), TIMER_DWELL);
        let _ = DestroyWindow(win.hwnd);
    }
    hwnd_slot.store(0, Ordering::Relaxed);
    drop(win.renderer);
    // SAFETY: balances the CoInitializeEx above; every COM object made on this thread has
    // been dropped by now.
    unsafe { CoUninitialize() };
}

fn create(level: Arc<AtomicU32>, events: Sender<OverlayEvent>) -> Result<Win, OverlayError> {
    // SAFETY: retrieving this module's own instance handle.
    let instance = unsafe { GetModuleHandleW(None) }
        .map_err(|e| OverlayError::Window(e.to_string()))?;

    let class = w!("CaptureOverlayWindow");
    // SAFETY: a null instance with a system cursor id loads the shared system cursor,
    // which needs no cleanup.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        lpszClassName: class,
        // A real cursor, because `Blocked` has buttons. With a null class cursor the
        // pointer keeps whatever shape the previous window set — so hovering a button
        // could show a text caret or a resize arrow, which reads as the pointer being
        // stuck rather than as a control being hoverable.
        hCursor: cursor,
        // No background brush: this window never receives WM_ERASEBKGND, because its
        // pixels come from UpdateLayeredWindow rather than from painting.
        ..Default::default()
    };
    // SAFETY: `wc` is fully initialised and `class` is a static wide string. Registering
    // the same class twice returns 0, which the CreateWindowExW below then reports.
    unsafe { RegisterClassExW(&wc) };

    // SAFETY: the class was just registered; a null parent is correct for a popup.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST,
            class,
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
    .map_err(|e| OverlayError::Window(e.to_string()))?;

    // Read the DPI from the window rather than the system: on a multi-monitor setup with
    // mixed scaling there is no single system DPI, and assuming one is exactly how §9.6's
    // matrix breaks.
    // SAFETY: the window exists.
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);

    // Built at the default size; `apply` rebuilds it when a state needs a different one.
    let renderer = Renderer::new(dpi, OverlayState::Hidden.size_dip())?;

    Ok(Win {
        hwnd,
        renderer,
        state: OverlayState::Hidden,
        level,
        meter: Meter::new(),
        last_tick: Instant::now(),
        dpi,
        animating: false,
        dwelling: false,
        events,
    })
}

fn message_loop(win: &mut Win, rx: &Receiver<Command>) {
    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` is a valid out-parameter; a null window filter takes messages for
        // every window on this thread, which is what a thread-owned loop wants.
        let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if got.0 <= 0 {
            return; // WM_QUIT, or an error that leaves nothing to pump
        }
        // SAFETY: `msg` was filled by GetMessageW.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        match msg.message {
            WM_OVERLAY_COMMAND if drain_commands(win, rx) => return,
            WM_OVERLAY_COMMAND => {}
            WM_TIMER if msg.wParam.0 == TIMER_ANIMATE => animate_tick(win),
            // A "brief" state's time is up. The overlay dismisses itself rather than
            // waiting to be told, so a caller that shows `Inserted` and then never speaks
            // again does not leave a pill on screen forever.
            //
            // The `win.dwelling` guard is load-bearing, not defensive. `KillTimer` stops
            // future firings but does **not** remove a `WM_TIMER` already posted to this
            // queue, so a dwell that expired microseconds before the next dictation started
            // is still waiting to be dispatched — and without this check it would hide the
            // fresh recording pill while the user was mid-sentence. That failure looks like
            // the compositor dropping the window, which is a long way from where the bug
            // actually is. No unit test can reach this: it needs a real message queue.
            WM_TIMER if msg.wParam.0 == TIMER_DWELL && win.dwelling => {
                apply(win, OverlayState::Hidden)
            }
            // Either the DPI changed under the window, or a monitor was added, removed or
            // rearranged. Both invalidate the render target's scale and the pill's
            // position, and both are §9.6's subject matter.
            //
            // Note what is *not* matched here: `WM_DPICHANGED` and `WM_DISPLAYCHANGE`
            // themselves. They are sent, so they never reach this match — see
            // `WM_OVERLAY_RESCALE`, which `wndproc` posts on their behalf. Putting them
            // back would be dead code that reads as a working handler.
            //
            // A hotplug sends several of these, so several posts can queue up.
            // `rebuild_if_needed` no-ops once the renderer already matches, so the repeats
            // are cheap; deliberately no coalescing flag and no delayed-reposition timer.
            WM_OVERLAY_RESCALE => rescale(win),
            // A control was clicked. Only reachable when the current state is not
            // click-through — `WS_EX_TRANSPARENT` means these messages go to the window
            // underneath instead, which is why `set_click_through` and `hit_targets` have
            // to agree (asserted in `state.rs`).
            WM_LBUTTONUP => on_click(win, msg.lParam),
            _ => {}
        }
    }
}

/// Apply every queued command. Returns true if the thread should stop.
fn drain_commands(win: &mut Win, rx: &Receiver<Command>) -> bool {
    loop {
        match rx.try_recv() {
            Ok(Command::Show(state)) => apply(win, state),
            Ok(Command::Hide) => apply(win, OverlayState::Hidden),
            Ok(Command::Shutdown) | Err(TryRecvError::Disconnected) => {
                // SAFETY: called on the thread that owns the window's message queue.
                unsafe { PostQuitMessage(0) };
                return true;
            }
            Err(TryRecvError::Empty) => return false,
        }
    }
}

fn apply(win: &mut Win, state: OverlayState) {
    // Read everything needed from `state` before it moves into `win`. It is no longer
    // `Copy` (see `OverlayState`), so the order here is load-bearing rather than stylistic.
    let visible = state.is_visible();
    let click_through = state.click_through();
    let animates = state.animates();
    let dwell = state.dwell();

    // Any previous dwell belongs to the state being replaced. Cancel it first, or an
    // `Inserted` immediately followed by a new `Recording` would hide the recording pill
    // partway through the next dictation.
    stop_dwelling(win);

    // A new recording starts from silence: without this the previous dictation's last bars
    // would scroll across the fresh pill. Only on *entering* Recording, so a Recording to
    // Recording update (lock engaged) keeps its history.
    let was_recording = matches!(win.state, OverlayState::Recording { .. });
    if matches!(state, OverlayState::Recording { .. }) && !was_recording {
        win.meter.reset();
        win.level.store(0.0f32.to_bits(), Ordering::Relaxed);
        win.last_tick = Instant::now();
    }
    win.state = state;

    // §8.1's click-through requirement is a per-state property (see `OverlayState`), so
    // the style is set from the state rather than fixed at creation.
    set_click_through(win.hwnd, click_through);

    // States are not all the same width (`Blocked` carries a sentence and two controls),
    // and the render target is sized at construction. Must happen before `position`, which
    // reads the renderer's pixel size to centre the pill.
    rebuild_if_needed(win);

    publish_hit_regions(win);

    if !visible {
        stop_animating(win);
        // SAFETY: the window exists and this thread owns it.
        unsafe { let _ = ShowWindow(win.hwnd, SW_HIDE); };
        return;
    }

    // Foreground, because this is the moment the pill is being shown: the window with focus
    // is approximately the window the text is going into, so that is the screen to appear on.
    position(win, Anchor::Foreground);
    redraw(win);
    // SHOWNOACTIVATE, not SHOW: taking focus here would make the overlay the foreground
    // window and G2 would then refuse every injection.
    // SAFETY: the window exists and this thread owns it.
    unsafe { let _ = ShowWindow(win.hwnd, SW_SHOWNOACTIVATE); };
    // SAFETY: the window exists and this thread owns it.
    if !unsafe { IsWindowVisible(win.hwnd) }.as_bool() {
        report("not-visible-after-show", &format!("state={}", state_name(&win.state)));
    }

    if animates {
        start_animating(win);
    } else {
        stop_animating(win);
    }
    if let Some(d) = dwell {
        start_dwelling(win, d);
    }
}

/// Publish the current state's controls, and the scale they were computed at, for
/// `WM_NCHITTEST`.
///
/// The window procedure is answered synchronously and cannot reach `Win`, so the geometry
/// has to be cached where it can. Empty for every click-through state, which is what makes
/// the pill transparent to the mouse again when it stops asking anything.
///
/// **The DPI is cached with the regions, so anything that changes the DPI must call this
/// again.** It is a function rather than three lines inside `apply` for exactly that
/// reason: `rescale` used to update `win.dpi` and leave this cache holding the old scale,
/// and `contains_px` then divided the click by the wrong factor. The window answered
/// `HTTRANSPARENT` over its own drawn buttons — so it never received `WM_LBUTTONUP` at all,
/// and `on_click`, which reads the fresh `win.dpi` and would have been right, never ran.
///
/// The consequence was confined to the three states that never dismiss themselves —
/// `Blocked`, `Preview`, `Failed` — leaving the user a pill they could not click and could
/// not clear, holding a dictation. Invisible on a single-monitor machine at one scaling,
/// which is every test this project has run.
fn publish_hit_regions(win: &Win) {
    let regions = win.state.hit_targets();
    let dpi = win.dpi;
    HIT_REGIONS.with(|h| *h.borrow_mut() = (dpi, regions));
}

/// Translate a click into an [`OverlayEvent`], if it landed on a control.
///
/// `WM_LBUTTONUP` rather than `WM_LBUTTONDOWN`: pressing and then dragging off a control
/// should cancel, which is what every other button on the system does. Paste-anyway is
/// irreversible, so the more forgiving of the two is the right one.
fn on_click(win: &mut Win, lparam: LPARAM) {
    let (x, y) = client_point(lparam);
    let Some(hit) = win.state.hit_test(x, y, win.dpi) else {
        return;
    };
    let event = match hit {
        Hit::Accept => OverlayEvent::Accept,
        Hit::PasteAnyway => OverlayEvent::PasteAnyway,
        Hit::Retry => OverlayEvent::Retry,
        Hit::Dismiss => OverlayEvent::Dismiss,
    };
    // A dead receiver means the consumer has gone away, which is not this thread's problem
    // — the window stays up and the shutdown path will take it down.
    let _ = win.events.send(event);
}

/// Extract the client-area coordinates packed into a mouse message's `LPARAM`.
///
/// The two halves are **signed** 16-bit values. Reading them as unsigned works fine on a
/// primary monitor and breaks on a secondary one positioned to the left of it, where
/// coordinates are legitimately negative and would come back as large positives — putting
/// every click far outside every hit target, so the buttons would simply stop working on
/// one monitor. `as i16` before widening is what makes the sign survive.
fn client_point(lparam: LPARAM) -> (i32, i32) {
    let packed = lparam.0 as u32;
    let x = (packed & 0xFFFF) as u16 as i16;
    let y = ((packed >> 16) & 0xFFFF) as u16 as i16;
    (x as i32, y as i32)
}

/// Toggle the all-or-nothing mouse-transparency style.
///
/// This is the coarse switch; `WM_NCHITTEST` is the fine one. `WS_EX_TRANSPARENT` removes
/// the window from hit-testing entirely, so with it set the window procedure is never even
/// asked. Clearing it is what lets `nc_hit_test` answer per pixel — which is why states
/// with controls clear it and every other state keeps it.
fn set_click_through(hwnd: HWND, on: bool) {
    // SAFETY: reading and writing this window's extended style.
    unsafe {
        let cur = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let bit = WS_EX_TRANSPARENT.0 as isize;
        let next = if on { cur | bit } else { cur & !bit };
        if next != cur {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            // Documented requirement, not superstition: extended styles set with
            // `SetWindowLongPtrW` are not guaranteed to take effect until the frame is
            // recalculated. Without this the pill can keep swallowing — or keep passing —
            // clicks after the state has already changed, which presents as buttons that
            // do nothing.
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

fn start_animating(win: &mut Win) {
    if win.animating {
        return;
    }
    // SAFETY: the window exists; a null callback means the timer arrives as WM_TIMER.
    unsafe { SetTimer(Some(win.hwnd), TIMER_ANIMATE, ANIMATE_MS, None) };
    win.animating = true;
}

fn stop_animating(win: &mut Win) {
    if !win.animating {
        return;
    }
    // SAFETY: the timer was set on this window by this thread.
    unsafe { let _ = KillTimer(Some(win.hwnd), TIMER_ANIMATE); };
    win.animating = false;
}

/// Arm the self-dismissal timer.
///
/// `SetTimer` with an existing id resets that timer rather than adding a second one, so
/// re-showing the same brief state restarts its countdown, which is what a user who
/// dictates twice quickly would expect.
fn start_dwelling(win: &mut Win, d: std::time::Duration) {
    // Windows takes milliseconds as a u32 and silently clamps out-of-range values; saturate
    // explicitly so a nonsensical duration is visible as a very long dwell rather than as a
    // wrapped-around short one.
    let ms = u32::try_from(d.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: the window exists; a null callback means the timer arrives as WM_TIMER.
    unsafe { SetTimer(Some(win.hwnd), TIMER_DWELL, ms, None) };
    win.dwelling = true;
}

fn stop_dwelling(win: &mut Win) {
    if !win.dwelling {
        return;
    }
    // SAFETY: the timer was set on this window by this thread.
    unsafe { let _ = KillTimer(Some(win.hwnd), TIMER_DWELL); };
    win.dwelling = false;
}

/// Re-read the DPI and rebuild everything that depends on it.
///
/// The rebuild is sized from the **current state**, not from the default. Sizing it from
/// the default here would mean a DPI change or a monitor rearrangement while `Blocked` is
/// showing silently shrinks the pill back to the narrow width and crops its buttons off —
/// while `hit_targets` still reports them where they ought to be, so the user would be
/// clicking controls that are no longer drawn. Rare enough to survive a great deal of
/// testing, which is exactly why it is stated here rather than left to be inferred.
fn rescale(win: &mut Win) {
    // SAFETY: the window exists.
    let dpi = unsafe { GetDpiForWindow(win.hwnd) }.max(96);
    win.dpi = dpi;
    rebuild_if_needed(win);
    // The controls did not move in DIPs, but the scale used to convert a click into DIPs
    // just changed, and that scale is cached alongside them. Omitting this leaves the
    // interactive states unclickable after a scaling change — see `publish_hit_regions`.
    publish_hit_regions(win);
    if win.state.is_visible() {
        // Overlay, not foreground. A scaling change is not a reason to relocate a pill that
        // is already up, and `win.dpi` was just read from *this* window's monitor — placing
        // it on someone else's would size it for one screen and put it on another.
        position(win, Anchor::Overlay);
        redraw(win);
    }
}

/// Rebuild the renderer when the DPI or the state's size no longer matches it.
fn rebuild_if_needed(win: &mut Win) {
    let size = win.state.size_dip();
    if win.renderer.matches(win.dpi, size) {
        return;
    }
    // On failure the old renderer is kept: it draws the previous size, which is wrong but
    // visible. Dropping it would leave the window with nothing to draw with at all.
    match Renderer::new(win.dpi, size) {
        Ok(r) => win.renderer = r,
        Err(e) => report(
            "renderer-rebuild-failed",
            &format!("state={} error={e:?}", state_name(&win.state)),
        ),
    }
}

/// Which window's monitor the pill is placed on.
///
/// A parameter rather than a rule baked into `position`, because the two callers genuinely
/// want different answers and the single rule was wrong for one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Anchor {
    /// The window the user is working in. Correct when a state is first **shown**: the
    /// foreground window is approximately the injection target, so the pill appears on the
    /// screen the user is typing on.
    Foreground,
    /// The overlay itself — stay on whichever monitor the pill is already on. Correct on a
    /// **rescale**, where the pill is not being newly shown and there is no reason for a
    /// scaling change to relocate it.
    Overlay,
}

/// Resolve an [`Anchor`] into the window handle to measure from.
///
/// Split out from `position` so the choice can be tested without a window, a monitor or a
/// scaling change. It only selects between handles and never dereferences one, which is why
/// the tests can pass fabricated values.
fn anchor_window(anchor: Anchor, foreground: HWND, overlay: HWND) -> HWND {
    match anchor {
        // A null handle does not mean "nearest to the overlay": `MonitorFromWindow(NULL, …)`
        // yields the *primary* monitor. During a hotplug the foreground window is being
        // relocated and can briefly be null, and taking the primary then is wrong in the
        // worst direction — on an undock the primary is often the display that just left.
        // `Blocked`, `Preview` and `Failed` never dismiss themselves, so the result would be
        // a dictation the user can neither see nor reach.
        //
        // The overlay's own window is the right fallback because it is always somewhere:
        // after a display change Windows has already moved it onto a surviving monitor.
        Anchor::Foreground if !foreground.is_invalid() => foreground,
        _ => overlay,
    }
}

/// Put the pill at the bottom-centre of a monitor, chosen per [`Anchor`].
///
/// `MONITOR_DEFAULTTONEAREST` throughout. Whispr used `MONITOR_DEFAULTTOPRIMARY`
/// (`overlay_win.rs:45`), which parks the overlay on the primary display no matter which
/// screen the user is typing on — a bug that is invisible on a laptop and obvious on a desk.
///
/// **Why the anchor is a parameter.** `rescale` used to reach this function with the
/// foreground rule still in force, and that made the overlay disagree with itself: `rescale`
/// sets `win.dpi` from the overlay's **own** monitor (`GetDpiForWindow(win.hwnd)`) and then
/// placed the pill on the *foreground* window's monitor, which may have a different DPI.
/// Observed on hardware — changing the secondary monitor's scaling moved the pill to the
/// primary, because the Settings window doing the changing was the foreground window. The
/// pill was sized at 96 and placed on a 120 screen, which guarantees a wrong-sized frame and
/// forces a corrective second pass. Anchoring to `win.hwnd` on that path makes the size and
/// the destination agree by construction.
fn position(win: &mut Win, anchor: Anchor) {
    let (w, h) = win.renderer.pixel_size();

    // Asked for only when it will be used: on the rescale path there is no foreground lookup
    // at all, so nothing can re-anchor by accident even if this function grows.
    let foreground = match anchor {
        // SAFETY: no arguments; returns null when nothing is focused, which `anchor_window`
        // handles rather than passing on to `MonitorFromWindow`.
        Anchor::Foreground => unsafe { GetForegroundWindow() },
        Anchor::Overlay => HWND::default(),
    };
    let handle = anchor_window(anchor, foreground, win.hwnd);

    // SAFETY: `handle` is a live window handle and NEAREST always returns a valid monitor.
    let monitor: HMONITOR = unsafe { MonitorFromWindow(handle, MONITOR_DEFAULTTONEAREST) };

    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` is set as the API requires.
    let area: RECT = if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        // Work area, not monitor bounds: sitting under the taskbar would hide the pill.
        info.rcWork
    } else {
        RECT { left: 0, top: 0, right: w, bottom: h }
    };

    let margin = scale(BOTTOM_MARGIN_DIP, win.dpi);
    let x = area.left + ((area.right - area.left) - w) / 2;
    let y = area.bottom - margin - h;

    // Where the pill was actually put, and what it was derived from. Off by default and
    // read from the environment rather than a build flag, so a display-hotplug repro can be
    // captured on a machine without a rebuild.
    //
    // This exists because the hotplug failure cannot be diagnosed by watching the screen:
    // a pill positioned onto a departed monitor and a pill that failed to render are the
    // same observation — nothing there — and they have nothing else in common.
    if std::env::var_os("CAPTURE_OVERLAY_DEBUG_POSITION").is_some() {
        println!(
            "  [position] dpi {} pill {w}x{h}px -> ({x},{y})  work \
             ({},{})-({},{})  anchor {}",
            win.dpi,
            area.left,
            area.top,
            area.right,
            area.bottom,
            // Naming the *path*, not just the outcome. The previous label said only
            // "foreground", which is what made the rescale-time re-anchoring take a hardware
            // session to spot: every line looked the same as a legitimate show.
            match (anchor, foreground.is_invalid()) {
                (Anchor::Foreground, false) => "foreground",
                (Anchor::Foreground, true) => "overlay (no foreground window)",
                (Anchor::Overlay, _) => "overlay (rescale)",
            },
        );
    }

    // SAFETY: the window exists and this thread owns it.
    unsafe {
        let _ = SetWindowPos(
            win.hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            0,
            0,
            // No SWP_NOZORDER: it makes Windows ignore the HWND_TOPMOST insert-after above,
            // so the pill was never re-raised and other topmost windows could cover it.
            // SWP_NOACTIVATE keeps this from ever taking focus.
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// One animation timer tick: advance the meter (recording only), then redraw.
fn animate_tick(win: &mut Win) {
    let now = Instant::now();
    let dt = now.duration_since(win.last_tick);
    win.last_tick = now;
    if matches!(win.state, OverlayState::Recording { .. }) {
        let level = f32::from_bits(win.level.load(Ordering::Relaxed));
        win.meter.tick(level, dt);
    }
    redraw(win);
}

fn redraw(win: &mut Win) {
    let bars = win.meter.bars();
    // Both timed states carry the same `since`, so the counter runs continuously across the
    // key-up transition instead of resetting under the user's eyes.
    let elapsed = match &win.state {
        OverlayState::Recording { since, .. }
        | OverlayState::Transcribing { since }
        | OverlayState::Refining { since } => since.elapsed(),
        // None of these show a counter, so there is nothing to compute.
        OverlayState::Inserted { .. }
        | OverlayState::Blocked { .. }
        | OverlayState::Preview { .. }
        | OverlayState::Failed { .. } => std::time::Duration::ZERO,
        OverlayState::Hidden => return,
    };
    // Cloned rather than borrowed: `draw` takes `&mut self` on the renderer, which lives in
    // the same struct as the state.
    let state = win.state.clone();
    if let Err(e) = win.renderer.draw(win.hwnd, &state, &bars, elapsed) {
        report("draw-failed", &format!("state={} error={e:?}", state_name(&state)));
    }
}

/// Variant name only. Never the contents: those carry dictated text and window names.
fn state_name(state: &OverlayState) -> &'static str {
    match state {
        OverlayState::Hidden => "Hidden",
        OverlayState::Recording { .. } => "Recording",
        OverlayState::Transcribing { .. } => "Transcribing",
        OverlayState::Refining { .. } => "Refining",
        OverlayState::Inserted { .. } => "Inserted",
        OverlayState::Blocked { .. } => "Blocked",
        OverlayState::Preview { .. } => "Preview",
        OverlayState::Failed { .. } => "Failed",
    }
}

/// Most lines written to the log file per process run.
const REPORT_CAP: usize = 50;
static REPORTED: AtomicUsize = AtomicUsize::new(0);

/// One log line: `<unix secs> <kind> <detail>`.
fn format_report(secs: u64, kind: &str, detail: &str) -> String {
    format!("{secs} {kind} {detail}")
}

/// Say that the overlay failed to show or draw, instead of failing silently (invariant 17).
/// Prints to stderr and appends to `%LOCALAPPDATA%\Capture\overlay.log`, at most
/// `REPORT_CAP` lines per run. Errors writing the log are ignored. Callers must pass
/// only state names and error text, never dictated text or window names.
fn report(kind: &str, detail: &str) {
    if REPORTED.fetch_add(1, Ordering::Relaxed) >= REPORT_CAP {
        return;
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format_report(secs, kind, detail);
    eprintln!("overlay: {line}");
    let Some(base) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let dir = std::path::Path::new(&base).join("Capture");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("overlay.log"))
    {
        use std::io::Write;
        let _ = writeln!(f, "{line}");
    }
}

/// Convert DIPs to physical pixels at `dpi`.
pub(crate) fn scale(dip: f32, dpi: u32) -> i32 {
    (dip * dpi as f32 / 96.0).round() as i32
}

thread_local! {
    /// Where the current state's controls are, for `WM_NCHITTEST`.
    ///
    /// A thread-local rather than a pointer stashed in `GWLP_USERDATA`, because the window
    /// procedure is only ever called on the thread that created the window — the same
    /// thread that owns `Win`. That makes the round-trip unnecessary and, more usefully,
    /// avoids handing the window procedure a raw pointer to state the message loop is
    /// holding a `&mut` to.
    static HIT_REGIONS: RefCell<(u32, Vec<(Hit, Rect)>)> =
        const { RefCell::new((96, Vec::new())) };
}

/// The window procedure.
///
/// Almost empty, and for the reason given at the top of this module: most of the messages
/// this window cares about are *posted* to the thread queue, so the loop can handle them
/// with `Win` to hand. The exceptions are the messages Windows **sends**, which never reach
/// `GetMessageW` as an `MSG` and so have to be dealt with here:
///
/// - `WM_NCHITTEST` — answered on the spot. Windows asks synchronously and needs the reply
///   before it will deliver anything else.
/// - `WM_DPICHANGED` / `WM_DISPLAYCHANGE` — converted into a posted `WM_OVERLAY_RESCALE`,
///   because the response needs `&mut Win`, which only the loop holds.
extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCHITTEST {
        return nc_hit_test(hwnd, lp);
    }

    // The DPI changed under this window, or a monitor was added, removed or rearranged.
    //
    // `lParam` carries a suggested window `RECT` for `WM_DPICHANGED`, and MSDN expects an
    // application to adopt it. This overlay deliberately ignores it: the pill is not a
    // document window the user positioned, it is anchored to the bottom centre of a monitor
    // work area, and `position()` recomputes that from `GetMonitorInfoW` at the new scale.
    // Adopting the suggestion would scale the *old* rectangle, which is only the right
    // answer while the window is already where it belongs.
    if msg == WM_DPICHANGED || msg == WM_DISPLAYCHANGE {
        // SAFETY: posting an application-defined message with no pointer payload, to the
        // queue of the thread that owns this window — which is the thread running
        // `message_loop`. A failed post means the window is going away, which is fine.
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_OVERLAY_RESCALE, WPARAM(0), LPARAM(0));
        }
        if msg == WM_DPICHANGED {
            return LRESULT(0); // handled
        }
        // `WM_DISPLAYCHANGE` still goes on to `DefWindowProcW`: it is a broadcast, and
        // swallowing it is not this window's call to make.
    }

    // SAFETY: forwarding unhandled messages, which is what a window procedure must do.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// Answer "is this point yours?" per pixel, so only the controls intercept the mouse.
///
/// `WS_EX_TRANSPARENT` is all-or-nothing: with it the whole window is invisible to the
/// mouse, and without it the whole window swallows clicks. Neither is right for `Blocked`,
/// which persists until the user decides — an all-or-nothing window would leave a
/// permanently topmost 560×64 strip at the bottom of the screen where clicks silently stop
/// working, with no explanation and no relationship to what the user was doing.
///
/// Returning `HTTRANSPARENT` tells Windows to keep looking underneath, so the pill is
/// click-through everywhere except the two buttons. The alternative — dismissing the pill
/// on a timer to free the screen — would either discard held text or leave it unreachable,
/// which is why this is worth a message handler rather than a compromise.
fn nc_hit_test(hwnd: HWND, lp: LPARAM) -> LRESULT {
    // `WM_NCHITTEST` carries **screen** coordinates, unlike the client coordinates every
    // other mouse message uses. Hit-testing without converting would be wrong by the
    // window's position on the desktop — and correct only when the pill happened to sit at
    // the origin.
    let (x, y) = client_point(lp);
    let mut pt = POINT { x, y };
    // SAFETY: the window exists and `pt` is a valid in/out parameter.
    let converted = unsafe { ScreenToClient(hwnd, &mut pt) }.as_bool();
    if !converted {
        return LRESULT(HTTRANSPARENT as isize);
    }

    let over_control = HIT_REGIONS.with(|regions| {
        let regions = regions.borrow();
        let (dpi, targets) = &*regions;
        targets.iter().any(|(_, r)| r.contains_px(pt.x, pt.y, *dpi))
    });

    LRESULT(if over_control { HTCLIENT as isize } else { HTTRANSPARENT as isize })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_line_has_secs_kind_detail() {
        assert_eq!(
            format_report(1700000000, "draw-failed", "state=Recording error=X"),
            "1700000000 draw-failed state=Recording error=X"
        );
    }

    #[test]
    fn dips_scale_to_physical_pixels() {
        assert_eq!(scale(100.0, 96), 100, "96 dpi is 1:1 by definition");
        assert_eq!(scale(100.0, 144), 150, "150% scaling");
        assert_eq!(scale(100.0, 192), 200, "200% scaling");
    }

    #[test]
    fn a_stale_scale_makes_a_control_unclickable() {
        // The arithmetic behind the `rescale` defect, pinned. `HIT_REGIONS` caches the
        // controls together with the DPI they are converted at, and `rescale` used to
        // update `win.dpi` without republishing that cache.
        //
        // Neither the thread-local nor the window is reachable from a unit test, so this
        // asserts the consequence instead: converting a real click with the wrong scale
        // misses the control it landed on. The window's answer to that miss is
        // `HTTRANSPARENT`, which means it never receives the click at all — and the states
        // this affects are the ones that never dismiss themselves.
        let state = OverlayState::Blocked { intended: "slack.exe".into(), retried: false };
        let paste = state.hit_targets()[0].1;

        // Where the user clicks after the display moves to 150%: the control is drawn at
        // 1.5x its DIP position, so that is where the pointer physically is.
        let cx = (((paste.left + paste.right) / 2.0) * 1.5) as i32;
        let cy = (((paste.top + paste.bottom) / 2.0) * 1.5) as i32;

        assert_eq!(
            state.hit_test(cx, cy, 144),
            Some(Hit::PasteAnyway),
            "the fresh scale finds the control the user clicked"
        );
        assert_eq!(
            state.hit_test(cx, cy, 96),
            None,
            "the stale scale does not — this is the pill that cannot be clicked or cleared"
        );

        // The same property at 125%, which is the pair the hardware run actually exercised
        // (96 → 120 on this machine). Pinned separately because the miss is not guaranteed
        // by the 150% case: the smaller the scale change, the closer the stale reading lands
        // to the real control, and at some factor it stops missing. See the commentary in
        // `DECISIONS.md` — at 1.25x a click on the *left edge* of `Paste anyway` reads, under
        // a stale 96, as a click on `Dismiss`, so `nc_hit_test` would answer `HTCLIENT` and
        // mask the defect. The centre, which is where a user aims, still misses.
        let cx = (((paste.left + paste.right) / 2.0) * 1.25) as i32;
        let cy = (((paste.top + paste.bottom) / 2.0) * 1.25) as i32;
        assert_eq!(state.hit_test(cx, cy, 120), Some(Hit::PasteAnyway), "fresh at 125%");
        // With a worded Discard button the stale coordinate can now hit the
        // neighboring control instead of empty space. Both are incorrect; fresh DPI
        // must be used to identify the control the user actually clicked.
        assert_ne!(state.hit_test(cx, cy, 96), Some(Hit::PasteAnyway), "stale at 125% targets the wrong place");
    }

    /// The anchor choice, pinned without a window, a monitor or a scaling change — which is
    /// what it took to find it in the first place.
    ///
    /// The finding this guards: on hardware, changing the **secondary** monitor's scaling
    /// moved the pill to the **primary**, because `rescale` reached `position` with the
    /// foreground rule still in force and the Settings window performing the change was the
    /// foreground window. The pill was then sized from one monitor and placed on another.
    ///
    /// **What this does not cover, deliberately stated:** that `rescale` actually *passes*
    /// `Anchor::Overlay`. That is wiring, and this file has already been bitten once by
    /// mistaking a test for a function for a test of its wiring — see
    /// `a_sent_display_message_is_reposted_to_the_loop`. The wiring is observable instead in
    /// the `CAPTURE_OVERLAY_DEBUG_POSITION` trace, which now prints `overlay (rescale)`
    /// rather than `foreground` on that path, and is checked on hardware during the §9.6 walk.
    #[test]
    fn a_rescale_anchors_to_the_overlay_and_a_show_anchors_to_the_foreground() {
        // Opaque stand-ins. `anchor_window` only selects between handles and never
        // dereferences one, so these values never reach Windows.
        //
        // Not `1` and `2`: `1` is `c_void`'s alignment, so clippy reads it as a hand-rolled
        // dangling pointer and offers `std::ptr::dangling_mut`. Taking that offer would give
        // both stand-ins the *same* value, and every assertion below would hold no matter
        // which handle `anchor_window` returned. The distinctness is the test.
        let foreground = HWND(0x1111 as *mut std::ffi::c_void);
        let overlay = HWND(0x2222 as *mut std::ffi::c_void);

        assert_eq!(
            anchor_window(Anchor::Foreground, foreground, overlay),
            foreground,
            "showing a state follows the window the user is working in"
        );
        assert_eq!(
            anchor_window(Anchor::Overlay, foreground, overlay),
            overlay,
            "a rescale stays put even with a foreground window available — this is the \
             re-anchoring that moved the pill onto the monitor Settings happened to be on"
        );
        assert_eq!(
            anchor_window(Anchor::Foreground, HWND::default(), overlay),
            overlay,
            "a null foreground window falls back to the overlay, not to the primary monitor"
        );
    }

    /// The wiring test. `a_stale_scale_makes_a_control_unclickable` above calls `rescale`
    /// through its own arithmetic, and `rescale` itself was reachable only from a match arm
    /// that Windows never triggered — so every test in this file passed while the DPI
    /// handling had never once run. A test for a function is not a test for its wiring.
    ///
    /// What this asserts is the half that was broken: that a **sent** `WM_DPICHANGED` or
    /// `WM_DISPLAYCHANGE` leaves a **posted** `WM_OVERLAY_RESCALE` in the queue, where
    /// `message_loop` can see it. It runs against a throwaway message-only window on the
    /// test thread, so it needs no monitor, no scaling change and no hardware — the
    /// conditions that made this defect expensive to observe in the first place.
    #[test]
    fn a_sent_display_message_is_reposted_to_the_loop() {
        use windows::Win32::UI::WindowsAndMessaging::{
            HWND_MESSAGE, PM_REMOVE, PeekMessageW, SendMessageW,
        };

        // SAFETY: retrieving this module's own instance handle.
        let instance = unsafe { GetModuleHandleW(None) }.expect("module handle");
        let class = w!("CaptureOverlayRoutingTest");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        // SAFETY: `wc` is fully initialised and `class` is a static wide string.
        unsafe { RegisterClassExW(&wc) };

        // A message-only window: it has a queue and a window procedure, and can never be
        // drawn, so a test run cannot flash anything on the user's screen.
        // SAFETY: the class was just registered.
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                class,
                PCWSTR::null(),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance.into()),
                None,
            )
        }
        .expect("message-only window");

        // Take anything already queued, so the assertions below cannot read a stale post.
        let mut msg = MSG::default();
        // SAFETY: `msg` is a valid out-parameter and `hwnd` is a live window.
        while unsafe { PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE) }.as_bool() {}

        let rescale_was_posted = |hwnd| {
            let mut msg = MSG::default();
            // SAFETY: `msg` is a valid out-parameter; the filter matches one message id.
            unsafe {
                PeekMessageW(&mut msg, Some(hwnd), WM_OVERLAY_RESCALE, WM_OVERLAY_RESCALE, PM_REMOVE)
            }
            .as_bool()
        };

        for (msg_id, name) in [(WM_DPICHANGED, "WM_DPICHANGED"), (WM_DISPLAYCHANGE, "WM_DISPLAYCHANGE")]
        {
            // SAFETY: a live window of a class whose procedure is `wndproc`. Same-thread,
            // so this reaches the procedure the way Windows delivers it — synchronously,
            // bypassing the queue, which is precisely why the loop could not see it.
            unsafe { SendMessageW(hwnd, msg_id, None, None) };
            assert!(
                rescale_was_posted(hwnd),
                "{name} left no WM_OVERLAY_RESCALE in the queue, so `rescale` will never run"
            );
        }

        // Negative control: the conversion is specific to those two, not a blanket repost.
        // SAFETY: as above.
        unsafe { SendMessageW(hwnd, WM_TIMER, None, None) };
        assert!(!rescale_was_posted(hwnd), "an unrelated message asked for a rescale");

        // SAFETY: the window was created on this thread and is not used afterwards.
        unsafe { let _ = DestroyWindow(hwnd); };
    }
}

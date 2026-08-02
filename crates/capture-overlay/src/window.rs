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
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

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
    GetForegroundWindow, GetMessageW, GetWindowLongPtrW, HWND_TOPMOST, KillTimer, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE,
    TranslateMessage, HTCLIENT, HTTRANSPARENT, IDC_ARROW, LoadCursorW, SWP_FRAMECHANGED,
    WM_APP, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONUP, WM_NCHITTEST, WM_TIMER, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::render::Renderer;
use crate::state::{Hit, Rect};
use crate::{Overlay, OverlayError, OverlayEvent, OverlayState};

/// Posted to wake the message loop when a command has been queued.
///
/// `GetMessageW` blocks until Windows has something to deliver, and a channel send is
/// invisible to it. Without this, a `show` would sit unread until some unrelated message
/// arrived.
const WM_OVERLAY_COMMAND: u32 = WM_APP + 1;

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
/// ~33 Hz. The level meter is the only thing moving fast enough to care, and this is a
/// status pill rather than a game — a higher rate would spend battery to no visible end.
/// The timer only runs while [`OverlayState::animates`] is true, so an idle overlay costs
/// nothing at all.
const ANIMATE_MS: u32 = 30;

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
            WM_TIMER if msg.wParam.0 == TIMER_ANIMATE => redraw(win),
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
            WM_DPICHANGED | WM_DISPLAYCHANGE => rescale(win),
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

    position(win);
    redraw(win);
    // SHOWNOACTIVATE, not SHOW: taking focus here would make the overlay the foreground
    // window and G2 would then refuse every injection.
    // SAFETY: the window exists and this thread owns it.
    unsafe { let _ = ShowWindow(win.hwnd, SW_SHOWNOACTIVATE); };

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
        position(win);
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
    if let Ok(r) = Renderer::new(win.dpi, size) {
        win.renderer = r;
    }
}

/// Put the pill at the bottom-centre of the monitor the user is actually looking at.
///
/// The monitor is chosen from the **foreground** window with `MONITOR_DEFAULTTONEAREST`.
/// Whispr used `MONITOR_DEFAULTTOPRIMARY` (`overlay_win.rs:45`), which parks the overlay on
/// the primary display no matter which screen the user is typing on — a bug that is
/// invisible on a laptop and obvious on a desk.
fn position(win: &mut Win) {
    let (w, h) = win.renderer.pixel_size();

    // SAFETY: a null handle is accepted and yields the primary monitor, which is the right
    // fallback when nothing is focused.
    let monitor: HMONITOR =
        unsafe { MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST) };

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

    // SAFETY: the window exists and this thread owns it.
    unsafe {
        let _ = SetWindowPos(
            win.hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

fn redraw(win: &mut Win) {
    let level = f32::from_bits(win.level.load(Ordering::Relaxed));
    // Both timed states carry the same `since`, so the counter runs continuously across the
    // key-up transition instead of resetting under the user's eyes.
    let elapsed = match &win.state {
        OverlayState::Recording { since, .. } | OverlayState::Transcribing { since } => {
            since.elapsed()
        }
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
    let _ = win.renderer.draw(win.hwnd, &state, level, elapsed);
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
/// Almost empty, and for the reason given at the top of this module: the messages this
/// window cares about are *posted* to the thread queue, so the loop can handle them with
/// `Win` to hand. `WM_NCHITTEST` is the exception, because it is **sent** — Windows asks
/// synchronously and needs the answer before it will deliver anything else.
extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCHITTEST {
        return nc_hit_test(hwnd, lp);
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
    }
}

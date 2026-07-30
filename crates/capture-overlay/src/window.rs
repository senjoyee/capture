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
//! - `WS_EX_TRANSPARENT` — clicks pass through to whatever is underneath (§8.1).
//! - `WS_EX_TOOLWINDOW` — keeps it out of the taskbar and out of Alt-Tab.
//! - `WS_EX_TOPMOST` — above the application being dictated into.

use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, GetMonitorInfoW,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_EXSTYLE,
    GetForegroundWindow, GetMessageW, GetWindowLongPtrW, HWND_TOPMOST, KillTimer, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE,
    TranslateMessage, WM_APP, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_TIMER, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::render::Renderer;
use crate::{Overlay, OverlayError, OverlayState};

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
}

pub(crate) fn spawn() -> Result<Overlay, OverlayError> {
    let (tx, rx) = channel();
    let level = Arc::new(AtomicU32::new(0));
    let hwnd_slot = Arc::new(AtomicIsize::new(0));

    // The thread reports the outcome of window creation back here, so `spawn` can fail
    // with a real error rather than returning a handle to a thread that already died.
    let (ready_tx, ready_rx) = channel::<Result<(), OverlayError>>();

    let thread_level = Arc::clone(&level);
    let thread_hwnd = Arc::clone(&hwnd_slot);
    let thread = std::thread::Builder::new()
        .name("capture-overlay".into())
        .spawn(move || thread_main(rx, thread_level, thread_hwnd, ready_tx))
        .map_err(|e| OverlayError::Thread(e.to_string()))?;

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(Overlay { tx, hwnd: hwnd_slot, level, thread: Some(thread) }),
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

    let mut win = match create(level) {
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

fn create(level: Arc<AtomicU32>) -> Result<Win, OverlayError> {
    // SAFETY: retrieving this module's own instance handle.
    let instance = unsafe { GetModuleHandleW(None) }
        .map_err(|e| OverlayError::Window(e.to_string()))?;

    let class = w!("CaptureOverlayWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        lpszClassName: class,
        // No background brush and no cursor: this window never receives WM_ERASEBKGND
        // (its pixels come from UpdateLayeredWindow) and never receives mouse messages
        // (WS_EX_TRANSPARENT).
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

    let renderer = Renderer::new(dpi)?;

    Ok(Win {
        hwnd,
        renderer,
        state: OverlayState::Hidden,
        level,
        dpi,
        animating: false,
        dwelling: false,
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

fn set_click_through(hwnd: HWND, on: bool) {
    // SAFETY: reading and writing this window's extended style.
    unsafe {
        let cur = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let bit = WS_EX_TRANSPARENT.0 as isize;
        let next = if on { cur | bit } else { cur & !bit };
        if next != cur {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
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
fn rescale(win: &mut Win) {
    // SAFETY: the window exists.
    let dpi = unsafe { GetDpiForWindow(win.hwnd) }.max(96);
    if dpi != win.dpi {
        win.dpi = dpi;
        if let Ok(r) = Renderer::new(dpi) {
            win.renderer = r;
        }
    }
    if win.state.is_visible() {
        position(win);
        redraw(win);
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
        // Neither shows a counter, so there is nothing to compute.
        OverlayState::Inserted { .. } => std::time::Duration::ZERO,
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

/// The window procedure.
///
/// Deliberately almost empty. The message loop above handles what matters, because it has
/// the `Win` state to hand and a window procedure would need a pointer round-trip through
/// `GWLP_USERDATA` to reach it. The messages this window cares about are all posted to the
/// thread queue rather than sent, so they are visible in the loop.
extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: forwarding unhandled messages, which is what a window procedure must do.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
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
}

//! The notification-area icon: the only always-visible part of Capture.
//!
//! Capture has no main window. Without a tray icon there is no way to tell that it is
//! running, no way to pause it before typing a password, and no way to quit it short of
//! Task Manager — which is not an acceptable exit path for something that owns a low-level
//! keyboard hook.
//!
//! ## Why this gets its own thread
//!
//! `Shell_NotifyIcon` needs a window, and that window needs a thread that pumps messages.
//! There are three candidate threads and two of them are wrong:
//!
//! - **The hotkey hook's thread** already runs a `GetMessageW` loop, so it looks like the
//!   cheap option. It is inside `capture-core::hotkey`, which `CLAUDE.md` names *the audit
//!   surface* — the one module whose behaviour has to be readable by someone deciding
//!   whether Capture is a keylogger. Adding menu handling to it makes that module harder to
//!   audit for no benefit, and it is in the wrong crate anyway (invariant 15: no UI in
//!   core).
//! - **The overlay's thread** pumps messages too, but its window is layered, click-through
//!   and topmost. A context menu owned by it inherits an activation story that took the
//!   whole of Phase 3 to get right.
//! - **A dedicated thread**, which is what this is. It owns one hidden window, one icon, and
//!   one blocking message loop, and it talks to the main loop by channel only.
//!
//! ## The window is hidden but not message-only
//!
//! `HWND_MESSAGE` windows are cheaper and would be the obvious choice for something never
//! shown. They do not receive broadcast messages, and `TaskbarCreated` — the message
//! Explorer broadcasts when it restarts — is exactly the broadcast this module must not
//! miss. An Explorer restart is routine on Windows, and a tray utility that vanishes from
//! the notification area until the next reboot looks like a crash. So: an ordinary top-level
//! window that is simply never shown.

use std::sync::mpsc::{Receiver, channel};

/// What the user picked from the tray menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    /// Stop responding to the hotkey. The hook stays installed; see `Ptt`'s `Pause`.
    Pause,
    /// Start responding again.
    Resume,
    /// Shut down: uninstall the hook, close the microphone, exit.
    Quit,
}

/// A live tray icon. Dropping it removes the icon and stops its thread.
#[derive(Debug)]
pub struct Tray {
    #[cfg(windows)]
    thread_id: u32,
    #[cfg(windows)]
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Start the tray icon, returning it and the channel its menu commands arrive on.
pub fn start() -> Result<(Tray, Receiver<TrayCommand>), String> {
    let (tx, rx) = channel();
    let tray = imp::start(tx)?;
    Ok((tray, rx))
}

impl Tray {
    /// Update the icon's tooltip to reflect paused or running.
    ///
    /// The tooltip is the only status Capture shows when the overlay is hidden, so "is it
    /// paused?" has to be answerable by hovering rather than by dictating and seeing whether
    /// anything happens.
    pub fn set_paused(&self, paused: bool) {
        imp::set_paused(self, paused);
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        imp::stop(self);
    }
}

#[cfg(windows)]
mod imp {
    use super::{Tray, TrayCommand};
    use std::cell::RefCell;
    use std::sync::mpsc::Sender;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetCursorPos, GetMessageW, HICON, IDI_APPLICATION, LoadIconW, MF_SEPARATOR,
        MF_STRING, MSG, PostMessageW, PostQuitMessage, PostThreadMessageW, RegisterClassExW,
        RegisterWindowMessageW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_RETURNCMD,
        TPM_RIGHTALIGN, TrackPopupMenu, TranslateMessage, WM_APP, WM_DESTROY, WM_QUIT,
        WM_RBUTTONUP, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
    };
    use windows::core::{PCWSTR, w};

    /// The tray icon's callback message. `WM_APP + n` is the documented private range.
    const WM_TRAY: u32 = WM_APP + 1;
    /// Posted to the tray thread to ask it to shut down.
    const WM_TRAY_QUIT: u32 = WM_APP + 2;
    /// Posted to the tray thread with the new paused state in `wParam`.
    const WM_TRAY_PAUSED: u32 = WM_APP + 3;

    /// Menu command ids. Any non-zero value works; these are just distinct.
    const ID_PAUSE: usize = 1;
    const ID_QUIT: usize = 2;

    /// One icon per process, so a fixed id is fine.
    const ICON_ID: u32 = 1;

    /// Per-thread state for the tray window. Thread-local rather than a static because
    /// exactly one thread ever touches it, which makes the `RefCell` sound without a lock —
    /// the same shape `hotkey::hook` uses for its state.
    struct TrayState {
        hwnd: HWND,
        commands: Sender<TrayCommand>,
        paused: bool,
        /// Explorer's "I just restarted, re-add your icon" broadcast, resolved at runtime.
        taskbar_created: u32,
    }

    thread_local! {
        static STATE: RefCell<Option<TrayState>> = const { RefCell::new(None) };
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Fill `szTip` from a `&str`, truncating rather than overflowing.
    ///
    /// `szTip` is a fixed 128-wide-character array. A tooltip longer than that is a bug in
    /// the caller, not something to fail a tray icon over, so it truncates — but it must
    /// leave room for the NUL, which is why the copy stops at 127.
    pub(super) fn tip(text: &str) -> [u16; 128] {
        let mut buf = [0u16; 128];
        for (slot, ch) in buf.iter_mut().zip(text.encode_utf16().take(127)) {
            *slot = ch;
        }
        buf
    }

    fn icon_data(hwnd: HWND, icon: HICON, tooltip: &str) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: icon,
            szTip: tip(tooltip),
            ..Default::default()
        }
    }

    pub(super) fn tooltip_for(paused: bool) -> &'static str {
        if paused {
            "Capture — paused"
        } else {
            "Capture — hold the hotkey to dictate"
        }
    }

    pub fn start(commands: Sender<TrayCommand>) -> Result<Tray, String> {
        let (ready, ready_rx) = std::sync::mpsc::channel();

        let thread = std::thread::Builder::new()
            .name("capture-tray".into())
            .spawn(move || tray_thread(commands, ready))
            .map_err(|e| e.to_string())?;

        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok(Tray { thread_id, thread: Some(thread) }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err("tray thread exited before it reported readiness".into()),
        }
    }

    fn tray_thread(commands: Sender<TrayCommand>, ready: Sender<Result<u32, String>>) {
        // SAFETY: retrieving this module's own instance handle.
        let instance = match unsafe { GetModuleHandleW(None) } {
            Ok(i) => i,
            Err(e) => {
                let _ = ready.send(Err(e.to_string()));
                return;
            }
        };

        let class = w!("CaptureTrayWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        // SAFETY: `wc` is fully initialised and `class` is a static wide string.
        unsafe { RegisterClassExW(&wc) };

        // Never shown — no WS_VISIBLE, and nothing calls ShowWindow. WS_EX_TOOLWINDOW keeps
        // it out of the Alt-Tab list, which it would otherwise join the moment anything
        // made it visible by accident.
        // SAFETY: the class was just registered.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class,
                w!("Capture"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )
        };
        let hwnd = match hwnd {
            Ok(h) => h,
            Err(e) => {
                let _ = ready.send(Err(e.to_string()));
                return;
            }
        };

        // The stock application icon. Capture has no icon resource yet, and invariant 17's
        // spirit applies: a missing icon should look like a missing icon, not like a missing
        // tray entry. A null HICON with NIF_ICON set produces a blank gap in the tray that
        // is very hard to find with a mouse.
        // SAFETY: a null instance with a system icon id loads a shared icon needing no
        // cleanup.
        let icon = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();

        let taskbar_created = {
            let name = wide("TaskbarCreated");
            // SAFETY: `name` is a valid NUL-terminated wide string that outlives the call.
            unsafe { RegisterWindowMessageW(PCWSTR(name.as_ptr())) }
        };

        let data = icon_data(hwnd, icon, tooltip_for(false));
        // SAFETY: `data` is fully initialised and `hwnd` is a window on this thread.
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool() {
            // SAFETY: destroying a window this thread created and will not use again.
            let _ = unsafe { DestroyWindow(hwnd) };
            let _ = ready.send(Err("Shell_NotifyIcon refused to add the icon".into()));
            return;
        }

        STATE.with(|s| {
            *s.borrow_mut() = Some(TrayState { hwnd, commands, paused: false, taskbar_created });
        });

        // SAFETY: reading this thread's own id.
        let thread_id = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let _ = ready.send(Ok(thread_id));

        run_message_loop(icon);

        // Remove the icon before the window goes away. Skipping this leaves a ghost icon in
        // the notification area until the user waves the mouse over it.
        let gone = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: ICON_ID,
            ..Default::default()
        };
        // SAFETY: `gone` identifies the icon added above.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &gone) };
        STATE.with(|s| *s.borrow_mut() = None);
        // SAFETY: destroying a window this thread created and will not use again.
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    fn run_message_loop(icon: HICON) {
        let mut msg = MSG::default();
        loop {
            // SAFETY: `msg` is a valid writable MSG. A null HWND collects thread messages
            // too, which is how WM_TRAY_QUIT arrives.
            let result = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if result.0 <= 0 {
                return; // WM_QUIT, or an error.
            }

            match msg.message {
                WM_TRAY_QUIT | WM_QUIT => return,
                WM_TRAY_PAUSED => {
                    let paused = msg.wParam.0 != 0;
                    STATE.with(|s| {
                        if let Some(state) = s.borrow_mut().as_mut() {
                            state.paused = paused;
                            let data = icon_data(state.hwnd, icon, tooltip_for(paused));
                            // SAFETY: `data` identifies the icon added at startup.
                            let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
                        }
                    });
                }
                other => {
                    // Explorer restarted and dropped every tray icon on the floor. Re-add
                    // ours. This is not registered as a constant because the id is assigned
                    // at runtime, so it cannot be matched in a pattern.
                    let readd = STATE.with(|s| {
                        s.borrow()
                            .as_ref()
                            .filter(|st| other != 0 && other == st.taskbar_created)
                            .map(|st| st.hwnd)
                    });
                    if let Some(hwnd) = readd {
                        let paused =
                            STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.paused));
                        let data = icon_data(hwnd, icon, tooltip_for(paused));
                        // SAFETY: `data` is fully initialised for a window on this thread.
                        let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
                        continue;
                    }
                    // SAFETY: `msg` was filled by GetMessageW and is untouched since.
                    let _ = unsafe { TranslateMessage(&msg) };
                    // SAFETY: as above.
                    unsafe { DispatchMessageW(&msg) };
                }
            }
        }
    }

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAY => {
                // The low word of lParam is the mouse message. Both buttons open the menu:
                // there is no primary action worth a left-click here, and a tray icon that
                // ignores left-clicks reads as unresponsive.
                let event = (lparam.0 as u32) & 0xffff;
                const WM_LBUTTONUP: u32 = 0x0202;
                if event == WM_RBUTTONUP || event == WM_LBUTTONUP {
                    show_menu(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                // SAFETY: posting a quit to this thread's own queue.
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            // SAFETY: forwarding a message this window does not handle.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn show_menu(hwnd: HWND) {
        let paused = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.paused));

        let mut pos = POINT::default();
        // SAFETY: `pos` is a valid writable POINT.
        if unsafe { GetCursorPos(&mut pos) }.is_err() {
            return;
        }

        // SAFETY: creates an empty popup menu, destroyed below on every path.
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else { return };

        let toggle = wide(if paused { "Resume dictation" } else { "Pause dictation" });
        let quit = wide("Quit Capture");

        // SAFETY: `menu` is a live menu and the strings outlive the AppendMenuW calls —
        // AppendMenuW copies the text.
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, ID_PAUSE, PCWSTR(toggle.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, PCWSTR(quit.as_ptr()));
        }

        // Required before TrackPopupMenu, and documented as such: without it the menu does
        // not dismiss when the user clicks elsewhere, and is left on screen over whatever
        // they clicked next.
        // SAFETY: `hwnd` is this thread's window.
        let _ = unsafe { SetForegroundWindow(hwnd) };

        // TPM_RIGHTALIGN | TPM_BOTTOMALIGN puts the menu above and left of the cursor, which
        // is where it belongs for an icon in the bottom-right notification area.
        //
        // TPM_RETURNCMD makes this return the chosen command id rather than posting a
        // WM_COMMAND. That matters here: it keeps the whole menu interaction inside this one
        // function, so there is no second entry point in the wndproc that has to re-derive
        // which item was clicked and what the paused state was when the menu opened.
        // SAFETY: `menu` is live, `hwnd` is this thread's window, and the `None` rect means
        // "no exclusion area".
        let picked = unsafe {
            TrackPopupMenu(
                menu,
                TPM_RIGHTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pos.x,
                pos.y,
                None,
                hwnd,
                None,
            )
        };

        // The documented companion to the SetForegroundWindow above: without this post, the
        // menu can stay up after the selection.
        // SAFETY: posting a benign message to this thread's own window.
        let _ = unsafe { PostMessageW(Some(hwnd), 0, WPARAM(0), LPARAM(0)) };

        // SAFETY: `menu` is not used after this.
        let _ = unsafe { DestroyMenu(menu) };

        let command = match picked.0 as usize {
            ID_PAUSE if paused => TrayCommand::Resume,
            ID_PAUSE => TrayCommand::Pause,
            ID_QUIT => TrayCommand::Quit,
            _ => return, // Dismissed without choosing.
        };

        STATE.with(|s| {
            if let Some(state) = s.borrow_mut().as_mut() {
                if let TrayCommand::Pause | TrayCommand::Resume = command {
                    state.paused = command == TrayCommand::Pause;
                }
                let _ = state.commands.send(command);
            }
        });
    }

    pub fn set_paused(tray: &Tray, paused: bool) {
        // SAFETY: posting to a thread started by this module and not yet joined.
        let _ = unsafe {
            PostThreadMessageW(
                tray.thread_id,
                WM_TRAY_PAUSED,
                WPARAM(usize::from(paused)),
                LPARAM(0),
            )
        };
    }

    pub fn stop(tray: &mut Tray) {
        if let Some(thread) = tray.thread.take() {
            // SAFETY: posting to a thread that is still running its message loop.
            let _ = unsafe {
                PostThreadMessageW(tray.thread_id, WM_TRAY_QUIT, WPARAM(0), LPARAM(0))
            };
            let _ = thread.join();
        }
    }
}

// INVARIANT 17: platform-specific code fails loudly. A stub that returned a `Tray` doing
// nothing would produce an app that claims to be in the notification area and is not, with
// no way to quit it — the exact class of silent no-op the prototype shipped.
#[cfg(not(windows))]
mod imp {
    use super::{Tray, TrayCommand};
    use std::sync::mpsc::Sender;

    pub fn start(_: Sender<TrayCommand>) -> Result<Tray, String> {
        Err("the tray icon is implemented for Windows only (charter invariant 17)".into())
    }
    pub fn set_paused(_: &Tray, _: bool) {}
    pub fn stop(_: &mut Tray) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_and_resume_are_distinct_commands() {
        // They arrive on one channel and drive opposite hook events; conflating them would
        // make the menu item a no-op every second click.
        assert_ne!(TrayCommand::Pause, TrayCommand::Resume);
    }

    #[cfg(windows)]
    #[test]
    fn a_long_tooltip_truncates_instead_of_overflowing() {
        // szTip is a fixed 128-wide-char array. The failure this prevents is a buffer
        // overrun in a struct handed straight to the shell.
        let long = "x".repeat(500);
        let buf = super::imp::tip(&long);
        assert_eq!(buf.len(), 128);
        assert_eq!(buf[127], 0, "the array must stay NUL-terminated");
        assert_eq!(buf[126], b'x' as u16, "and must otherwise be filled");
    }

    #[cfg(windows)]
    #[test]
    fn a_short_tooltip_is_nul_terminated_right_after_the_text() {
        let buf = super::imp::tip("hi");
        assert_eq!(buf[0], b'h' as u16);
        assert_eq!(buf[1], b'i' as u16);
        assert_eq!(buf[2], 0);
    }

    /// The tray's whole lifecycle: create the window, add the icon, tear it down, join.
    ///
    /// This is the one test that executes any Win32 in this module, and it exists because
    /// `main` treats `start()` failing as **fatal** — a broken tray does not degrade Capture,
    /// it stops it launching. The three string tests above would all pass with the window
    /// creation completely broken.
    ///
    /// It also pins the shutdown ordering. `Drop` posts `WM_TRAY_QUIT` and then *joins* the
    /// tray thread; if the loop ever stopped answering that message, this test hangs rather
    /// than the user's machine keeping a stray process and a ghost icon after Quit.
    ///
    /// Briefly adds and removes a real notification-area icon. That is the point.
    #[cfg(windows)]
    #[test]
    fn the_tray_starts_and_shuts_down_cleanly() {
        let (tray, _commands) = start().expect("the tray must start — main treats this as fatal");
        // Exercise the tooltip-update message path too: it posts to the same loop.
        tray.set_paused(true);
        tray.set_paused(false);
        drop(tray); // Must return. A hang here is the regression this test exists to catch.
    }

    #[cfg(windows)]
    #[test]
    fn the_tooltip_says_whether_capture_is_paused() {
        // With the overlay hidden this string is the only status Capture shows.
        assert!(super::imp::tooltip_for(true).contains("paused"));
        assert!(!super::imp::tooltip_for(false).contains("paused"));
    }
}

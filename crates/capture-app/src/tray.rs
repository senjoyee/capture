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
    /// Select a saved recording; the next hotkey binds its fresh destination.
    Recover,
    /// Turn the near-live words in the overlay on or off. Carries the new state, which is
    /// the opposite of what the menu showed when it was clicked.
    LiveText(bool),
}

/// The menu text for the near-live item, and whether it is greyed out.
///
/// `limit` is the request limit Azure has reported, 0 if it has not reported one yet. An
/// unknown limit is **not** unavailable: the first dictation of a session has no limit to
/// read, and greying the item then would make it look broken before it has been tried.
/// Only a limit that is known and too low greys it, and the text says why.
///
/// Pure and outside the Windows module so a test can check it without a menu.
pub(crate) fn live_item(limit: u32) -> (String, bool) {
    const LABEL: &str = "Show words while speaking (uses more Azure)";
    if limit != 0 && !capture_core::stt::live_available(limit) {
        (
            format!("{LABEL} — unavailable: Azure allows {limit} requests/min"),
            true,
        )
    } else {
        (LABEL.to_owned(), false)
    }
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
    /// Switch the icon and its tooltip between running and paused.
    ///
    /// With the overlay hidden this is the only status Capture shows, so "is it paused?" has
    /// to be answerable by looking rather than by dictating and seeing whether anything
    /// happens. The icon greys out; the tooltip says so in words for anyone who cannot rely
    /// on the colour.
    pub fn set_paused(&self, paused: bool) {
        imp::set_paused(self, paused);
    }

    /// Show whether the near-live words are on, and grey the item out when the deployment's
    /// known request limit is too low for them. `limit` is 0 while it is unknown.
    pub fn set_live(&self, enabled: bool, limit: u32) {
        imp::set_live(self, enabled, limit);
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
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
        DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, HICON,
        IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, LoadIconW, LoadImageW, MF_CHECKED, MF_ENABLED,
        MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, PostMessageW, PostQuitMessage, PostThreadMessageW, RegisterClassExW,
        RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow, TPM_BOTTOMALIGN,
        TPM_RETURNCMD, TPM_RIGHTALIGN, TrackPopupMenu, TranslateMessage, WM_APP, WM_DESTROY,
        WM_QUIT, WM_RBUTTONUP, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
    };
    use windows::core::{PCWSTR, w};

    /// The tray icon's callback message. `WM_APP + n` is the documented private range.
    const WM_TRAY: u32 = WM_APP + 1;
    /// Posted to the tray thread to ask it to shut down.
    const WM_TRAY_QUIT: u32 = WM_APP + 2;
    /// Posted to the tray thread with the new paused state in `wParam`.
    const WM_TRAY_PAUSED: u32 = WM_APP + 3;
    /// Posted to the tray thread: near-live on/off in `wParam`, request limit in `lParam`.
    const WM_TRAY_LIVE: u32 = WM_APP + 4;

    /// Menu command ids. Any non-zero value works; these are just distinct.
    const ID_PAUSE: usize = 1;
    const ID_QUIT: usize = 2;
    const ID_RECOVER: usize = 3;
    const ID_LIVE: usize = 4;

    /// One icon per process, so a fixed id is fine.
    const ICON_ID: u32 = 1;

    /// Resource ids from `assets/capture.rc`. Changing either means changing both files.
    const IDI_CAPTURE: u16 = 1;
    const IDI_CAPTURE_PAUSED: u16 = 2;

    /// The two microphone icons, and whether they are ours to destroy.
    ///
    /// The distinction is not cosmetic. An icon loaded from this module's own resources
    /// belongs to this process and leaks if it is not destroyed; the stock system icon used
    /// as a fallback is shared and destroying it is a bug. Rather than remember which is
    /// which at teardown, the flag records it at load time.
    #[derive(Clone, Copy)]
    pub(super) struct Icons {
        pub(super) running: HICON,
        pub(super) paused: HICON,
        pub(super) owned: bool,
    }

    impl Icons {
        fn for_state(&self, paused: bool) -> HICON {
            if paused { self.paused } else { self.running }
        }
    }

    /// Load one icon at the size the notification area actually draws.
    ///
    /// `LoadIconW` would be shorter and is what this module used before it had icons of its
    /// own. It always yields the large (32-pixel) image and leaves the shell to shrink it,
    /// which is the usual cause of a soft, muddy tray icon. Asking `LoadImageW` for the
    /// small-icon metric picks the 16- or 20-pixel image out of the .ico directly.
    fn load_small_icon(instance: HINSTANCE, id: u16) -> Option<HICON> {
        // SAFETY: two documented system metrics, no arguments to get wrong.
        let cx = unsafe { GetSystemMetrics(SM_CXSMICON) };
        // SAFETY: as above.
        let cy = unsafe { GetSystemMetrics(SM_CYSMICON) };

        // SAFETY: `instance` is this module's own handle, and a resource id is passed in the
        // name pointer as a small integer — the MAKEINTRESOURCE convention the API defines.
        let handle = unsafe {
            LoadImageW(
                Some(instance),
                PCWSTR(id as usize as *const u16),
                IMAGE_ICON,
                cx,
                cy,
                LR_DEFAULTCOLOR,
            )
        }
        .ok()?;
        Some(HICON(handle.0))
    }

    /// Both icons, falling back to the stock application icon if the resources are missing.
    ///
    /// A null `HICON` with `NIF_ICON` set produces a blank gap in the notification area that
    /// is very hard to find with a mouse — and the menu behind it is the only way to quit
    /// Capture. So a missing resource degrades to an ugly icon, never to no icon. The build
    /// script makes a missing resource a build failure, so this path should be unreachable.
    pub(super) fn load_icons(instance: HINSTANCE) -> Icons {
        if let (Some(running), Some(paused)) = (
            load_small_icon(instance, IDI_CAPTURE),
            load_small_icon(instance, IDI_CAPTURE_PAUSED),
        ) {
            return Icons {
                running,
                paused,
                owned: true,
            };
        }

        // SAFETY: a null instance with a system icon id loads a shared icon needing no
        // cleanup — which is exactly what `owned: false` records.
        let stock = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
        Icons {
            running: stock,
            paused: stock,
            owned: false,
        }
    }

    pub(super) fn destroy_icons(icons: Icons) {
        if !icons.owned {
            return;
        }
        // SAFETY: both handles came from LoadImageW without LR_SHARED, so they are this
        // process's to destroy, and nothing uses them after this point.
        unsafe {
            let _ = DestroyIcon(icons.running);
            let _ = DestroyIcon(icons.paused);
        }
    }

    /// Per-thread state for the tray window. Thread-local rather than a static because
    /// exactly one thread ever touches it, which makes the `RefCell` sound without a lock —
    /// the same shape `hotkey::hook` uses for its state.
    struct TrayState {
        hwnd: HWND,
        commands: Sender<TrayCommand>,
        paused: bool,
        /// Whether the near-live words are on, as the menu shows it.
        live: bool,
        /// The request limit Azure reported, 0 if unknown. Decides whether the item is greyed.
        live_limit: u32,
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
            Ok(Ok(thread_id)) => Ok(Tray {
                thread_id,
                thread: Some(thread),
            }),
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

        let icons = load_icons(instance.into());

        let taskbar_created = {
            let name = wide("TaskbarCreated");
            // SAFETY: `name` is a valid NUL-terminated wide string that outlives the call.
            unsafe { RegisterWindowMessageW(PCWSTR(name.as_ptr())) }
        };

        let data = icon_data(hwnd, icons.for_state(false), tooltip_for(false));
        // SAFETY: `data` is fully initialised and `hwnd` is a window on this thread.
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool() {
            // SAFETY: destroying a window this thread created and will not use again.
            let _ = unsafe { DestroyWindow(hwnd) };
            destroy_icons(icons);
            let _ = ready.send(Err("Shell_NotifyIcon refused to add the icon".into()));
            return;
        }

        STATE.with(|s| {
            *s.borrow_mut() = Some(TrayState {
                hwnd,
                commands,
                paused: false,
                live: false,
                live_limit: 0,
                taskbar_created,
            });
        });

        // SAFETY: reading this thread's own id.
        let thread_id = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let _ = ready.send(Ok(thread_id));

        run_message_loop(icons);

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
        // After the window, because the shell may still be drawing the icon until it is gone.
        destroy_icons(icons);
    }

    fn run_message_loop(icons: Icons) {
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
                            let data =
                                icon_data(state.hwnd, icons.for_state(paused), tooltip_for(paused));
                            // SAFETY: `data` identifies the icon added at startup.
                            let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
                        }
                    });
                }
                WM_TRAY_LIVE => {
                    STATE.with(|s| {
                        if let Some(state) = s.borrow_mut().as_mut() {
                            state.live = msg.wParam.0 != 0;
                            state.live_limit = msg.lParam.0 as u32;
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
                        let data = icon_data(hwnd, icons.for_state(paused), tooltip_for(paused));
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
        let (paused, live, live_limit) = STATE.with(|s| {
            s.borrow()
                .as_ref()
                .map_or((false, false, 0), |st| (st.paused, st.live, st.live_limit))
        });

        let mut pos = POINT::default();
        // SAFETY: `pos` is a valid writable POINT.
        if unsafe { GetCursorPos(&mut pos) }.is_err() {
            return;
        }

        // SAFETY: creates an empty popup menu, destroyed below on every path.
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            return;
        };

        let toggle = wide(if paused {
            "Resume dictation"
        } else {
            "Pause dictation"
        });
        let quit = wide("Quit Capture");
        let recover = wide("Recover next saved recording?");
        let (live_text, live_grayed) = super::live_item(live_limit);
        let live_text = wide(&live_text);
        let live_flags = MF_STRING
            | if live { MF_CHECKED } else { MF_UNCHECKED }
            | if live_grayed { MF_GRAYED } else { MF_ENABLED };

        // SAFETY: `menu` is a live menu and the strings outlive the AppendMenuW calls —
        // AppendMenuW copies the text.
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, ID_PAUSE, PCWSTR(toggle.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, ID_RECOVER, PCWSTR(recover.as_ptr()));
            let _ = AppendMenuW(menu, live_flags, ID_LIVE, PCWSTR(live_text.as_ptr()));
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
            ID_RECOVER => TrayCommand::Recover,
            ID_LIVE => TrayCommand::LiveText(!live),
            _ => return, // Dismissed without choosing.
        };

        STATE.with(|s| {
            if let Some(state) = s.borrow_mut().as_mut() {
                if let TrayCommand::Pause | TrayCommand::Resume = command {
                    state.paused = command == TrayCommand::Pause;
                }
                if let TrayCommand::LiveText(on) = command {
                    state.live = on;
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

    pub fn set_live(tray: &Tray, enabled: bool, limit: u32) {
        // SAFETY: posting to a thread started by this module and not yet joined.
        let _ = unsafe {
            PostThreadMessageW(
                tray.thread_id,
                WM_TRAY_LIVE,
                WPARAM(usize::from(enabled)),
                LPARAM(limit as isize),
            )
        };
    }

    pub fn stop(tray: &mut Tray) {
        if let Some(thread) = tray.thread.take() {
            // SAFETY: posting to a thread that is still running its message loop.
            let _ =
                unsafe { PostThreadMessageW(tray.thread_id, WM_TRAY_QUIT, WPARAM(0), LPARAM(0)) };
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
    pub fn set_live(_: &Tray, _: bool, _: u32) {}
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

    /// The icons really are compiled into this binary, and are two different icons.
    ///
    /// Without this, a broken `assets/capture.rc`, a renamed .ico or a resource id that
    /// drifted out of step with the `.rc` file would all fall through to the stock
    /// application icon and show up only as "the tray icon looks wrong" during a manual
    /// session — the exact silent-degradation class the charter's invariant 17 is about.
    #[cfg(windows)]
    #[test]
    fn the_microphone_icons_are_embedded_in_the_binary() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;

        // SAFETY: retrieving this module's own instance handle.
        let instance = unsafe { GetModuleHandleW(None) }.expect("this module has a handle");
        let icons = super::imp::load_icons(instance.into());

        assert!(
            icons.owned,
            "fell back to the stock icon — the .rc resources did not load"
        );
        assert_ne!(
            icons.running.0, icons.paused.0,
            "running and paused must be distinct icons"
        );
        super::imp::destroy_icons(icons);
    }

    #[test]
    fn the_live_item_is_greyed_only_for_a_known_low_limit() {
        let (text, grayed) = live_item(0);
        assert!(!grayed, "an unknown limit is not unavailable");
        assert!(text.starts_with("Show words while speaking"));
        assert!(!live_item(10_000).1);
        let (text, grayed) = live_item(3);
        assert!(grayed);
        assert!(text.contains("unavailable") && text.contains("3 requests/min"));
    }

    #[cfg(windows)]
    #[test]
    fn the_tooltip_says_whether_capture_is_paused() {
        // With the overlay hidden this string is the only status Capture shows.
        assert!(super::imp::tooltip_for(true).contains("paused"));
        assert!(!super::imp::tooltip_for(false).contains("paused"));
    }
}

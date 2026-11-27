//! `WH_KEYBOARD_LL` installation, the hook callback, and the message loop that owns them.
//!
//! Read the module docs in `mod.rs` first — they state what this code is allowed to do,
//! and the list is short.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, KillTimer, MSG,
    PostThreadMessageW, SetTimer, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
};

use super::binding::{Binding, Key};
use crate::ptt::{Action, DOUBLE_TAP_WINDOW, Event, Generation, Ptt};
use crate::time::Clock;

/// Posted by [`HotkeyHook::post`] to feed an event in from outside the hook — pause and
/// resume from the tray, or a discard from the overlay's affordance (§7.8).
const WM_CAPTURE_EVENT: u32 = WM_APP + 1;
/// Posted by [`HotkeyHook::stop`] to end the message loop.
const WM_CAPTURE_QUIT: u32 = WM_APP + 2;

/// Set in `KBDLLHOOKSTRUCT::flags` when the event came from `SendInput` rather than a
/// physical key.
///
/// Checking this is not optional. Capture's own injector uses `SendInput` (§7.6), so
/// without this test the hook would observe the text it just injected and could feed its
/// own synthetic keystrokes back into the state machine.
const LLKHF_INJECTED: u32 = 0x10;

#[derive(Debug, thiserror::Error)]
pub enum HookError {
    #[error("failed to install the keyboard hook: {0}")]
    Install(String),
    #[error("the hook thread is gone")]
    ThreadGone,
}

/// Application processing cancellation is separate from the pure PTT machine.
/// A generation survives completion races and new recordings; no stale job may paste.
#[derive(Debug, Default)]
pub struct ProcessingGate {
    generation: AtomicU64,
    /// True while a job is transcribing/refining; Esc is taken then, never while a pill waits on the user.
    active: AtomicBool,
}
impl ProcessingGate {
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
    pub fn is_current(&self, generation: u64) -> bool {
        self.generation() == generation
    }
    pub fn finish(&self) {
        self.active.store(false, Ordering::SeqCst);
    }
    pub fn cancel(&self) {
        self.active.store(false, Ordering::SeqCst);
        self.generation.fetch_add(1, Ordering::SeqCst);
    }
    pub fn begin(&self) {
        self.active.store(true, Ordering::SeqCst);
    }
}

thread_local! {
    /// The hook callback has no user-data parameter, so its state is thread-local. Only
    /// the hook thread ever touches this.
    static STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

struct HookState {
    processing: Arc<ProcessingGate>,
    ptt: Ptt,
    binding: Binding,
    clock: Clock,
    actions: Sender<Action>,
    tagged: Option<Sender<(Action, u64)>>,
    /// Whether the dictate key is physically down, so auto-repeat can be told from a
    /// fresh press.
    key_down: bool,
    /// Ignore the bound key entirely until it is next released.
    ///
    /// Set when the hook starts observing a key that is *already* held — at install, and
    /// on resume from pause. Without it, resuming while the user still happens to be
    /// holding the binding starts a recording they never asked for: the machine is back
    /// in `Idle`, and the next keyboard auto-repeat looks exactly like a fresh press.
    ///
    /// This is a hook-layer concern rather than a state-machine one. The machine is pure
    /// and reasons about logical press and release; only the hook knows that a physical
    /// key was already down before it started paying attention.
    suppress_until_release: bool,
    /// The tap timer currently armed, if any: its `SetTimer` id and the generation to
    /// echo back.
    timer: Option<(usize, Generation)>,
    /// Whether a given virtual key is currently down.
    ///
    /// A function pointer rather than a direct `GetAsyncKeyState` call so that the
    /// swallow decisions in [`HookState::on_key`] can be tested. Those decisions are the
    /// security-relevant behaviour of this module — swallowing `Esc` when it should be
    /// passed through breaks the user's focused application (§7.8) — and they should not
    /// be reachable only by pressing real keys.
    key_state: fn(u32) -> bool,
}

impl HookState {
    /// Feed an event to the machine and dispatch the actions it returns.
    fn dispatch(&mut self, event: Event) {
        let now = self.clock.now();
        for action in self.ptt.handle(event, now) {
            if matches!(
                action,
                Action::StartCapture | Action::Discard | Action::CloseAudioStream
            ) {
                self.processing.cancel();
            }
            if action == Action::StopAndProcess {
                self.processing.begin();
            }
            match action {
                // The tap timer belongs to this thread's message loop, so it is performed
                // here rather than forwarded. Spawning a thread per tap would put §4.4's
                // leak back, one per tap instead of one per recording.
                Action::ArmTapTimer(generation) => self.arm_timer(generation),
                other => {
                    // StartCapture is deliberately *not* performed here. It has to capture
                    // the target window's identity, which means OpenProcess and
                    // QueryFullProcessImageNameW — far too slow for a low-level hook
                    // callback, which Windows will silently remove if it exceeds
                    // LowLevelHooksTimeout. The application thread does it on receipt; a
                    // channel hop costs well under a millisecond.
                    if let Some(tx) = &self.tagged {
                        let _ = tx.send((other, self.processing.generation()));
                    }
                    let _ = self.actions.send(other);
                }
            }
        }
    }

    fn arm_timer(&mut self, generation: Generation) {
        self.kill_timer();
        // SAFETY: a thread timer (null HWND) with no callback, so WM_TIMER is delivered to
        // this thread's message queue. Killed in kill_timer and on loop exit.
        let id = unsafe {
            SetTimer(
                Some(HWND::default()),
                0,
                DOUBLE_TAP_WINDOW.as_millis() as u32,
                None,
            )
        };
        if id != 0 {
            self.timer = Some((id, generation));
        }
    }

    fn kill_timer(&mut self) {
        if let Some((id, _)) = self.timer.take() {
            // SAFETY: `id` came from SetTimer with the same null HWND and has not been
            // killed yet.
            let _ = unsafe { KillTimer(Some(HWND::default()), id) };
        }
    }

    /// Handle a physical key event. Returns true if the key should be swallowed.
    fn on_key(&mut self, vk: u32, pressed: bool) -> bool {
        if vk == self.binding.key.0 {
            // A modifier-only binding (hold RightCtrl) must never be swallowed: the user
            // still needs that key as a modifier for everything else.
            let swallow = !self.binding.is_modifier_only();

            if pressed {
                if self.suppress_until_release {
                    // Held over from before the hook started watching. Swallow it so it
                    // does not leak to the focused application, but drive nothing.
                    return swallow;
                }
                if !self.key_down && !self.modifiers_held() {
                    // The bound key went down without its modifiers — this is an ordinary
                    // press of that key and none of our business.
                    return false;
                }
                self.key_down = true;
                self.dispatch(Event::KeyDown);
            } else {
                if self.suppress_until_release {
                    self.suppress_until_release = false;
                    self.key_down = false;
                    return swallow;
                }
                if !self.key_down {
                    return false;
                }
                self.key_down = false;
                self.dispatch(Event::KeyUp);
            }
            return swallow;
        }

        // §7.8, and the reason `consumes_escape` is a query rather than an event: Esc is
        // taken while the dictate key is held, or while a job is transcribing/refining
        // (gate active), and never while a pill waits on the user. While locked the
        // user's hands are free and they are working in the target application, where Esc
        // dismisses dialogs, closes menus and leaves vim insert mode.
        if vk == Key::ESCAPE.0 && pressed && self.processing.active.load(Ordering::SeqCst) {
            self.processing.cancel();
            if let Some(tx) = &self.tagged {
                let _ = tx.send((Action::Discard, self.processing.generation()));
            }
            let _ = self.actions.send(Action::Discard);
            return true;
        }
        if vk == Key::ESCAPE.0 && pressed && self.ptt.consumes_escape() {
            self.dispatch(Event::Cancel);
            return true;
        }

        false
    }

    /// Re-align with physical reality after the machine returns to `Idle` from a state
    /// that ignores the keyboard.
    fn resync_to_physical_key(&mut self) {
        if (self.key_state)(self.binding.key.0) {
            self.suppress_until_release = true;
            self.key_down = false;
        }
    }

    fn modifiers_held(&self) -> bool {
        let m = self.binding.modifiers;
        if m.is_none() {
            return true;
        }
        let down = self.key_state;
        (!m.ctrl || down(VK_CONTROL.0 as u32))
            && (!m.shift || down(VK_SHIFT.0 as u32))
            && (!m.alt || down(VK_MENU.0 as u32))
            && (!m.win || down(VK_LWIN.0 as u32) || down(VK_RWIN.0 as u32))
    }
}

fn key_is_down(vk: u32) -> bool {
    // SAFETY: GetAsyncKeyState takes a virtual-key code and has no preconditions.
    // The high bit of the result means the key is currently down.
    (unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000) != 0
}

/// The `WH_KEYBOARD_LL` callback.
///
/// Runs on the hook thread for every key event in the session. It must return quickly:
/// Windows silently removes hooks that exceed `LowLevelHooksTimeout`. Everything it does
/// is a state-machine transition and a channel send.
unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // Negative codes must be passed straight through without inspection, per the Win32
    // hook contract.
    if code < 0 {
        // SAFETY: forwarding the call unchanged, as the contract requires.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }

    // SAFETY: for HC_ACTION, lParam is a pointer to a KBDLLHOOKSTRUCT owned by the OS and
    // valid for the duration of this call.
    let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };

    // Never react to our own injected input (§7.6 uses SendInput).
    if info.flags.0 & LLKHF_INJECTED != 0 {
        // SAFETY: as above.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }

    let pressed = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
    let released = matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP);
    if !pressed && !released {
        // SAFETY: as above.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }

    let swallow = STATE.with(|s| {
        s.borrow_mut()
            .as_mut()
            .is_some_and(|state| state.on_key(info.vkCode, pressed))
    });

    if swallow {
        // Non-zero tells Windows to discard the keystroke, so it never reaches the
        // focused application.
        return LRESULT(1);
    }
    // SAFETY: forwarding a key we do not own, unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// An installed keyboard hook and the thread running its message loop.
#[derive(Debug)]
pub struct HotkeyHook {
    processing: Arc<ProcessingGate>,
    thread: Option<JoinHandle<()>>,
    thread_id: u32,
}

impl HotkeyHook {
    /// Install the hook on a dedicated thread and start its message loop.
    ///
    /// Returns the hook and the receiver of [`Action`]s the application must perform.
    /// `ArmTapTimer` never appears on that channel — it is handled internally.
    pub fn install(
        binding: Binding,
    ) -> Result<(Self, std::sync::mpsc::Receiver<Action>), HookError> {
        Self::install_inner(binding, None)
    }
    pub fn install_tagged(
        binding: Binding,
    ) -> Result<(Self, std::sync::mpsc::Receiver<(Action, u64)>), HookError> {
        let (tx, rx) = channel();
        let (hook, _) = Self::install_inner(binding, Some(tx))?;
        Ok((hook, rx))
    }
    fn install_inner(
        binding: Binding,
        tagged: Option<Sender<(Action, u64)>>,
    ) -> Result<(Self, std::sync::mpsc::Receiver<Action>), HookError> {
        let (actions, rx) = channel();
        let (ready, ready_rx) = channel();
        let processing = Arc::new(ProcessingGate::default());
        let thread_processing = processing.clone();

        let thread = std::thread::Builder::new()
            .name("capture-hotkey-hook".into())
            .spawn(move || hook_thread(binding, actions, ready, thread_processing, tagged))
            .map_err(|e| HookError::Install(e.to_string()))?;

        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok((
                Self {
                    thread: Some(thread),
                    thread_id,
                    processing,
                },
                rx,
            )),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err(HookError::ThreadGone),
        }
    }

    pub fn processing_gate(&self) -> Arc<ProcessingGate> {
        self.processing.clone()
    }

    /// Feed an event in from outside the hook: pause and resume from the tray, or a
    /// discard from the overlay's affordance (§7.8).
    pub fn post(&self, event: Event) -> Result<(), HookError> {
        let code = match event {
            Event::Cancel => 1usize,
            Event::Pause => 2,
            Event::Resume => 3,
            // KeyDown, KeyUp and TapTimerFired originate inside the hook thread and
            // cannot meaningfully be injected from outside.
            _ => return Ok(()),
        };
        // SAFETY: posting a message to a thread we started and have not yet joined.
        unsafe { PostThreadMessageW(self.thread_id, WM_CAPTURE_EVENT, WPARAM(code), LPARAM(0)) }
            .map_err(|_| HookError::ThreadGone)
    }

    /// Uninstall the hook and join its thread. Idempotent.
    pub fn stop(&mut self) {
        if let Some(thread) = self.thread.take() {
            // SAFETY: posting to a thread that is still running its message loop.
            let _ = unsafe {
                PostThreadMessageW(self.thread_id, WM_CAPTURE_QUIT, WPARAM(0), LPARAM(0))
            };
            let _ = thread.join();
        }
    }
}

impl Drop for HotkeyHook {
    fn drop(&mut self) {
        self.stop();
    }
}

fn hook_thread(
    binding: Binding,
    actions: Sender<Action>,
    ready: Sender<Result<u32, HookError>>,
    processing: Arc<ProcessingGate>,
    tagged: Option<Sender<(Action, u64)>>,
) {
    // SAFETY: WH_KEYBOARD_LL takes a null module handle and a zero thread id to hook the
    // whole session. The hook is uninstalled before this function returns.
    let hook = match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0) } {
        Ok(h) => h,
        Err(e) => {
            let _ = ready.send(Err(HookError::Install(e.to_string())));
            return;
        }
    };

    STATE.with(|s| {
        *s.borrow_mut() = Some(HookState {
            processing,
            tagged,
            ptt: Ptt::new(),
            binding,
            clock: Clock::new(),
            actions,
            key_down: false,
            suppress_until_release: false,
            timer: None,
            key_state: key_is_down,
        });
    });

    STATE.with(|s| {
        if let Some(state) = s.borrow_mut().as_mut() {
            state.resync_to_physical_key();
        }
    });

    // SAFETY: no preconditions.
    let thread_id = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    if ready.send(Ok(thread_id)).is_err() {
        uninstall(hook);
        return;
    }

    run_message_loop();
    uninstall(hook);
}

fn uninstall(hook: HHOOK) {
    STATE.with(|s| {
        if let Some(state) = s.borrow_mut().as_mut() {
            state.kill_timer();
        }
        *s.borrow_mut() = None;
    });
    // SAFETY: `hook` came from SetWindowsHookExW on this thread and is not used again.
    let _ = unsafe { UnhookWindowsHookEx(hook) };
}

fn run_message_loop() {
    let mut msg = MSG::default();
    loop {
        // SAFETY: msg is a valid, writable MSG. A null HWND retrieves messages for the
        // whole thread, which is what thread timers and PostThreadMessageW deliver to.
        let result = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if result.0 <= 0 {
            return; // WM_QUIT, or an error.
        }

        match msg.message {
            WM_TIMER => {
                let fired = msg.wParam.0;
                STATE.with(|s| {
                    if let Some(state) = s.borrow_mut().as_mut()
                        && let Some((id, generation)) = state.timer
                        && id == fired
                    {
                        state.kill_timer();
                        state.dispatch(Event::TapTimerFired(generation));
                    }
                });
            }
            WM_CAPTURE_EVENT => {
                let event = match msg.wParam.0 {
                    1 => Event::Cancel,
                    2 => Event::Pause,
                    3 => Event::Resume,
                    _ => continue,
                };
                STATE.with(|s| {
                    if let Some(state) = s.borrow_mut().as_mut() {
                        state.dispatch(event);
                        if matches!(event, Event::Resume) {
                            // The machine is back in Idle. If the binding is still
                            // physically held, do not let its auto-repeat look like a
                            // fresh press.
                            state.resync_to_physical_key();
                        }
                    }
                });
            }
            WM_CAPTURE_QUIT | WM_QUIT => return,
            _ => {
                // SAFETY: msg was filled by GetMessageW and is untouched since.
                let _ = unsafe { TranslateMessage(&msg) };
                // SAFETY: as above.
                unsafe { DispatchMessageW(&msg) };
            }
        }
    }
}

#[cfg(test)]
mod tests_support {
    use super::*;
    use crate::hotkey::binding::Modifiers;
    use std::sync::mpsc::Receiver;

    fn all_down(_: u32) -> bool {
        true
    }
    fn none_down(_: u32) -> bool {
        false
    }

    pub(super) fn build(
        binding: Binding,
        key_state: fn(u32) -> bool,
    ) -> (HookState, Receiver<Action>) {
        let (actions, rx) = channel();
        let state = HookState {
            processing: Arc::new(ProcessingGate::default()),
            tagged: None,
            ptt: Ptt::new(),
            binding,
            clock: Clock::new(),
            actions,
            key_down: false,
            suppress_until_release: false,
            timer: None,
            key_state,
        };
        (state, rx)
    }

    /// A *chord* binding, used by the tests that assert swallowing.
    ///
    /// Not `Binding::dictate_default()`: the default is a modifier-only hold, which is
    /// deliberately never swallowed, so it cannot exercise the swallow path.
    pub(super) fn chord() -> Binding {
        Binding::new(crate::hotkey::binding::Key::SPACE, Modifiers::ctrl_shift())
    }

    pub(super) fn state_all_modifiers_down() -> (HookState, Receiver<Action>) {
        build(chord(), all_down)
    }

    pub(super) fn state_no_modifiers_down() -> (HookState, Receiver<Action>) {
        build(chord(), none_down)
    }

    pub(super) fn modifier_probe(down: bool) -> fn(u32) -> bool {
        if down { all_down } else { none_down }
    }

    pub(super) fn drain(rx: &Receiver<Action>) {
        while rx.try_recv().is_ok() {}
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::*;
    use super::*;
    use crate::hotkey::binding::{Key, Modifiers};
    use crate::ptt::State;
    use std::sync::mpsc::Receiver;

    #[test]
    fn processing_escape_invalidates_the_job_before_discard_is_received() {
        let (mut s, rx) = default_state();
        s.processing.begin();
        let token = s.processing.generation();
        assert!(s.on_key(Key::ESCAPE.0, true));
        assert!(!s.processing.is_current(token));
        assert_eq!(rx.try_recv(), Ok(Action::Discard));
        assert!(
            !s.on_key(Key::ESCAPE.0, true),
            "idle Esc must pass through again"
        );
        assert!(!s.on_key(Key::ESCAPE.0, false));
    }

    #[test]
    fn esc_passes_through_once_processing_reaches_a_waiting_pill() {
        let (mut s, rx) = default_state();
        s.processing.begin();
        let token = s.processing.generation();
        s.processing.finish();
        assert!(!s.on_key(Key::ESCAPE.0, true));
        assert!(rx.try_recv().is_err(), "no Discard may be sent");
        assert!(s.processing.is_current(token));
    }

    #[test]
    fn esc_is_consumed_while_transcribing_or_refining() {
        let (mut s, rx) = default_state();
        s.processing.begin();
        let token = s.processing.generation();
        assert!(s.on_key(Key::ESCAPE.0, true));
        assert_eq!(rx.try_recv(), Ok(Action::Discard));
        assert!(!s.processing.is_current(token));
    }

    #[test]
    fn queued_actions_carry_their_own_generation_instead_of_the_latest_job_token() {
        let (mut s, _) = default_state();
        let (tx, rx) = channel();
        s.tagged = Some(tx);
        s.dispatch(Event::KeyDown);
        let (action, first) = rx.recv().unwrap();
        assert_eq!(action, Action::StartCapture);
        s.processing.begin();
        assert!(s.on_key(Key::ESCAPE.0, true));
        let (action, cancelled) = rx.recv().unwrap();
        assert_eq!(action, Action::Discard);
        assert_ne!(first, cancelled);
        assert!(!s.processing.is_current(first));
    }

    /// The tests that matter here are about what the hook swallows. Timer arming is a
    /// `SetTimer` call, which needs the message loop; these drive `on_key` directly and
    /// assert on decisions and on emitted actions.
    fn state_with(binding: Binding, modifiers_down: bool) -> (HookState, Receiver<Action>) {
        build(binding, modifier_probe(modifiers_down))
    }

    /// A chord binding with its modifiers held. Used by the swallow tests; the shipped
    /// default is modifier-only and takes the never-swallowed path instead, which
    /// `a_modifier_only_binding_is_never_swallowed` covers.
    fn default_state() -> (HookState, Receiver<Action>) {
        state_with(chord(), true)
    }

    #[test]
    fn the_dictate_binding_is_swallowed_on_both_edges_and_starts_a_capture() {
        let (mut s, rx) = default_state();
        assert!(
            s.on_key(Key::SPACE.0, true),
            "the binding must not reach the focused app"
        );
        assert_eq!(rx.try_recv(), Ok(Action::StartCapture));
        assert_eq!(s.ptt.state(), State::Holding);

        // The release is swallowed too. Letting it through would deliver a key-up the
        // focused application never saw a key-down for.
        //
        // Note this lands in PendingLock rather than ending the recording: the hook runs
        // on the real clock, so a press and release in the same microsecond is a tap, not
        // a hold. Hold-versus-tap timing is exercised over synthesised timelines in
        // `tests/ptt.rs`, where it belongs — the hook's job is only to feed the edges in.
        assert!(s.on_key(Key::SPACE.0, false));
        assert_eq!(s.ptt.state(), State::PendingLock);
    }

    #[test]
    fn the_bound_key_without_its_modifiers_is_left_alone() {
        // Space is Space when Ctrl+Shift are not held. Swallowing it would make the
        // machine unusable.
        let (mut s, rx) = state_with(chord(), false);
        assert!(!s.on_key(Key::SPACE.0, true));
        assert!(rx.try_recv().is_err(), "no capture may start");
        assert_eq!(s.ptt.state(), State::Idle);
    }

    #[test]
    fn a_release_without_a_matching_press_is_left_alone() {
        // The user pressed Space normally, then held Ctrl+Shift before releasing it.
        let (mut s, _rx) = state_with(chord(), false);
        assert!(!s.on_key(Key::SPACE.0, false));
    }

    #[test]
    fn escape_is_swallowed_only_while_the_binding_is_held() {
        let (mut s, rx) = default_state();

        // Idle: Esc belongs to whatever the user is working in.
        assert!(!s.on_key(Key::ESCAPE.0, true));

        s.on_key(Key::SPACE.0, true);
        let _ = rx.try_recv();
        assert!(s.on_key(Key::ESCAPE.0, true), "held: cancel is unambiguous");
        assert_eq!(rx.try_recv(), Ok(Action::Discard));
        assert_eq!(s.ptt.state(), State::Cancelled);
    }

    #[test]
    fn escape_is_never_swallowed_while_locked() {
        // The regression this guards: in locked mode the user's hands are free and they
        // are working in the target application. Stealing Esc there kills their dictation
        // instead of dismissing their dialog (§7.8).
        let (mut s, rx) = default_state();
        s.on_key(Key::SPACE.0, true); // press
        s.on_key(Key::SPACE.0, false); // quick release -> PendingLock
        s.on_key(Key::SPACE.0, true); // second tap -> Locked
        while rx.try_recv().is_ok() {}
        assert_eq!(s.ptt.state(), State::Locked);

        assert!(
            !s.on_key(Key::ESCAPE.0, true),
            "Esc must reach the focused application"
        );
        assert!(rx.try_recv().is_err(), "and must not cancel the dictation");
        assert_eq!(s.ptt.state(), State::Locked);
    }

    #[test]
    fn escape_release_is_never_swallowed() {
        // Only the press is consumed; swallowing the release would leave the focused
        // application seeing a key that went down and never came up.
        let (mut s, _rx) = default_state();
        s.on_key(Key::SPACE.0, true);
        assert!(s.on_key(Key::ESCAPE.0, true));
        assert!(!s.on_key(Key::ESCAPE.0, false));
    }

    #[test]
    fn a_modifier_only_binding_is_never_swallowed() {
        // Hold-RightCtrl is the comfortable ergonomic §7.8 wants, but RightCtrl is still
        // a modifier for everything else the user does. Swallowing it would break Ctrl+C.
        let (mut s, rx) = state_with(Binding::new(Key::RIGHT_CONTROL, Modifiers::NONE), true);
        assert!(
            !s.on_key(Key::RIGHT_CONTROL.0, true),
            "must reach the focused app"
        );
        assert_eq!(
            rx.try_recv(),
            Ok(Action::StartCapture),
            "but still starts a capture"
        );
    }

    #[test]
    fn unrelated_keys_are_never_touched() {
        let (mut s, rx) = default_state();
        s.on_key(Key::SPACE.0, true);
        let _ = rx.try_recv();

        // Everything else passes through even mid-recording: the hook observes the
        // session's keys and owns exactly two of them.
        for vk in [0x41u32, 0x42, 0x09, 0x0D, 0x70, Key::V.0] {
            assert!(!s.on_key(vk, true), "vk {vk:#04X} must pass through");
            assert!(!s.on_key(vk, false));
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn auto_repeat_does_not_restart_the_capture() {
        let (mut s, rx) = default_state();
        s.on_key(Key::SPACE.0, true);
        assert_eq!(rx.try_recv(), Ok(Action::StartCapture));

        for _ in 0..10 {
            assert!(s.on_key(Key::SPACE.0, true), "still swallowed");
        }
        assert!(rx.try_recv().is_err(), "but produces no further action");
    }

    #[test]
    fn arm_tap_timer_never_reaches_the_application() {
        // It is performed on the hook thread's message loop. If it leaked onto the channel
        // the application would have to own a timer too, and the two would race.
        let (mut s, rx) = default_state();
        s.on_key(Key::SPACE.0, true);
        assert_eq!(rx.try_recv(), Ok(Action::StartCapture));

        s.on_key(Key::SPACE.0, false); // quick tap
        assert!(
            rx.try_recv().is_err(),
            "ArmTapTimer is the hook thread's business, not the application's"
        );
        assert_eq!(s.ptt.state(), State::PendingLock);
    }
}

#[cfg(test)]
mod resume_tests {
    use super::tests_support::*;
    use super::*;
    use crate::hotkey::binding::Key;
    use crate::ptt::State;

    #[test]
    fn resuming_while_the_binding_is_still_held_does_not_start_a_recording() {
        // The defect this guards: pause from the tray while holding the key, then resume.
        // The machine is back in Idle and the key is still physically down, so the next
        // auto-repeat looks exactly like a fresh press — and the user gets a recording
        // they never asked for, immediately after asking to stop listening.
        let (mut s, rx) = state_all_modifiers_down();

        s.on_key(Key::SPACE.0, true);
        assert_eq!(rx.try_recv(), Ok(Action::StartCapture));

        s.dispatch(Event::Pause);
        drain(&rx);
        assert_eq!(s.ptt.state(), State::Paused);

        s.dispatch(Event::Resume);
        drain(&rx);
        s.resync_to_physical_key(); // the key is still down, per the probe
        assert_eq!(s.ptt.state(), State::Idle);

        for _ in 0..10 {
            assert!(
                s.on_key(Key::SPACE.0, true),
                "still swallowed, so it cannot leak"
            );
        }
        assert!(rx.try_recv().is_err(), "but must not start a recording");
        assert_eq!(s.ptt.state(), State::Idle);
    }

    #[test]
    fn the_binding_works_again_after_it_is_released() {
        let (mut s, rx) = state_all_modifiers_down();
        s.resync_to_physical_key(); // as if held at install time
        drain(&rx);

        assert!(s.on_key(Key::SPACE.0, true));
        assert!(rx.try_recv().is_err(), "the held-over press drives nothing");

        assert!(
            s.on_key(Key::SPACE.0, false),
            "the release clears the suppression"
        );
        assert!(rx.try_recv().is_err(), "and is not a logical KeyUp either");

        assert!(s.on_key(Key::SPACE.0, true), "a genuine fresh press");
        assert_eq!(rx.try_recv(), Ok(Action::StartCapture));
    }

    #[test]
    fn a_key_that_is_not_held_at_install_needs_no_suppression() {
        let (mut s, rx) = state_no_modifiers_down();
        s.resync_to_physical_key();
        assert!(!s.suppress_until_release);
        drain(&rx);
    }
}

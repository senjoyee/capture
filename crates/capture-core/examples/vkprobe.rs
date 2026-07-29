//! Answers one question: what virtual-key code does a low-level hook report for Right
//! Shift?
//!
//! Windows sometimes reports the side-specific code (VK_RSHIFT, 0xA1) and sometimes the
//! generic one (VK_SHIFT, 0x10). If it is the generic code, the default binding never
//! matches and dictation silently does nothing.
//!
//! This installs its own hook that — unlike the real one — does *not* ignore injected
//! input, so it can synthesise a Right Shift press and observe what arrives. It touches
//! no production code.

use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
    VK_RSHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, KBDLLHOOKSTRUCT, MSG, PeekMessageW, PM_REMOVE,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
};

static SEEN: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn proc_(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for HC_ACTION, lParam points to an OS-owned KBDLLHOOKSTRUCT.
        let info = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        SEEN.store(info.vkCode, Ordering::Relaxed);
    }
    // SAFETY: forwarding unchanged.
    unsafe { CallNextHookEx(None, code, w, l) }
}

fn main() {
    // SAFETY: session-wide low-level keyboard hook, removed before returning.
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(proc_), None, 0) }
        .expect("install hook");

    let ev = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_RSHIFT,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };

    // SAFETY: valid INPUT array and the documented size argument.
    unsafe { SendInput(&[ev(Default::default())], std::mem::size_of::<INPUT>() as i32) };

    // Pump messages so the hook callback runs.
    let mut msg = MSG::default();
    for _ in 0..2000 {
        // SAFETY: msg is valid and writable.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: msg was just filled by PeekMessageW.
            unsafe { DispatchMessageW(&msg) };
        }
        if SEEN.load(Ordering::Relaxed) != 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    // SAFETY: valid INPUT array; releases the key we just pressed.
    unsafe { SendInput(&[ev(KEYEVENTF_KEYUP)], std::mem::size_of::<INPUT>() as i32) };
    // SAFETY: hook came from SetWindowsHookExW above.
    let _ = unsafe { UnhookWindowsHookEx(hook) };

    let seen = SEEN.load(Ordering::Relaxed);
    let expected = VIRTUAL_KEY(0xA1).0 as u32;
    println!("sent VK_RSHIFT (0xA1); hook observed vkCode {seen:#04X}");
    if seen == expected {
        println!("OK — the default binding will match Right Shift");
    } else {
        println!("MISMATCH — Binding::dictate_default() must use {seen:#04X}, not 0xA1");
    }
}

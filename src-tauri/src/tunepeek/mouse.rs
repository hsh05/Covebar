//! Mouse side buttons as the flyout's shortcut ("Mouse4", "Ctrl+Mouse5"), and closing the
//! flyout with a click outside it. RegisterHotKey can't see mouse buttons and the flyout never
//! has focus, so both use a low-level mouse hook. It is only installed while TunePeek is on.
//!
//! The hook runs for every mouse event on the system, so it only compares a few numbers.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use tauri::AppHandle;
use windows::Win32::Foundation::{LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, HC_ACTION, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, WH_MOUSE_LL, WM_LBUTTONDOWN,
    WM_MBUTTONDOWN, WM_QUIT, WM_RBUTTONDOWN, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

const CTRL: u32 = 1;
const ALT: u32 = 2;
const SHIFT: u32 = 4;
const WIN: u32 = 8;

/// The button (1 = back, 2 = forward) and modifiers to react to; 0 = none.
static BUTTON: AtomicU32 = AtomicU32::new(0);
static MODS: AtomicU32 = AtomicU32::new(0);
/// We took a button press, so its release is taken too.
static TAKEN: AtomicBool = AtomicBool::new(false);
/// The flyout's visible card on screen, in physical pixels.
static AREA: [AtomicI32; 4] = [const { AtomicI32::new(0) }; 4];
static APP: OnceLock<AppHandle> = OnceLock::new();
/// The hook's thread while it runs.
static THREAD: Mutex<Option<u32>> = Mutex::new(None);

/// "Ctrl+Mouse4" -> (button, modifiers). None if it isn't a mouse shortcut.
pub fn parse(s: &str) -> Option<(u32, u32)> {
    let mut parts: Vec<String> = s.split('+').map(|p| p.trim().to_ascii_lowercase()).collect();
    let button = match parts.pop()?.as_str() {
        "mouse4" => 1,
        "mouse5" => 2,
        _ => return None,
    };
    let mut mods = 0;
    for p in parts {
        mods |= match p.as_str() {
            "ctrl" => CTRL,
            "alt" => ALT,
            "shift" => SHIFT,
            "win" => WIN,
            _ => return None,
        };
    }
    Some((button, mods))
}

pub fn bind(binding: Option<(u32, u32)>) {
    let (button, mods) = binding.unwrap_or_default();
    MODS.store(mods, Ordering::SeqCst);
    BUTTON.store(button, Ordering::SeqCst);
}

pub fn set_area(r: RECT) {
    for (slot, v) in AREA.iter().zip([r.left, r.top, r.right, r.bottom]) {
        slot.store(v, Ordering::SeqCst);
    }
}

fn outside(x: i32, y: i32) -> bool {
    let [l, t, r, b] = [0, 1, 2, 3].map(|i| AREA[i].load(Ordering::SeqCst));
    x < l || x >= r || y < t || y >= b
}

fn mods_now() -> u32 {
    let held = |k: VIRTUAL_KEY| unsafe { GetAsyncKeyState(k.0 as i32) as u16 & 0x8000 != 0 };
    let mut m = 0;
    for (on, bit) in [
        (held(VK_CONTROL), CTRL),
        (held(VK_MENU), ALT),
        (held(VK_SHIFT), SHIFT),
        (held(VK_LWIN) || held(VK_RWIN), WIN),
    ] {
        if on {
            m |= bit;
        }
    }
    m
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = &*(lp.0 as *const MSLLHOOKSTRUCT);
        match wp.0 as u32 {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN if super::is_open() && outside(info.pt.x, info.pt.y) => {
                if let Some(app) = APP.get().cloned() {
                    std::thread::spawn(move || super::hide(&app));
                }
            }
            WM_XBUTTONDOWN => {
                let want = BUTTON.load(Ordering::SeqCst);
                if want != 0 && info.mouseData >> 16 == want && mods_now() == MODS.load(Ordering::SeqCst) {
                    TAKEN.store(true, Ordering::SeqCst);
                    if let Some(app) = APP.get().cloned() {
                        std::thread::spawn(move || super::toggle(&app));
                    }
                    return LRESULT(1); // keep the browser from also going back
                }
            }
            WM_XBUTTONUP if TAKEN.swap(false, Ordering::SeqCst) => return LRESULT(1),
            _ => {}
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

pub fn start(app: &AppHandle) {
    let _ = APP.set(app.clone());
    let mut thread = THREAD.lock().unwrap();
    if thread.is_some() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || unsafe {
        // Make sure the thread has a message queue before `stop` posts to it.
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let _ = tx.send(GetCurrentThreadId());
        let module = GetModuleHandleW(None).ok().map(|m| m.into());
        let h = match SetWindowsHookExW(WH_MOUSE_LL, Some(hook), module, 0) {
            Ok(h) => Some(h),
            Err(e) => {
                crate::dlog!("tunepeek: mouse hook failed: {e}");
                None
            }
        };
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if let Some(h) = h {
            let _ = UnhookWindowsHookEx(h);
        }
    });
    *thread = rx.recv().ok();
}

pub fn stop() {
    if let Some(id) = THREAD.lock().unwrap().take() {
        unsafe {
            let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mouse_shortcuts() {
        assert_eq!(parse("Mouse4"), Some((1, 0)));
        assert_eq!(parse("Ctrl+Shift+Mouse5"), Some((2, CTRL | SHIFT)));
        assert_eq!(parse("Ctrl+Alt+M"), None);
        assert_eq!(parse("Nope+Mouse4"), None);
        assert_eq!(parse(""), None);
    }
}

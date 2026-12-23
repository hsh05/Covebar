//! TunePeek as a Covebar add-on: a now-playing flyout that opens with a shortcut or a mouse
//! side button, in any corner of the screen, and never takes keyboard focus. The standalone
//! app lives at https://github.com/hsh05/Tunepeek.

mod lyrics;
pub mod mouse;
mod session;

pub use lyrics::fetch as fetch_lyrics;

use crate::settings::{Corner, Edge, Monitor, TunePeek};
use crate::state::AppState;
use crate::worker::{com_mta, Worker};
use crate::{hotkeys, popups, win};
use session::Tracker;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize};
use windows::Win32::Foundation::RECT;

pub const LABEL: &str = "tunepeek";
/// Size (CSS px) of the card, without the shadow margin.
const WIDTH: f64 = 380.0;
const HEIGHT: f64 = 140.0;
const HEIGHT_LYRICS: f64 = 172.0;

/// The settings in use while the add-on is on.
static CONFIG: Mutex<Option<TunePeek>> = Mutex::new(None);
/// Present while the add-on is on; dropping it ends its thread.
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);
static OPEN: AtomicBool = AtomicBool::new(false);
static SESSION: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Lives on the worker's thread.
    static TRACKER: RefCell<Tracker> = RefCell::default();
}

pub fn is_open() -> bool {
    OPEN.load(Ordering::SeqCst)
}

fn config() -> Option<TunePeek> {
    CONFIG.lock().unwrap().clone()
}

fn on_worker(f: impl FnOnce() + Send + 'static) {
    if let Some(w) = WORKER.lock().unwrap().as_ref() {
        w.run(f);
    }
}

/// Turn the add-on on or off, or take over changed settings. Call on the main thread.
pub fn apply(app: &AppHandle, cfg: &TunePeek) {
    let was_on = {
        let mut c = CONFIG.lock().unwrap();
        let was_on = c.is_some();
        *c = cfg.enabled.then(|| cfg.clone());
        was_on
    };
    if cfg.enabled && !was_on {
        let a = app.clone();
        let mut last = Instant::now();
        *WORKER.lock().unwrap() = Some(Worker::spawn(com_mta, Duration::from_millis(500), move || {
            if is_open() {
                publish(&a);
            } else if last.elapsed() > Duration::from_millis(1500) {
                // Closed: only keep track of which player started last.
                last = Instant::now();
                if let Some(c) = config() {
                    TRACKER.with_borrow_mut(|t| t.follow(&c.sources));
                }
            }
        }));
        mouse::start(app);
        // Load the page now so the first press of the shortcut opens it at once.
        popups::with_lazy(app, LABEL, WIDTH, HEIGHT, |_, _| {});
    } else if !cfg.enabled && was_on {
        SESSION.fetch_add(1, Ordering::SeqCst);
        if OPEN.swap(false, Ordering::SeqCst) {
            hotkeys::watch_escape(false);
        }
        mouse::stop();
        *WORKER.lock().unwrap() = None;
        popups::drop_lazy(app, LABEL);
    }
}

/// Read the player and send it to the page. Runs on the worker.
fn publish(app: &AppHandle) {
    let Some(c) = config() else { return };
    TRACKER.with_borrow_mut(|t| {
        let track = t.read(&c.sources);
        let key = track.as_ref().map(|t| t.key.clone());
        let _ = app.emit_to(LABEL, "tunepeek-state", track);
        // The cover can be megabytes, so it goes once per track rather than with every update.
        if !t.art_sent && key.is_some() {
            t.art_sent = true;
            let _ = app.emit_to(LABEL, "tunepeek-art", serde_json::json!({ "key": key, "art": t.art }));
        }
    });
}

pub fn toggle(app: &AppHandle) {
    if is_open() {
        hide(app);
    } else {
        show(app);
    }
}

pub fn show(app: &AppHandle) {
    let a = app.clone();
    // Window calls belong on the main thread; shortcuts and the mouse hook come from others.
    let _ = app.run_on_main_thread(move || {
        if config().is_none() {
            return;
        }
        popups::with_lazy(&a, LABEL, WIDTH, HEIGHT, |app, w| {
            let Some(c) = config() else { return };
            let Some(h) = win::tauri_hwnd(&w) else { return };
            SESSION.fetch_add(1, Ordering::SeqCst);
            place(app, &w, &c);
            let _ = app.emit_to(LABEL, "tunepeek-show", ());
            win::show_no_activate(h);
            OPEN.store(true, Ordering::SeqCst);
            // The flyout has no keyboard focus, so Esc has to be a global shortcut while it's up.
            hotkeys::watch_escape(true);
            let app = app.clone();
            on_worker(move || {
                TRACKER.with_borrow_mut(|t| t.art_sent = false);
                publish(&app);
            });
        });
    });
}

/// Play the exit animation, then hide the window.
pub fn hide(app: &AppHandle) {
    if !OPEN.swap(false, Ordering::SeqCst) {
        return;
    }
    let me = SESSION.fetch_add(1, Ordering::SeqCst) + 1;
    hotkeys::watch_escape(false);
    let _ = app.emit_to(LABEL, "tunepeek-out", ());
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(180));
        let a = app.clone();
        let _ = app.run_on_main_thread(move || {
            if SESSION.load(Ordering::SeqCst) != me {
                return; // reopened meanwhile
            }
            if let Some(h) = a.get_webview_window(LABEL).and_then(|w| win::tauri_hwnd(&w)) {
                win::hide(h);
            }
        });
    });
}

fn place(app: &AppHandle, w: &tauri::WebviewWindow, c: &TunePeek) {
    let primary = win::primary_monitor();
    let monitor = if c.monitor == Monitor::Primary { primary } else { win::cursor_monitor() };
    let scale = win::monitor_scale(monitor);
    let px = |css: f64| (css * scale).round() as i32;
    let mut area = win::work_area(monitor);
    if monitor == primary {
        let d = *app.state::<AppState>().dock.lock().unwrap();
        // The pill floats over the work area without reserving it: stay clear of the bar.
        match d.edge {
            Edge::Bottom => area.bottom = area.bottom.min(d.y + d.inset),
            Edge::Top => area.top = area.top.max(d.y + d.h - d.inset),
        }
    }
    let size = (px(WIDTH), px(if c.lyrics { HEIGHT_LYRICS } else { HEIGHT }));
    let (x, y) = origin(&area, c.corner, px(c.margin as f64), size);
    mouse::set_area(RECT { left: x, top: y, right: x + size.0, bottom: y + size.1 });

    let pad = px(popups::PAD);
    let at = PhysicalPosition::new(x - pad, y - pad);
    // Moving to a monitor with another scale makes Windows resize the window, so move it
    // there first, then size it, then put it exactly in place.
    let _ = w.set_position(at);
    let _ = w.set_size(PhysicalSize::new((size.0 + 2 * pad) as u32, (size.1 + 2 * pad) as u32));
    let _ = w.set_position(at);
}

/// Top-left of a card of `size` in the given part of `area`.
fn origin(area: &RECT, corner: Corner, margin: i32, (w, h): (i32, i32)) -> (i32, i32) {
    use Corner::*;
    let x = match corner {
        TopLeft | BottomLeft => area.left + margin,
        TopRight | BottomRight => area.right - w - margin,
        TopCenter | Center | BottomCenter => (area.left + area.right - w) / 2,
    };
    let y = match corner {
        TopLeft | TopCenter | TopRight => area.top + margin,
        BottomLeft | BottomCenter | BottomRight => area.bottom - h - margin,
        Center => (area.top + area.bottom - h) / 2,
    };
    (x, y)
}

// ---------------------------------------------------------------- controls

pub fn command(app: AppHandle, source: String, action: String) {
    on_worker(move || {
        if let Err(e) = TRACKER.with_borrow_mut(|t| t.command(&source, &action)) {
            crate::dlog!("tunepeek {action}: {e}");
        }
        publish(&app);
    });
}

pub fn seek(source: String, seconds: f64) {
    on_worker(move || {
        if let Err(e) = TRACKER.with_borrow_mut(|t| t.seek(&source, seconds)) {
            crate::dlog!("tunepeek seek: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_the_card() {
        // A monitor left of the primary one has negative coordinates.
        let area = RECT { left: -1000, top: 0, right: 0, bottom: 800 };
        assert_eq!(origin(&area, Corner::TopLeft, 10, (200, 100)), (-990, 10));
        assert_eq!(origin(&area, Corner::BottomRight, 10, (200, 100)), (-210, 690));
        assert_eq!(origin(&area, Corner::Center, 10, (200, 100)), (-600, 350));
        assert_eq!(origin(&area, Corner::BottomCenter, 0, (200, 100)), (-600, 700));
    }
}

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowLongPtrW, GWLP_HWNDPARENT};

pub const LABEL: &str = "status-notch";
const NOTICES: &[&str] = &["shot", "recording", "saving", "replay", "replay-off", "disk-full", "error", "pad-hidden"];
/// Only the app says this one: a viewer could use it to have the person open up a controller for others.
const FROM_APP: &str = "pad-hidden";
/// Notices waiting to end, each with its thread: a viewer sending them without end can't pile them up.
const MAX_WAITING: usize = 32;
static WAITING: AtomicUsize = AtomicUsize::new(0);
const NOTICE_MS: u64 = 2500;
/// A notice with something to do about it, not just seen.
const LONG_NOTICE_MS: u64 = 8000;
const RECORDING_NOTICE_WAIT_MS: u64 = 1200;
/// When each machine's viewer last closed or lost its stream.
static CLOSED: std::sync::LazyLock<Mutex<HashMap<String, Instant>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));
const DOCK_DEFAULT: (f64, f64) = (540.0, 60.0);

struct State {
    items: HashMap<String, Vec<Value>>,
    placement: String,
    pos: (f64, f64),
    dock_pos: (f64, f64),
    size: (f64, f64),
    shown: Option<String>,
    under_dock: bool,
    next: u64,
    dock: (f64, f64),
    /// Counts what is sent to the pages.
    seq: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static BUILDING: AtomicBool = AtomicBool::new(false);

// Refreshed from several threads: a second build while the first is still being made registers a second window under
// the label, and the first stays on screen with what it showed last. One builds.
fn build(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    if BUILDING.swap(true, Ordering::AcqRel) {
        return None;
    }
    let built = crate::overlay::build_overlay(app, LABEL, false);
    BUILDING.store(false, Ordering::Release);
    built
}

/// The notch is built as GpuVM starts, before any picture, so nothing is made as a picture appears. It never takes the
/// foreground (`overlay::build_overlay`).
pub fn prewarm(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        if crate::viewer::any_open() || app.get_webview_window(LABEL).is_some() {
            return;
        }
        let _ = build(&app);
    });
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get_or_insert_with(|| State { items: HashMap::new(), placement: "picture".into(), pos: (0.5, 0.93), dock_pos: (0.5, 0.0), size: (0.0, 0.0), shown: None, under_dock: false, next: 1, dock: DOCK_DEFAULT, seq: 0 });
    f(s)
}

pub fn set(app: &AppHandle, vm: &str, id: &str, item: Option<Value>) {
    with(|s| {
        let list = s.items.entry(vm.to_string()).or_default();
        list.retain(|i| i["id"] != id);
        if let Some(mut item) = item {
            item["id"] = json!(id);
            list.push(item);
        }
    });
    refresh(app);
}

struct Waiting;

impl Waiting {
    fn start() -> Option<Self> {
        let waiting = Self;
        (WAITING.fetch_add(1, Ordering::Relaxed) < MAX_WAITING).then_some(waiting)
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        WAITING.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn flash(app: &AppHandle, vm: &str, key: &str) {
    if !NOTICES.contains(&key) {
        return;
    }
    let Some(waiting) = Waiting::start() else { return };
    let id = with(|s| {
        s.next += 1;
        let id = format!("notice:{}", s.next);
        let list = s.items.entry(vm.to_string()).or_default();
        list.retain(|i| i["key"] != key);
        list.push(json!({ "id": id, "kind": "notice", "key": key }));
        while list.len() > 4 {
            if let Some(k) = list.iter().position(|i| i["kind"] == "notice") { list.remove(k); } else { break; }
        }
        id
    });
    refresh(app);
    let app = app.clone();
    let vm = vm.to_string();
    let shown = if key == FROM_APP { LONG_NOTICE_MS } else { NOTICE_MS };
    std::thread::spawn(move || {
        let _waiting = waiting;
        std::thread::sleep(Duration::from_millis(shown));
        with(|s| { if let Some(l) = s.items.get_mut(&vm) { l.retain(|i| i["id"] != id.as_str()); } });
        refresh(&app);
    });
}

pub fn on_viewer(app: &AppHandle, vm: &str, msg: &Value) {
    match msg["type"].as_str().unwrap_or("") {
        "recording" => {
            let on = msg["on"].as_bool().unwrap_or(false);
            set(app, vm, "recording", on.then(|| json!({ "kind": "recording", "since": now_ms() })));
        }
        "notice" => {
            let key = msg["key"].as_str().unwrap_or("").to_string();
            if key == FROM_APP {
                return;
            }
            if key != "recording" {
                return flash(app, vm, &key);
            }
            // A recording that ends because the machine went away (an agent shut it down) is saved as the viewer
            // closes: shown then, the notice flashed for a moment. It waits a little and is dropped if the viewer
            // closed meanwhile.
            let Some(waiting) = Waiting::start() else { return };
            let (app, vm, at) = (app.clone(), vm.to_string(), Instant::now());
            std::thread::spawn(move || {
                let _waiting = waiting;
                std::thread::sleep(Duration::from_millis(RECORDING_NOTICE_WAIT_MS));
                let closed = CLOSED.lock().unwrap_or_else(|e| e.into_inner()).get(&vm).is_some_and(|t| *t >= at);
                if !closed {
                    flash(&app, &vm, &key);
                }
            });
        }
        "window" | "panel" => refresh(app),
        "closed" | "ended" => {
            CLOSED.lock().unwrap_or_else(|e| e.into_inner()).insert(vm.to_string(), Instant::now());
            with(|s| { s.items.remove(vm); });
            refresh(app);
        }
        _ => {}
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn current() -> Option<(String, Vec<Value>, String)> {
    with(|s| current_in(&s.items, &s.placement, crate::viewer::picture_on_screen))
}

// What a page shows, numbered in the order it was read: two threads can deliver theirs the other way round, and the page
// keeps the newest. Without it, the end of the agent's command, late, covered that the person had taken control.
fn numbered(read: impl FnOnce(&State) -> Option<(String, Vec<Value>, String)>) -> (Option<(String, Vec<Value>, String)>, Value) {
    with(|s| {
        s.seq += 1;
        let now = read(s);
        let payload = match &now {
            Some((vm, items, placement)) => json!({ "seq": s.seq, "vm": vm, "items": items, "placement": placement }),
            None => json!({ "seq": s.seq, "vm": Value::Null, "items": [], "placement": s.placement }),
        };
        (now, payload)
    })
}

fn snapshot() -> (Option<(String, Vec<Value>, String)>, Value) {
    numbered(|s| current_in(&s.items, &s.placement, crate::viewer::picture_on_screen))
}

fn current_in(items: &HashMap<String, Vec<Value>>, placement: &str, on_screen: impl Fn(&str) -> bool) -> Option<(String, Vec<Value>, String)> {
    items.iter().filter(|(_, l)| !l.is_empty())
        .find(|(vm, _)| on_screen(vm))
        .map(|(vm, l)| (vm.clone(), l.clone(), placement.to_string()))
}

/// The machine whose notch is shown over its picture: none while the notices are kept to the side panel.
fn notch_vm(now: Option<&(String, Vec<Value>, String)>) -> Option<String> {
    now.filter(|(_, _, placement)| placement != "panel").map(|(vm, _, _)| vm.clone())
}

fn placement_pref(placement: String) -> String {
    if placement == "panel" { placement } else { "picture".into() }
}

pub fn ensure(app: &AppHandle) {
    let want = current().map(|(vm, _, placement)| (vm, placement == "panel"));
    let shown = with(|s| s.shown.clone());
    let showing = shown.is_some() && app.get_webview_window(LABEL).is_some();
    match (&want, showing) {
        (Some((vm, false)), true) if shown.as_deref() == Some(vm.as_str()) => {}
        (None, false) | (Some((_, true)), false) => {}
        _ => refresh(app),
    }
}

pub fn refresh(app: &AppHandle) {
    let (now, payload) = snapshot();
    let _ = app.emit("status-items", payload.clone());
    let Some(vm) = notch_vm(now.as_ref()) else {
        with(|s| s.shown = None);
        if let Some(w) = app.get_webview_window(LABEL) {
            let _ = w.emit("status-notch", payload);
            let app = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(320));
                if with(|s| s.shown.is_none()) {
                    if let Some(w) = app.get_webview_window(LABEL) {
                        crate::overlay::hide_quiet(&w);
                    }
                }
            });
        }
        return;
    };
    let switched = with(|s| { let other = s.shown.as_deref() != Some(&vm); s.shown = Some(vm.clone()); other });
    // One window, reused: a destroyed one could linger on screen while its replacement opened.
    let window = match app.get_webview_window(LABEL) {
        Some(w) => {
            if switched {
                crate::overlay::hide_quiet(&w);
                with(|s| s.size = (0.0, 0.0));
            }
            w
        }
        None => {
            // Refreshed from several threads: a second build while the first is still being made registers a second
            // window under the label, and the first stays on screen with what it showed last. One builds; it sends
            // what is current once its window exists.
            let Some(w) = build(app) else { return };
            with(|s| s.size = (0.0, 0.0));
            if app.get_webview_window(LABEL).is_some() {
                return refresh(app);
            }
            w
        }
    };
    let _ = window.emit("status-notch", payload);
    place(app, &window, &vm, false);
}

// On the main thread, one at a time: called from the agents' loop and from the page's resize, a place with an older
// size applied after a newer one left the window a row short (a lock instead deadlocked against the main thread).
fn place(app: &AppHandle, window: &tauri::WebviewWindow, vm: &str, slide: bool) {
    let (a, w, vm) = (app.clone(), window.clone(), vm.to_string());
    let _ = app.run_on_main_thread(move || place_now(&a, &w, &vm, slide));
}

fn place_now(app: &AppHandle, window: &tauri::WebviewWindow, vm: &str, slide: bool) {
    let Some(viewer) = crate::viewer::viewer_hwnd(vm) else { return };
    let Some((x, y, w, h, scale)) = crate::overlay::client_rect(viewer) else { return };
    let (placement, (lw, lh)) = with(|s| (s.placement.clone(), s.size));
    if lw <= 0.0 || lh <= 0.0 {
        return;
    }
    let (nw, nh) = (((lw * scale) as i32).min(w), (lh * scale) as i32);
    let ((fx, fy), (dfx, dfy)) = with(|s| (s.pos, s.dock_pos));
    let docked = crate::agent::docked_vm().as_deref() == Some(vm);
    let at = |fx: f64, fy: f64, bw: i32, bh: i32| -> (i32, i32) { (x + ((w - bw).max(0) as f64 * fx).round() as i32, y + ((h - bh).max(0) as f64 * fy).round() as i32) };
    let (px, mut py) = at(fx, fy, nw, nh);
    let px = crate::overlay::clear_of_panel(app, vm, x, w, px, nw);
    let (dw, dh) = with(|s| s.dock);
    let (dw, dh) = (((dw * scale) as i32).min(w), (dh * scale) as i32);
    let (dx, dy) = at(dfx, dfy, dw, dh);
    let dx = crate::overlay::clear_of_panel(app, vm, x, w, dx, dw);
    let touches = px < dx + dw && dx < px + nw && py < dy + dh && dy < py + nh;
    let under = docked && touches;
    if under {
        py = if dfy > 0.5 { dy - nh - (6.0 * scale) as i32 } else { dy + dh + (6.0 * scale) as i32 };
    }
    let was_under = with(|s| std::mem::replace(&mut s.under_dock, under));
    let _ = window.set_size(PhysicalSize::new(nw.max(1) as u32, nh.max(1) as u32));
    // Resizing can bring the caption back.
    crate::overlay::borderless(window);
    if let Ok(own) = window.hwnd() {
        // SAFETY: the viewer becomes the window's owner, so the notch stays just above the picture and moves with it.
        unsafe { SetWindowLongPtrW(own.0 as HWND, GWLP_HWNDPARENT, viewer) };
    }
    crate::overlay::raise_over(window, viewer as isize);
    if (slide || was_under != under) && window.is_visible().unwrap_or(false) {
        let from = window.outer_position().map(|p| (p.x, p.y)).unwrap_or((px, py));
        let w2 = window.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            let dur = Duration::from_millis(320);
            loop {
                let t = (start.elapsed().as_secs_f64() / dur.as_secs_f64()).min(1.0);
                let e = 1.0 - (1.0 - t).powi(3);
                let nx = from.0 + ((px - from.0) as f64 * e) as i32;
                let ny = from.1 + ((py - from.1) as f64 * e) as i32;
                let _ = w2.set_position(PhysicalPosition::new(nx, ny));
                if t >= 1.0 { break; }
                std::thread::sleep(Duration::from_millis(12));
            }
        });
    } else {
        let _ = window.set_position(PhysicalPosition::new(px, py));
    }
    if !window.is_visible().unwrap_or(false) {
        crate::overlay::show_quiet(window);
        crate::overlay::mark_taskbar(window, crate::viewer::viewer_full_screen(vm));
    }
    let _ = window.emit("status-place", json!({ "placement": placement, "under": under }));
}

pub fn start(app: &AppHandle) {
    use tauri::Listener;
    let handle = app.clone();
    app.listen_any("dock-size", move |e| {
        let Ok(v) = serde_json::from_str::<Value>(e.payload()) else { return };
        let (w, h) = (v["width"].as_f64().unwrap_or(0.0), v["height"].as_f64().unwrap_or(0.0));
        if !(1.0..=2000.0).contains(&w) || !(1.0..=400.0).contains(&h) {
            return;
        }
        let changed = with(|s| { let c = s.dock != (w, h); s.dock = (w, h); c });
        if changed {
            dock_changed(&handle);
        }
    });
}

pub fn dock_changed(app: &AppHandle) {
    let Some(vm) = with(|s| s.shown.clone()) else { return };
    if let Some(w) = app.get_webview_window(LABEL) {
        place(app, &w, &vm, true);
    }
}

#[tauri::command]
pub fn status_resize(app: AppHandle, width: f64, height: f64) {
    with(|s| s.size = (width.clamp(1.0, 900.0), height.clamp(1.0, 400.0)));
    let Some(vm) = with(|s| s.shown.clone()) else { return };
    if let Some(w) = app.get_webview_window(LABEL) {
        place(&app, &w, &vm, false);
    }
}

#[tauri::command]
pub fn status_state() -> Value {
    snapshot().1
}

#[tauri::command]
pub async fn status_action(app: AppHandle, id: String) -> Result<(), String> {
    // Ids repeat across machines ("live", "control"): the machine the notch is showing comes first.
    let (vm, item) = with(|s| {
        let find = |vm: &String| s.items.get(vm).and_then(|l| l.iter().find(|i| i["id"] == id.as_str())).map(|i| (vm.clone(), i.clone()));
        s.shown.as_ref().and_then(find).or_else(|| s.items.keys().find_map(find))
    }).ok_or("That notice already went.")?;
    let result = match item["kind"].as_str().unwrap_or("") {
        "control" | "paused" => crate::agent::resume(&app, item["client"].as_str().unwrap_or(""), &vm).await,
        "live" => crate::agent::take_control(&app, &vm).await,
        _ => Err("This notice has no action.".into()),
    };
    // The click activated the notch: the keyboard goes back to the picture.
    if let Some(viewer) = crate::viewer::viewer_hwnd(&vm) {
        crate::viewer::allow_viewer_foreground(&vm);
        let _ = crate::viewer::send_to(&vm, &json!({ "type": "focus" }));
        crate::overlay::bring_to_front(viewer);
        // Coming forward puts the viewer over the windows it owns: they go back above it (on the main thread, which
        // owns them).
        let a = app.clone();
        let _ = app.run_on_main_thread(move || {
            for label in [LABEL, "agent-dock", "agent-live"] {
                if let Some(w) = a.get_webview_window(label).filter(|w| w.is_visible().unwrap_or(false)) {
                    crate::overlay::raise_over(&w, viewer);
                }
            }
        });
    }
    result
}

pub fn dock_placement() -> (f64, f64) {
    with(|s| s.dock_pos)
}

#[tauri::command]
pub fn set_status_prefs(app: AppHandle, placement: String, x: Option<f64>, y: Option<f64>, dock_x: Option<f64>, dock_y: Option<f64>) {
    let placement = placement_pref(placement);
    let f = |v: Option<f64>, d: f64| v.filter(|v| v.is_finite()).unwrap_or(d).clamp(0.0, 1.0);
    let (pos, dock_pos) = ((f(x, 0.5), f(y, 0.93)), (f(dock_x, 0.5), f(dock_y, 0.0)));
    with(|s| { s.pos = pos; s.dock_pos = dock_pos; });
    let changed = with(|s| { let c = s.placement != placement; s.placement = placement; c });
    if changed {
        with(|s| s.size = (0.0, 0.0));
        if let Some(w) = app.get_webview_window(LABEL) {
            crate::overlay::hide_quiet(&w);
        }
        with(|s| s.shown = None);
        refresh(&app);
    } else {
        dock_changed(&app);
        if let (Some(vm), Some(w)) = (with(|s| s.shown.clone()), app.get_webview_window(LABEL)) {
            place(&app, &w, &vm, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent_run() -> HashMap<String, Vec<Value>> {
        let agent = json!({ "id": "agent", "kind": "control", "client": "c1", "clientName": "Claude Code" });
        let live = json!({ "id": "live", "kind": "live", "client": "c1", "clientName": "Claude Code", "method": "input.act", "intent": "Opening Paint", "shape": null, "thinking": false });
        HashMap::from([("win10".to_string(), vec![agent, live]), ("idle".to_string(), vec![])])
    }

    fn notch_over(placement: &str, on_screen: impl Fn(&str) -> bool) -> Option<String> {
        notch_vm(current_in(&agent_run(), &placement_pref(placement.into()), on_screen).as_ref())
    }

    #[test]
    fn what_a_page_shows_is_numbered_in_the_order_it_was_read() {
        let seq = |v: &Value| v["seq"].as_u64().unwrap();
        let (_, older) = numbered(|_| Some(("win10".into(), vec![json!({ "id": "live" })], "picture".into())));
        let (_, newer) = numbered(|_| None);
        assert!(seq(&newer) > seq(&older));
        assert_eq!((&older["vm"], &newer["vm"], &newer["items"]), (&json!("win10"), &Value::Null, &json!([])));
    }

    #[test]
    fn by_default_an_agent_runs_with_its_notch_over_the_picture() {
        assert_eq!(with(|s| s.placement.clone()), "picture");
        assert_eq!(notch_over("picture", |vm| vm == "win10"), Some("win10".into()));
    }

    #[test]
    fn only_in_the_side_panel_shows_no_notch_but_keeps_the_notices_for_the_panel() {
        assert_eq!(placement_pref("panel".into()), "panel");
        assert_eq!(notch_over("panel", |vm| vm == "win10"), None);
        let now = current_in(&agent_run(), "panel", |vm| vm == "win10").expect("the side panel still gets the run's notices");
        assert_eq!((now.0.as_str(), now.1.len(), now.2.as_str()), ("win10", 2, "panel"));
    }

    #[test]
    fn any_other_placement_is_the_picture() {
        for other in ["", "Panel", "notch", "side"] {
            assert_eq!(placement_pref(other.into()), "picture", "{other:?}");
            assert_eq!(notch_over(other, |vm| vm == "win10"), Some("win10".into()), "{other:?}");
        }
    }

    #[test]
    fn no_notch_without_a_picture_on_screen_or_without_notices() {
        assert_eq!(notch_over("picture", |_| false), None);
        assert_eq!(notch_over("picture", |vm| vm == "idle"), None);
    }
}

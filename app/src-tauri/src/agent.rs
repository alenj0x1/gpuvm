// The dock and notch are Medium-integrity windows: the Low viewer can't click them (UIPI); its input can at most pause an agent.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowLongPtrW, GWLP_HWNDPARENT};

pub const DOCK: &str = "agent-dock";
const SLIDE_MS: u64 = 320;
const ARM: Duration = Duration::from_millis(700);

static TAKE_ON_INPUT: AtomicBool = AtomicBool::new(true);

struct Docked {
    vm: String,
    request: Value,
    shown: Instant,
}
static DOCKED: Mutex<Option<Docked>> = Mutex::new(None);
static STATUS: Mutex<Option<HashMap<String, (String, String)>>> = Mutex::new(None);
static WATCHING: Mutex<Option<HashSet<String>>> = Mutex::new(None);
// Machines an agent holds or paused for the person: their viewer leaves the person's cursor free, so GpuVM's buttons over the picture can be clicked.
static HELD: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static PAUSED_AT: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
// The service's list can still say "paused" for a moment after a resume; watching must not be turned off meanwhile.
static RESUMED_AT: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
// When this app last took each machine for the person or gave it back.
static CHANGED_AT: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
// A poll that started before the pause must not watch these again (it would swallow the person's next click).
static PAUSING: Mutex<Option<HashSet<String>>> = Mutex::new(None);
// Handed back while pausing; only touched with PAUSING locked, so a hand-back and a pause landing never miss each other.
static HAND_BACK: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static SETTINGS_STALE: AtomicBool = AtomicBool::new(false);

#[tauri::command]
pub fn agent_settings_changed() {
    SETTINGS_STALE.store(true, Ordering::Relaxed);
}
// Input within VIEWER_SETTLE of the picture showing is the viewer settling, not the person taking control.
static SHOWN_AT: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
const VIEWER_SETTLE: Duration = Duration::from_secs(4);
static CLIENTS: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static NOTIFIED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static ANSWERED: Mutex<Vec<String>> = Mutex::new(Vec::new());

// Only a machine held by a live agent session opens: a process running `--view` must not open or power on the person's machines.
static AGENT_VIEW: Mutex<Option<(String, Instant)>> = Mutex::new(None);
static AGENT_VIEW_READY: Mutex<Option<String>> = Mutex::new(None);
const VIEW_WAIT: Duration = Duration::from_secs(180);

pub fn request_view(app: &AppHandle, name: &str) {
    let clients = queue_view(name);
    release_view(app, &clients);
}

fn queue_view(name: &str) -> Vec<Value> {
    *lock(&AGENT_VIEW) = Some((name.to_string(), Instant::now()));
    lock(&CLIENTS).clone()
}

fn held_by_agent(clients: &[Value], name: &str) -> bool {
    let named = |m: &Value| m.as_str().is_some_and(|m| m.eq_ignore_ascii_case(name));
    clients.iter().any(|c| (named(&c["machine"]) || c["machines"].as_array().is_some_and(|all| all.iter().any(named)))
        && c["state"].as_str().is_some_and(|s| s != "stopped"))
}

fn claim_view(clients: &[Value]) -> Option<String> {
    let name = {
        let mut pending = lock(&AGENT_VIEW);
        match pending.as_ref() {
            Some((_, at)) if at.elapsed() > VIEW_WAIT => { *pending = None; return None; }
            Some((name, _)) if held_by_agent(clients, name) => { let n = name.clone(); *pending = None; n }
            _ => return None,
        }
    };
    *lock(&AGENT_VIEW_READY) = Some(name.clone());
    Some(name)
}

fn release_view(app: &AppHandle, clients: &[Value]) {
    let Some(name) = claim_view(clients) else { return };
    // Not over a request waiting for the person: a click meant for another window must never land on it. A picture
    // already on screen comes forward here, whatever the page is doing (it may still be opening the machine).
    if crate::viewer::picture_on_screen(&name) {
        crate::viewer::raise_picture(app, &name);
    } else {
        if WAITING.load(Ordering::Relaxed) == 0 {
            crate::raise_main_quietly(app);
        } else if let Some(w) = app.get_webview_window("main") {
            let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.emit("agent-view", name);
    }
}

#[tauri::command]
pub fn pending_agent_view() -> Option<String> {
    lock(&AGENT_VIEW_READY).take()
}

#[tauri::command]
pub fn agent_view_taken() {
    *lock(&AGENT_VIEW_READY) = None;
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn tr3(es: &str, en: &str, zh: &str) -> String {
    match crate::lang() {
        crate::Lang::En => en.to_string(),
        crate::Lang::Zh => zh.to_string(),
        crate::Lang::Es => es.to_string(),
    }
}

async fn call(app: &AppHandle, cmd: &str, args: Value) -> Result<Value, String> {
    let state = app.state::<crate::AppState>();
    let request = json!({ "id": crate::next_id(&state), "cmd": cmd, "args": args });
    crate::query(&state, request).await.and_then(crate::into_data)
}

fn list(v: Result<Value, String>) -> Option<Vec<Value>> {
    match v {
        Ok(Value::Array(a)) => Some(a),
        Ok(Value::Null) => Some(vec![]),
        Ok(other) => Some(vec![other]),
        Err(_) => None,
    }
}

pub fn start(app: AppHandle) {
    let _ = app.run_on_main_thread(toast::clear_all);
    tauri::async_runtime::spawn(async move {
        // Started to notify, before its page says the person's language: the notification waits for it.
        for _ in 0..100 {
            if !crate::in_tray() || crate::LANGUAGE_KNOWN.load(Ordering::Relaxed) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let (mut round, mut settings, mut broker) = (0u64, Value::Null, Value::Null);
        loop {
            let viewing = crate::viewer::any_open();
            let fetched = Instant::now();
            let clients = list(call(&app, "Get-GpuVMAgentClient", json!({})).await);
            let Some(clients) = clients else {
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            };
            let requests = list(call(&app, "Get-GpuVMAgentRequest", json!({})).await).unwrap_or_default();
            let offers = list(call(&app, "Get-GpuVMAgentOffer", json!({})).await).unwrap_or_default();
            let machines: Vec<Value> = list(call(&app, "Get-GpuVMAgent", json!({})).await).unwrap_or_default().iter()
                .map(|m| json!({ "name": m["name"], "state": m["state"], "lastError": m["lastError"] })).collect();
            if round % 10 == 0 || SETTINGS_STALE.swap(false, Ordering::Relaxed) {
                settings = call(&app, "Get-GpuVMAgentSettings", json!({})).await.ok().and_then(|v| v.get(0).cloned()).unwrap_or(Value::Null);
                broker = call(&app, "Get-GpuVMAgentBroker", json!({})).await.ok().and_then(|v| v.get(0).cloned()).unwrap_or(Value::Null);
            }
            round += 1;
            update(&app, clients, fetched, requests, offers, machines, &settings, &broker);
            let busy = lock(&CLIENTS).iter().any(|c| c["state"].as_str().is_some_and(|s| s != "idle" && s != "stopped") || holds(c))
                || lock(&COPIES).as_ref().is_some_and(|c| c.values().any(|x| x.state == "copying" || x.state == "pending"));
            tokio::time::sleep(Duration::from_millis(if viewing && busy { 1000 } else if busy { 2000 } else { 5000 })).await;
        }
    });
}

fn offer_request(o: &Value) -> Value {
    let name = o["name"].as_str().unwrap_or("");
    let created = o["createdAt"].clone();
    json!({
        "id": format!("offer:{}", o["id"].as_str().unwrap_or("")), "offerId": o["id"], "client": o["connection"], "clientName": o["clientName"],
        "machine": o["machine"], "kind": "deliver", "title": format!("Deliver {name}"), "reason": o["note"], "createdAt": created,
        "expiresAt": o["expiresAt"],
        "file": { "name": name, "sizeBytes": o["sizeBytes"] },
    })
}

#[allow(clippy::too_many_arguments)]
fn update(app: &AppHandle, clients: Vec<Value>, fetched: Instant, requests: Vec<Value>, offers: Vec<Value>, machines: Vec<Value>, settings: &Value, broker: &Value) {
    let _ = app.emit("agents-state", json!({ "clients": clients, "requests": requests, "offers": offers, "machines": machines, "settings": settings, "broker": broker, "recordings": recordings() }));
    *lock(&CLIENTS) = clients.clone();
    release_view(app, &clients);
    let answered = lock(&ANSWERED).clone();
    let human = clients.iter().filter(|c| c["state"] == "human" && c["machine"].is_string()).map(|c| json!({
        "id": format!("human:{}", c["id"].as_str().unwrap_or("")), "client": c["id"], "clientName": c["name"], "machine": c["machine"],
        "kind": "admin", "title": c["reason"].as_str().filter(|s| !s.is_empty()).unwrap_or("Windows needs you"), "human": true,
        "createdAt": 0, "expiresAt": Value::Null,
    }));
    let pending = requests.into_iter().filter(|r| r["state"].as_str().unwrap_or("pending") == "pending")
        .map(|mut r| { r["client"] = r["connection"].clone(); r });
    let mut waiting: Vec<Value> = pending.chain(human).chain(offers.iter().filter(|o| o["state"] == "pending").map(offer_request))
        .filter(|r| !answered.iter().any(|a| Some(a.as_str()) == r["id"].as_str()))
        .collect();
    waiting.sort_by(|a, b| a["createdAt"].as_f64().unwrap_or(0.0).total_cmp(&b["createdAt"].as_f64().unwrap_or(0.0)));

    let on_input = TAKE_ON_INPUT.load(Ordering::Relaxed);
    let resumed: HashSet<String> = {
        let mut at = lock(&RESUMED_AT);
        let at = at.get_or_insert_with(HashMap::new);
        at.retain(|_, t| t.elapsed() < Duration::from_secs(5));
        at.keys().cloned().collect()
    };
    let working = to_watch(&clients, &resumed, on_input, |vm| crate::viewer::viewer_running(vm.to_string()));
    sync_flag(&WATCHING, &working, |vm, on| crate::viewer::send_to(vm, &json!({ "type": "agent-watch", "on": on })).is_ok());
    let now = to_hold(&clients, |vm| crate::viewer::viewer_running(vm.to_string()));
    sync_flag(&HELD, &now, |vm, on| crate::viewer::send_to(vm, &json!({ "type": "agent-mouse", "on": on })).is_ok());

    sync_status(app, &clients, fetched);
    crate::status::ensure(app);
    sync_recordings(app, &clients, &machines);
    sync_copies(app, &offers);

    let docked = waiting.iter().find(|r| {
        let vm = r["machine"].as_str().unwrap_or("");
        crate::viewer::picture_on_screen(vm)
    }).cloned();
    match docked {
        Some(r) => show_dock(app, r),
        None => hide_dock(app),
    }

    let shown_id = lock(&DOCKED).as_ref().map(|d| d.request["id"].clone());
    {
        let mut notified = lock(&NOTIFIED);
        let notified = notified.get_or_insert_with(HashSet::new);
        for r in &waiting {
            let id = r["id"].as_str().unwrap_or("").to_string();
            if id.is_empty() || notified.contains(&id) || Some(&r["id"]) == shown_id.as_ref() {
                continue;
            }
            notified.insert(id);
            notify(app, r);
        }
        let live: HashSet<String> = waiting.iter().filter_map(|r| r["id"].as_str().map(str::to_string)).collect();
        for gone in notified.iter().filter(|id| !live.contains(*id)).cloned().collect::<Vec<_>>() {
            let _ = app.run_on_main_thread(move || toast::remove(&gone));
        }
        notified.retain(|id| live.contains(id));
        lock(&ANSWERED).retain(|id| live.contains(id));
    }
    mark_waiting(app, waiting.len());
}

fn to_watch(clients: &[Value], resumed: &HashSet<String>, on_input: bool, open: impl Fn(&str) -> bool) -> HashSet<String> {
    clients.iter()
        .filter(|c| holds(c) || c["machine"].as_str().is_some_and(|vm| resumed.contains(vm)))
        .filter_map(|c| c["machine"].as_str().map(str::to_string))
        .filter(|vm| on_input && open(vm))
        .filter(|vm| !person_has(vm) && !lock(&PAUSING).as_ref().is_some_and(|p| p.contains(vm)))
        .collect()
}

fn to_hold(clients: &[Value], open: impl Fn(&str) -> bool) -> HashSet<String> {
    clients.iter()
        .filter(|c| holds(c) || matches!(c["state"].as_str(), Some("control") | Some("paused") | Some("human")))
        .filter_map(|c| c["machine"].as_str().map(str::to_string))
        .filter(|vm| open(vm))
        .collect()
}

// A machine joins the set only once its viewer took the message; one that left is told and dropped.
fn sync_flag(set: &Mutex<Option<HashSet<String>>>, now: &HashSet<String>, send: impl Fn(&str, bool) -> bool) {
    let mut set = lock(set);
    let set = set.get_or_insert_with(HashSet::new);
    for vm in now.difference(set).cloned().collect::<Vec<_>>() {
        if send(&vm, true) {
            set.insert(vm);
        }
    }
    for vm in set.difference(now).cloned().collect::<Vec<_>>() {
        let _ = send(&vm, false);
        set.remove(&vm);
    }
}

static WAITING: AtomicU32 = AtomicU32::new(0);

fn mark_waiting(app: &AppHandle, count: usize) {
    let count = count as u32;
    let before = WAITING.swap(count, Ordering::Relaxed);
    if before == count {
        return;
    }
    crate::set_tray_waiting(app, count);
    if count > before && !main_in_front(app) {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
    }
}

fn holds(c: &Value) -> bool {
    c["machine"].is_string() && matches!(c["state"].as_str(), Some("working") | Some("idle") | Some("waiting"))
}

fn main_in_front(app: &AppHandle) -> bool {
    app.get_webview_window("main").is_some_and(|w| w.is_focused().unwrap_or(false) && w.is_visible().unwrap_or(false))
}

fn place(app: &AppHandle, window: &tauri::WebviewWindow, vm: &str, rect: Rect) -> bool {
    // Showing a window owned by a viewer that waits below the app brings that viewer above the app.
    if !crate::viewer::viewer_visible(vm) {
        return false;
    }
    let Some(viewer) = crate::viewer::viewer_hwnd(vm) else { return false };
    let Some((x, y, w, h, scale)) = crate::overlay::client_rect(viewer) else { return false };
    let (px, py, pw, ph) = match rect {
        Rect::Picture => (x, y, w - crate::overlay::open_width(app, vm).unwrap_or(0).min(w / 2), h),
        Rect::Top => {
            let (fx, fy) = crate::status::dock_placement();
            let (bw, bh) = (((560.0 * scale) as i32).min(w), (72.0 * scale) as i32);
            let px = x + ((w - bw).max(0) as f64 * fx) as i32;
            (crate::overlay::clear_of_panel(app, vm, x, w, px, bw), y + ((h - bh).max(0) as f64 * fy) as i32, bw, bh)
        }
    };
    let _ = window.set_size(PhysicalSize::new(pw.max(1) as u32, ph.max(1) as u32));
    crate::overlay::borderless(window);
    let _ = window.set_position(PhysicalPosition::new(px, py));
    if let Ok(own) = window.hwnd() {
        // SAFETY: the viewer becomes the window's owner, so it stays just above the picture and moves with it.
        unsafe { SetWindowLongPtrW(own.0 as HWND, GWLP_HWNDPARENT, viewer) };
    }
    crate::overlay::raise_over(window, viewer as isize);
    true
}

pub(crate) fn place_over_picture(app: &AppHandle, window: &tauri::WebviewWindow, vm: &str) -> bool {
    place(app, window, vm, Rect::Picture)
}

pub(crate) fn person_has(vm: &str) -> bool {
    lock(&STATUS).as_ref().is_some_and(|s| s.contains_key(vm))
}

pub async fn take_control(app: &AppHandle, vm: &str) -> Result<(), String> {
    let client = control_client(vm)?;
    let _ = crate::viewer::send_to(vm, &json!({ "type": "agent-watch", "on": false }));
    pause_for_control(app, vm, &client).await
}

fn control_client(vm: &str) -> Result<Value, String> {
    let client = lock(&CLIENTS).iter().find(|c| c["machine"].as_str() == Some(vm) && holds(c)).cloned().ok_or("No agent is working on this machine.")?;
    lock(&WATCHING).as_mut().map(|w| w.remove(vm));
    Ok(client)
}

fn suspend_args(vm: &str, id: &str) -> Value {
    json!({ "Name": vm, "Connection": id, "Reason": "control", "Message": "You took control" })
}

fn pausing(vm: &str) {
    lock(&PAUSING).get_or_insert_with(HashSet::new).insert(vm.to_string());
}

fn pause_failed(vm: &str) {
    let mut pausing = lock(&PAUSING);
    pausing.as_mut().map(|p| p.remove(vm));
    lock(&HAND_BACK).as_mut().map(|h| h.remove(vm));
}

// True when the person handed the machine back while this take-control was on its way.
fn paused_for_control(vm: &str, id: String) -> bool {
    let mut pausing = lock(&PAUSING);
    lock(&STATUS).get_or_insert_with(HashMap::new).insert(vm.to_string(), ("control".into(), id));
    lock(&CHANGED_AT).get_or_insert_with(HashMap::new).insert(vm.to_string(), Instant::now());
    pausing.as_mut().map(|p| p.remove(vm));
    lock(&HAND_BACK).as_mut().is_some_and(|h| h.remove(vm))
}

// The client to give the machine back from, when the person hands it back. While the take-control is still on its way
// to the service there is none yet: the hand-back is kept and done as soon as the pause lands.
fn hand_back_target(vm: &str) -> Option<String> {
    let pausing = lock(&PAUSING);
    if pausing.as_ref().is_some_and(|p| p.contains(vm)) {
        lock(&HAND_BACK).get_or_insert_with(HashSet::new).insert(vm.to_string());
        return None;
    }
    lock(&STATUS).as_ref().and_then(|s| s.get(vm).map(|(_, client)| client.clone()))
}

async fn pause_for_control(app: &AppHandle, vm: &str, client: &Value) -> Result<(), String> {
    let id = client["id"].as_str().unwrap_or("").to_string();
    pausing(vm);
    let result = call(app, "Suspend-GpuVMAgent", suspend_args(vm, &id)).await;
    if result.is_err() {
        pause_failed(vm);
    }
    result?;
    let hand_back = paused_for_control(vm, id.clone());
    crate::live::clear(app, vm);
    if hand_back && resume(app, &id, vm).await.is_ok() {
        return Ok(());
    }
    crate::status::set(app, vm, "agent", Some(json!({ "kind": "control", "client": id, "clientName": client["name"] })));
    let _ = app.emit("agents-changed", json!({}));
    Ok(())
}

#[derive(Clone, Copy)]
enum Rect {
    Picture,
    Top,
}

fn build(app: &AppHandle, label: &str) -> Option<tauri::WebviewWindow> {
    crate::overlay::build_overlay(app, label, false)
}

fn show_dock(app: &AppHandle, request: Value) {
    let vm = request["machine"].as_str().unwrap_or("").to_string();
    let human = request["human"].as_bool() == Some(true);
    let same_vm = {
        let mut d = lock(&DOCKED);
        let same = d.as_ref().is_some_and(|d| d.vm == vm && (d.request["human"].as_bool() == Some(true)) == human);
        if d.as_ref().is_some_and(|d| d.request["id"] == request["id"]) {
            return;
        }
        *d = Some(Docked { vm: vm.clone(), request: request.clone(), shown: Instant::now() });
        same
    };
    if let Some(window) = app.get_webview_window(DOCK) {
        if same_vm {
            let _ = window.emit("agent-dock", json!({ "request": request }));
            return;
        }
        crate::overlay::destroy_and_wait(app, window);
    }
    let Some(window) = build(app, DOCK) else { return };
    if !place(app, &window, &vm, if human { Rect::Top } else { Rect::Picture }) {
        let _ = window.destroy();
        *lock(&DOCKED) = None;
        return;
    }
    DOCK_LOADING.store(true, Ordering::Relaxed);
    let generation = DOCK_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        if DOCK_GENERATION.load(Ordering::Relaxed) == generation && DOCK_LOADING.swap(false, Ordering::Relaxed) {
            let app2 = app.clone();
            let _ = app.run_on_main_thread(move || reveal_dock(&app2));
        }
    });
}

static DOCK_LOADING: AtomicBool = AtomicBool::new(false);
static DOCK_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn reveal_dock(app: &AppHandle) {
    let Some((vm, human)) = lock(&DOCKED).as_ref().map(|d| (d.vm.clone(), d.request["human"].as_bool() == Some(true))) else { return };
    let Some(window) = app.get_webview_window(DOCK) else { return };
    if !place(app, &window, &vm, if human { Rect::Top } else { Rect::Picture }) {
        let _ = window.destroy();
        *lock(&DOCKED) = None;
        return;
    }
    crate::overlay::show_quiet(&window);
    crate::overlay::mark_taskbar(&window, crate::viewer::viewer_full_screen(&vm));
    crate::status::dock_changed(app);
    if !human {
        // The keyboard comes here too, so nothing typed meanwhile goes into the machine (and no key answers it).
        let _ = crate::viewer::send_to(&vm, &json!({ "type": "capture", "on": false }));
        if let Ok(own) = window.hwnd() {
            crate::overlay::bring_to_front(own.0 as isize);
        }
    }
}

fn hide_dock(app: &AppHandle) {
    let Some(d) = lock(&DOCKED).take() else { return };
    crate::status::dock_changed(app);
    let Some(window) = app.get_webview_window(DOCK) else { return };
    let _ = window.emit("agent-dock", json!({ "request": Value::Null }));
    let had_focus = window.is_focused().unwrap_or(false);
    let human = d.request["human"].as_bool() == Some(true);
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(SLIDE_MS));
        if lock(&DOCKED).is_some() {
            return;
        }
        if let Some(w) = app.get_webview_window(DOCK) {
            let _ = w.destroy();
        }
        if human {
            return;
        }
        if had_focus {
            if let Some(viewer) = crate::viewer::viewer_hwnd(&d.vm) {
                crate::viewer::allow_viewer_foreground(&d.vm);
                let _ = crate::viewer::send_to(&d.vm, &json!({ "type": "focus" }));
                crate::overlay::bring_to_front(viewer);
            }
        }
        if crate::overlay::open_width(&app, &d.vm).is_none() {
            let _ = crate::viewer::send_to(&d.vm, &json!({ "type": "capture", "on": true }));
        }
    });
}

// A newer request that replaced the docked one between the page's draw and the click is never answered by that click.
fn docked_request(id: &str) -> Result<(Value, String, Instant), String> {
    let d = lock(&DOCKED);
    let d = d.as_ref().ok_or("The request already closed.")?;
    if id.is_empty() || d.request["id"].as_str() != Some(id) {
        return Err("That request changed. Look again before answering.".into());
    }
    Ok((d.request.clone(), d.vm.clone(), d.shown))
}

fn task_allowed(request: &Value) -> bool {
    request["kind"].as_str() != Some("send")
}

fn send_shown(request: &Value) -> bool {
    if request["kind"].as_str() != Some("send") {
        return true;
    }
    send_paths(request).next().is_some()
}

fn send_paths(request: &Value) -> impl Iterator<Item = &str> {
    request["paths"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|p| !p.trim().is_empty())
}

fn answerable(id: &str, allow: bool, for_task: bool) -> Result<Value, String> {
    let (request, _, shown) = docked_request(id)?;
    if request["human"].as_bool() == Some(true) {
        return Err("Only you can do this, in the machine.".into());
    }
    if shown.elapsed() < ARM {
        return Err("The request just appeared.".into());
    }
    if for_task && !task_allowed(&request) {
        return Err("This one is answered on its own.".into());
    }
    if allow && !send_shown(&request) {
        return Err("It doesn't say what it would copy.".into());
    }
    Ok(request)
}

#[tauri::command]
pub async fn agent_dock_answer(app: AppHandle, id: String, allow: bool, for_task: bool) -> Result<(), String> {
    let request = answerable(&id, allow, for_task)?;
    answer(&app, &request, allow, for_task).await?;
    lock(&ANSWERED).push(request["id"].as_str().unwrap_or("").to_string());
    hide_dock(&app);
    let _ = app.emit("agents-changed", json!({}));
    Ok(())
}

async fn answer(app: &AppHandle, request: &Value, allow: bool, for_task: bool) -> Result<(), String> {
    let (cmd, args) = resolve_command(request, allow, for_task)?;
    call(app, cmd, args).await.map(|_| ())
}

fn resolve_command(request: &Value, allow: bool, for_task: bool) -> Result<(&'static str, Value), String> {
    if let Some(offer) = request["offerId"].as_str() {
        Ok(("Resolve-GpuVMAgentOffer", json!({ "Id": offer, "Accept": allow })))
    } else {
        let id = request["id"].as_str().ok_or("The request isn't valid.")?;
        let mut args = json!({ "Id": id, "Allow": allow });
        if allow && for_task {
            args["ForTask"] = json!(true);
        }
        Ok(("Resolve-GpuVMAgentRequest", args))
    }
}

#[tauri::command]
pub async fn agent_dock_resume(app: AppHandle, id: String) -> Result<(), String> {
    let (client, vm) = resumable(&id)?;
    resume(&app, &client, &vm).await?;
    hide_dock(&app);
    Ok(())
}

#[tauri::command]
pub fn agent_dock_request(app: AppHandle) -> Value {
    let request = lock(&DOCKED).as_ref().map(|d| d.request.clone()).unwrap_or(Value::Null);
    if !request.is_null() && DOCK_LOADING.swap(false, Ordering::Relaxed) {
        let app2 = app.clone();
        let _ = app.run_on_main_thread(move || reveal_dock(&app2));
    }
    request
}

fn sync_status(app: &AppHandle, clients: &[Value], fetched: Instant) {
    let (gone, shown) = status_changes(clients, fetched);
    for vm in gone {
        crate::status::set(app, &vm, "agent", None);
    }
    for (vm, state, id, name) in shown {
        crate::status::set(app, &vm, "agent", Some(json!({ "kind": state, "client": id, "clientName": name })));
    }
}

// The notch's agent rows that go and that change, from the service's list fetched at `fetched`. A machine this app took
// or gave back since then keeps its row as it is: the list is older than that (a take-control right after a hand-back
// must stay, or the next Return to agent finds nothing to give back).
fn status_changes(clients: &[Value], fetched: Instant) -> (Vec<String>, Vec<(String, String, String, Value)>) {
    let newer: HashSet<String> = lock(&CHANGED_AT).as_ref()
        .map(|c| c.iter().filter(|(_, at)| **at > fetched).map(|(vm, _)| vm.clone()).collect()).unwrap_or_default();
    let now: HashMap<String, (String, String, Value)> = clients.iter()
        .filter(|c| c["state"] == "control" || c["state"] == "paused")
        .filter(|c| !c["machine"].as_str().is_some_and(|vm| newer.contains(vm)))
        .filter_map(|c| Some((c["machine"].as_str()?.to_string(), (c["state"].as_str()?.to_string(), c["id"].as_str().unwrap_or("").to_string(), c["name"].clone()))))
        .collect();
    let mut last = lock(&STATUS);
    let last = last.get_or_insert_with(HashMap::new);
    let gone: Vec<String> = last.keys().filter(|vm| !now.contains_key(*vm) && !newer.contains(*vm)).cloned().collect();
    for vm in &gone {
        last.remove(vm);
    }
    let mut shown = Vec::new();
    for (vm, (state, id, name)) in now {
        if last.get(&vm) == Some(&(state.clone(), id.clone())) {
            continue;
        }
        last.insert(vm.clone(), (state.clone(), id.clone()));
        shown.push((vm, state, id, name));
    }
    (gone, shown)
}

fn resumable(id: &str) -> Result<(String, String), String> {
    let (request, vm, _) = docked_request(id)?;
    if request["human"].as_bool() != Some(true) {
        return Err("Answer it with its buttons.".into());
    }
    Ok((request["client"].as_str().unwrap_or("").to_string(), vm))
}

pub fn docked_vm() -> Option<String> {
    lock(&DOCKED).as_ref().map(|d| d.vm.clone())
}

pub async fn resume(app: &AppHandle, client: &str, vm: &str) -> Result<(), String> {
    if vm.is_empty() {
        return Err("The agent isn't valid.".into());
    }
    call(app, "Resume-GpuVMAgent", resume_args(client, vm)).await?;
    mark_resumed(vm);
    // At once, not at the next round: a key pressed meanwhile would reach the machine the agent works in.
    if TAKE_ON_INPUT.load(Ordering::Relaxed) && crate::viewer::viewer_running(vm.to_string())
        && crate::viewer::send_to(vm, &json!({ "type": "agent-watch", "on": true })).is_ok() {
        lock(&WATCHING).get_or_insert_with(HashSet::new).insert(vm.to_string());
    }
    crate::status::set(app, vm, "agent", None);
    let _ = app.emit("agents-changed", json!({}));
    Ok(())
}

fn mark_resumed(vm: &str) {
    lock(&STATUS).as_mut().map(|s| s.remove(vm));
    lock(&RESUMED_AT).get_or_insert_with(HashMap::new).insert(vm.to_string(), Instant::now());
    lock(&CHANGED_AT).get_or_insert_with(HashMap::new).insert(vm.to_string(), Instant::now());
}

fn resume_args(client: &str, vm: &str) -> Value {
    if client.is_empty() { json!({ "Name": vm }) } else { json!({ "Name": vm, "Connection": client }) }
}

#[derive(Debug, PartialEq)]
enum Input {
    Ignore,
    Rewatch,
    Pause(Value),
}

fn input_outcome(vm: &str) -> Input {
    if !TAKE_ON_INPUT.load(Ordering::Relaxed) || !lock(&WATCHING).as_mut().is_some_and(|w| w.remove(vm)) {
        return Input::Ignore;
    }
    if lock(&SHOWN_AT).as_ref().and_then(|s| s.get(vm)).is_some_and(|t| t.elapsed() < VIEWER_SETTLE) {
        return Input::Ignore;
    }
    {
        let mut at = lock(&PAUSED_AT);
        let at = at.get_or_insert_with(HashMap::new);
        if at.get(vm).is_some_and(|t| t.elapsed() < Duration::from_millis(1500)) {
            return Input::Ignore;
        }
        at.insert(vm.to_string(), Instant::now());
    }
    let resumed = lock(&RESUMED_AT).as_ref().and_then(|r| r.get(vm)).is_some_and(|t| t.elapsed() < Duration::from_secs(5));
    let client = lock(&CLIENTS).iter()
        .find(|c| c["machine"].as_str() == Some(vm) && (holds(c) || (resumed && matches!(c["state"].as_str(), Some("control") | Some("paused")))))
        .cloned();
    match client {
        Some(c) => Input::Pause(c),
        None => Input::Rewatch,
    }
}

pub fn on_input(app: &AppHandle, vm: &str) {
    let client = match input_outcome(vm) {
        Input::Ignore => return,
        Input::Rewatch => {
            // The viewer stopped watching when it reported: without a pause, it watches again.
            if crate::viewer::send_to(vm, &json!({ "type": "agent-watch", "on": true })).is_ok() {
                lock(&WATCHING).get_or_insert_with(HashSet::new).insert(vm.to_string());
            }
            return;
        }
        Input::Pause(c) => c,
    };
    // The viewer stops watching and shows the machine's cursor again.
    let _ = crate::viewer::send_to(vm, &json!({ "type": "agent-watch", "on": false }));
    // Now, not in the task: the viewer's next message may be the hand-back.
    pausing(vm);
    let started = Instant::now();
    let app = app.clone();
    let vm = vm.to_string();
    tauri::async_runtime::spawn(async move {
        let result = pause_for_control(&app, &vm, &client).await;
        eprintln!("agent take-control {vm} paused in {} ms ({})", started.elapsed().as_millis(), if result.is_ok() { "ok" } else { "failed" });
    });
}

pub fn on_viewer(app: &AppHandle, vm: &str, msg: &Value) {
    match msg["type"].as_str().unwrap_or("") {
        // Only this app's own record of a take-control decides which session; nothing else is resumed.
        "agent-resume" => {
            if let Some(client) = hand_back_target(vm) {
                let (app, vm) = (app.clone(), vm.to_string());
                tauri::async_runtime::spawn(async move {
                    let _ = resume(&app, &client, &vm).await;
                });
            }
        }
        "window" => {
            let docked = lock(&DOCKED).as_ref().filter(|d| d.vm == vm).map(|d| d.request["human"].as_bool() == Some(true));
            if let (Some(human), Some(w)) = (docked, app.get_webview_window(DOCK)) {
                place(app, &w, vm, if human { Rect::Top } else { Rect::Picture });
            }
        }
        // A viewer drops commands sent before its session is up: watching is asked again once it is.
        "connected" | "first-frame" => {
            for msg in reasserted(vm) {
                let _ = crate::viewer::send_to(vm, &msg);
            }
        }
        "closed" | "ended" => {
            if undock(vm) {
                if let Some(w) = app.get_webview_window(DOCK) {
                    let _ = w.destroy();
                }
            }
            forget_viewer(vm);
        }
        _ => {}
    }
}

fn reasserted(vm: &str) -> Vec<Value> {
    let mut out = Vec::new();
    if lock(&WATCHING).as_ref().is_some_and(|w| w.contains(vm)) {
        out.push(json!({ "type": "agent-watch", "on": true }));
    }
    if lock(&HELD).as_ref().is_some_and(|h| h.contains(vm)) {
        out.push(json!({ "type": "agent-mouse", "on": true }));
    }
    out
}

fn undock(vm: &str) -> bool {
    if lock(&DOCKED).as_ref().is_some_and(|d| d.vm == vm) {
        *lock(&DOCKED) = None;
        return true;
    }
    false
}

fn forget_viewer(vm: &str) {
    lock(&STATUS).as_mut().map(|s| s.remove(vm));
    lock(&WATCHING).as_mut().map(|w| w.remove(vm));
    lock(&HELD).as_mut().map(|h| h.remove(vm));
}

pub fn picture_shown(vm: &str) {
    lock(&SHOWN_AT).get_or_insert_with(HashMap::new).insert(vm.to_string(), Instant::now());
}

static COPIES: Mutex<Option<HashMap<String, Delivery>>> = Mutex::new(None);

struct Delivery {
    vm: String,
    state: String,
    shown_at: Option<Instant>,
}
const COPY_RESULT: Duration = Duration::from_secs(6);

fn copy_notice(offer: &Value) -> Option<Value> {
    let state = offer["state"].as_str()?;
    if !matches!(state, "copying" | "accepted" | "failed") {
        return None;
    }
    Some(json!({ "kind": "copy", "state": state, "name": offer["name"], "error": offer["error"] }))
}

fn copy_step(before: Option<&str>, now: &str) -> Option<&'static str> {
    match (before, now) {
        (Some("copying"), "copying") => None,
        (_, "copying") => Some("copying"),
        (Some("pending" | "copying"), "accepted" | "failed") => Some("result"),
        _ => None,
    }
}

fn sync_copies(app: &AppHandle, offers: &[Value]) {
    let mut copies = lock(&COPIES);
    let copies = copies.get_or_insert_with(HashMap::new);
    for o in offers {
        let (Some(id), Some(vm)) = (o["id"].as_str(), o["machine"].as_str().filter(|m| !m.is_empty())) else { continue };
        let state = o["state"].as_str().unwrap_or("");
        let before = copies.get(id).map(|c| c.state.clone());
        let key = format!("copy:{id}");
        match copy_step(before.as_deref(), state) {
            Some("copying") => crate::status::set(app, vm, &key, copy_notice(o)),
            Some(_) => {
                crate::status::set(app, vm, &key, copy_notice(o));
                copies.insert(id.to_string(), Delivery { vm: vm.to_string(), state: state.to_string(), shown_at: Some(Instant::now()) });
                continue;
            }
            None => {}
        }
        let shown_at = copies.get(id).and_then(|c| c.shown_at);
        copies.insert(id.to_string(), Delivery { vm: vm.to_string(), state: state.to_string(), shown_at });
    }
    let live: HashSet<&str> = offers.iter().filter_map(|o| o["id"].as_str()).collect();
    let gone: Vec<(String, String, bool)> = copies.iter()
        .filter(|(id, c)| !live.contains(id.as_str()) || c.shown_at.is_some_and(|t| t.elapsed() > COPY_RESULT))
        .map(|(id, c)| (id.clone(), c.vm.clone(), live.contains(id.as_str()))).collect();
    for (id, vm, still_listed) in gone {
        crate::status::set(app, &vm, &format!("copy:{id}"), None);
        if still_listed {
            if let Some(c) = copies.get_mut(&id) { c.shown_at = None; c.state = "done".into(); }
        } else {
            copies.remove(&id);
        }
    }
}

struct Rec {
    client: String,
    client_name: Value,
    ours: bool,
    stopping: Option<Instant>,
    opening: bool,
    // Until then "record" is resent each round: a viewer just opened has no picture yet and refuses it ("no-stream").
    confirmed: bool,
}
static RECS: Mutex<Option<HashMap<String, Rec>>> = Mutex::new(None);
static RECORDINGS: Mutex<Vec<Value>> = Mutex::new(Vec::new());

fn sync_recordings(app: &AppHandle, clients: &[Value], machines: &[Value]) {
    let taken: HashMap<String, (String, Value)> = clients.iter()
        .filter(|c| !matches!(c["state"].as_str(), Some("stopped") | None))
        .filter_map(|c| Some((c["machine"].as_str()?.to_string(), (c["id"].as_str().unwrap_or("").to_string(), c["name"].clone()))))
        .collect();
    let mut recs = lock(&RECS);
    let recs = recs.get_or_insert_with(HashMap::new);
    for (vm, rec) in recs.iter_mut().filter(|(vm, r)| !taken.contains_key(*vm) && r.stopping.is_none() && !r.opening) {
        let _ = crate::viewer::send_to(vm, &json!({ "type": "record", "on": false }));
        rec.stopping = Some(Instant::now());
    }
    let late: Vec<String> = recs.iter().filter(|(_, r)| r.stopping.is_some_and(|t| t.elapsed() > Duration::from_secs(20))).map(|(vm, _)| vm.clone()).collect();
    for vm in late {
        if let Some(r) = recs.remove(&vm) {
            close_if_ours(&vm, r.ours);
        }
    }
    recs.retain(|vm, r| r.opening || r.stopping.is_some() || crate::viewer::viewer_running(vm.clone()));
    for (vm, rec) in recs.iter_mut().filter(|(_, r)| !r.opening && r.stopping.is_none() && !r.confirmed) {
        if crate::capture::is_recording(vm) {
            rec.confirmed = true;
        } else {
            let _ = crate::viewer::send_to(vm, &record_agent_work());
        }
    }
    for (vm, (client, name)) in taken {
        if recs.contains_key(&vm) {
            continue;
        }
        // Only a machine whose agent is up: one that is off, starting or being deleted has no picture to record.
        if !machines.iter().any(|m| m["name"].as_str() == Some(vm.as_str()) && m["state"] == "ready") {
            continue;
        }
        recs.insert(vm.clone(), Rec { client, client_name: name, ours: false, stopping: None, opening: true, confirmed: false });
        let app = app.clone();
        tauri::async_runtime::spawn(async move { start_recording(&app, &vm).await });
    }
}

fn record_agent_work() -> Value {
    json!({ "type": "record", "on": true, "light": true })
}

async fn start_recording(app: &AppHandle, vm: &str) {
    let mut ours = false;
    if !crate::viewer::viewer_running(vm.to_string()) {
        let vm2 = vm.to_string();
        let app2 = app.clone();
        let opened = tauri::async_runtime::spawn_blocking(move || -> Result<bool, String> {
            let lock = crate::viewer::opening_lock(&vm2);
            let opening = lock.lock().unwrap_or_else(|e| e.into_inner());
            if crate::viewer::viewer_running(vm2.clone()) {
                return Ok(false);
            }
            let mut conn = crate::backend::connect()?;
            // Off, being deleted or gone (the session may still hold it a moment): nothing to record, nothing to report.
            let found = conn.call(&json!({ "id": format!("agent-rec-state-{vm2}"), "cmd": "Get-GpuVM", "args": { "Name": vm2 } }), |_| {})?;
            if !found["data"].as_array().is_some_and(|l| l.iter().any(|m| m["State"] == "Running")) {
                return Err(String::new());
            }
            crate::sandbox::sandbox_for(&vm2)?;
            let request = json!({ "id": format!("agent-rec-{vm2}"), "cmd": "Connect-GpuVM", "args": { "Name": vm2, "Viewer": true } });
            let result = conn.call(&request, |_| {})?;
            if result["ok"] != true {
                return Err(result["error"].as_str().unwrap_or("Couldn't open the machine.").to_string());
            }
            let launch = crate::viewer::launch_in(&result["data"]).ok_or("The machine didn't say how to open it.")?;
            let opened = crate::viewer::start_viewer(&mut conn, &vm2, launch, &request, |launch| crate::viewer::open_background(&app2, &vm2, launch), |_| {});
            drop(opening);
            let opened = opened.map_err(|fail| if fail == crate::viewer::Fail::Closed { crate::viewer::why_closed(&mut conn, &vm2) } else { fail });
            match opened {
                Ok(()) => Ok(true),
                Err(crate::viewer::Fail::Off(_)) => Err(String::new()),
                Err(fail) => Err(fail.message()),
            }
        }).await.map_err(|e| e.to_string()).and_then(|r| r);
        match opened {
            Err(e) => {
                // Turned off or deleted while it was opening: nothing went wrong.
                let closed = e.is_empty() || crate::viewer::turned_off(&e)
                    || e.contains("unable to find a virtual machine with name")
                    // Destroyed while opening: its address already belongs to another machine, whose pin refused it
                    // (a real mismatch still shows when the person opens the machine).
                    || e.contains("showed another certificate");
                if !closed {
                    eprintln!("agent recording {vm}: couldn't open the viewer: {e}");
                }
                lock(&RECS).as_mut().map(|r| r.remove(vm));
                return;
            }
            Ok(false) => {}
            Ok(true) => ours = true,
        }
    }
    let started = crate::viewer::send_to(vm, &record_agent_work()).is_ok();
    let mut recs = lock(&RECS);
    if let Some(r) = recs.as_mut().and_then(|r| r.get_mut(vm)) {
        r.ours = ours;
        r.opening = false;
        if !started {
            r.stopping = Some(Instant::now());
        }
    }
}

pub fn viewer_replaced(vm: &str) {
    if let Some(r) = lock(&RECS).as_mut().and_then(|r| r.get_mut(vm)) {
        r.confirmed = false;
    }
    lock(&WATCHING).as_mut().map(|w| w.remove(vm));
}

fn close_if_ours(vm: &str, ours: bool) {
    if ours && crate::viewer::background(vm) && !crate::viewer::viewer_visible(vm) {
        let _ = crate::viewer::send_to(vm, &json!({ "type": "quit" }));
    }
}

pub fn on_capture_saved(app: &AppHandle, vm: &str, saved: &Value) {
    if saved["kind"] != "recording" && saved["kind"] != "clip" {
        return;
    }
    let rec = {
        let mut recs = lock(&RECS);
        let recs = recs.get_or_insert_with(HashMap::new);
        match recs.get(vm) {
            Some(r) if r.stopping.is_some() => recs.remove(vm),
            Some(r) => Some(Rec { client: r.client.clone(), client_name: r.client_name.clone(), ours: false, stopping: None, opening: false, confirmed: true }),
            None => None,
        }
    };
    let Some(rec) = rec else { return };
    let mut list = lock(&RECORDINGS);
    list.push(json!({ "machine": vm, "client": rec.client, "clientName": rec.client_name, "path": saved["path"], "name": saved["name"],
        "durationMs": saved["durationMs"], "bytes": saved["bytes"], "at": saved["at"] }));
    if list.len() > 50 {
        list.remove(0);
    }
    drop(list);
    if rec.stopping.is_some() {
        close_if_ours(vm, rec.ours);
    }
    let _ = app.emit("agents-changed", json!({}));
}

/// A locked machine's recordings are in its vault: the list forgets them.
pub fn forget_recordings(vm: &str) {
    lock(&RECORDINGS).retain(|r| !r["machine"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(vm)));
}

#[tauri::command]
pub fn agent_recordings() -> Value {
    recordings()
}

pub fn recordings() -> Value {
    Value::Array(lock(&RECORDINGS).clone())
}

// The time to answer is the service's own setting, written only when the person changes it in Settings: don't write it here.
#[tauri::command]
pub fn set_agent_prefs(take_control: String) -> Result<(), String> {
    TAKE_ON_INPUT.store(take_control != "button", Ordering::Relaxed);
    if take_control == "button" {
        if let Some(w) = lock(&WATCHING).take() {
            for vm in w {
                let _ = crate::viewer::send_to(&vm, &json!({ "type": "agent-watch", "on": false }));
            }
        }
    }
    Ok(())
}

#[tauri::command]
pub fn mcp_exe_path() -> Result<String, String> {
    std::env::current_exe().map(|p| p.display().to_string()).map_err(|e| e.to_string())
}

// Nothing is ever approved from the notification: its only action opens the machine in GpuVM.
fn notify(app: &AppHandle, request: &Value) {
    let who = request["clientName"].as_str().unwrap_or(match crate::lang() {
        crate::Lang::En => "An agent",
        crate::Lang::Zh => "某个智能体",
        crate::Lang::Es => "Un agente",
    });
    let what = request["title"].as_str().unwrap_or("");
    let vm = request["machine"].as_str().unwrap_or("").to_string();
    let human = request["human"].as_bool() == Some(true);
    let paths: Vec<&str> = send_paths(request).collect();
    let send_body = match paths.len() {
        0 => String::new(),
        1 => paths[0].to_string(),
        n => match crate::lang() {
            crate::Lang::En => format!("{} and {} more", paths[0], n - 1),
            crate::Lang::Zh => format!("{} 以及另外 {} 个", paths[0], n - 1),
            crate::Lang::Es => format!("{} y {} más", paths[0], n - 1),
        },
    };
    let (title, body) = if human {
        (tr3(&format!("{who} te necesita"), &format!("{who} needs you"), &format!("{who} 需要你处理")), format!("{} · {vm}", title_or(what)))
    } else if request["kind"].as_str() == Some("send") {
        (tr3(&format!("{who} quiere copiar a {vm}"), &format!("{who} wants to copy to {vm}"), &format!("{who} 想复制到 {vm}")), send_body)
    } else {
        match crate::lang() {
            crate::Lang::En => (format!("{who} asks: {what}"), format!("{vm} · Waiting for your answer")),
            crate::Lang::Zh => (format!("{who} 请求：{}", title_for(what)), format!("{vm} · 等待你的答复")),
            crate::Lang::Es => (format!("{who} pide: {}", title_for(what)), format!("{vm} · Espera tu respuesta")),
        }
    };
    let view = tr3("Ver", "View", "查看");
    let app2 = app.clone();
    let target = if human { vm } else { String::new() };
    let tag = request["id"].as_str().unwrap_or("").to_string();
    let _ = app.run_on_main_thread(move || {
        if let Err(e) = toast::show(&tag, &title, &body, &view, move || open_viewer(&app2, &target)) {
            eprintln!("agent notification: {e}");
        }
    });
}

// Titles the agent sends in English, shown in the interface language where they are known.
fn title_or(text: &str) -> String {
    match crate::lang() {
        crate::Lang::En => text.to_string(),
        crate::Lang::Es => match text {
            "Windows asks for a password" => "Windows pide una contraseña".into(),
            "Windows asks for administrator permission" => "Windows pide permiso de administrador".into(),
            "Windows needs you" => "Windows te necesita".into(),
            other => other.to_string(),
        },
        crate::Lang::Zh => match text {
            "Windows asks for a password" => "Windows 请求输入密码".into(),
            "Windows asks for administrator permission" => "Windows 请求管理员权限".into(),
            "Windows needs you" => "Windows 需要你处理".into(),
            other => other.to_string(),
        },
    }
}

fn open_viewer(app: &AppHandle, vm: &str) {
    crate::show_main(app);
    if let Some(w) = app.get_webview_window("main") {
        if vm.is_empty() {
            let _ = w.emit("open-route", ":agents");
        } else {
            let _ = w.emit("open-viewer", vm);
        }
    }
}

fn title_for(en: &str) -> String {
    let pairs: &[(&str, &str)] = match crate::lang() {
        crate::Lang::En => return en.to_string(),
        crate::Lang::Es => &[("Deliver ", "Entregar "), ("Connect to ", "Conectarse a "), ("Install ", "Instalar "), ("Go back to the restore point ", "Volver al punto "), ("Delete ", "Eliminar ")],
        crate::Lang::Zh => &[("Deliver ", "交付 "), ("Connect to ", "连接到 "), ("Install ", "安装 "), ("Go back to the restore point ", "回到还原点 "), ("Delete ", "删除 ")],
    };
    for (a, b) in pairs {
        if let Some(rest) = en.strip_prefix(a) {
            return format!("{b}{rest}");
        }
    }
    en.to_string()
}


mod toast {
    use windows::core::{Interface, HSTRING};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

    const AUMID: &str = "dev.alenj0x1.gpuvm";

    fn escape(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    }

    const GROUP: &str = "agents";

    // Windows limits a tag's length: the request's id, hashed.
    fn tag(id: &str) -> HSTRING {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut h);
        HSTRING::from(format!("{:016x}", h.finish()))
    }

    // A reminder stays on screen until it is hidden: taking it out of the history alone leaves it there.
    pub fn remove(id: &str) {
        let t = tag(id);
        let kept = KEEP.with(|k| {
            let mut k = k.borrow_mut();
            let at = k.iter().position(|n| n.Tag().is_ok_and(|g| g == t));
            at.map(|i| k.remove(i))
        });
        if let (Some(n), Ok(notifier)) = (kept, ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))) {
            let _ = notifier.Hide(&n);
        }
        if let Ok(history) = ToastNotificationManager::History() {
            let _ = history.RemoveGroupedTagWithId(&t, &HSTRING::from(GROUP), &HSTRING::from(AUMID));
        }
    }

    /// Requests from an earlier run were answered or expired without this app.
    pub fn clear_all() {
        if let Ok(history) = ToastNotificationManager::History() {
            let _ = history.RemoveGroupWithId(&HSTRING::from(GROUP), &HSTRING::from(AUMID));
        }
    }

    pub fn show(id: &str, title: &str, body: &str, action: &str, on_open: impl Fn() + Send + Sync + 'static) -> windows::core::Result<()> {
        let xml = format!(
            "<toast activationType=\"foreground\" launch=\"agents\" scenario=\"reminder\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual>\
             <actions><action content=\"{}\" arguments=\"agents\" activationType=\"foreground\"/></actions></toast>",
            escape(title), escape(body), escape(action));
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        if !id.is_empty() {
            toast.SetTag(&tag(id))?;
            toast.SetGroup(&HSTRING::from(GROUP))?;
        }
        toast.Activated(&TypedEventHandler::<ToastNotification, windows::core::IInspectable>::new(move |_, _| {
            on_open();
            Ok(())
        }))?;
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?;
        notifier.Show(&toast)?;
        // Kept alive until it goes, so its click still reaches the handler.
        let _ = toast.cast::<windows::core::IInspectable>();
        KEEP.with(|k| {
            let mut k = k.borrow_mut();
            k.push(toast);
            if k.len() > 8 {
                k.remove(0);
            }
        });
        Ok(())
    }

    thread_local! {
        static KEEP: std::cell::RefCell<Vec<ToastNotification>> = const { std::cell::RefCell::new(Vec::new()) };
    }
}


#[cfg(test)]
mod state_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn client(machine: &str, state: &str) -> Value {
        json!({ "id": "c1", "name": "lab", "machine": machine, "state": state })
    }

    #[test]
    fn agent_work_is_recorded_light() {
        let m = record_agent_work();
        assert_eq!(m["type"], "record");
        assert_eq!(m["on"], true);
        assert_eq!(m["light"], true);
    }

    #[test]
    fn view_opens_only_machines_a_live_session_holds() {
        let clients = vec![client("lab054-1", "idle"), client("win-gpu-x", "stopped")];
        assert!(held_by_agent(&clients, "lab054-1"));
        assert!(held_by_agent(&clients, "LAB054-1"));
        assert!(!held_by_agent(&clients, "win-gpu-x"));
        assert!(!held_by_agent(&clients, "win-gpu"));
        assert!(!held_by_agent(&[], "lab054-1"));
        assert!(!held_by_agent(&[json!({ "id": "c2", "machine": null, "state": "working" })], "lab054-1"));
    }

    #[test]
    fn take_control_watches_working_and_idle_only() {
        assert!(holds(&client("m", "working")));
        assert!(holds(&client("m", "idle")));
        assert!(holds(&client("m", "waiting")));
        for s in ["control", "paused", "human", "stopped"] {
            assert!(!holds(&client("m", s)), "{s}");
        }
        assert!(!holds(&json!({ "machine": null, "state": "working" })));
    }

    #[test]
    fn dock_answers_only_the_request_it_shows() {
        *lock(&DOCKED) = Some(Docked { vm: "m".into(), request: json!({ "id": "r2", "kind": "network" }), shown: Instant::now() });
        assert!(docked_request("r2").is_ok());
        assert!(docked_request("r1").is_err());
        assert!(docked_request("").is_err());
        *lock(&DOCKED) = None;
        assert!(docked_request("r2").is_err());
    }

    #[test]
    fn a_copy_from_the_pc_is_answered_one_at_a_time_and_only_with_its_path() {
        let send = json!({ "id": "s", "kind": "send", "paths": ["C:\\Users\\a\\file.zip"], "files": 1, "bytes": 10 });
        assert!(!task_allowed(&send));
        assert!(send_shown(&send));
        assert!(!send_shown(&json!({ "kind": "send" })));
        assert!(!send_shown(&json!({ "kind": "send", "paths": [] })));
        assert!(!send_shown(&json!({ "kind": "send", "paths": ["  ", 3] })));
        assert!(task_allowed(&json!({ "kind": "network" })));
        assert!(send_shown(&json!({ "kind": "network" })));
    }

    #[test]
    fn a_delivery_shows_copying_then_its_result() {
        let o = |state: &str| json!({ "id": "o1", "machine": "m", "name": "report.md", "state": state, "error": if state == "failed" { json!("Disk full") } else { Value::Null } });
        assert_eq!(copy_notice(&o("copying")).unwrap()["state"], "copying");
        assert_eq!(copy_notice(&o("accepted")).unwrap()["name"], "report.md");
        assert_eq!(copy_notice(&o("failed")).unwrap()["error"], "Disk full");
        for s in ["pending", "refused", "expired", ""] {
            assert!(copy_notice(&o(s)).is_none(), "{s}");
        }
        assert_eq!(copy_step(Some("pending"), "accepted"), Some("result"));
        assert_eq!(copy_step(Some("pending"), "copying"), Some("copying"));
        assert_eq!(copy_step(Some("copying"), "copying"), None);
        assert_eq!(copy_step(Some("copying"), "failed"), Some("result"));
        assert_eq!(copy_step(None, "accepted"), None);
        assert_eq!(copy_step(Some("done"), "accepted"), None);
        assert_eq!(copy_step(Some("pending"), "refused"), None);
    }

    #[test]
    fn return_to_agent_names_the_machine() {
        assert_eq!(resume_args("c1", "lab054-1"), json!({ "Name": "lab054-1", "Connection": "c1" }));
        assert_eq!(resume_args("", "lab054-1"), json!({ "Name": "lab054-1" }));
    }
}
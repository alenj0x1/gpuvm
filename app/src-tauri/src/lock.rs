// The app's part of the machine lock: it tells the service when GpuVM quits (every vault locks), reports the person's
// input while a machine's viewer is on screen (so an open vault isn't locked as idle while it is used), sends the
// captures of a machine with a lock into its vault instead of the Pictures folder, and forgets what it kept of a
// machine once it is locked.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const STATE_FOR: Duration = Duration::from_secs(10);
const ACTIVITY_EVERY: Duration = Duration::from_secs(60);

pub fn lock_all_on_quit() {
    let Some(mut conn) = crate::backend::connect_existing() else { return };
    if conn.send(&json!({ "id": "quit-lock", "cmd": "Lock-GpuVM", "args": { "All": true } })).is_ok() {
        conn.detach();
    }
}

static STATES: Mutex<Option<HashMap<String, (Instant, bool)>>> = Mutex::new(None);

/// Whether the machine has a lock (open or not), asked of the service and kept a few seconds.
pub fn has_lock(vm: &str) -> bool {
    let key = vm.to_lowercase();
    if let Some((at, v)) = STATES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key).copied()) {
        if at.elapsed() < STATE_FOR {
            return v;
        }
    }
    let answer = crate::backend::connect_existing()
        .and_then(|mut c| c.call(&json!({ "id": "lock-state", "cmd": "Get-GpuVMLockStatus", "args": { "Name": vm } }), |_| {}).ok())
        .map(|r| r["data"][0]["machines"][0]["state"].as_str().is_some_and(|s| s != "plain"));
    // When the service can't say, the capture is treated as one of a locked machine: it never lands outside a vault.
    let v = answer.unwrap_or(!cfg!(debug_assertions));
    STATES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key, (Instant::now(), v));
    v
}

/// Hands a viewer capture to the service, which moves it into the machine's vault (or deletes it if the vault is
/// closed). Returns what the service kept.
pub fn save_capture(vm: &str, source: &std::path::Path) -> Result<Value, String> {
    let mut conn = crate::backend::connect_existing().ok_or("The GpuVM service isn't running.")?;
    let reply = conn.call(&json!({ "id": "lock-capture", "cmd": "Save-GpuVMCapture", "args": { "Name": vm, "Source": source.to_string_lossy() } }), |_| {})?;
    if reply["ok"] != true {
        return Err(reply["error"].as_str().unwrap_or("The capture couldn't be kept.").to_string());
    }
    Ok(reply["data"][0].clone())
}

fn since_last_input() -> Duration {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: a local struct with its size set, as GetLastInputInfo asks.
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return Duration::MAX;
    }
    // SAFETY: a call without arguments.
    let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() };
    Duration::from_millis(now.wrapping_sub(info.dwTime) as u64)
}

/// Every minute: a machine with a lock whose viewer is on screen while the person uses the PC is in use.
pub fn start_activity() {
    std::thread::spawn(|| loop {
        std::thread::sleep(ACTIVITY_EVERY);
        if since_last_input() > ACTIVITY_EVERY + Duration::from_secs(30) {
            continue;
        }
        let shown: Vec<String> = crate::viewer::viewer_list().iter()
            .filter(|v| v["visible"] == true)
            .filter_map(|v| v["vm"].as_str().map(str::to_string))
            .collect();
        for vm in shown.into_iter().filter(|vm| has_lock(vm)) {
            if let Some(mut conn) = crate::backend::connect_existing() {
                let _ = conn.call(&json!({ "id": "lock-activity", "cmd": "Set-GpuVMLockActivity", "args": { "Name": vm } }), |_| {});
            }
        }
    });
}

// The lock commands the page sends itself; enabling and removing a lock go through `job` (they can take minutes).
const PAGE_CMDS: &[&str] = &[
    "Get-GpuVMLockStatus", "Set-GpuVMLockSettings", "Unlock-GpuVM", "Lock-GpuVM", "Set-GpuVMLockPassword",
    "Start-GpuVMWipeFreeSpace", "Get-GpuVMWipeFreeSpace", "Stop-GpuVMWipeFreeSpace", "Get-GpuVMCapture", "Export-GpuVMCapture",
];
// A person's own mistakes, not the app's: they aren't written to the error log.
const ANSWERS: &[&str] = &["wrong_password", "wrong_recovery_key", "bad_recovery_key", "bad_password", "throttled", "running", "busy", "exists"];

/// Runs a lock command on its own connection (an unlock must not hold up the machine list) and hands back the whole
/// answer, its error code and wait included, for the page to show.
#[tauri::command]
pub async fn lock_ps(webview: tauri::WebviewWindow, cmd: String, args: Option<Value>) -> Result<Value, String> {
    if webview.label() != "main" || !PAGE_CMDS.contains(&cmd.as_str()) {
        return Err("This window can't do that.".into());
    }
    let request = json!({ "id": format!("lock-{}", cmd), "cmd": cmd, "args": args.unwrap_or(json!({})) });
    let reply = tauri::async_runtime::spawn_blocking(move || crate::backend::connect()?.call(&request, |_| {}))
        .await
        .map_err(|e| e.to_string())??;
    let code = reply["code"].as_str().unwrap_or("");
    if reply["ok"] != true && !ANSWERS.contains(&code) {
        crate::diag::log_error(&cmd, reply["error"].as_str().unwrap_or("Unknown error"));
    }
    Ok(json!({ "ok": reply["ok"] == true, "data": reply["data"], "error": reply["error"], "code": reply["code"], "waitMs": reply["waitMs"] }))
}

fn recovery_key_ok(key: &str) -> bool {
    key.chars().all(|c| c.is_ascii_digit() || c == '-') && key.chars().filter(char::is_ascii_digit).count() == 48
}

/// Writes a recovery key the person just saw to the text file they chose in the save dialog.
#[tauri::command]
pub fn lock_save_key(webview: tauri::WebviewWindow, path: String, name: String, key: String) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("This window can't do that.".into());
    }
    let target = std::path::Path::new(&path);
    let txt = target.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt"));
    if !txt || !target.is_absolute() || !recovery_key_ok(&key) || name.len() > 64 || name.chars().any(|c| c.is_control()) {
        return Err("That file can't be written.".into());
    }
    let text = format!("GpuVM\r\n{name}\r\n\r\n{key}\r\n");
    std::fs::write(target, text).map_err(|e| format!("The recovery key couldn't be saved: {e}"))
}

/// The app forgets a machine that was just locked: its viewer state, its last capture and the agents' recordings of
/// it (they are in its vault).
#[tauri::command]
pub fn forget_locked_machine(vm: String) {
    STATES.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|m| m.remove(&vm.to_lowercase()));
    crate::viewer::forget_state(&vm);
    crate::capture::forget(&vm);
    crate::agent::forget_recordings(&vm);
}

//! An elevated window drops our input silently; a csrss hard-error box leaves no foreground window and blocks all input.
use crate::token::*;
use crate::util::wstr;
use crate::win::{each_window, object_name, own_session, session_information, text_of, Owned, WtsMemory};
use serde_json::{json, Value};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// OpenInputDesktop fails (error 5) on the secure desktop: UAC prompt, Ctrl+Alt+Del screen.
pub fn desktop_state() -> &'static str {
    // SAFETY: plain values; the desktop it opens is closed below.
    if let Ok(h) = unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(0x0001)) } {
        let name = object_name(HANDLE(h.0));
        // SAFETY: the desktop just opened, closed once; no thread was moved to it.
        let _ = unsafe { CloseDesktop(h) };
        if name.is_some_and(|n| n.eq_ignore_ascii_case("Default")) {
            return "default";
        }
    }
    if session_locked() {
        "locked"
    } else {
        "secure"
    }
}

fn session_locked() -> bool {
    let Some((info, bytes)) = session_information(WTS_CURRENT_SESSION, WTSSessionInfoEx) else { return false };
    if bytes < std::mem::size_of::<WTSINFOEXW>() {
        return false;
    }
    // SAFETY: WTSSessionInfoEx answers a WTSINFOEXW, all of it there (checked above), in a block Windows aligns for any
    // structure and `info` keeps.
    let info = unsafe { &*info.as_ptr().cast::<WTSINFOEXW>() };
    // SAFETY: level 1 says that this is the member Windows wrote.
    info.Level == 1 && unsafe { info.Data.WTSInfoExLevel1 }.SessionFlags == WTS_SESSIONSTATE_LOCK as i32
}

/// This session's processes by name, as the terminal server lists them.
fn session_processes(session: u32) -> Option<Vec<(u32, String)>> {
    let mut list: *mut WTS_PROCESS_INFOW = std::ptr::null_mut();
    let mut n = 0u32;
    // SAFETY: both places it writes to outlive the call.
    unsafe { WTSEnumerateProcessesW(Some(WTS_CURRENT_SERVER_HANDLE), 0, 1, &mut list, &mut n) }.ok()?;
    if list.is_null() {
        return Some(Vec::new());
    }
    // SAFETY: a successful call leaves one block, names included, for this caller to free with WTSFreeMemory.
    let _freed = unsafe { WtsMemory::own(list.cast()) };
    // SAFETY: the block starts with `n` of these structures and lives until `_freed` is dropped.
    let list = unsafe { std::slice::from_raw_parts(list, n as usize) };
    // SAFETY: each name is null or NUL-terminated, in the same block.
    Some(list.iter().filter(|p| p.SessionId == session).filter_map(|p| Some((p.ProcessId, unsafe { text_of(p.pProcessName) }?))).collect())
}

/// Every process by name.
fn all_processes() -> Vec<(u32, String)> {
    let mut v = Vec::new();
    // SAFETY: plain values; the snapshot is owned from here on.
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map(|h| Owned::own(h)) }) else { return v };
    let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    // SAFETY: an open snapshot and a structure that says its size.
    let mut ok = unsafe { Process32FirstW(snap.raw(), &mut e) }.is_ok();
    while ok {
        v.push((e.th32ProcessID, wstr(&e.szExeFile)));
        // SAFETY: the same.
        ok = unsafe { Process32NextW(snap.raw(), &mut e) }.is_ok();
    }
    v
}

/// A standard user can't open csrss (protected), so it can't be filtered by opening the process.
fn csrss_pids() -> &'static Vec<u32> {
    static P: OnceLock<Vec<u32>> = OnceLock::new();
    P.get_or_init(|| {
        // the terminal server's list carries the session id without opening csrss: this session's only; Toolhelp by name as a fallback
        let list = session_processes(own_session()).unwrap_or_else(all_processes);
        list.into_iter().filter(|(_, name)| name.eq_ignore_ascii_case("csrss.exe")).map(|(pid, _)| pid).collect()
    })
}

pub fn window_text(h: HWND) -> String {
    let mut t = [0u16; 256];
    // SAFETY: a buffer passed with its length; a window that is gone has no text.
    let n = unsafe { GetWindowTextW(h, &mut t) };
    String::from_utf16_lossy(&t[..n.max(0) as usize])
}

pub fn window_class(h: HWND) -> String {
    let mut t = [0u16; 128];
    // SAFETY: a buffer passed with its length; a window that is gone has no class.
    let n = unsafe { GetClassNameW(h, &mut t) };
    String::from_utf16_lossy(&t[..n.max(0) as usize])
}

pub fn window_pid(h: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: writes one number, which outlives the call; a window that is gone leaves it at zero.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

pub fn window_visible(h: HWND) -> bool {
    // SAFETY: a plain value; a window that is gone isn't visible.
    unsafe { IsWindowVisible(h) }.as_bool()
}

fn window_rect(h: HWND) -> Option<RECT> {
    let mut rc = RECT::default();
    // SAFETY: writes one structure, which outlives the call; a window that is gone is refused.
    unsafe { GetWindowRect(h, &mut rc) }.ok()?;
    Some(rc)
}

pub fn foreground_window() -> HWND {
    // SAFETY: no arguments.
    unsafe { GetForegroundWindow() }
}

pub fn error_boxes() -> Vec<(isize, String)> {
    let pids = csrss_pids();
    let mut out = Vec::new();
    if !pids.is_empty() {
        each_window(|h| {
            if window_visible(h) && pids.contains(&window_pid(h)) {
                out.push((h.0 as isize, window_text(h)));
            }
        });
    }
    out
}

pub fn own_integrity() -> u32 {
    static IL: OnceLock<u32> = OnceLock::new();
    *IL.get_or_init(|| token_integrity(&self_token()).unwrap_or(IL_MEDIUM))
}

pub struct Fg {
    pub hwnd: HWND,
    pub title: String,
    pub process: String,
    pub integrity: Option<u32>,
    pub blocked: Option<&'static str>,
}

pub fn window_block(h: HWND) -> (Option<&'static str>, ProcInfo) {
    let info = process_info(window_pid(h));
    let b = match info.integrity {
        // a UIAccess process (osk.exe...) can drive elevated windows: input to it would reach them
        Some(il) if il <= own_integrity() && !info.uiaccess => None,
        _ => Some("blocked_elevated"),
    };
    (b, info)
}

/// Right after a window closes there briefly is no foreground window.
pub fn foreground(wait: Duration) -> Fg {
    let desk = desktop_state();
    let mut hwnd = foreground_window();
    let t = Instant::now();
    while hwnd.0.is_null() && t.elapsed() < wait {
        std::thread::sleep(Duration::from_millis(20));
        hwnd = foreground_window();
    }
    if desk != "default" {
        return Fg { hwnd, title: String::new(), process: String::new(), integrity: None, blocked: Some("secure_desktop") };
    }
    if hwnd.0.is_null() {
        return Fg { hwnd, title: String::new(), process: String::new(), integrity: None, blocked: Some("no_foreground") };
    }
    let (blocked, info) = window_block(hwnd);
    // a csrss box in front counts as blocked too: input to it hung the session
    let blocked = blocked.or_else(|| csrss_pids().contains(&window_pid(hwnd)).then_some("no_foreground"));
    Fg { hwnd, title: window_text(hwnd), process: info.image, integrity: info.integrity, blocked }
}

pub fn fg_json(f: &Fg) -> Value {
    json!({
        "title": f.title, "process": f.process,
        "integrity": f.integrity.map(il_name).unwrap_or("unknown"),
        "blocked": f.blocked.is_some(), "reason": f.blocked,
    })
}

pub fn block_message(code: &str, f: &Fg) -> String {
    match code {
        "secure_desktop" => "a secure desktop (UAC prompt, lock or sign-in screen) has the input: only the person can act there".into(),
        "blocked_elevated" if !f.hwnd.0.is_null() && csrss_pids().contains(&window_pid(f.hwnd)) => {
            let where_ = if window_on_screen(f.hwnd) { "" } else { " outside the visible screen (the agent's screenshot doesn't show it)" };
            format!("a system error box '{}' is open{where_}: only the person can close it; ask the person", f.title)
        }
        "blocked_elevated" => format!("the window '{}' ({}) runs elevated: the agent can't act on it; ask the person", f.title, f.process),
        _ => {
            let boxes = error_boxes();
            match boxes.first() {
                Some((_, t)) => format!("a system error box '{t}' blocks input: ask the person to close it"),
                None => "there is no foreground window".into(),
            }
        }
    }
}

pub fn window_on_screen(h: HWND) -> bool {
    let Some(rc) = window_rect(h) else { return false };
    match crate::capture::output_rect() {
        Some(s) => rc.right > s.left && rc.left < s.right && rc.bottom > s.top && rc.top < s.bottom,
        None => true,
    }
}

pub fn screen_state() -> Value {
    let desk = desktop_state();
    let f = foreground(Duration::from_millis(0));
    let all = error_boxes();
    let boxes: Vec<String> = all.iter().map(|(_, t)| t.clone()).collect();
    // a box csrss places by an old layout can be off-screen
    let origin = crate::capture::output_rect().map(|r| (r.left, r.top)).unwrap_or((0, 0));
    let rects: Vec<Value> = all
        .iter()
        .map(|(h, t)| {
            let rc = window_rect(HWND(*h as _)).unwrap_or_default();
            json!({"title": t, "bbox": [rc.left - origin.0, rc.top - origin.1, rc.right - rc.left, rc.bottom - rc.top], "onScreen": window_on_screen(HWND(*h as _))})
        })
        .collect();
    let screen = crate::capture::output_rect().map(|r| json!({"w": r.right - r.left, "h": r.bottom - r.top}));
    json!({"desktop": desk, "foreground": fg_json(&f), "errorBoxes": boxes, "errorBoxRects": rects, "screen": screen})
}

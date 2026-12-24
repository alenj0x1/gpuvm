use crate::fault::Fault;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, LocalFree, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};
use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentProcess, OpenProcessToken, WaitForMultipleObjects, WaitForSingleObject};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const MAX_LINE: usize = 16 * 1024;
const PANEL_GAP: Duration = Duration::from_millis(250);
const FROM_VIEWER: &[&str] = &["hello", "stage", "stage-failed", "connected", "error", "app-running", "window", "first-frame", "stats", "panel", "home", "ended", "drag",
    "agent-resume",
    "capture", "capture-error", "recording",
    "input",
    "notice",
    "pointer-fence",
    "rumble"];
const TO_VIEWER: &[&str] = &["inset", "capture", "fullscreen", "stats", "quit", "focus", "screenshot", "record", "replay-save", "agent-watch", "agent-mouse"];

struct Pipe(HANDLE);
// SAFETY: a pipe handle can be used from any thread; reads and writes are overlapped, each with its own event.
unsafe impl Send for Pipe {}
unsafe impl Sync for Pipe {}
impl Drop for Pipe {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this value and closed once.
        unsafe { CloseHandle(self.0) };
    }
}

struct Viewer {
    pipe: Pipe,
    child: crate::lowbox::LowChild,
    sandbox: String,
    raise_until: Mutex<Option<Instant>>,
    write: Mutex<()>,
    hwnd: AtomicIsize,
    embed: bool,
    visible: std::sync::atomic::AtomicBool,
    revealed: std::sync::atomic::AtomicBool,
    first_frame: std::sync::atomic::AtomicBool,
    full_now: std::sync::atomic::AtomicBool,
    last_toggle: Mutex<Option<Instant>>,
    last_drag: Mutex<Option<Instant>>,
    full_screen: bool,
    replaced: std::sync::atomic::AtomicBool,
    // Set once the app is done with its end (the process gone, its state and listeners told).
    ended: std::sync::atomic::AtomicBool,
    // Where the PC's pointer stays while this window is in front (screen pixels: x, y, width, height).
    fence: Mutex<Option<[i32; 4]>>,
    // What the machine asks of the controllers' motors.
    rumble: Mutex<crate::gamepad::Motors>,
}

const TITLEBAR: f64 = 40.0;

fn content_rect(app: &AppHandle) -> Option<(isize, i32, i32, i32, i32)> {
    use tauri::Manager;
    let main = app.get_webview_window("main")?;
    if main.is_minimized().unwrap_or(false) {
        return None;
    }
    let hwnd = main.hwnd().ok()?.0 as isize;
    let pos = main.inner_position().ok()?;
    let size = main.inner_size().ok()?;
    let top = (TITLEBAR * main.scale_factor().unwrap_or(1.0)).round() as i32;
    let height = size.height as i32 - top;
    if size.width == 0 || height <= 0 {
        return None;
    }
    Some((hwnd, pos.x, pos.y + top, size.width as i32, height))
}

static FOLLOW: Mutex<Option<(i32, i32, i32, i32)>> = Mutex::new(None);
static FOLLOWING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn follow_main(app: &AppHandle) {
    let Some((_, x, y, w, h)) = content_rect(app) else { return };
    *FOLLOW.lock().unwrap_or_else(|e| e.into_inner()) = Some((x, y, w, h));
    if FOLLOWING.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| loop {
        let next = FOLLOW.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some((x, y, w, h)) = next else {
            FOLLOWING.store(false, Ordering::Release);
            if FOLLOW.lock().unwrap_or_else(|e| e.into_inner()).is_some() && !FOLLOWING.swap(true, Ordering::AcqRel) {
                continue;
            }
            return;
        };
        let list: Vec<Arc<Viewer>> = viewers().as_ref().map(|v| v.values().cloned().collect()).unwrap_or_default();
        for viewer in list.iter().filter(|v| v.embed) {
            send_raw(viewer, &json!({ "type": "place", "x": x, "y": y, "w": w, "h": h }));
        }
    });
}

/// An owner set through GWLP_HWNDPARENT doesn't keep the viewer above the app when the app comes forward: a picture in
/// the window is put back over it, with the pieces it owns over the picture.
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static GUARDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn raise_embedded(app: &AppHandle) {
    use tauri::Manager;
    let list: Vec<(String, Arc<Viewer>)> = viewers().as_ref().map(|v| v.iter().map(|(k, x)| (k.clone(), x.clone())).collect()).unwrap_or_default();
    let Some(main) = app.get_webview_window("main").and_then(|w| w.hwnd().ok()) else { return };
    MAIN_HWND.store(main.0 as isize, Ordering::Relaxed);
    for (vm, viewer) in list.into_iter().filter(|(_, v)| v.embed && v.visible.load(Ordering::Relaxed)) {
        let hwnd = viewer.hwnd.load(Ordering::Relaxed);
        if hwnd == 0 || !window_of(hwnd, viewer.child.pid) || viewer_full_screen(&vm) {
            continue;
        }
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindow, SetWindowPos, GW_HWNDPREV, HWND_TOP, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
        // SAFETY: a window of the viewer's own process (checked above) moved right above this app's main window; posted
        // to the viewer's thread (ASYNCWINDOWPOS), so a busy viewer never holds this one.
        unsafe {
            let above = GetWindow(main.0 as _, GW_HWNDPREV);
            // Already right above the main window: left there, under whatever the person brought over both.
            if above as isize != hwnd {
                let after = if above.is_null() { HWND_TOP } else { above };
                SetWindowPos(hwnd as _, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
            }
        }
        for label in [crate::status::LABEL, "agent-dock", "agent-live", crate::overlay::LABEL] {
            if let Some(w) = app.get_webview_window(label).filter(|w| w.is_visible().unwrap_or(false)) {
                crate::overlay::raise_over(&w, hwnd);
            }
        }
    }
}

/// A picture already on screen but covered by another program comes back in front, leaving that program the keyboard.
pub fn raise_picture(app: &AppHandle, vm: &str) {
    let Some(viewer) = viewers().as_ref().and_then(|v| v.get(vm).cloned()) else { return };
    let hwnd = viewer.hwnd.load(Ordering::Relaxed);
    if hwnd == 0 || !viewer.visible.load(Ordering::Relaxed) || !window_of(hwnd, viewer.child.pid) {
        return;
    }
    if viewer.embed && !viewer.full_now.load(Ordering::Relaxed) {
        crate::raise_main_quietly(app);
        let a = app.clone();
        let _ = app.run_on_main_thread(move || raise_embedded(&a));
        return;
    }
    raise_on_top(app, hwnd);
}

fn raise_on_top(app: &AppHandle, hwnd: isize) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        use tauri::Manager;
        raise_without_focus(hwnd, false);
        for label in [crate::status::LABEL, "agent-dock", "agent-live", crate::overlay::LABEL] {
            if let Some(w) = a.get_webview_window(label).filter(|w| w.is_visible().unwrap_or(false)) {
                crate::overlay::raise_over(&w, hwnd);
            }
        }
    });
}

// The viewer goes full screen after it is told to show itself, and can end up under GpuVM's window, which would stay
// over the picture: raised again while it settles.
fn keep_on_top(app: &AppHandle, viewer: &Viewer, hwnd: isize) {
    use tauri::Manager;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let Some(main) = app.get_webview_window("main").and_then(|w| w.hwnd().ok()).map(|h| h.0 as isize) else { return };
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
        if !viewer.visible.load(Ordering::Relaxed) || !window_of(hwnd, viewer.child.pid) {
            return;
        }
        // SAFETY: reads which window is in front.
        let chosen = unsafe { GetForegroundWindow() } as isize == main;
        if left_under(viewer.full_now.load(Ordering::Relaxed), below(hwnd, main), chosen) {
            raise_on_top(app, hwnd);
        }
    }
}

// A GpuVM window the person brought to the front stays there.
fn left_under(full: bool, below_main: bool, main_in_front: bool) -> bool {
    full && below_main && !main_in_front
}

// While a picture is inside the window, out of full screen: anything that brings the main window forward afterwards
// (a click on it, the app showing a page) covers the picture again, and the viewer can't come back by itself.
fn guard_embedded(app: AppHandle) {
    if GUARDING.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let main = MAIN_HWND.load(Ordering::Relaxed);
            let shown: Vec<isize> = viewers().as_ref().map(|v| v.values()
                .filter(|x| x.embed && x.visible.load(Ordering::Relaxed) && !x.full_now.load(Ordering::Relaxed))
                .map(|x| x.hwnd.load(Ordering::Relaxed)).filter(|h| *h != 0).collect()).unwrap_or_default();
            if shown.is_empty() {
                break;
            }
            if main != 0 && shown.iter().any(|h| below(*h, main)) {
                let a = app.clone();
                let _ = app.run_on_main_thread(move || raise_embedded(&a));
            }
        }
        GUARDING.store(false, Ordering::Release);
    });
}

fn below(hwnd: isize, other: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindow, GW_HWNDPREV};
    // SAFETY: reads the z-order only; a window that goes away ends the walk with null.
    unsafe {
        let mut h = GetWindow(hwnd as _, GW_HWNDPREV);
        for _ in 0..1024 {
            if h.is_null() {
                return false;
            }
            if h as isize == other {
                return true;
            }
            h = GetWindow(h, GW_HWNDPREV);
        }
    }
    false
}

fn window_of(hwnd: isize, pid: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};
    if hwnd == 0 {
        return false;
    }
    let mut owner = 0u32;
    // SAFETY: plain queries on a window handle; a stale or foreign handle only makes them fail or differ.
    unsafe { IsWindow(hwnd as _) != 0 && GetWindowThreadProcessId(hwnd as _, &mut owner) != 0 && owner == pid }
}

fn bring_forward(hwnd: isize, pid: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    if !window_of(hwnd, pid) {
        return;
    }
    raise_without_focus(hwnd, false);
    if may_take_keyboard(pid) {
        // SAFETY: a window of the viewer's own process, checked just above.
        unsafe { SetForegroundWindow(hwnd as _) };
    }
}

// The picture gets the keyboard only from GpuVM or from itself: an agent opening it while the person types in another
// program brings it in front and leaves them the keyboard.
fn keyboard_to_picture(front: u32, own: u32, viewer: u32) -> bool {
    front == 0 || front == own || front == viewer
}

// The viewer raises and activates its window on show, reveal and focus; with "activate": false it shows it without
// taking the keyboard and leaves the placing to the app.
fn keyboard_flag(mut msg: Value, keyboard: bool) -> Value {
    if !keyboard && matches!(msg["type"].as_str(), Some("show" | "reveal" | "focus")) {
        msg["activate"] = json!(false);
    }
    msg
}

#[derive(Debug, PartialEq)]
enum Placement {
    // Inside GpuVM's window: GpuVM's main window comes in front of the person's program, the picture right above it,
    // the overlays above the picture.
    AboveMain,
    // Full screen, or a window of its own: the picture on top, the overlays above it.
    OnTop,
}

// Told not to take the keyboard, the viewer doesn't raise its window either: the app places it, without activating it.
fn placement(keyboard: bool, embed: bool, full: bool) -> Option<Placement> {
    match (keyboard, embed && !full) {
        (true, _) => None,
        (false, true) => Some(Placement::AboveMain),
        (false, false) => Some(Placement::OnTop),
    }
}

// The viewer shows its window a moment after the message: placed once it is visible.
fn place_shown(app: &AppHandle, viewer: &Arc<Viewer>, keyboard: bool, full_soon: bool) {
    if keyboard {
        return;
    }
    let (app, viewer) = (app.clone(), viewer.clone());
    std::thread::spawn(move || {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        let until = Instant::now() + Duration::from_millis(1500);
        let hwnd = loop {
            let h = viewer.hwnd.load(Ordering::Relaxed);
            // SAFETY: reads whether a window of the viewer's own process (checked first) is shown.
            if window_of(h, viewer.child.pid) && unsafe { IsWindowVisible(h as _) } != 0 {
                break h;
            }
            if Instant::now() >= until || !viewer.visible.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let full = full_soon || viewer.full_now.load(Ordering::Relaxed);
        match placement(false, viewer.embed, full) {
            Some(Placement::AboveMain) => {
                crate::raise_main_quietly(&app);
                let a = app.clone();
                let _ = app.run_on_main_thread(move || raise_embedded(&a));
                guard_embedded(app);
            }
            Some(Placement::OnTop) => {
                raise_on_top(&app, hwnd);
                keep_on_top(&app, &viewer, hwnd);
            }
            None => {}
        }
    });
}

fn for_picture(msg: Value, viewer_pid: u32) -> Value {
    keyboard_flag(msg, may_take_keyboard(viewer_pid))
}

fn may_take_keyboard(viewer_pid: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut front = 0u32;
    // SAFETY: reads which process owns the foreground window; none leaves the id at 0.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut front) };
    keyboard_to_picture(front, std::process::id(), viewer_pid)
}

// HWND_TOP is ignored for a program that isn't in front; the topmost round trip isn't.
pub(crate) fn raise_without_focus(hwnd: isize, restore: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOWNA, SW_SHOWNOACTIVATE};
    // SAFETY: plain Win32 calls on a window handle this app holds.
    unsafe {
        if restore {
            ShowWindow(hwnd as _, if IsIconic(hwnd as _) != 0 { SW_SHOWNOACTIVATE } else { SW_SHOWNA });
        }
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let topmost = windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd as _, windows_sys::Win32::UI::WindowsAndMessaging::GWL_EXSTYLE) as u32 & windows_sys::Win32::UI::WindowsAndMessaging::WS_EX_TOPMOST != 0;
        SetWindowPos(hwnd as _, HWND_TOPMOST, 0, 0, 0, 0, flags);
        if !topmost {
            SetWindowPos(hwnd as _, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
        }
    }
}

// At Low integrity its own request to go there can be ignored, so the app places it.
fn keep_below_app(app: &AppHandle, viewer: &Viewer) {
    use tauri::Manager;
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE};
    if !viewer.embed || viewer.visible.load(Ordering::Relaxed) {
        return;
    }
    let hwnd = viewer.hwnd.load(Ordering::Relaxed);
    let Some(main) = app.get_webview_window("main").and_then(|w| w.hwnd().ok()) else { return };
    if hwnd == 0 || !window_of(hwnd, viewer.child.pid) {
        return;
    }
    // SAFETY: a window of the viewer's own process (checked above) placed after this app's main window.
    unsafe {
        if IsWindowVisible(hwnd as _) != 0 {
            SetWindowPos(hwnd as _, main.0 as _, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
        }
    }
}

fn allow_foreground(pid: u32) {
    #[link(name = "user32")]
    extern "system" {
        fn AllowSetForegroundWindow(pid: u32) -> i32;
    }
    if !may_take_keyboard(pid) {
        return;
    }
    // SAFETY: plain Win32 call with a process id.
    unsafe { AllowSetForegroundWindow(pid) };
}

static WAITERS: Mutex<Option<HashMap<String, std::sync::mpsc::Sender<Value>>>> = Mutex::new(None);

static VIEWERS: Mutex<Option<HashMap<String, Arc<Viewer>>>> = Mutex::new(None);

// The second screen's window of a machine with two screens, apart from VIEWERS: GpuVM's panel, agents, captures and
// status only ever deal with the main window.
static SECONDS: Mutex<Option<HashMap<String, Arc<Viewer>>>> = Mutex::new(None);

// What the second screen's window needs, kept from the open until the main window shows its first picture.
type SecondLaunch = (Value, String, PathBuf, Vec<u8>);
static PENDING_SECOND: Mutex<Option<HashMap<String, SecondLaunch>>> = Mutex::new(None);

fn seconds() -> std::sync::MutexGuard<'static, Option<HashMap<String, Arc<Viewer>>>> {
    SECONDS.lock().unwrap_or_else(|e| e.into_inner())
}

fn to_second(vm: &str, msg: &Value) {
    let Some(viewer) = seconds().as_ref().and_then(|v| v.get(vm).cloned()) else { return };
    let msg = &for_picture(msg.clone(), viewer.child.pid);
    if msg["type"] == "quit" {
        viewer.replaced.store(true, Ordering::Relaxed);
    }
    send_raw(&viewer, msg);
    if msg["type"] == "quit" {
        let vm = vm.to_string();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(5));
            if viewer.child.running() {
                eprintln!("viewer {vm}: the second screen didn't quit; ended");
                viewer.child.kill();
            }
        });
    }
}

// The port in the second screen's address ("stream", "ip:port", ...).
fn second_port(arguments: &[String]) -> Option<u16> {
    arguments.get(1)?.rsplit_once(':')?.1.parse().ok()
}

// The viewer's saved hosts with every saved port (HTTP) on the second screen's Sunshine.
fn second_ini(ini: &str, port: u16) -> String {
    ini.lines()
        .map(|l| match l.split_once('=') {
            Some((k, v)) if k.ends_with("port") && v.parse::<u16>().is_ok_and(|p| p != 0) => format!("{k}={port}"),
            _ => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\r\n")
}

#[cfg(test)]
mod second_screen_tests {
    #[test]
    fn the_second_screen_viewer_only_knows_its_port() {
        let ini = "[hosts]\r\n1\\localport=0\r\n1\\manualaddress=172.29.0.2\r\n1\\manualport=47989\r\nsize=1";
        let out = super::second_ini(ini, 48089);
        assert!(out.contains("1\\manualport=48089") && out.contains("1\\localport=0") && out.contains("size=1"), "{out}");
        assert_eq!(super::second_port(&["stream".into(), "172.29.0.2:48089".into()]), Some(48089));
    }
}

// The second screen's window, on the PC's other monitor, once the main one shows the picture. Its own copy of the
// viewer's saved hosts (the paired machine), so the two never write the same file.
fn open_second(app: &AppHandle, vm: &str, launch: &Value, sandbox: &str, exe: &std::path::Path, identity: &[u8]) -> Result<(), String> {
    let mut arguments: Vec<String> = launch["arguments"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
    if arguments.first().map(String::as_str) != Some("stream") {
        return Err("The module didn't say how to open the second screen.".into());
    }
    arguments = arguments.into_iter().map(|a| if a.len() >= 2 && a.starts_with('"') && a.ends_with('"') { a[1..a.len() - 1].to_string() } else { a }).collect();
    let monitor = &launch["monitor"];
    let (Some(x), Some(y), Some(w), Some(h)) = (monitor["x"].as_i64(), monitor["y"].as_i64(), monitor["width"].as_i64(), monitor["height"].as_i64()) else {
        return Err("The module didn't say where the second screen goes.".into());
    };
    arguments.extend(["--gpuvm-display".into(), format!("{},{}", x + w / 2, y + h / 2)]);
    let main = crate::lowbox::viewer_data(sandbox).ok_or("The viewer's sandbox for this machine isn't ready.")?;
    let data = main.join("Screen2");
    std::fs::create_dir_all(data.join("GpuVM")).map_err(|e| format!("Couldn't prepare the second screen's folder: {e}"))?;
    // The copy points at the second screen's Sunshine only: a saved main port polled first would stream the main screen.
    let ini = std::fs::read_to_string(main.join("GpuVM").join("Viewer.ini")).map_err(|e| format!("Couldn't read the viewer's paired machine: {e}"))?;
    let port = second_port(&arguments).ok_or("The module didn't say the second screen's port.")?;
    std::fs::write(data.join("GpuVM").join("Viewer.ini"), second_ini(&ini, port)).map_err(|e| format!("Couldn't copy the viewer's paired machine: {e}"))?;
    if let Some(old) = seconds().as_mut().and_then(|v| v.remove(vm)) {
        old.replaced.store(true, Ordering::Relaxed);
        old.child.kill();
    }
    open_window(app.clone(), vm.to_string(), sandbox, exe.to_path_buf(), arguments, false, true, identity, Some(&data)).map(|_| ())
}

fn viewers() -> std::sync::MutexGuard<'static, Option<HashMap<String, Arc<Viewer>>>> {
    VIEWERS.lock().unwrap_or_else(|e| e.into_inner())
}

static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();
static PICTURE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static MAIN_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static MAIN_WAKE: (Mutex<bool>, std::sync::Condvar) = (Mutex::new(false), std::sync::Condvar::new());

// The VMs share this PC's GPU: animations behind the stream, or in a window nobody can see, slow the stream.
fn announce_cover() {
    // One at a time: two callers reading and announcing out of order would leave the last word stale.
    static ANNOUNCING: Mutex<()> = Mutex::new(());
    static LAST: Mutex<(bool, bool)> = Mutex::new((false, false));
    let _turn = ANNOUNCING.lock().unwrap_or_else(|e| e.into_inner());
    // A background viewer counts as visible from its start until its first frame hides it: it never shows a picture.
    let shown: Vec<String> = viewers().as_ref().map(|v| v.iter().filter(|(_, x)| x.visible.load(Ordering::Relaxed)).map(|(name, _)| name.clone()).collect()).unwrap_or_default();
    let picture = shown.iter().any(|name| !background(name));
    let hidden = MAIN_HIDDEN.load(Ordering::Relaxed);
    PICTURE.store(picture, Ordering::Relaxed);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != (picture, hidden) {
        *last = (picture, hidden);
        eprintln!("cover: picture on screen {picture} (viewers marked visible {shown:?}), main window hidden {hidden}");
        if let Some(app) = APP.get() {
            let _ = app.emit("viewer-cover", cover_state());
        }
    }
}

// Apart, because the page knows when the main window has the focus, and a window in front is never hidden.
fn cover_state() -> Value {
    json!({ "picture": PICTURE.load(Ordering::Relaxed), "hidden": MAIN_HIDDEN.load(Ordering::Relaxed) })
}

#[tauri::command]
pub fn viewer_covered() -> Value {
    cover_state()
}

/// The main window minimized, hidden, on another virtual desktop or almost wholly under other programs' windows also
/// counts as covered. Rechecked when a window comes forward, moves or is minimized or restored, and every second.
pub fn watch_main(app: &AppHandle) {
    use tauri::Manager;
    use windows_sys::Win32::UI::WindowsAndMessaging::{EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, WINEVENT_OUTOFCONTEXT};
    // Declared here: windows-sys's Accessibility feature would rebuild every crate that shares windows-sys.
    #[link(name = "user32")]
    extern "system" {
        fn SetWinEventHook(min: u32, max: u32, module: *mut std::ffi::c_void, callback: Option<WinEventProc>, pid: u32, tid: u32, flags: u32) -> *mut std::ffi::c_void;
    }
    let _ = APP.set(app.clone());
    let Some(main) = app.get_webview_window("main").and_then(|w| w.hwnd().ok()).map(|h| h.0 as isize) else { return };
    // SAFETY: an out-of-context hook owned by this thread, the main thread, which pumps messages for the app's
    // lifetime; the callback only wakes the watcher. Narrow ranges: every click elsewhere starts a capture event.
    for (min, max) in [(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND), (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND), (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND)] {
        unsafe { SetWinEventHook(min, max, std::ptr::null_mut(), Some(on_window_change), 0, 0, WINEVENT_OUTOFCONTEXT) };
    }
    std::thread::spawn(move || {
        let mut soon = false;
        loop {
            let why = main_hidden(main);
            if MAIN_HIDDEN.swap(why.is_some(), Ordering::AcqRel) != why.is_some() {
                eprintln!("cover: main window {}", why.as_deref().unwrap_or("visible"));
                announce_cover();
            }
            // Once more shortly after a change: a window that is still animating hasn't settled yet.
            let wait = if soon { Duration::from_millis(250) } else { Duration::from_secs(1) };
            let (lock, wake) = &MAIN_WAKE;
            let woke = lock.lock().unwrap_or_else(|e| e.into_inner());
            let (mut woke, timeout) = wake.wait_timeout_while(woke, wait, |w| !*w).unwrap_or_else(|e| e.into_inner());
            soon = !timeout.timed_out();
            *woke = false;
        }
    });
}

/// Called when the main window gets the focus: a window in front is visible, whatever the watcher last saw.
pub fn main_focused() {
    if MAIN_HIDDEN.swap(false, Ordering::AcqRel) {
        std::thread::spawn(|| {
            eprintln!("cover: main window focused");
            announce_cover();
        });
    }
    main_changed();
}

pub fn main_changed() {
    let (lock, wake) = &MAIN_WAKE;
    *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
    wake.notify_one();
}

type WinEventProc = unsafe extern "system" fn(*mut std::ffi::c_void, u32, windows_sys::Win32::Foundation::HWND, i32, i32, u32, u32);

unsafe extern "system" fn on_window_change(_: *mut std::ffi::c_void, _: u32, _: windows_sys::Win32::Foundation::HWND, _: i32, _: i32, _: u32, _: u32) {
    main_changed();
}

// Why nobody can see the main window, or None when it can be seen.
fn main_hidden(main: isize) -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, IsWindow, IsWindowVisible, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT};
    // SAFETY: read-only Win32 calls on this app's own main window.
    unsafe {
        if IsWindow(main as _) == 0 || IsWindowVisible(main as _) == 0 {
            return Some("hidden".into());
        }
        if IsIconic(main as _) != 0 {
            return Some("minimized".into());
        }
        if cloaked(main) {
            return Some("cloaked".into());
        }
        if GetForegroundWindow() as isize == main {
            return None;
        }
    }
    let area = window_rect(main)?;
    // Only opaque, ordinary windows: a see-through overlay (layered, click-through or composited) hides nothing.
    let mut over = Vec::new();
    let mut owners = Vec::new();
    walk_above(main, |ex, pid, r| {
        if ex & (WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP) == 0 && pid != std::process::id() {
            over.push(*r);
            if !owners.contains(&pid) {
                owners.push(pid);
            }
        }
        false
    });
    let hidden = covered_fraction(&area, &over);
    (hidden >= 0.95).then(|| format!("under other windows ({:.0} %, processes {owners:?})", hidden * 100.0))
}

// How much of `area` the rectangles hide, from a 32 by 32 grid of points.
fn covered_fraction(area: &windows_sys::Win32::Foundation::RECT, over: &[windows_sys::Win32::Foundation::RECT]) -> f64 {
    const N: i32 = 32;
    let (w, h) = (area.right - area.left, area.bottom - area.top);
    if w <= 0 || h <= 0 {
        return 1.0;
    }
    let mut hidden = 0;
    for i in 0..N {
        for j in 0..N {
            let x = area.left + (2 * i + 1) * w / (2 * N);
            let y = area.top + (2 * j + 1) * h / (2 * N);
            if over.iter().any(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom) {
                hidden += 1;
            }
        }
    }
    hidden as f64 / (N * N) as f64
}

fn window_rect(hwnd: isize) -> Option<windows_sys::Win32::Foundation::RECT> {
    let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: read-only Win32 call; the rectangle is local.
    (unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd as _, &mut r) } != 0).then_some(r)
}

// Suspended Store apps and windows on other virtual desktops are "visible" but cloaked: nothing of them is on screen.
fn cloaked(hwnd: isize) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: read-only DWM query into a local.
    unsafe { windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute(hwnd as _, windows_sys::Win32::Graphics::Dwm::DWMWA_CLOAKED as u32, (&mut cloaked as *mut u32).cast(), 4) };
    cloaked != 0
}

// The visible, uncloaked windows above `main` in the z-order, nearest first, with their extended style, process and
// rectangle, until `found` says so.
fn walk_above(main: isize, mut found: impl FnMut(u32, u32, &windows_sys::Win32::Foundation::RECT) -> bool) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindow, GetWindowLongPtrW, GetWindowThreadProcessId, IsWindowVisible, GWL_EXSTYLE, GW_HWNDPREV};
    // SAFETY: read-only Win32 calls on window handles.
    unsafe {
        let mut h = GetWindow(main as _, GW_HWNDPREV);
        let mut steps = 0;
        while !h.is_null() && steps < 500 {
            steps += 1;
            if IsWindowVisible(h) != 0 && !cloaked(h as isize) {
                if let Some(r) = window_rect(h as isize) {
                    let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(h, &mut pid);
                    if found(ex, pid, &r) {
                        return true;
                    }
                }
            }
            h = GetWindow(h, GW_HWNDPREV);
        }
    }
    false
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn random_hex(bytes: usize) -> Result<String, String> {
    let mut buffer = vec![0u8; bytes];
    // SAFETY: the buffer is valid for its length; the system RNG needs no algorithm handle.
    let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), buffer.as_mut_ptr(), buffer.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status != 0 {
        return Err("Couldn't create a key for the viewer.".into());
    }
    Ok(buffer.iter().map(|b| format!("{b:02x}")).collect())
}

fn current_user_sid() -> Result<String, String> {
    // SAFETY: standard token query; buffers are sized from the first call and freed below.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err("Couldn't read the current user.".into());
        }
        let mut size = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut size);
        let mut buffer = vec![0u8; size as usize];
        let ok = GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), size, &mut size);
        CloseHandle(token);
        if ok == 0 {
            return Err("Couldn't read the current user.".into());
        }
        let user = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut text: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return Err("Couldn't read the current user.".into());
        }
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Ok(sid)
    }
}

pub fn viewer_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let installed = exe.parent()?.join("gpuvm").join("viewer").join("GpuVMViewer.exe");
    if installed.is_file() {
        return Some(installed);
    }
    #[cfg(debug_assertions)]
    {
        let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(r"..\..\viewer\GpuVMViewer.exe");
        if dev.is_file() {
            return Some(dev);
        }
    }
    None
}

fn overlapped_io(pipe: HANDLE, write: Option<&[u8]>, read: Option<&mut [u8]>, timeout: Option<Duration>) -> Result<usize, ()> {
    // SAFETY: the OVERLAPPED, its event and the buffer live until the operation completes or is cancelled and waited for.
    unsafe {
        let event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        if event.is_null() {
            return Err(());
        }
        let mut ov: OVERLAPPED = std::mem::zeroed();
        ov.hEvent = event;
        let started = match (write, read) {
            (Some(data), _) => WriteFile(pipe, data.as_ptr(), data.len() as u32, std::ptr::null_mut(), &mut ov),
            (None, Some(buf)) => ReadFile(pipe, buf.as_mut_ptr(), buf.len() as u32, std::ptr::null_mut(), &mut ov),
            _ => 0,
        };
        if started == 0 && GetLastError() != ERROR_IO_PENDING {
            CloseHandle(event);
            return Err(());
        }
        if let Some(t) = timeout {
            if WaitForSingleObject(event, t.as_millis() as u32) != WAIT_OBJECT_0 {
                CancelIoEx(pipe, &ov);
            }
        }
        let mut done = 0u32;
        let ok = GetOverlappedResult(pipe, &ov, &mut done, 1);
        CloseHandle(event);
        if ok == 0 { Err(()) } else { Ok(done as usize) }
    }
}

fn wait_connect(pipe: HANDLE, process: HANDLE, timeout: Duration) -> bool {
    // SAFETY: as in overlapped_io.
    unsafe {
        let event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        let mut ov: OVERLAPPED = std::mem::zeroed();
        ov.hEvent = event;
        let connected = if ConnectNamedPipe(pipe, &mut ov) != 0 {
            true
        } else {
            match GetLastError() {
                ERROR_PIPE_CONNECTED => true,
                ERROR_IO_PENDING => {
                    if WaitForMultipleObjects(2, [event, process].as_ptr(), 0, timeout.as_millis() as u32) != WAIT_OBJECT_0 {
                        CancelIoEx(pipe, &ov);
                    }
                    let mut done = 0u32;
                    GetOverlappedResult(pipe, &ov, &mut done, 1) != 0
                }
                _ => false,
            }
        };
        CloseHandle(event);
        connected
    }
}

fn read_line(pipe: HANDLE, pending: &mut Vec<u8>, timeout: Option<Duration>) -> Option<Vec<u8>> {
    let deadline = timeout.map(|t| Instant::now() + t);
    loop {
        if let Some(pos) = pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = pending.drain(..=pos).collect();
            return Some(line[..line.len() - 1].to_vec());
        }
        if pending.len() > MAX_LINE {
            return None;
        }
        let left = match deadline {
            Some(d) => Some(d.checked_duration_since(Instant::now())?),
            None => None,
        };
        let mut chunk = [0u8; 4096];
        let n = overlapped_io(pipe, None, Some(&mut chunk), left).ok()?;
        if n == 0 {
            return None;
        }
        pending.extend_from_slice(&chunk[..n]);
    }
}

fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// The machine's pairing identity, kept by the service (never on disk where the viewer or another Low process could
// read it); the viewer gets it through an inherited pipe and holds it in memory only.
fn viewer_identity(vm: &str) -> Result<Vec<u8>, Fault> {
    let mut conn = crate::backend::connect()?;
    let request = json!({ "id": format!("viewer-identity-{vm}"), "cmd": "Get-GpuVMViewerIdentity", "args": { "Name": vm } });
    let result = conn.call(&request, |_| {})?;
    if result["ok"] != true {
        return Err(Fault::of(&result, "The viewer isn't paired with this machine."));
    }
    let data = &result["data"];
    let identity = if data.is_array() { &data[0] } else { data };
    if !identity["cert"].is_string() || !identity["key"].is_string() {
        return Err("The viewer isn't paired with this machine.".into());
    }
    Ok(json!({ "cert": identity["cert"], "key": identity["key"] }).to_string().into_bytes())
}

#[allow(clippy::too_many_arguments)]
fn open_blocking(app: AppHandle, vm: String, sandbox: &str, exe: PathBuf, arguments: Vec<String>, embed: bool, full_screen: bool, identity: &[u8]) -> Result<u32, String> {
    open_window(app, vm, sandbox, exe, arguments, embed, full_screen, identity, None)
}

#[allow(clippy::too_many_arguments)]
fn open_window(app: AppHandle, vm: String, sandbox: &str, exe: PathBuf, arguments: Vec<String>, embed: bool, full_screen: bool, identity: &[u8], second: Option<&std::path::Path>) -> Result<u32, String> {
    let pipe_name = format!(r"\\.\pipe\gpuvm-viewer-{}", random_hex(16)?);
    let token = random_hex(32)?;
    // This user, and only through this machine's sandbox; the Low label lets the sandboxed viewer open it.
    let sddl = format!("D:P(A;;GA;;;{})(A;;GA;;;{})S:(ML;;NW;;;LW)", current_user_sid()?, crate::lowbox::package_sid(sandbox)?);
    let mut sd = std::ptr::null_mut();
    // SAFETY: valid NUL-terminated SDDL; the descriptor is freed after the pipe is created.
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(&sddl).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
        return Err("Couldn't prepare the connection with the viewer.".into());
    }
    let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
    // SAFETY: valid name and attributes; the handle is owned by Pipe from here on.
    let handle = unsafe {
        CreateNamedPipeW(wide(&pipe_name).as_ptr(), PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 65536, 65536, 0, &sa)
    };
    // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
    unsafe { LocalFree(sd) };
    if handle == INVALID_HANDLE_VALUE {
        return Err("Couldn't prepare the connection with the viewer.".into());
    }
    let pipe = Pipe(handle);

    const TOKEN_VAR: &str = "GPUVM_VIEWER_TOKEN";
    let _ = APP.set(app.clone());
    crate::lowbox::remove_legacy_identity();
    let mut keys = crate::lowbox::ChildPipe::new(true)?;
    if !keys.write_all(identity) {
        return Err("Couldn't prepare the viewer's identity.".into());
    }
    keys.close_ours();
    let mut all = arguments.clone();
    all.extend(["--gpuvm-pipe".into(), pipe_name.clone(), "--gpuvm-token-env".into(), TOKEN_VAR.into(), "--gpuvm-identity-in".into(), keys.child_value()]);
    let data = second.map(|d| d.to_string_lossy().into_owned());
    let mut env = vec![(TOKEN_VAR, token.as_str())];
    if let Some(d) = &data {
        env.push(("GPUVM_VIEWER_DATA", d.as_str()));
    }
    let child = crate::lowbox::spawn_low(sandbox, &exe, &all, &env, &[keys.child]);
    drop(keys);
    let child = child?;
    let pid = child.pid;

    let refuse = |message: &str| -> Result<u32, String> {
        child.kill();
        Err(message.to_string())
    };
    if !wait_connect(pipe.0, child.handle(), Duration::from_secs(20)) {
        // Say how a viewer that ended before connecting failed (0xC0000142: a DLL or the console failed at Low or in its job).
        if let Some(code) = child.exit_code() {
            eprintln!("viewer {vm}: ended before connecting, exit code {code:#010x}");
            return refuse(&format!("The viewer closed as it started (code {code:#010x})."));
        }
        return refuse("The viewer didn't respond.");
    }
    let mut client = 0u32;
    // SAFETY: connected pipe handle.
    if unsafe { GetNamedPipeClientProcessId(pipe.0, &mut client) } == 0 || client != pid {
        return refuse("Another program tried to connect instead of the viewer.");
    }
    let mut pending = Vec::new();
    let hello = read_line(pipe.0, &mut pending, Some(Duration::from_secs(10)))
        .and_then(|l| serde_json::from_slice::<Value>(&l).ok())
        .unwrap_or(Value::Null);
    if hello["type"] != "hello" || !same_token(hello["token"].as_str().unwrap_or(""), &token) {
        return refuse("The viewer didn't identify itself.");
    }
    drop(token);

    let viewer = Arc::new(Viewer { pipe, child, sandbox: sandbox.to_string(), raise_until: Mutex::new(None), write: Mutex::new(()), hwnd: AtomicIsize::new(0), embed, visible: std::sync::atomic::AtomicBool::new(!embed), revealed: std::sync::atomic::AtomicBool::new(!embed), first_frame: std::sync::atomic::AtomicBool::new(false), full_now: std::sync::atomic::AtomicBool::new(false), last_toggle: Mutex::new(None), last_drag: Mutex::new(None), full_screen, replaced: std::sync::atomic::AtomicBool::new(false), ended: std::sync::atomic::AtomicBool::new(false), fence: Mutex::new(None), rumble: Mutex::default() });
    if second.is_some() {
        seconds().get_or_insert_with(HashMap::new).insert(vm.clone(), viewer.clone());
        std::thread::spawn(move || {
            // The second screen only shows the machine: what it says goes nowhere, and it ends with the main window.
            while let Some(line) = read_line(viewer.pipe.0, &mut pending, None) {
                let Ok(msg) = serde_json::from_slice::<Value>(&line) else { continue };
                if msg["type"] == "window" {
                    let hwnd = msg["hwnd"].as_f64().unwrap_or(0.0) as isize;
                    let own = window_of(hwnd, viewer.child.pid);
                    viewer.hwnd.store(if own { hwnd } else { 0 }, Ordering::Relaxed);
                    // At Low integrity it can't come in front of the other monitor's windows by itself.
                    if own && msg["fullScreen"] == true {
                        raise_without_focus(hwnd, false);
                    }
                }
                // Full screen on its monitor, taking the mouse, once it has a picture.
                if msg["type"] == "first-frame" && !viewer.first_frame.swap(true, Ordering::AcqRel) {
                    send_raw(&viewer, &for_picture(json!({ "type": "reveal", "fullscreen": true }), viewer.child.pid));
                    let late = viewer.clone();
                    std::thread::spawn(move || {
                        for wait in [300, 700, 1500] {
                            std::thread::sleep(Duration::from_millis(wait));
                            let hwnd = late.hwnd.load(Ordering::Relaxed);
                            if hwnd != 0 && window_of(hwnd, late.child.pid) {
                                raise_without_focus(hwnd, false);
                            }
                        }
                    });
                }
            }
            let mut all = seconds();
            if all.as_ref().and_then(|v| v.get(&vm)).is_some_and(|v| Arc::ptr_eq(v, &viewer)) {
                all.as_mut().map(|v| v.remove(&vm));
            }
            drop(all);
            // Closed from its own window (Ctrl+Alt+Shift+Q): the machine's picture closes as a whole.
            if !viewer.replaced.load(Ordering::Relaxed) {
                if let Some(main) = viewers().as_ref().and_then(|v| v.get(&vm).cloned()) {
                    send_raw(&main, &json!({ "type": "quit" }));
                }
            }
        });
        return Ok(pid);
    }
    viewers().get_or_insert_with(HashMap::new).insert(vm.clone(), viewer.clone());
    crate::dropzone::watch(&app);
    crate::gamepad::start(&app);
    let _ = app.emit("viewer", json!({ "vm": vm, "msg": { "type": "opened", "pid": pid } }));
    send_raw(&viewer, &crate::capture::setup_message());

    std::thread::spawn(move || {
        while let Some(line) = read_line(viewer.pipe.0, &mut pending, None) {
            let Ok(mut msg) = serde_json::from_slice::<Value>(&line) else { continue };
            let kind = msg["type"].as_str().unwrap_or("").to_string();
            if !FROM_VIEWER.contains(&kind.as_str()) || kind == "hello" {
                continue;
            }
            if viewer.replaced.load(Ordering::Relaxed) {
                continue;
            }
            if kind == "window" {
                let hwnd = msg["hwnd"].as_f64().unwrap_or(0.0) as isize;
                // Only a window of the viewer's own process: another program's handle would put GpuVM's panel and focus there.
                viewer.hwnd.store(if window_of(hwnd, viewer.child.pid) { hwnd } else { 0 }, Ordering::Relaxed);
                let full = msg["fullScreen"].as_bool().unwrap_or(false);
                viewer.full_now.store(full, Ordering::Relaxed);
                // At Low integrity the viewer can't come in front of this app: raised once, only right after the app asked for the picture.
                let shown = viewer.hwnd.load(Ordering::Relaxed);
                if full && shown != 0 && viewer.visible.load(Ordering::Relaxed) && take_raise(&viewer) {
                    bring_forward(shown, viewer.child.pid);
                }
                keep_below_app(&app, &viewer);
                // Out of full screen inside the window: at Low integrity it can't go above the app by itself.
                if !full && viewer.embed && viewer.visible.load(Ordering::Relaxed) {
                    let app = app.clone();
                    // On the main thread, which owns GpuVM's windows: moved from another thread, each move waits on it.
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(300));
                        let a = app.clone();
                        let _ = app.run_on_main_thread(move || raise_embedded(&a));
                        guard_embedded(app);
                    });
                }
                if let Some(o) = msg.as_object_mut() {
                    o.remove("hwnd");
                }
            }
            if kind == "ended" {
                to_second(&vm, &json!({ "type": "quit" }));
            }
            if kind == "pointer-fence" {
                *viewer.fence.lock().unwrap_or_else(|e| e.into_inner()) = fence_of(&msg);
                start_fence();
                continue;
            }
            if kind == "rumble" {
                if let Some((slot, motors)) = crate::gamepad::rumble_of(&msg) {
                    viewer.rumble.lock().unwrap_or_else(|e| e.into_inner()).ask(slot, motors, Instant::now());
                }
                continue;
            }
            if kind == "drag" {
                let mut last = viewer.last_drag.lock().unwrap_or_else(|e| e.into_inner());
                if !last.is_some_and(|t| t.elapsed() < PANEL_GAP) && viewer.visible.load(Ordering::Relaxed) {
                    *last = Some(Instant::now());
                    crate::dropzone::on_drag(&app, &vm);
                }
                continue;
            }
            if kind == "input" {
                crate::agent::on_input(&app, &vm);
                continue;
            }
            if kind == "recording" {
                crate::capture::on_recording(&vm, msg["on"].as_bool().unwrap_or(false));
            }
            if kind == "capture" {
                crate::capture::on_file(&app, &vm, &msg);
                continue;
            }
            if matches!(kind.as_str(), "panel" | "home") {
                let mut last = viewer.last_toggle.lock().unwrap_or_else(|e| e.into_inner());
                if last.is_some_and(|t| t.elapsed() < PANEL_GAP) {
                    continue;
                }
                *last = Some(Instant::now());
            }
            let _ = app.emit("viewer", json!({ "vm": vm, "msg": msg }));
            crate::overlay::on_viewer(&app, &vm, &msg);
            crate::agent::on_viewer(&app, &vm, &msg);
            crate::status::on_viewer(&app, &vm, &msg);
            crate::live::on_viewer(&app, &vm, &msg);
            let sent_home = viewer.revealed.load(Ordering::Relaxed) && !viewer.visible.load(Ordering::Relaxed);
            if kind == "first-frame" && !background(&vm) && !sent_home {
                publish_state(&vm, "picture");
            }
            if kind == "first-frame" && background(&vm) && !viewer.first_frame.swap(true, Ordering::AcqRel) {
                viewer.visible.store(false, Ordering::Relaxed);
                send_raw(&viewer, &json!({ "type": "hide" }));
                announce_cover();
            }
            if kind == "first-frame" && !viewer.replaced.load(Ordering::Relaxed) {
                let second = PENDING_SECOND.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|p| p.remove(&vm));
                if let Some((launch, sandbox, exe, identity)) = second {
                    let (app, vm) = (app.clone(), vm.clone());
                    std::thread::spawn(move || {
                        if let Err(e) = open_second(&app, &vm, &launch, &sandbox, &exe, &identity) {
                            eprintln!("viewer {vm}: second screen: {e}");
                        }
                    });
                }
            }
            if kind == "first-frame" && viewer.embed && !viewer.first_frame.swap(true, Ordering::AcqRel) {
                let (late, app) = (viewer.clone(), app.clone());
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(2000));
                    if !late.revealed.load(Ordering::Relaxed) {
                        reveal(&app, &late);
                    }
                });
            }
            if matches!(kind.as_str(), "connected" | "first-frame") {
                keep_below_app(&app, &viewer);
            }
            if kind == "connected" {
                let (app, viewer) = (app.clone(), viewer.clone());
                std::thread::spawn(move || {
                    for _ in 0..60 {
                        std::thread::sleep(Duration::from_millis(100));
                        if viewer.visible.load(Ordering::Relaxed) || !viewer.child.running() {
                            break;
                        }
                        keep_below_app(&app, &viewer);
                    }
                });
            }
            if kind == "connected" && !viewer.replaced.load(Ordering::Relaxed) {
                if let Some(waiter) = WAITERS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|w| w.get(&vm)) {
                    let _ = waiter.send(msg.clone());
                }
            }
            if matches!(kind.as_str(), "first-frame" | "error" | "app-running" | "stage-failed" | "ended") && !viewer.replaced.load(Ordering::Relaxed) {
                if let Some(waiter) = WAITERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|w| w.remove(&vm)) {
                    let _ = waiter.send(msg.clone());
                }
            }
        }
        if viewer.replaced.load(Ordering::Relaxed) {
            let mut all = viewers();
            if all.as_ref().and_then(|v| v.get(&vm)).is_some_and(|v| Arc::ptr_eq(v, &viewer)) {
                all.as_mut().map(|v| v.remove(&vm));
            }
            viewer.ended.store(true, Ordering::Release);
            return;
        }
        set_background(&vm, false);
        to_second(&vm, &json!({ "type": "quit" }));
        let mut all = viewers();
        if all.as_ref().and_then(|v| v.get(&vm)).is_some_and(|v| Arc::ptr_eq(v, &viewer)) {
            all.as_mut().map(|v| v.remove(&vm));
        }
        let none_left = all.as_ref().is_none_or(|v| v.is_empty());
        drop(all);
        if none_left {
            crate::clipboard::clear();
        }
        announce_cover();
        crate::capture::on_recording(&vm, false);
        write_state(&vm, "closed", closes);
        let closed = json!({ "type": "closed" });
        if let Some(waiter) = WAITERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|w| w.remove(&vm)) {
            let _ = waiter.send(closed.clone());
        }
        let _ = app.emit("viewer", json!({ "vm": vm, "msg": closed }));
        crate::overlay::on_viewer(&app, &vm, &closed);
        viewer.ended.store(true, Ordering::Release);
    });
    Ok(pid)
}

pub fn launch_in(data: &Value) -> Option<Value> {
    let items: Vec<&Value> = match data {
        Value::Array(a) => a.iter().collect(),
        other => vec![other],
    };
    items.into_iter().rev().find_map(|v| v.get("viewerLaunch").filter(|l| l.is_object()).cloned())
}

// One opening per machine at a time: two Connects on a new copy left a pure black picture.
pub fn opening_lock(vm: &str) -> Arc<Mutex<()>> {
    static LOCKS: Mutex<Option<HashMap<String, Arc<Mutex<()>>>>> = Mutex::new(None);
    let mut all = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    all.get_or_insert_with(HashMap::new).entry(vm.to_lowercase()).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
}

fn with_embed(app: &AppHandle, mut arguments: Vec<String>) -> Vec<String> {
    if let (Some(i), Some((hwnd, x, y, w, h))) = (arguments.iter().position(|a| a == "--gpuvm-embed"), content_rect(app)) {
        if let Some(value) = arguments.get_mut(i + 1) {
            *value = format!("{hwnd},{x},{y},{w},{h}");
        }
    }
    arguments
}

pub fn viewer_state_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("GpuVM").join("viewer-state.json"))
}

pub fn read_viewer_states() -> Value {
    viewer_state_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}))
}

static STATE_FILE: Mutex<()> = Mutex::new(());

pub(crate) fn publish_state(vm: &str, state: &str) {
    write_state(vm, state, |_| true);
}

// The state file tells an agent's open_viewer what the person sees, so a viewer's end only closes a picture the person
// had (shown, or sent Home): a start that fails before its picture is told by whoever started it, after any start
// over, and the agent's recording (in the background) tells nobody.
fn closes(now: &str) -> bool {
    matches!(now, "picture" | "hidden")
}

fn write_state(vm: &str, state: &str, over: fn(&str) -> bool) {
    let Some(path) = viewer_state_path() else { return };
    let _guard = STATE_FILE.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = read_viewer_states();
    if !all.is_object() {
        all = json!({});
    }
    if !over(all[vm.to_lowercase()]["state"].as_str().unwrap_or("")) {
        return;
    }
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    all[vm.to_lowercase()] = json!({ "state": state, "at": at });
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, all.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// A locked machine leaves the viewers' state file.
pub(crate) fn forget_state(vm: &str) {
    let Some(path) = viewer_state_path() else { return };
    let _guard = STATE_FILE.lock().unwrap_or_else(|e| e.into_inner());
    let Value::Object(mut all) = read_viewer_states() else { return };
    if all.remove(&vm.to_lowercase()).is_none() {
        return;
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, Value::Object(all).to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

// At start no viewer is open: a state left by a previous run would tell an agent the person sees a machine.
pub(crate) fn reset_states() {
    // Every machine's sandbox exists before the service pairs a viewer in it (the service never creates one).
    crate::sandbox::start();
    let Some(path) = viewer_state_path() else { return };
    let _guard = STATE_FILE.lock().unwrap_or_else(|e| e.into_inner());
    let Value::Object(all) = read_viewer_states() else { return };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let day = 24 * 3600 * 1000;
    let kept: serde_json::Map<String, Value> = all.into_iter()
        .filter(|(_, v)| v["at"].as_u64().is_some_and(|at| now.saturating_sub(at) < day))
        .map(|(k, v)| (k, if v["state"] == "closed" { v } else { json!({ "state": "closed", "at": now }) }))
        .collect();
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, Value::Object(kept).to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub fn open_and_wait(app: &AppHandle, vm: &str, launch: &Value) -> Result<(), Fail> {
    if !background(vm) {
        publish_state(vm, "opening");
    }
    let outcome = outcome_of(&open_and_watch(app, vm, launch)?);
    if outcome.is_err() {
        let_end(vm);
    }
    outcome
}

fn open_and_watch(app: &AppHandle, vm: &str, launch: &Value) -> Result<Value, Fault> {
    crate::agent::picture_shown(vm);
    let arguments: Vec<String> = launch["arguments"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
    if arguments.first().map(String::as_str) != Some("stream") {
        return Err("The module didn't say how to open the machine.".into());
    }
    // The module quotes the name for a command line; passed as its own argument, the quotes would become part of it.
    let mut arguments: Vec<String> = arguments.into_iter()
        .map(|a| if a.len() >= 2 && a.starts_with('"') && a.ends_with('"') { a[1..a.len() - 1].to_string() } else { a })
        .collect();
    let monitor = &launch["monitor"];
    if let (Some(x), Some(y), Some(w), Some(h)) = (monitor["x"].as_i64(), monitor["y"].as_i64(), monitor["width"].as_i64(), monitor["height"].as_i64()) {
        arguments.push("--gpuvm-display".into());
        arguments.push(format!("{},{}", x + w / 2, y + h / 2));
    }
    let already = viewers().as_ref().and_then(|v| v.get(vm).cloned());
    if let Some(existing) = already {
        send_raw(&existing, &for_picture(json!({ "type": "focus" }), existing.child.pid));
        return Ok(json!({ "type": "focused" }));
    }
    let exe = viewer_path().ok_or("GpuVM's viewer isn't installed.")?;
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let mut waiters = WAITERS.lock().unwrap_or_else(|e| e.into_inner());
        let waiters = waiters.get_or_insert_with(HashMap::new);
        if waiters.contains_key(vm) {
            return Err("This machine is already opening.".into());
        }
        waiters.insert(vm.to_string(), tx);
    }
    let full_screen = match arguments.iter().position(|a| a == "--display-mode") {
        Some(i) => arguments.get(i + 1).map(String::as_str) != Some("windowed"),
        None => true,
    };
    if let Some(i) = arguments.iter().position(|a| a == "--display-mode") {
        arguments.drain(i..(i + 2).min(arguments.len()));
    }
    arguments.push("--display-mode".into());
    arguments.push("windowed".into());
    if let Some((hwnd, x, y, w, h)) = content_rect(app) {
        arguments.push("--gpuvm-embed".into());
        arguments.push(format!("{hwnd},{x},{y},{w},{h}"));
    }
    let embed = arguments.iter().any(|a| a == "--gpuvm-embed");
    let identity = match crate::sandbox::sandbox_for(vm).and_then(|s| viewer_identity(vm).map(|i| (s, i))) {
        Ok(i) => i,
        Err(e) => {
            WAITERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|w| w.remove(vm));
            return Err(e);
        }
    };
    let (sandbox, identity) = identity;
    {
        let mut pending = PENDING_SECOND.lock().unwrap_or_else(|e| e.into_inner());
        let pending = pending.get_or_insert_with(HashMap::new);
        if launch["second"].is_object() {
            pending.insert(vm.to_string(), (launch["second"].clone(), sandbox.clone(), exe.clone(), identity.clone()));
        } else {
            pending.remove(vm);
        }
    }
    if let Err(e) = open_blocking(app.clone(), vm.to_string(), &sandbox, exe.clone(), arguments.clone(), embed, full_screen, &identity) {
        WAITERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|w| w.remove(vm));
        return Err(e.into());
    }
    // A first session after Sunshine restarts or changes the display mode can stay black: no picture within FIRST_PICTURE reopens the viewer once.
    const FIRST_PICTURE: Duration = Duration::from_secs(6);
    let started = Instant::now();
    let mut connected_at: Option<Instant> = None;
    let mut retried = false;
    let msg = loop {
        let left = Duration::from_secs(90).saturating_sub(started.elapsed());
        let wait = match connected_at {
            Some(t) if !retried => FIRST_PICTURE.saturating_sub(t.elapsed()).min(left),
            _ => left,
        };
        match rx.recv_timeout(wait) {
            Ok(m) if m["type"] == "connected" => {
                connected_at.get_or_insert_with(Instant::now);
            }
            Ok(m) => break m,
            Err(_) if connected_at.is_some() && !retried && !left.is_zero() => {
                retried = true;
                connected_at = None;
                eprintln!("viewer {vm}: no picture {}s after connecting; opening it once more", FIRST_PICTURE.as_secs());
                if let Some(old) = viewers().as_ref().and_then(|v| v.get(vm).cloned()) {
                    old.replaced.store(true, Ordering::Relaxed);
                    old.child.kill();
                }
                viewers().as_mut().map(|v| v.remove(vm));
                // A second screen the replaced window already opened goes too; the new window opens it again.
                to_second(vm, &json!({ "type": "quit" }));
                if launch["second"].is_object() {
                    PENDING_SECOND.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new)
                        .insert(vm.to_string(), (launch["second"].clone(), sandbox.clone(), exe.clone(), identity.clone()));
                }
                crate::capture::on_recording(vm, false);
                crate::agent::viewer_replaced(vm);
                let args = with_embed(app, arguments.clone());
                if let Err(e) = open_blocking(app.clone(), vm.to_string(), &sandbox, exe.clone(), args, embed, full_screen, &identity) {
                    break json!({ "type": "not-started", "message": e });
                }
            }
            Err(_) => break json!({ "type": "timeout" }),
        }
    };
    WAITERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|w| w.remove(vm));
    Ok(msg)
}

/// How a viewer start ended without its picture.
#[derive(Debug, PartialEq)]
pub enum Fail {
    /// The stream didn't get through to the machine: what a restart meanwhile looks like.
    Stream(String),
    /// Closed before its picture.
    Closed,
    /// Turned off or deleted meanwhile: nothing went wrong.
    Off(String),
    Other(Fault),
}

impl From<Fault> for Fail {
    fn from(fault: Fault) -> Fail {
        if fault.machine_gone() { Fail::Off(fault.message) } else { Fail::Other(fault) }
    }
}

impl Fail {
    pub fn message(&self) -> String {
        match self {
            Fail::Stream(e) | Fail::Off(e) => e.clone(),
            Fail::Other(fault) => fault.message.clone(),
            Fail::Closed => "The viewer closed before showing the picture.".into(),
        }
    }

    /// The code of the job's answer, as the service's own answer would carry it.
    pub fn code(&self) -> Option<&'static str> {
        matches!(self, Fail::Off(_)).then_some(crate::fault::MACHINE_CLOSED)
    }
}

// The viewer's last word on a start. One that ends with reason "error" failed, even with nothing said before.
fn outcome_of(msg: &Value) -> Result<(), Fail> {
    let said = |fallback: &str| msg["message"].as_str().unwrap_or(fallback).chars().take(200).collect::<String>();
    match msg["type"].as_str().unwrap_or("") {
        "first-frame" => Ok(()),
        "error" => Err(Fail::Stream(said("The viewer couldn't connect."))),
        "stage-failed" => Err(Fail::Stream(format!("Couldn't connect ({}).", msg["stage"].as_str().unwrap_or("?")))),
        "ended" if msg["reason"] == "error" => Err(Fail::Stream("The viewer couldn't connect.".into())),
        "app-running" => Err(Fail::Other("The machine has another session open. Close it and try again.".into())),
        "not-started" => Err(Fail::Other(said("The viewer didn't start.").into())),
        "closed" | "ended" => Err(Fail::Closed),
        _ => Ok(()),
    }
}

// A viewer that failed before its picture exits by itself: the app is done with its end (ended past 5 s) before the
// start is over, so neither a start over nor an open queued behind this one takes it for an open viewer.
fn let_end(vm: &str) {
    let Some(viewer) = viewers().as_ref().and_then(|v| v.get(vm).cloned()) else { return };
    let started = Instant::now();
    let mut killed = false;
    while !viewer.ended.load(Ordering::Acquire) && started.elapsed() < Duration::from_secs(8) {
        if !killed && started.elapsed() > Duration::from_secs(5) {
            viewer.child.kill();
            killed = true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn fence_of(msg: &Value) -> Option<[i32; 4]> {
    if msg["on"] != true {
        return None;
    }
    let n = |k: &str| msg[k].as_i64().filter(|v| v.abs() < 100_000).map(|v| v as i32);
    let r = [n("x")?, n("y")?, n("w")?, n("h")?];
    (r[2] > 0 && r[3] > 0).then_some(r)
}

// The viewer's sandbox may not clip the PC's pointer, so GpuVM does it: to the picture of the viewer in front that
// asked for it, and lets go once another window is in front. Only a clip GpuVM set is ever removed.
fn start_fence() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            use windows_sys::Win32::Foundation::RECT;
            use windows_sys::Win32::UI::WindowsAndMessaging::{ClipCursor, GetClipCursor, GetForegroundWindow};
            let mut ours: Option<RECT> = None;
            loop {
                std::thread::sleep(Duration::from_millis(50));
                // SAFETY: reading the foreground window has no preconditions.
                let front = unsafe { GetForegroundWindow() } as isize;
                let want = viewers().as_ref().and_then(|all| {
                    all.values().find(|v| front != 0 && v.hwnd.load(Ordering::Relaxed) == front && v.visible.load(Ordering::Relaxed) && window_of(front, v.child.pid))
                        .and_then(|v| *v.fence.lock().unwrap_or_else(|e| e.into_inner()))
                });
                let mut now: RECT = unsafe { std::mem::zeroed() };
                // SAFETY: valid out pointer.
                unsafe { GetClipCursor(&mut now) };
                let same = |a: &RECT, b: &RECT| a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom;
                match want {
                    Some([x, y, w, h]) => {
                        let r = RECT { left: x, top: y, right: x + w, bottom: y + h };
                        if !same(&now, &r) {
                            // SAFETY: valid rectangle.
                            unsafe { ClipCursor(&r) };
                        }
                        ours = Some(r);
                    }
                    None => {
                        if let Some(r) = ours.take() {
                            if same(&now, &r) {
                                // SAFETY: a null rectangle frees the pointer.
                                unsafe { ClipCursor(std::ptr::null()) };
                            }
                        }
                    }
                }
            }
        });
    });
}

/// Starts on a new line too: one cut short by its time limit doesn't spoil the next (the viewer skips empty ones).
fn line_of(msg: &Value) -> Vec<u8> {
    format!("\n{msg}\n").into_bytes()
}

fn send_raw(viewer: &Viewer, msg: &Value) -> bool {
    let line = line_of(msg);
    let _guard = viewer.write.lock().unwrap_or_else(|e| e.into_inner());
    overlapped_io(viewer.pipe.0, Some(&line), None, Some(Duration::from_secs(2))).is_ok()
}

#[tauri::command]
pub async fn viewer_send(app: AppHandle, vm: String, msg: Value) -> Result<(), String> {
    match send_route(msg["type"].as_str().unwrap_or("")) {
        SendRoute::Home => leave(&app, &vm, true).await,
        _ => send_to(&vm, &msg),
    }
}

#[derive(Debug, PartialEq)]
enum SendRoute {
    Home,
    Viewer,
    Refused,
}

// A picture hidden by the page goes through Home's own steps: hidden by the viewer alone, GpuVM would still take it for
// shown and keep its overlays over the desktop.
fn send_route(kind: &str) -> SendRoute {
    if kind == "hide" {
        SendRoute::Home
    } else if TO_VIEWER.contains(&kind) {
        SendRoute::Viewer
    } else {
        SendRoute::Refused
    }
}

pub fn send_to(vm: &str, msg: &Value) -> Result<(), String> {
    let kind = msg["type"].as_str().unwrap_or("");
    if !TO_VIEWER.contains(&kind) {
        return Err("Invalid command for the viewer.".into());
    }
    let viewer = viewers().as_ref().and_then(|v| v.get(vm).cloned()).ok_or("This machine's viewer isn't open.")?;
    if kind == "fullscreen" {
        allow_raise(&viewer);
    }
    let msg = &for_picture(msg.clone(), viewer.child.pid);
    if send_raw(&viewer, msg) { Ok(()) } else { Err("The viewer didn't respond.".into()) }
}

pub fn broadcast(msg: &Value) {
    let list: Vec<Arc<Viewer>> = viewers().as_ref().map(|v| v.values().cloned().collect()).unwrap_or_default();
    for viewer in list {
        send_raw(&viewer, msg);
    }
}

pub fn viewer_full_screen(vm: &str) -> bool {
    viewers().as_ref().and_then(|v| v.get(vm)).is_some_and(|v| v.full_now.load(Ordering::Relaxed))
}

pub fn any_open() -> bool {
    viewers().as_ref().is_some_and(|v| !v.is_empty())
}

pub fn viewer_hwnd(vm: &str) -> Option<isize> {
    let viewer = viewers().as_ref()?.get(vm).cloned()?;
    let hwnd = viewer.hwnd.load(Ordering::Relaxed);
    // Checked again on use: a closed window's handle can be reused by another program.
    window_of(hwnd, viewer.child.pid).then_some(hwnd)
}

/// The machine whose picture is on screen under the pointer, not covered by another window.
pub fn picture_at_cursor() -> Option<String> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetCursorPos, WindowFromPoint, GA_ROOT};
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: plain queries on the pointer and the window under it.
    let root = unsafe {
        if GetCursorPos(&mut p) == 0 {
            return None;
        }
        GetAncestor(WindowFromPoint(p), GA_ROOT) as isize
    };
    if root == 0 {
        return None;
    }
    let vm = viewers().as_ref()?.iter()
        .find(|(_, v)| v.visible.load(Ordering::Relaxed) && v.hwnd.load(Ordering::Relaxed) == root && window_of(root, v.child.pid))
        .map(|(name, _)| name.clone())?;
    let (x, y, w, h) = crate::overlay::picture_rect(root, &vm)?;
    (p.x >= x && p.x < x + w && p.y >= y && p.y < y + h).then_some(vm)
}

pub fn allow_viewer_foreground(vm: &str) {
    if let Some(pid) = viewers().as_ref().and_then(|v| v.get(vm)).map(|v| v.child.pid) {
        allow_foreground(pid);
    }
}

const RAISE_WINDOW: Duration = Duration::from_secs(3);

fn allow_raise(viewer: &Viewer) {
    *viewer.raise_until.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + RAISE_WINDOW);
}

fn take_raise(viewer: &Viewer) -> bool {
    viewer.raise_until.lock().unwrap_or_else(|e| e.into_inner()).take().is_some_and(|until| Instant::now() < until)
}

fn reveal(app: &AppHandle, viewer: &Arc<Viewer>) {
    allow_raise(viewer);
    viewer.visible.store(true, Ordering::Relaxed);
    announce_cover();
    viewer.revealed.store(true, Ordering::Relaxed);
    allow_foreground(viewer.child.pid);
    let keyboard = may_take_keyboard(viewer.child.pid);
    send_raw(viewer, &keyboard_flag(json!({ "type": "reveal", "fullscreen": viewer.full_screen }), keyboard));
    place_shown(app, viewer, keyboard, viewer.full_screen);
}

#[tauri::command]
pub async fn viewer_reveal(app: AppHandle, vm: String) -> Result<(), String> {
    let viewer = viewers().as_ref().and_then(|v| v.get(&vm).cloned()).ok_or("This machine's viewer isn't open.")?;
    set_background(&vm, false);
    crate::agent::picture_shown(&vm);
    if !viewer.visible.load(Ordering::Relaxed) {
        reveal(&app, &viewer);
        to_second(&vm, &json!({ "type": "show" }));
        if let Some(second) = seconds().as_ref().and_then(|v| v.get(&vm).cloned()) {
            let hwnd = second.hwnd.load(Ordering::Relaxed);
            if hwnd != 0 {
                raise_without_focus(hwnd, true);
            }
        }
    }
    if viewer.first_frame.load(Ordering::Relaxed) {
        publish_state(&vm, "picture");
    }
    crate::status::refresh(&app);
    Ok(())
}

#[tauri::command]
pub async fn viewer_home(app: AppHandle, vm: String, keep: bool) -> Result<(), String> {
    leave(&app, &vm, keep).await
}

#[tauri::command]
pub async fn viewer_disconnect(app: AppHandle, vm: String) -> Result<(), String> {
    leave(&app, &vm, false).await
}

// The picture's window hides at its size, then what was over it (hidden first, they would uncover the black band beside
// the picture), and only then does a disconnected viewer end. Closing the side panel first grew the picture back while
// the viewer ended: drawn at another size, then gone.
fn leave_messages(keep: bool) -> Vec<Value> {
    let mut messages = vec![json!({ "type": "hide" })];
    if !keep {
        messages.push(json!({ "type": "quit" }));
    }
    messages
}

async fn leave(app: &AppHandle, vm: &str, keep: bool) -> Result<(), String> {
    let Some(viewer) = viewers().as_ref().and_then(|v| v.get(vm).cloned()) else {
        hide_overlays(app, vm);
        return Err("This machine's viewer isn't open.".into());
    };
    viewer.visible.store(false, Ordering::Relaxed);
    // Sent Home before its first picture: it isn't revealed late.
    viewer.revealed.store(true, Ordering::Relaxed);
    // Connected behind Home is not the person seeing it: an agent's open_viewer has to bring it back.
    publish_state(vm, "hidden");
    crate::status::refresh(app);
    announce_cover();
    let mut messages = leave_messages(keep).into_iter();
    let mut sent = true;
    if let Some(first) = messages.next() {
        sent = send_raw(&viewer, &first);
        to_second(vm, &first);
    }
    let (hwnd, pid) = (viewer.hwnd.load(Ordering::Relaxed), viewer.child.pid);
    let _ = tauri::async_runtime::spawn_blocking(move || {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        let until = Instant::now() + Duration::from_millis(300);
        // SAFETY: reads whether a window of the viewer's own process (checked each time) is still shown.
        while window_of(hwnd, pid) && unsafe { IsWindowVisible(hwnd as _) } != 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
    }).await;
    hide_overlays(app, vm);
    for msg in messages {
        sent &= send_raw(&viewer, &msg);
        to_second(vm, &msg);
    }
    // Home is GpuVM's window, not whichever program was under the picture: only when another program's window covers
    // it (usually it is right under the picture and nothing changes). Plain Win32, on the main thread: Tauri's focus
    // also moves WebView2's focus (with the panel's window closing, that once froze the page), and activating the
    // window from this thread delivered its messages while Tauri was building a window (a panic).
    // Checked again a moment later: Windows hands the foreground on only once the picture's window is gone.
    // Never while the picture is still on screen: a full-screen picture that loses the foreground leaves full screen
    // first, a flash of the picture shrinking.
    let (a, viewer_pid, picture) = (app.clone(), pid, hwnd);
    std::thread::spawn(move || {
        for wait in [0, 300, 500, 700] {
            std::thread::sleep(Duration::from_millis(wait));
            let app = a.clone();
            let _ = a.run_on_main_thread(move || {
                use tauri::Manager;
                let Some(main) = app.get_webview_window("main").and_then(|w| w.hwnd().ok()).map(|h| h.0 as isize) else { return };
                use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE};
                // SAFETY: plain Win32 calls on this app's own main window, from the thread that owns it.
                unsafe {
                    if picture != 0 && IsWindow(picture as _) != 0 && IsWindowVisible(picture as _) != 0 {
                        return;
                    }
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
                    let elsewhere = pid != 0 && pid != std::process::id() && pid != viewer_pid;
                    if IsIconic(main as _) != 0 {
                        ShowWindow(main as _, SW_RESTORE);
                        SetForegroundWindow(main as _);
                    } else if elsewhere || covered_by_another_program(main, viewer_pid) {
                        SetForegroundWindow(main as _);
                    }
                }
            });
        }
    });
    if sent { Ok(()) } else { Err("The viewer didn't respond.".into()) }
}

// Hidden at once, without the side panel's slide: closing it would grow the picture back first.
fn hide_overlays(app: &AppHandle, vm: &str) {
    use tauri::Manager;
    let open_here = crate::overlay::open_width(app, vm).is_some();
    crate::overlay::hide_all(app, vm);
    if open_here {
        if let Some(panel) = app.get_webview_window(crate::overlay::LABEL) {
            let _ = panel.emit("viewer-panel", json!({ "open": false, "vm": vm }));
        }
    }
}

#[cfg(test)]
mod leave_tests {
    fn kinds(messages: Vec<serde_json::Value>) -> Vec<String> {
        messages.iter().map(|m| m["type"].as_str().unwrap_or("").to_string()).collect()
    }

    #[test]
    fn the_picture_hides_at_its_size_before_a_disconnected_viewer_ends() {
        assert_eq!(kinds(super::leave_messages(true)), ["hide"]);
        assert_eq!(kinds(super::leave_messages(false)), ["hide", "quit"]);
    }

    #[test]
    fn hiding_the_old_picture_when_switching_machines_goes_through_the_app() {
        assert_eq!(super::send_route("hide"), super::SendRoute::Home);
        assert_eq!(super::send_route("quit"), super::SendRoute::Viewer);
        assert_eq!(super::send_route("place"), super::SendRoute::Refused);
    }
}

// A visible, ordinary window of another program (not this app, not the viewer, not a topmost or tool window such as the
// taskbar) above GpuVM's main window and overlapping it.
fn covered_by_another_program(main: isize, viewer_pid: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{WS_EX_TOOLWINDOW, WS_EX_TOPMOST};
    let Some(m) = window_rect(main) else { return false };
    walk_above(main, |ex, pid, r| {
        ex & (WS_EX_TOPMOST | WS_EX_TOOLWINDOW) == 0 && pid != std::process::id() && pid != viewer_pid
            && r.left < m.right && r.right > m.left && r.top < m.bottom && r.bottom > m.top
    })
}

#[cfg(test)]
mod keyboard_tests {
    #[test]
    fn the_picture_takes_the_keyboard_only_from_gpuvm_or_itself() {
        let (own, viewer, notepad) = (100, 200, 300);
        assert!(super::keyboard_to_picture(own, own, viewer));
        assert!(super::keyboard_to_picture(viewer, own, viewer));
        assert!(super::keyboard_to_picture(0, own, viewer));
        assert!(!super::keyboard_to_picture(notepad, own, viewer));
    }

    #[test]
    fn the_viewer_is_told_not_to_take_the_keyboard_only_when_it_must_not() {
        use serde_json::json;
        for kind in ["show", "reveal", "focus"] {
            assert_eq!(super::keyboard_flag(json!({ "type": kind }), false), json!({ "type": kind, "activate": false }));
            assert_eq!(super::keyboard_flag(json!({ "type": kind }), true), json!({ "type": kind }));
        }
        assert_eq!(super::keyboard_flag(json!({ "type": "quit" }), false), json!({ "type": "quit" }));
    }

    #[test]
    fn a_picture_that_leaves_the_keyboard_is_placed_by_the_app_above_gpuvm() {
        use super::Placement::*;
        assert_eq!(super::placement(true, true, false), None);
        assert_eq!(super::placement(true, false, true), None);
        assert_eq!(super::placement(false, true, false), Some(AboveMain));
        assert_eq!(super::placement(false, true, true), Some(OnTop));
        assert_eq!(super::placement(false, false, false), Some(OnTop));
    }

    #[test]
    fn a_full_screen_picture_left_under_gpuvm_is_raised_unless_the_person_chose_gpuvm() {
        assert!(super::left_under(true, true, false));
        assert!(!super::left_under(true, true, true));
        assert!(!super::left_under(true, false, false));
        assert!(!super::left_under(false, true, false));
    }
}

#[cfg(test)]
mod cover_tests {
    use windows_sys::Win32::Foundation::RECT;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn a_window_counts_as_hidden_only_when_almost_wholly_covered() {
        let main = r(100, 100, 1100, 700);
        assert_eq!(super::covered_fraction(&main, &[]), 0.0);
        assert_eq!(super::covered_fraction(&main, &[r(0, 0, 1920, 1080)]), 1.0);
        let half = super::covered_fraction(&main, &[r(0, 0, 600, 1080)]);
        assert!((half - 0.5).abs() < 0.05, "{half}");
        // Two windows side by side hide it together, but a strip left uncovered keeps it visible.
        assert!(super::covered_fraction(&main, &[r(0, 0, 600, 1080), r(600, 0, 1920, 1080)]) >= 0.95);
        assert!(super::covered_fraction(&main, &[r(0, 0, 1920, 600)]) < 0.95);
        assert_eq!(super::covered_fraction(&r(0, 0, 0, 0), &[]), 1.0);
    }
}

#[tauri::command]
pub async fn viewer_show(app: AppHandle, vm: String) -> Result<(), String> {
    let viewer = viewers().as_ref().and_then(|v| v.get(&vm).cloned()).ok_or("This machine's viewer isn't open.")?;
    set_background(&vm, false);
    crate::agent::picture_shown(&vm);
    if viewer.first_frame.load(Ordering::Relaxed) {
        publish_state(&vm, "picture");
    }
    if viewer.embed {
        if let Some((_, x, y, w, h)) = content_rect(&app) {
            send_raw(&viewer, &json!({ "type": "place", "x": x, "y": y, "w": w, "h": h }));
        }
    }
    allow_foreground(viewer.child.pid);
    allow_raise(&viewer);
    viewer.visible.store(true, Ordering::Relaxed);
    viewer.revealed.store(true, Ordering::Relaxed);
    let keyboard = may_take_keyboard(viewer.child.pid);
    if !send_raw(&viewer, &keyboard_flag(json!({ "type": "show" }), keyboard)) {
        return Err("The viewer didn't respond.".into());
    }
    place_shown(&app, &viewer, keyboard, false);
    let hwnd = viewer.hwnd.load(Ordering::Relaxed);
    if viewer.full_now.load(Ordering::Relaxed) && hwnd != 0 && take_raise(&viewer) {
        bring_forward(hwnd, viewer.child.pid);
        // The main window, raised to answer an agent's open_viewer, can come back over the picture a moment later.
        if let Some(main) = { use tauri::Manager; app.get_webview_window("main").and_then(|w| w.hwnd().ok()) } {
            MAIN_HWND.store(main.0 as isize, Ordering::Relaxed);
        }
        let (a, v) = (app.clone(), viewer.clone());
        std::thread::spawn(move || {
            for wait in [400, 800] {
                std::thread::sleep(Duration::from_millis(wait));
                let h = v.hwnd.load(Ordering::Relaxed);
                let main = MAIN_HWND.load(Ordering::Relaxed);
                // SAFETY: reads which window has the foreground.
                let focused_main = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } as isize == main;
                if !v.visible.load(Ordering::Relaxed) || !v.full_now.load(Ordering::Relaxed) || h == 0 || main == 0 || !(below(h, main) || focused_main) {
                    continue;
                }
                let (app, pid) = (a.clone(), v.child.pid);
                let _ = a.run_on_main_thread(move || {
                    use tauri::Manager;
                    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
                    // The keyboard too, unless the person went to another program meanwhile.
                    // SAFETY: reads which window has the foreground.
                    if unsafe { GetForegroundWindow() } as isize == main {
                        allow_foreground(pid);
                        bring_forward(h, pid);
                    } else {
                        raise_without_focus(h, false);
                    }
                    for label in [crate::status::LABEL, "agent-dock", "agent-live", crate::overlay::LABEL] {
                        if let Some(w) = app.get_webview_window(label).filter(|w| w.is_visible().unwrap_or(false)) {
                            crate::overlay::raise_over(&w, h);
                        }
                    }
                });
            }
        });
    }
    viewer.visible.store(true, Ordering::Relaxed);
    viewer.revealed.store(true, Ordering::Relaxed);
    announce_cover();
    crate::status::refresh(&app);
    Ok(())
}

static BACKGROUND: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);

pub fn background(vm: &str) -> bool {
    BACKGROUND.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(vm))
}

pub fn set_background(vm: &str, on: bool) {
    let mut s = BACKGROUND.lock().unwrap_or_else(|e| e.into_inner());
    let s = s.get_or_insert_with(Default::default);
    if on { s.insert(vm.to_string()); } else { s.remove(vm); }
}

pub fn open_background(app: &AppHandle, vm: &str, launch: &Value) -> Result<(), Fail> {
    set_background(vm, true);
    let result = open_and_wait(app, vm, launch);
    if result.is_err() {
        set_background(vm, false);
    }
    result
}

/// The run a viewer start was for: the machine's agent connection, which starts again with every Windows start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Run {
    /// Not an agent machine, or the service didn't say: a failure counts as it is.
    Unknown,
    /// Windows going down or coming up.
    Down,
    Up(u64),
}

#[derive(Debug, PartialEq)]
pub(crate) struct Look {
    pub gone: Option<String>,
    pub run: Run,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Meanwhile {
    Same,
    Restarted,
    Gone(String),
    Unanswered(u64),
}

// As in the service's opening: a failure from Windows going down (Sunshine stopped within 7 s of a `shutdown`) can come
// before the agent's connection drops, so the same run is looked at once more after this long before the failure counts.
const SETTLE: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_secs(3);
const BACK: Duration = Duration::from_secs(300);
// Games mode's change is a restart: two in a row (as an agent may ask) still end with the picture.
const MAX_STARTS: u32 = 3;

// Get-GpuVMAgent's answer about the machine.
pub(crate) fn read_look(answer: Result<Value, String>, vm: &str) -> Look {
    let entry = answer.ok().filter(|r| r["ok"] == true).and_then(|r| match r["data"].clone() {
        Value::Array(all) => all.into_iter().find(|m| m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(vm))),
        Value::Null => None,
        one => Some(one),
    });
    let Some(m) = entry else { return Look { gone: None, run: Run::Unknown } };
    match (m["state"].as_str().unwrap_or(""), m["connectedSince"].as_u64()) {
        ("off", _) => Look { gone: Some(format!("The VM '{vm}' is off. Open it from GpuVM to turn it on.")), run: Run::Down },
        ("no-agent", _) => Look { gone: Some(format!("The VM '{vm}' no longer exists.")), run: Run::Unknown },
        (_, Some(since)) => Look { gone: None, run: Run::Up(since) },
        _ => Look { gone: None, run: Run::Down },
    }
}

// After a stream failure: the machine off or deleted, the run the viewer started on still up, or a new run (waited for
// while Windows goes down and comes up, up to `bound`).
pub(crate) fn judge(run: Run, look: &dyn Fn() -> Look, settle: Duration, tick: Duration, bound: Duration, progress: &dyn Fn(&str)) -> Meanwhile {
    if run == Run::Unknown {
        return Meanwhile::Same;
    }
    let started = Instant::now();
    let mut settled = false;
    let mut announced = false;
    loop {
        let now = look();
        if let Some(why) = now.gone {
            return Meanwhile::Gone(why);
        }
        match now.run {
            Run::Up(since) if run != Run::Up(since) => return Meanwhile::Restarted,
            Run::Up(_) if settled => return Meanwhile::Same,
            Run::Up(_) => {
                settled = true;
                std::thread::sleep(settle);
                continue;
            }
            _ => {}
        }
        if started.elapsed() > bound {
            return Meanwhile::Unanswered(started.elapsed().as_secs());
        }
        if !announced {
            progress("Waiting for the machine to answer again");
            announced = true;
        }
        std::thread::sleep(tick);
    }
}

// Sunshine's answer while it finds no screen to capture, as for a moment after Windows starts.
const NO_SCREEN: &str = "(Error 503)";

// A viewer start the machine restarted under starts again on the new run, and one that found no screen yet starts once
// more; any other failure counts as it is.
pub(crate) fn redo_after_restart(mut start: impl FnMut(bool) -> Result<(), Fail>, mut meanwhile: impl FnMut() -> Meanwhile, progress: &dyn Fn(&str)) -> Result<(), Fail> {
    let mut starts = 0;
    let mut waited = false;
    loop {
        starts += 1;
        let e = match start(starts > 1) {
            Err(Fail::Stream(e)) => e,
            done => return done,
        };
        match meanwhile() {
            Meanwhile::Same if !waited && starts < MAX_STARTS && e.contains(NO_SCREEN) => {
                waited = true;
                progress("Waiting for the machine to answer again");
            }
            Meanwhile::Same => return Err(Fail::Stream(e)),
            Meanwhile::Gone(why) => return Err(Fail::Off(why)),
            Meanwhile::Unanswered(secs) => return Err(Fail::Stream(format!("{e} (GpuVM waited {secs} s for the machine to answer again)"))),
            Meanwhile::Restarted if starts >= MAX_STARTS => return Err(Fail::Stream(e)),
            Meanwhile::Restarted => progress("The machine restarted while it opened; opening it again"),
        }
    }
}

/// Opens the viewer with the `launch` Connect-GpuVM (`request`) gave. When the machine restarts under it (games mode's
/// change, an agent's restart), waits for the new run, connects again (the service waits for Windows and Sunshine) and
/// opens once more; never turning the machine on: Connect runs again only once Windows is back.
pub(crate) fn start_viewer(conn: &mut crate::backend::Conn, vm: &str, launch: Value, request: &Value, open: impl FnMut(&Value) -> Result<(), Fail>, on_event: impl FnMut(&Value)) -> Result<(), Fail> {
    let conn = std::cell::RefCell::new(conn);
    let on_event = std::cell::RefCell::new(on_event);
    let open = std::cell::RefCell::new(open);
    let progress = |m: &str| (on_event.borrow_mut())(&json!({ "id": request["id"], "type": "progress", "message": m }));
    let ask = json!({ "id": format!("{}-run", request["id"].as_str().unwrap_or("viewer")), "cmd": "Get-GpuVMAgent", "args": { "Name": vm } });
    let look = || read_look(conn.borrow_mut().call(&ask, |_| {}), vm);
    let run = std::cell::Cell::new(look().run);
    let mut first = Some(launch);
    redo_after_restart(|again| {
        let launch = match first.take() {
            Some(l) if !again => l,
            _ => {
                let result = conn.borrow_mut().call(request, |e| (on_event.borrow_mut())(e)).map_err(|e| Fail::Other(e.into()))?;
                if result["ok"] != true {
                    return Err(Fault::of(&result, "Couldn't open the machine.").into());
                }
                let l = launch_in(&result["data"]).ok_or_else(|| Fail::Other("The machine didn't say how to open it.".into()))?;
                run.set(look().run);
                l
            }
        };
        (open.borrow_mut())(&launch)
    }, || judge(run.get(), &look, SETTLE, TICK, BACK, &progress), &progress)
}

/// Why a viewer closed before its picture: GpuVM closes the one of a machine turned off or deleted while it opened; any
/// other counts as closed.
pub(crate) fn why_closed(conn: &mut crate::backend::Conn, vm: &str) -> Fail {
    let ask = json!({ "id": format!("closed-{vm}"), "cmd": "Get-GpuVMAgent", "args": { "Name": vm } });
    let conn = std::cell::RefCell::new(conn);
    closed_with(&|| read_look(conn.borrow_mut().call(&ask, |_| {}), vm), SETTLE, TICK)
}

// The viewer can close while Windows is still going down, so one look isn't enough.
fn closed_with(look: &dyn Fn() -> Look, settle: Duration, tick: Duration) -> Fail {
    const GOING_OFF: Duration = Duration::from_secs(60);
    let now = look();
    if let Some(why) = now.gone {
        return Fail::Off(why);
    }
    match judge(now.run, look, settle, tick, GOING_OFF, &|_| {}) {
        Meanwhile::Gone(why) => Fail::Off(why),
        _ => Fail::Closed,
    }
}

pub fn viewer_visible(vm: &str) -> bool {
    viewers().as_ref().and_then(|v| v.get(vm)).is_some_and(|v| v.visible.load(Ordering::Relaxed))
}

/// The machine's picture is on screen in a window of its own: what shows in the machine is seen and answered there.
pub fn picture_on_screen(vm: &str) -> bool {
    viewer_visible(vm) && viewer_hwnd(vm).is_some()
}

#[tauri::command]
pub fn viewer_gone(vm: String) {
    let Some(viewer) = viewers().as_ref().and_then(|v| v.get(&vm).cloned()) else { return };
    send_raw(&viewer, &json!({ "type": "quit" }));
    to_second(&vm, &json!({ "type": "quit" }));
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        if viewer.child.running() {
            eprintln!("viewer {vm}: the machine is gone and the viewer didn't quit; ended");
            viewer.child.kill();
        }
    });
}

pub fn quit_all() {
    let list: Vec<Arc<Viewer>> = viewers().as_ref().map(|v| v.values().cloned().collect()).unwrap_or_default();
    for viewer in list {
        send_raw(&viewer, &json!({ "type": "quit" }));
    }
    let list: Vec<Arc<Viewer>> = seconds().as_ref().map(|v| v.values().cloned().collect()).unwrap_or_default();
    for viewer in list {
        send_raw(&viewer, &json!({ "type": "quit" }));
    }
}

pub fn foreground_vm() -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: reading the foreground window has no preconditions.
    let foreground = unsafe { GetForegroundWindow() } as isize;
    let all = viewers();
    all.as_ref()?.iter().find(|(_, v)| v.hwnd.load(Ordering::Relaxed) == foreground && window_of(foreground, v.child.pid)).map(|(name, _)| name.clone())
}

/// An open machine, for its controllers.
pub struct PadTarget {
    pub vm: String,
    pub pid: u32,
    pub front: bool,
    pub rumble: crate::gamepad::Rumble,
    viewer: Arc<Viewer>,
}

impl PadTarget {
    /// Never waits for a viewer that isn't reading, nor for another message on its way to it.
    pub fn send(&self, msg: &Value) -> crate::gamepad::Taken {
        use crate::gamepad::Taken;
        let _guard = match self.viewer.write.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Taken::Later,
        };
        match overlapped_io(self.viewer.pipe.0, Some(&line_of(msg)), None, Some(Duration::from_millis(20))) {
            Ok(_) => Taken::Yes,
            Err(()) => Taken::No,
        }
    }
}

pub fn pad_targets() -> Vec<PadTarget> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, IsWindowVisible};
    // SAFETY: only reads the foreground window and its state.
    let (foreground, on_screen) = unsafe {
        let h = GetForegroundWindow();
        (h as isize, IsWindowVisible(h) != 0 && IsIconic(h) == 0)
    };
    let is_front = |v: &Viewer| on_screen && v.hwnd.load(Ordering::Relaxed) == foreground && window_of(foreground, v.child.pid);
    let list: Vec<(String, Arc<Viewer>)> = viewers().as_ref().map(|v| v.iter().map(|(vm, x)| (vm.clone(), x.clone())).collect()).unwrap_or_default();
    // Either window of a machine with two screens; its main one has the controllers.
    let second = seconds().as_ref().and_then(|v| v.iter().find(|(_, x)| is_front(x)).map(|(vm, _)| vm.clone()));
    list.into_iter().map(|(vm, viewer)| {
        let rumble = viewer.rumble.lock().unwrap_or_else(|e| e.into_inner()).at(Instant::now());
        PadTarget { pid: viewer.child.pid, front: is_front(&viewer) || second.as_deref() == Some(vm.as_str()), rumble, vm, viewer }
    }).collect()
}

/// The sandbox the machine's open viewer runs in.
pub fn sandbox_of(vm: &str) -> Option<String> {
    viewers().as_ref()?.get(vm).map(|v| v.sandbox.clone())
}

/// The sandboxes open viewers run in.
pub fn open_sandboxes() -> Vec<String> {
    viewers().as_ref().map(|v| v.values().map(|x| x.sandbox.clone()).collect()).unwrap_or_default()
}

#[tauri::command]
pub fn viewer_list() -> Vec<Value> {
    viewers().as_ref().map(|v| v.iter().map(|(name, x)| json!({ "vm": name, "embed": x.embed, "visible": x.visible.load(Ordering::Relaxed) })).collect()).unwrap_or_default()
}

// For the page: a viewer the agent's recording is still starting in the background (a restart may replace it) isn't
// one the person can be shown yet, so the person's opening waits its turn behind the recording's.
#[tauri::command]
pub fn viewer_is_open(vm: String) -> bool {
    viewer_running(vm.clone()) && (!background(&vm) || viewers().as_ref().and_then(|v| v.get(&vm).cloned()).is_some_and(|v| v.first_frame.load(Ordering::Relaxed)))
}

pub fn viewer_running(vm: String) -> bool {
    let Some(viewer) = viewers().as_ref().and_then(|v| v.get(&vm).cloned()) else { return false };
    if viewer.child.running() {
        return true;
    }
    let mut all = viewers();
    if all.as_ref().and_then(|v| v.get(&vm)).is_some_and(|v| Arc::ptr_eq(v, &viewer)) {
        all.as_mut().map(|v| v.remove(&vm));
    }
    false
}

#[cfg(test)]
mod restart_tests {
    use super::*;
    use std::cell::RefCell;

    const NO: Duration = Duration::ZERO;
    const TIMED_OUT: &str = "Socket operation timed out (Error 4)";

    fn up(since: u64) -> Look {
        Look { gone: None, run: Run::Up(since) }
    }

    fn down() -> Look {
        Look { gone: None, run: Run::Down }
    }

    fn off() -> Look {
        Look { gone: Some("The VM 'work' is off. Open it from GpuVM to turn it on.".into()), run: Run::Down }
    }

    // The machine as each look finds it, in order; a look past the last fails the test.
    fn looks(seq: Vec<Look>) -> impl Fn() -> Look {
        let seq = RefCell::new(seq.into_iter());
        move || seq.borrow_mut().next().expect("looked at the machine more than expected")
    }

    fn redo(results: Vec<Result<(), Fail>>, meanwhile: Vec<Meanwhile>) -> (Result<(), Fail>, Vec<bool>, Vec<String>) {
        let (starts, said) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
        let (results, meanwhile) = (RefCell::new(results.into_iter()), RefCell::new(meanwhile.into_iter()));
        let out = redo_after_restart(
            |again| {
                starts.borrow_mut().push(again);
                results.borrow_mut().next().expect("started more than expected")
            },
            || meanwhile.borrow_mut().next().expect("looked at the machine more than expected"),
            &|m| said.borrow_mut().push(m.to_string()),
        );
        (out, starts.into_inner(), said.into_inner())
    }

    #[test]
    fn a_viewer_start_the_machine_restarted_under_starts_again_on_the_new_run() {
        let (out, starts, said) = redo(vec![Err(Fail::Stream(TIMED_OUT.into())), Ok(())], vec![Meanwhile::Restarted]);
        assert_eq!(out, Ok(()));
        assert_eq!(starts, vec![false, true]);
        assert_eq!(said, vec!["The machine restarted while it opened; opening it again"]);
    }

    #[test]
    fn a_machine_whose_screen_is_not_ready_yet_is_opened_once_more() {
        let no_screen = || Err(Fail::Stream("Host returned error: Failed to initialize video capture/encoding. Is a display connected and turned on? (Error 503)".into()));
        let (out, starts, _) = redo(vec![no_screen(), Ok(())], vec![Meanwhile::Same]);
        assert_eq!(out, Ok(()));
        assert_eq!(starts, vec![false, true]);
        let (out, starts, _) = redo(vec![no_screen(), no_screen()], vec![Meanwhile::Same, Meanwhile::Same]);
        assert!(matches!(out, Err(Fail::Stream(e)) if e.contains("(Error 503)")), "a screen that never comes is still told");
        assert_eq!(starts.len(), 2);
    }

    #[test]
    fn two_restarts_in_a_row_still_end_with_the_picture_and_starts_are_bounded() {
        let timed_out = || Err(Fail::Stream(TIMED_OUT.into()));
        let (out, starts, _) = redo(vec![timed_out(), timed_out(), Ok(())], vec![Meanwhile::Restarted, Meanwhile::Restarted]);
        assert_eq!(out, Ok(()));
        assert_eq!(starts, vec![false, true, true]);
        let (out, starts, _) = redo(vec![timed_out(), timed_out(), timed_out()], vec![Meanwhile::Restarted, Meanwhile::Restarted, Meanwhile::Restarted]);
        assert_eq!(out, Err(Fail::Stream(TIMED_OUT.into())));
        assert_eq!(starts.len(), MAX_STARTS as usize);
    }

    #[test]
    fn a_failure_on_the_same_run_counts_as_it_is() {
        let (out, starts, said) = redo(vec![Err(Fail::Stream(TIMED_OUT.into()))], vec![Meanwhile::Same]);
        assert_eq!(out, Err(Fail::Stream(TIMED_OUT.into())));
        assert_eq!((starts, said), (vec![false], vec![]));
        // Closed by the person, or refused by the machine: it isn't looked at.
        let (out, starts, _) = redo(vec![Err(Fail::Closed)], vec![]);
        assert_eq!((out, starts), (Err(Fail::Closed), vec![false]));
        let busy = "The machine has another session open. Close it and try again.";
        let (out, starts, _) = redo(vec![Err(Fail::Other(busy.into()))], vec![]);
        assert_eq!((out, starts), (Err(Fail::Other(busy.into())), vec![false]));
    }

    #[test]
    fn a_machine_turned_off_or_deleted_meanwhile_ends_quietly() {
        let why = "The VM 'work' is off. Open it from GpuVM to turn it on.".to_string();
        let (out, starts, _) = redo(vec![Err(Fail::Stream(TIMED_OUT.into()))], vec![Meanwhile::Gone(why.clone())]);
        assert_eq!((out, starts), (Err(Fail::Off(why.clone())), vec![false]));
        let answer = |code: &str| Fail::from(Fault::of(&json!({ "ok": false, "code": code, "error": why }), ""));
        assert_eq!(answer(crate::fault::MACHINE_CLOSED), Fail::Off(why.clone()));
        assert_eq!(answer(crate::fault::NO_MACHINE), Fail::Off(why.clone()));
        assert!(matches!(answer(crate::fault::OTHER_CERTIFICATE), Fail::Other(f) if f.other_machine()));
        let said = RefCell::new(0);
        assert_eq!(judge(Run::Up(1), &looks(vec![down(), off()]), NO, NO, Duration::from_secs(60), &|_| *said.borrow_mut() += 1), Meanwhile::Gone(why));
    }

    #[test]
    fn a_viewer_closed_with_its_machine_ends_quietly_and_any_other_still_counts() {
        let closed = |seen: Vec<Look>| closed_with(&looks(seen), NO, NO);
        let gone = Fail::Off(off().gone.unwrap());
        assert_eq!(closed(vec![off()]), gone);
        // Still going down when the viewer closed.
        assert_eq!(closed(vec![down(), down(), off()]), gone);
        assert_eq!(closed(vec![up(1), up(1), off()]), gone);
        assert_eq!(closed(vec![up(1), down(), down(), off()]), gone);
        assert_eq!(closed(vec![up(1), up(1), up(1)]), Fail::Closed);
        assert_eq!(closed(vec![down(), up(2)]), Fail::Closed);
        let deleted = read_look(Ok(json!({ "ok": true, "data": [{ "name": "work", "state": "no-agent" }] })), "work");
        assert!(matches!(closed(vec![deleted]), Fail::Off(why) if why == "The VM 'work' no longer exists."));
    }

    #[test]
    fn a_machine_that_doesnt_come_back_says_how_long_it_was_waited_for() {
        let (out, _, _) = redo(vec![Err(Fail::Stream(TIMED_OUT.into()))], vec![Meanwhile::Unanswered(301)]);
        assert_eq!(out, Err(Fail::Stream(format!("{TIMED_OUT} (GpuVM waited 301 s for the machine to answer again)"))));
        let seen = RefCell::new(Vec::new());
        let waited = judge(Run::Up(1), &looks(vec![down(), down()]), NO, Duration::from_millis(20), Duration::from_millis(10), &|m| seen.borrow_mut().push(m.to_string()));
        assert!(matches!(waited, Meanwhile::Unanswered(_)), "{waited:?}");
        assert_eq!(seen.into_inner(), vec!["Waiting for the machine to answer again"]);
    }

    #[test]
    fn a_new_run_is_told_by_the_agents_connection() {
        let quiet = |_: &str| {};
        let bound = Duration::from_secs(60);
        // Windows went down and came back: a new connection.
        assert_eq!(judge(Run::Up(1), &looks(vec![down(), down(), up(2)]), NO, NO, bound, &quiet), Meanwhile::Restarted);
        // Started while Windows was coming up: its first connection is the new run.
        assert_eq!(judge(Run::Down, &looks(vec![up(5)]), NO, NO, bound, &quiet), Meanwhile::Restarted);
        // Not an agent machine (or the service didn't say): the failure counts as it is, without waiting.
        assert_eq!(judge(Run::Unknown, &looks(vec![]), NO, NO, bound, &quiet), Meanwhile::Same);
    }

    #[test]
    fn the_same_run_is_looked_at_once_more_before_the_failure_counts() {
        let quiet = |_: &str| {};
        let bound = Duration::from_secs(60);
        assert_eq!(judge(Run::Up(1), &looks(vec![up(1), up(1)]), NO, NO, bound, &quiet), Meanwhile::Same);
        // The stream failed as Windows began to go down, before the agent's connection dropped.
        assert_eq!(judge(Run::Up(1), &looks(vec![up(1), down(), up(2)]), NO, NO, bound, &quiet), Meanwhile::Restarted);
    }

    #[test]
    fn get_gpuvm_agent_answers_read_as_runs() {
        let answer = |m: Value| Ok(json!({ "type": "result", "ok": true, "data": [{ "name": "other", "state": "ready", "connectedSince": 9 }, m] }));
        assert_eq!(read_look(answer(json!({ "name": "Work", "state": "ready", "connectedSince": 1700 })), "work"), up(1700));
        assert_eq!(read_look(answer(json!({ "name": "work", "state": "no-display", "connectedSince": 1800 })), "work"), up(1800));
        assert_eq!(read_look(answer(json!({ "name": "work", "state": "starting", "connectedSince": null })), "work"), down());
        assert_eq!(read_look(answer(json!({ "name": "work", "state": "off" })), "work"), off());
        assert_eq!(read_look(answer(json!({ "name": "work", "state": "no-agent" })), "work"),
            Look { gone: Some("The VM 'work' no longer exists.".into()), run: Run::Unknown });
        assert_eq!(read_look(Ok(json!({ "ok": false, "error": "x" })), "work").run, Run::Unknown);
        assert_eq!(read_look(Err("GpuVM stopped responding.".into()), "work").run, Run::Unknown);
    }

    #[test]
    fn a_viewer_that_ends_with_an_error_failed_its_start() {
        assert_eq!(outcome_of(&json!({ "type": "first-frame" })), Ok(()));
        assert_eq!(outcome_of(&json!({ "type": "focused" })), Ok(()));
        assert_eq!(outcome_of(&json!({ "type": "error", "message": TIMED_OUT })), Err(Fail::Stream(TIMED_OUT.into())));
        assert_eq!(outcome_of(&json!({ "type": "ended", "reason": "error" })), Err(Fail::Stream("The viewer couldn't connect.".into())));
        assert_eq!(outcome_of(&json!({ "type": "stage-failed", "stage": "RTSP handshake" })), Err(Fail::Stream("Couldn't connect (RTSP handshake).".into())));
        assert_eq!(outcome_of(&json!({ "type": "ended", "reason": "closed" })), Err(Fail::Closed));
        assert_eq!(outcome_of(&json!({ "type": "closed" })), Err(Fail::Closed));
        assert!(matches!(outcome_of(&json!({ "type": "app-running" })), Err(Fail::Other(_))));
        assert!(matches!(outcome_of(&json!({ "type": "not-started", "message": "The viewer didn't respond." })), Err(Fail::Other(_))));
    }

    #[test]
    fn a_viewers_end_closes_only_a_picture_the_person_had() {
        assert!(closes("picture"));
        assert!(closes("hidden"));
        // A start still deciding (or the agent's recording, which writes nothing): its opener tells how it ended.
        for state in ["preparing", "opening", "failed", "closed", ""] {
            assert!(!closes(state), "{state}");
        }
    }
}

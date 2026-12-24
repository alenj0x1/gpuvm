// Never activated: activating a window mid-drag makes Windows cancel the drag.
// The web view can't take the drop: wry registers its drop target when the window is built, and this one is built hidden.

use serde_json::{json, Value};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{E_NOINTERFACE, E_POINTER, HWND, POINTL, RPC_E_CALL_COMPLETE};
use windows_sys::Win32::System::Com::{FORMATETC, STGMEDIUM, TYMED_HGLOBAL};
use windows_sys::Win32::System::Ole::{OleInitialize, RegisterDragDrop, ReleaseStgMedium, CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_NONE};

use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetWindowLongPtrW, RegisterClassW, SetLayeredWindowAttributes,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, GWLP_HWNDPARENT, GWL_EXSTYLE, HWND_TOP, LWA_ALPHA, MSG, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SW_HIDE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

pub const LABEL: &str = "viewer-drop";
const UNCONFIRMED: Duration = Duration::from_millis(1500);
const KEEP: usize = 20;

struct Zone {
    vm: Option<String>,
    shown_at: Option<Instant>,
    state: &'static str,
    id: Option<String>,
}
static ZONE: Mutex<Zone> = Mutex::new(Zone { vm: None, shown_at: None, state: "drag", id: None });
static HOVER: AtomicBool = AtomicBool::new(false);
static APP: Mutex<Option<AppHandle>> = Mutex::new(None);
static CATCHER: AtomicIsize = AtomicIsize::new(0);

fn zone() -> std::sync::MutexGuard<'static, Zone> {
    ZONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn drop_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(w) = app.get_webview_window(LABEL) {
        return Some(w);
    }
    let w = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into())).additional_browser_args(crate::BROWSER_ARGS).general_autofill_enabled(false)
        .title("GpuVM")
        .decorations(false)
        .transparent(true).no_redirection_bitmap(true)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true)
        .focused(false)
        .visible(false)
        .disable_drag_drop_handler()
        .build()
        .ok()?;
    if let Ok(h) = w.hwnd() {
        // SAFETY: reads the style bits of our own window.
        let ex = unsafe { GetWindowLongPtrW(h.0 as HWND, GWL_EXSTYLE) };
        // SAFETY: style bits of the same window, not a pointer: never activated by a click or by being shown.
        unsafe { SetWindowLongPtrW(h.0 as HWND, GWL_EXSTYLE, ex | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) as isize) };
    }
    Some(w)
}

fn tell(app: &AppHandle, state: &'static str, id: Option<&str>) {
    let vm = {
        let mut z = zone();
        z.state = state;
        z.id = id.map(str::to_string);
        z.vm.clone()
    };
    let _ = app.emit_to(LABEL, "viewer-drop", json!({ "vm": vm, "state": state, "id": id }));
}

pub fn on_drag(app: &AppHandle, vm: &str) {
    show_zone(app, vm, true);
}

/// `confirm`: hidden again when the drag doesn't come into it soon (a viewer's notice); the watcher hides it itself.
fn show_zone(app: &AppHandle, vm: &str, confirm: bool) {
    let Some(viewer) = crate::viewer::viewer_hwnd(vm) else { return };
    let Some((x, y, w, h)) = crate::overlay::picture_rect(viewer, vm) else { return };
    let Some(window) = drop_window(app) else { return };
    let catcher = ensure_catcher(app);
    {
        let mut z = zone();
        z.vm = Some(vm.to_string());
        z.shown_at = Some(Instant::now());
    }
    HOVER.store(false, Ordering::Relaxed);
    tell(app, "drag", None);
    if let Ok(own) = window.hwnd() {
        let show_over = |window: isize, owner: isize| {
            // SAFETY: one of our own windows, given its owner; a viewer's window that is already gone is refused.
            unsafe { SetWindowLongPtrW(window as HWND, GWLP_HWNDPARENT, owner) };
            // SAFETY: the same window, placed and shown without activating it.
            unsafe { SetWindowPos(window as HWND, HWND_TOP, x, y, w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE) };
        };
        show_over(own.0 as isize, viewer);
        if catcher != 0 {
            show_over(catcher, own.0 as isize);
        }
    }
    if !confirm {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(UNCONFIRMED);
        let stale = zone().shown_at.is_some_and(|t| t.elapsed() >= UNCONFIRMED);
        if stale && !HOVER.load(Ordering::Relaxed) {
            hide(&app);
        }
    });
}

const WATCH_EVERY: Duration = Duration::from_millis(50);
static WATCHING: AtomicBool = AtomicBool::new(false);

/// The window holding the mouse in the foreground thread, when it is OLE's drag loop (a drag of files or text from
/// any program); 0 otherwise. A window moved by its title bar or a selection drawn with the mouse never matches.
fn ole_drag_capture() -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetGUIThreadInfo, GUITHREADINFO};
    let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: a structure of ours to fill, with its size set as the call asks.
    if unsafe { GetGUIThreadInfo(0, &mut info) } == 0 || info.hwndCapture.is_null() {
        return 0;
    }
    let mut class = [0u16; 32];
    // SAFETY: a buffer of the length given, in characters; a window that is gone by now has no name.
    let n = unsafe { GetClassNameW(info.hwndCapture, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
    if String::from_utf16_lossy(&class[..n]) == "CLIPBRDWNDCLASS" { info.hwndCapture as isize } else { 0 }
}

/// The viewer runs in an AppContainer, whose windows drags from this PC's programs never reach: while a picture is
/// open GpuVM watches for a drag that comes over it and puts its own drop area there.
pub fn watch(app: &AppHandle) {
    if WATCHING.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(WATCH_EVERY);
        if !crate::viewer::any_open() {
            WATCHING.store(false, Ordering::Release);
            // A viewer that opened just now found this watcher still running: it keeps going for it.
            if crate::viewer::any_open() && !WATCHING.swap(true, Ordering::AcqRel) {
                continue;
            }
            return;
        }
        let dragging = ole_drag_capture() != 0;
        // Shown for a drag that hasn't come into the drop area yet.
        let waiting = zone().shown_at.is_some() && !HOVER.load(Ordering::Relaxed);
        if waiting {
            if !dragging || !cursor_over(CATCHER.load(Ordering::Relaxed)) {
                hide(&app);
            }
            continue;
        }
        if dragging {
            if let Some(vm) = crate::viewer::picture_at_cursor() {
                show_zone(&app, &vm, false);
            }
        }
    });
}

fn cursor_over(hwnd: isize) -> bool {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect, IsWindowVisible};
    let mut p = POINT { x: 0, y: 0 };
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: questions about our own window and the pointer, answered in structures of ours.
    unsafe {
        hwnd != 0 && IsWindowVisible(hwnd as HWND) != 0 && GetCursorPos(&mut p) != 0 && GetWindowRect(hwnd as HWND, &mut r) != 0
            && p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
    }
}

const CARD: (f64, f64) = (300.0, 76.0);
const CARD_MARGIN: f64 = 16.0;

fn show_card(app: &AppHandle, vm: &str, id: &str) {
    zone().shown_at = None;
    HOVER.store(false, Ordering::Relaxed);
    hide_catcher();
    let (Some(window), Some(viewer)) = (app.get_webview_window(LABEL), crate::viewer::viewer_hwnd(vm)) else { return hide(app) };
    let Some((x, y, w, h)) = crate::overlay::picture_rect(viewer, vm) else { return hide(app) };
    // SAFETY: a question about a window; one that is gone answers 0.
    let scale = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(viewer as HWND).max(96) } as f64 / 96.0;
    let (cw, ch, m) = ((CARD.0 * scale) as i32, (CARD.1 * scale) as i32, (CARD_MARGIN * scale) as i32);
    tell(app, "card", Some(id));
    if let Ok(own) = window.hwnd() {
        // SAFETY: our window, still owned by the viewer, moved without activation.
        unsafe { SetWindowPos(own.0 as HWND, HWND_TOP, x + w - cw - m, y + h - ch - m, cw, ch, SWP_SHOWWINDOW | SWP_NOACTIVATE) };
    }
}

fn hide_catcher() {
    let catcher = CATCHER.load(Ordering::Relaxed);
    if catcher != 0 {
        // SAFETY: our own window, alive for the app's whole life.
        unsafe { ShowWindow(catcher as HWND, SW_HIDE) };
    }
}

// Hidden with Win32: shown with Win32 without activation, Tauri still takes it for hidden and its hide() does nothing.
pub fn hide(app: &AppHandle) {
    zone().shown_at = None;
    HOVER.store(false, Ordering::Relaxed);
    hide_catcher();
    if let Some(w) = app.get_webview_window(LABEL) {
        if let Ok(own) = w.hwnd() {
            // SAFETY: our own window, just looked up.
            unsafe { ShowWindow(own.0 as HWND, SW_HIDE) };
        }
    }
}

fn dropped(app: &AppHandle, paths: Vec<String>) {
    let vm = zone().vm.clone();
    let (Some(vm), false) = (vm, paths.is_empty()) else {
        crate::diag::log_error("drop", "nothing to send: no machine or no files in the drop");
        return hide(app);
    };
    let folder = "Received";
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match start(&app, vm.clone(), paths, None, folder.to_string()).await {
            Ok(id) => show_card(&app, &vm, &id),
            Err(e) => {
                crate::diag::log_error("drop", &e);
                hide(&app)
            }
        }
    });
}

#[repr(C)]
struct DropTargetVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    drag_enter: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, POINTL, *mut u32) -> i32,
    drag_over: unsafe extern "system" fn(*mut c_void, u32, POINTL, *mut u32) -> i32,
    drag_leave: unsafe extern "system" fn(*mut c_void) -> i32,
    drop: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, POINTL, *mut u32) -> i32,
}
#[repr(C)]
struct DropTarget {
    vtbl: *const DropTargetVtbl,
}
// SAFETY: it holds only a pointer to a static table of functions, and nothing ever writes to either.
unsafe impl Sync for DropTarget {}

const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const IID_IDROPTARGET: GUID = GUID::from_u128(0x00000122_0000_0000_c000_000000000046);


static VTBL: DropTargetVtbl = DropTargetVtbl { query_interface, add_ref, release, drag_enter, drag_over, drag_leave, drop };
static TARGET: DropTarget = DropTarget { vtbl: &VTBL };

fn same_guid(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

// The interface's functions, called by OLE on the thread that registered TARGET, with the pointers IDropTarget promises.
unsafe extern "system" fn query_interface(this: *mut c_void, riid: *const GUID, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: null, or the interface asked for.
    let known = unsafe { riid.as_ref() }.is_some_and(|id| same_guid(id, &IID_IUNKNOWN) || same_guid(id, &IID_IDROPTARGET));
    // SAFETY: where the caller wants the answer (not null). TARGET is static, so there is nothing to count.
    unsafe { *out = if known { this } else { std::ptr::null_mut() } };
    if known { 0 } else { E_NOINTERFACE }
}
// TARGET is never freed: the counts are only an answer.
unsafe extern "system" fn add_ref(_: *mut c_void) -> u32 {
    2
}
unsafe extern "system" fn release(_: *mut c_void) -> u32 {
    1
}
// Only Medium integrity or above: a Low viewer taken over by the stream could drag this PC's files onto the drop area.
static SOURCE_OK: AtomicBool = AtomicBool::new(false);

fn source_trusted() -> bool {
    use windows_sys::Win32::System::Com::{CoImpersonateClient, CoRevertToSelf};
    // SAFETY: asks about the call this thread is answering, if any; undone below.
    match unsafe { CoImpersonateClient() } {
        0 => {}
        // No call to answer: the drag comes from this app itself.
        RPC_E_CALL_COMPLETE => return true,
        // A source can choose not to be identified (its calls, not ours): then it isn't trusted.
        error => {
            crate::diag::log_error("drop", &format!("couldn't tell which program the files come from: {error:#010x}"));
            return false;
        }
    }
    let level = thread_integrity();
    // SAFETY: ends the impersonation this thread began above.
    unsafe { CoRevertToSelf() };
    // SECURITY_MANDATORY_MEDIUM_RID
    level.is_some_and(|level| level >= 0x2000)
}

// The integrity level of whoever this thread is impersonating.
fn thread_integrity() -> Option<u32> {
    use windows_sys::Win32::Security::{GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel, TOKEN_MANDATORY_LABEL, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};
    let mut token = std::ptr::null_mut();
    // SAFETY: this thread, whose handle isn't closed, and a pointer of ours for the token.
    if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) } == 0 {
        return None;
    }
    let mut buf = [0u64; 16];
    let mut len = 0u32;
    // SAFETY: the token just opened, and a buffer of the size given.
    let read = unsafe { GetTokenInformation(token, TokenIntegrityLevel, buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf) as u32, &mut len) } != 0;
    // SAFETY: opened above, closed once.
    unsafe { windows_sys::Win32::Foundation::CloseHandle(token) };
    if !read {
        return None;
    }
    // SAFETY: that information is a TOKEN_MANDATORY_LABEL, for which the buffer is aligned.
    let sid = unsafe { (*buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid };
    // SAFETY: the label's SID, whole, in the same buffer.
    let count = unsafe { *GetSidSubAuthorityCount(sid) };
    // SAFETY: the same SID; the last of its parts, of which there is at least one.
    (count > 0).then(|| unsafe { *GetSidSubAuthority(sid, count as u32 - 1) })
}

unsafe extern "system" fn drag_enter(_: *mut c_void, _: *mut c_void, _: u32, _: POINTL, effect: *mut u32) -> i32 {
    let trusted = source_trusted();
    SOURCE_OK.store(trusted, Ordering::Relaxed);
    // SAFETY: OLE's own variable, valid during the call.
    unsafe { *effect = if trusted { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
    if !trusted {
        return 0;
    }
    HOVER.store(true, Ordering::Relaxed);
    zone().shown_at = None;
    if let Some(app) = APP.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        tell(&app, "over", None);
    }
    0
}
unsafe extern "system" fn drag_over(_: *mut c_void, _: u32, _: POINTL, effect: *mut u32) -> i32 {
    // SAFETY: OLE's own variable, valid during the call.
    unsafe { *effect = if SOURCE_OK.load(Ordering::Relaxed) { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
    0
}
unsafe extern "system" fn drag_leave(_: *mut c_void) -> i32 {
    if let Some(app) = APP.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        hide(&app);
    }
    0
}
unsafe extern "system" fn drop(_: *mut c_void, data: *mut c_void, _: u32, _: POINTL, effect: *mut u32) -> i32 {
    // Checked again at the drop itself (not only at the enter): a source below Medium never names files here.
    if !SOURCE_OK.swap(false, Ordering::Relaxed) || !source_trusted() {
        crate::diag::log_error("drop", "refused: the program the files came from isn't trusted");
        // SAFETY: OLE's own variable, valid during the call.
        unsafe { *effect = DROPEFFECT_NONE };
        if let Some(app) = APP.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            hide(&app);
        }
        return 0;
    }
    // SAFETY: the drop's IDataObject, which OLE holds during the call.
    let paths = unsafe { paths_of(data) };
    // SAFETY: OLE's own variable, valid during the call.
    unsafe { *effect = if paths.is_empty() { DROPEFFECT_NONE } else { DROPEFFECT_COPY } };
    if let Some(app) = APP.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        hide_catcher();
        dropped(&app, paths);
    }
    0
}

/// # Safety
/// `data` is null or an IDataObject the caller holds during the call.
unsafe fn paths_of(data: *mut c_void) -> Vec<String> {
    if data.is_null() {
        return Vec::new();
    }
    type GetData = unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> i32;
    // SAFETY: a COM object starts with the pointer to its functions; GetData comes right after IUnknown's three, and has
    // this signature.
    let get_data = unsafe { *(*data.cast::<*const GetData>()).add(3) };
    let format = FORMATETC { cfFormat: CF_HDROP, ptd: std::ptr::null_mut(), dwAspect: 1, lindex: -1, tymed: TYMED_HGLOBAL as u32 };
    let mut medium = STGMEDIUM::default();
    // SAFETY: the object it came from, and structures of ours to read and fill.
    if unsafe { get_data(data, &format, &mut medium) } != 0 {
        return Vec::new();
    }
    // Whatever was asked for, the source chooses what it answers: only this kind holds a block.
    let paths = if medium.tymed == TYMED_HGLOBAL as u32 {
        // SAFETY: what GetData filled holds a block, as its kind says, and it is ours until the release below.
        unsafe { crate::clipboard::files_of(medium.u.hGlobal) }
    } else {
        Vec::new()
    };
    // SAFETY: filled by GetData, released once.
    unsafe { ReleaseStgMedium(&mut medium) };
    paths
}

// OLE drop targets need a single-threaded apartment that runs its messages.
fn ensure_catcher(app: &AppHandle) -> isize {
    // One at a time: a viewer's notice and the watcher can both come here for the first drag, and a second window would
    // stay over the picture, with nobody to hide it.
    static MAKING: Mutex<()> = Mutex::new(());
    let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    let current = CATCHER.load(Ordering::Relaxed);
    if current != 0 {
        return current;
    }
    *APP.lock().unwrap_or_else(|e| e.into_inner()) = Some(app.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let Some(hwnd) = make_catcher() else {
            let _ = tx.send(0);
            return;
        };
        let _ = tx.send(hwnd as isize);
        let mut msg = MSG::default();
        // SAFETY: a message of ours to fill, for any window of this thread; OLE's calls come through here too.
        while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
            // SAFETY: the message just received.
            unsafe { DispatchMessageW(&msg) };
        }
    });
    let hwnd = rx.recv_timeout(Duration::from_secs(2)).unwrap_or(0);
    CATCHER.store(hwnd, Ordering::Relaxed);
    hwnd
}

// The window belongs to the thread that calls this, which has to go on receiving its messages.
fn make_catcher() -> Option<HWND> {
    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
        // SAFETY: the message as Windows gave it to this procedure.
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }
    // SAFETY: this thread's own OLE, kept for its whole life; without it the registration below fails.
    unsafe { OleInitialize(std::ptr::null_mut()) };
    let class = wide("GpuVMDropCatcher");
    let wc = WNDCLASSW { lpfnWndProc: Some(proc_), lpszClassName: class.as_ptr(), ..Default::default() };
    // SAFETY: a class with a name that ends in a NUL, copied by Windows, and a procedure that is always there.
    unsafe { RegisterClassW(&wc) };
    // SAFETY: the class just registered.
    let hwnd = unsafe {
        CreateWindowExW(WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, class.as_ptr(), class.as_ptr(), WS_POPUP,
            0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
    };
    // Alpha 1: invisible, but it still takes the pointer (a fully transparent one would let it through).
    // SAFETY: this thread's own window (a null one is refused).
    if unsafe { SetLayeredWindowAttributes(hwnd, 0, 1, LWA_ALPHA) } == 0 {
        return None;
    }
    // SAFETY: the same window, and a static object with IDropTarget's functions, which never writes to itself.
    (unsafe { RegisterDragDrop(hwnd, (&raw const TARGET).cast_mut().cast()) } == 0).then_some(hwnd)
}

#[tauri::command]
pub fn viewer_drop_state() -> Value {
    let z = zone();
    json!({ "vm": z.vm, "state": z.state, "id": z.id })
}

static TRANSFERS: Mutex<Vec<Value>> = Mutex::new(Vec::new());

fn update(app: &AppHandle, id: &str, change: impl FnOnce(&mut Value)) {
    let snapshot = {
        let mut list = TRANSFERS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(t) = list.iter_mut().find(|t| t["id"] == id) else { return };
        change(t);
        t.clone()
    };
    let _ = app.emit("transfer", snapshot);
}

fn percent_of(message: &str) -> Option<u32> {
    let rest = message.strip_prefix("Sending ")?;
    rest.split_whitespace().next()?.parse().ok()
}

#[tauri::command]
pub async fn transfer_start(app: AppHandle, vm: String, paths: Vec<String>, from: Option<String>, folder: String) -> Result<String, String> {
    start(&app, vm, paths, from, folder).await
}

async fn start(app: &AppHandle, vm: String, paths: Vec<String>, from: Option<String>, folder: String) -> Result<String, String> {
    if paths.is_empty() || paths.len() > 1000 {
        return Err("Choose between 1 and 1000 items.".into());
    }
    let from = from.filter(|f| !f.is_empty());
    let id = crate::viewer::random_hex(16)?;
    let names: Vec<String> = paths.iter().map(|p| p.rsplit(['\\', '/']).next().unwrap_or(p).to_string()).collect();
    let entry = json!({ "id": id, "vm": vm, "from": from, "names": names, "state": "running", "percent": 0, "message": "", "error": null, "items": [] });
    {
        let mut list = TRANSFERS.lock().unwrap_or_else(|e| e.into_inner());
        list.push(entry.clone());
        let ended = list.iter().filter(|t| t["state"] != "running").count();
        if ended > KEEP {
            let mut drop_n = ended - KEEP;
            list.retain(|t| if drop_n > 0 && t["state"] != "running" { drop_n -= 1; false } else { true });
        }
    }
    let _ = app.emit("transfer", entry);
    let mut args = json!({ "Name": vm, "Path": paths, "Folder": folder, "TransferId": id });
    if let Some(f) = &from {
        args["FromVM"] = json!(f);
    }
    let request = json!({ "id": id, "cmd": "Send-GpuVMFile", "args": args });
    let mut conn = tauri::async_runtime::spawn_blocking(crate::backend::connect).await.map_err(|e| e.to_string())??;
    let (app2, id2) = (app.clone(), id.clone());
    std::thread::spawn(move || {
        let result = conn.call(&request, |event| {
            if event["type"] == "progress" {
                let message = event["message"].as_str().unwrap_or("").to_string();
                update(&app2, &id2, |t| {
                    if let Some(p) = percent_of(&message) {
                        t["percent"] = json!(p);
                    }
                    t["message"] = json!(message);
                });
            }
        });
        update(&app2, &id2, |t| match result {
            Ok(r) if r["ok"] == true => {
                t["state"] = json!("done");
                t["percent"] = json!(100);
                t["items"] = r["data"][0]["items"].clone();
                t["folder"] = r["data"][0]["folder"].clone();
            }
            Ok(r) => {
                let fault = crate::fault::Fault::of(&r, "It couldn't be copied.");
                t["state"] = json!(if fault.cancelled() { "cancelled" } else { "error" });
                t["error"] = json!(fault.message);
            }
            Err(e) => {
                t["state"] = json!("error");
                t["error"] = json!(e);
            }
        });
    });
    Ok(id)
}

#[tauri::command]
pub async fn transfer_cancel(state: tauri::State<'_, crate::AppState>, id: String) -> Result<(), String> {
    if !id.chars().all(|c| c.is_ascii_hexdigit()) || id.len() != 32 {
        return Err("Unknown copy.".into());
    }
    let request = json!({ "id": crate::next_id(&state), "cmd": "Stop-GpuVMTransfer", "args": { "TransferId": id } });
    crate::into_data(crate::query(&state, request).await?).map(|_| ())
}

#[tauri::command]
pub fn transfer_list() -> Vec<Value> {
    TRANSFERS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[tauri::command]
pub fn viewer_drop_hide(app: AppHandle) {
    hide(&app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_from_the_app_itself_is_trusted() {
        assert!(std::thread::spawn(|| {
            // SAFETY: this thread's own OLE; the thread ends right after.
            unsafe { OleInitialize(std::ptr::null_mut()) };
            source_trusted()
        }).join().unwrap());
    }
}

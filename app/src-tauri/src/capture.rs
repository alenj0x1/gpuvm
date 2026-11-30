// The viewer is untrusted: only a bare, fixed-shape file name from its own Captures folder is moved, never following links.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, GetFileInformationByHandle, GetFinalPathNameByHandleW, SetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FILE_SHARE_READ,
};

const MAX_SHOT: u64 = 256 << 20;
const MAX_VIDEO: u64 = 512 << 30;
const RECENT_MAX: usize = 64;

#[derive(Clone, Default)]
struct Prefs {
    replay: bool,
    shots: Option<PathBuf>,
    videos: Option<PathBuf>,
    lang: String,
}

static PREFS: Mutex<Option<Prefs>> = Mutex::new(None);
static RECENT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[derive(Default)]
struct MachineState {
    last: Option<Value>,
    recording_since: Option<u64>,
}
static STATE: Mutex<Option<std::collections::HashMap<String, MachineState>>> = Mutex::new(None);

fn with_state<R>(vm: &str, f: impl FnOnce(&mut MachineState) -> R) -> R {
    let mut all = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(all.get_or_insert_with(Default::default).entry(vm.to_string()).or_default())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn on_recording(vm: &str, on: bool) {
    with_state(vm, |s| s.recording_since = if on { s.recording_since.or(Some(now_ms())) } else { None });
}

pub fn is_recording(vm: &str) -> bool {
    with_state(vm, |s| s.recording_since.is_some())
}

#[tauri::command]
pub fn capture_state(vm: String) -> Value {
    with_state(&vm, |s| json!({ "last": s.last.clone(), "recordingSince": s.recording_since }))
}

fn prefs() -> Prefs {
    PREFS.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

pub(crate) fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
    let mut raw: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: on success the shell allocates a NUL-terminated string that is freed with CoTaskMemFree.
    unsafe {
        if SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) != 0 || raw.is_null() {
            return None;
        }
        let len = (0..).take_while(|&i| *raw.add(i) != 0).count();
        let path = String::from_utf16_lossy(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw as _);
        Some(PathBuf::from(path))
    }
}

fn default_folder(video: bool) -> Option<PathBuf> {
    use windows_sys::Win32::UI::Shell::{FOLDERID_Pictures, FOLDERID_Videos};
    let base = known_folder(if video { &FOLDERID_Videos } else { &FOLDERID_Pictures })?;
    Some(base.join("GpuVM"))
}

fn folder(video: bool) -> Option<PathBuf> {
    let p = prefs();
    let chosen = if video { p.videos } else { p.shots };
    chosen.or_else(|| default_folder(video))
}

fn safe_name(vm: &str) -> String {
    let cleaned: String = vm.chars().filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c)).take(64).collect();
    let cleaned = cleaned.trim().trim_end_matches('.').to_string();
    if cleaned.is_empty() || cleaned.chars().all(|c| c == '.') { "GpuVM".into() } else { cleaned }
}

fn parse_name(name: &str) -> Option<(&'static str, String, &'static str)> {
    let (stem, ext) = name.rsplit_once('.')?;
    let ext = match ext { "png" => "png", "mp4" => "mp4", _ => return None };
    let mut parts = stem.split('-');
    let kind = match (parts.next()?, ext) { ("shot", "png") => "shot", ("clip", "mp4") => "clip", ("replay", "mp4") => "replay", _ => return None };
    let (date, time, n) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || date.len() != 8 || time.len() != 6 || n.is_empty() || n.len() > 4 {
        return None;
    }
    if !date.bytes().chain(time.bytes()).chain(n.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let shown = format!("{}-{}-{} {}.{}.{}", &date[..4], &date[4..6], &date[6..], &time[..2], &time[2..4], &time[4..]);
    Some((kind, shown, ext))
}

fn final_path(file: &std::fs::File) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    // SAFETY: valid handle and buffer of the given length.
    let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle() as _, buf.as_mut_ptr(), buf.len() as u32, FILE_NAME_NORMALIZED) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..n]).to_lowercase())
}

fn open_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    const DELETE: u32 = 0x0001_0000;
    const GENERIC_READ: u32 = 0x8000_0000;
    std::fs::OpenOptions::new()
        .read(true)
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn take(vm: &str, name: &str) -> Result<(PathBuf, &'static str), String> {
    let (kind, shown, ext) = parse_name(name).ok_or("name")?;
    let captures = crate::sandbox::data_of(vm).ok_or("folder")?.join("Captures");
    let source = captures.join(name);
    // A junction anywhere on the way (the viewer can replace its own folders) would show up as another path.
    let expected = format!("\\\\?\\{}", source.to_string_lossy()).to_lowercase();
    let mut file = open_no_follow(&source).map_err(|_| "open")?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: valid handle and out struct.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
        return Err("open".into());
    }
    let size = ((info.nFileSizeHigh as u64) << 32) | info.nFileSizeLow as u64;
    let real = final_path(&file).ok_or("open")?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | 0x10) != 0 || info.nNumberOfLinks != 1 || real != expected {
        return Err("link".into());
    }
    if size == 0 || size > if ext == "png" { MAX_SHOT } else { MAX_VIDEO } {
        return Err("size".into());
    }
    let mut head = [0u8; 12];
    file.read_exact(&mut head).map_err(|_| "read")?;
    let ok = if ext == "png" { head[..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] } else { &head[4..8] == b"ftyp" };
    if !ok {
        return Err("format".into());
    }

    let base = folder(ext == "mp4").ok_or("folder")?.join(safe_name(vm));
    std::fs::create_dir_all(&base).map_err(|_| "folder")?;
    let stem = format!("{} {}", safe_name(vm), shown);
    let (mut out, target) = (1..100)
        .find_map(|i| {
            let file_name = if i == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({i}).{ext}") };
            let p = base.join(file_name);
            std::fs::OpenOptions::new().write(true).create_new(true).open(&p).ok().map(|f| (f, p))
        })
        .ok_or("exists")?;
    let copied = (|| -> std::io::Result<()> {
        out.write_all(&head)?;
        let mut buf = vec![0u8; 1 << 20];
        let mut total = head.len() as u64;
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > size {
                return Err(std::io::Error::other("grew"));
            }
            out.write_all(&buf[..n])?;
        }
        out.flush()
    })();
    drop(out);
    if copied.is_err() {
        let _ = std::fs::remove_file(&target);
        return Err("copy".into());
    }
    // Made of what the guest sent: marked as from the internet, like a delivery.
    let mut zone = target.clone().into_os_string();
    zone.push(":Zone.Identifier");
    // Unmarked, it would open as a file of this PC: without the mark it isn't kept.
    if std::fs::write(&zone, "[ZoneTransfer]\r\nZoneId=3\r\n").is_err() {
        let _ = std::fs::remove_file(&target);
        return Err("zone".into());
    }
    // The viewer's copy is deleted through the handle that was read (the same file, whatever its name says now).
    let mut disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: valid handle opened with DELETE access; the struct outlives the call.
    unsafe {
        SetFileInformationByHandle(file.as_raw_handle() as _, FileDispositionInfo, &mut disposition as *mut _ as _, std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32);
    }
    let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    recent.push(target.clone());
    let excess = recent.len().saturating_sub(RECENT_MAX);
    recent.drain(..excess);
    Ok((target, kind))
}

fn clean_thumb(v: &Value) -> Value {
    let Some(s) = v.as_str() else { return Value::Null };
    let Some(data) = s.strip_prefix("data:image/jpeg;base64,") else { return Value::Null };
    if data.len() > 13000 || !data.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=') {
        return Value::Null;
    }
    Value::String(s.to_string())
}

pub fn on_file(app: &AppHandle, vm: &str, msg: &Value) {
    static BUSY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    use std::sync::atomic::Ordering::SeqCst;
    if BUSY.fetch_add(1, SeqCst) >= 4 {
        BUSY.fetch_sub(1, SeqCst);
        return;
    }
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) { BUSY.fetch_sub(1, SeqCst); }
    }
    let (app, vm, msg) = (app.clone(), vm.to_string(), msg.clone());
    std::thread::spawn(move || {
        let _done = Done;
        let name = msg["file"].as_str().unwrap_or("");
        if crate::lock::has_lock(&vm) {
            into_vault(&app, &vm, name, &msg);
            return;
        }
        match take(&vm, name) {
            Ok((path, kind)) => {
                let shown = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let saved = json!({
                    "vm": vm, "kind": kind, "path": path.to_string_lossy(), "name": shown,
                    "thumb": clean_thumb(&msg["thumb"]),
                    "durationMs": msg["durationMs"].as_f64().unwrap_or(0.0).max(0.0),
                    "width": msg["width"].as_u64().unwrap_or(0).min(16384), "height": msg["height"].as_u64().unwrap_or(0).min(16384),
                    "bytes": std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                    "at": now_ms(),
                });
                with_state(&vm, |s| s.last = Some(saved.clone()));
                let _ = app.emit("capture-saved", saved.clone());
                crate::agent::on_capture_saved(&app, &vm, &saved);
            }
            Err(reason) => {
                let _ = app.emit("viewer", json!({ "vm": vm, "msg": { "type": "capture-error", "kind": "move", "reason": reason } }));
            }
        }
    });
}

// A machine with a lock keeps its captures in its vault: the service moves the viewer's file in (or deletes it when
// the vault is closed); the app never copies it to Pictures. Exporting one is the explicit Export-GpuVMCapture.
fn into_vault(app: &AppHandle, vm: &str, name: &str, msg: &Value) {
    let Some((kind, _, _)) = parse_name(name) else { return };
    let Some(source) = crate::sandbox::data_of(vm).map(|d| d.join("Captures").join(name)) else { return };
    match crate::lock::save_capture(vm, &source) {
        Ok(kept) => {
            let saved = json!({
                "vm": vm, "kind": kind, "path": Value::Null, "inVault": true, "name": kept["file"], "bytes": kept["bytes"],
                "thumb": clean_thumb(&msg["thumb"]), "durationMs": msg["durationMs"].as_f64().unwrap_or(0.0).max(0.0),
                "width": msg["width"].as_u64().unwrap_or(0).min(16384), "height": msg["height"].as_u64().unwrap_or(0).min(16384), "at": now_ms(),
            });
            with_state(vm, |s| s.last = Some(saved.clone()));
            let _ = app.emit("capture-saved", saved.clone());
            crate::agent::on_capture_saved(app, vm, &saved);
        }
        Err(_) => {
            if let Ok(file) = open_no_follow(&source) {
                delete_through(&file);
            }
            let _ = app.emit("viewer", json!({ "vm": vm, "msg": { "type": "capture-error", "kind": "move", "reason": "locked" } }));
        }
    }
}

fn delete_through(file: &std::fs::File) {
    let mut disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: valid handle opened with DELETE access; the struct outlives the call.
    unsafe {
        SetFileInformationByHandle(file.as_raw_handle() as _, FileDispositionInfo, &mut disposition as *mut _ as _, std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32);
    }
}

/// A locked machine: its last capture is forgotten, and when its viewer isn't open the unclaimed and partial capture
/// files in its viewer's folder go too (only then is it sure none is being written).
pub fn forget(vm: &str) {
    if let Some(all) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        all.remove(vm);
    }
    if crate::viewer::sandbox_of(vm).is_some() {
        return;
    }
    let Some(dir) = crate::sandbox::data_of(vm).map(|d| d.join("Captures")) else { return };
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let leftover = parse_name(&name).is_some() || name.strip_suffix(".part").is_some_and(|n| parse_name(n).is_some());
        if leftover && e.file_type().is_ok_and(|t| t.is_file()) {
            if let Ok(file) = open_no_follow(&e.path()) {
                delete_through(&file);
            }
        }
    }
}

// A capture or a partial one, by the viewer's names: what the folder is for (the rest is the viewer's own).
fn capture_file(name: &str) -> Option<bool> {
    let whole = name.strip_suffix(".part").unwrap_or(name);
    parse_name(whole).map(|(_, _, ext)| ext == "mp4")
}

/// The captures the viewers' shared folder of earlier versions still holds (never claimed, or partial), moved into
/// `recovered` in GpuVM's Pictures and Videos folders before that folder goes: they belong to no machine it can name
/// (one may be locked), and a person's files are never deleted quietly. True when none is left there.
pub fn recover_legacy(viewer: &Path) -> bool {
    recover_into(viewer, &|video| default_folder(video).map(|f| f.join("recovered")))
}

fn recover_into(viewer: &Path, to: &dyn Fn(bool) -> Option<PathBuf>) -> bool {
    let mut left = false;
    for dir in ["Captures", "Temp"].map(|d| viewer.join(d)) {
        // A link in place of the folder (or of anything in it) goes itself, never what it points to.
        if is_link(&dir) {
            left |= !remove_link(&dir);
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            if is_link(&path) {
                left |= !remove_link(&path);
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(video) = capture_file(&name) else { continue };
            if to(video).ok_or("folder").and_then(|base| recover_one(&path, &name, &base)).is_err() {
                left = true;
            }
        }
    }
    !left
}

fn is_link(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

// Opened as the reparse point itself (never its target) and deleted when that handle closes.
fn remove_link(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_DELETE, FILE_SHARE_WRITE};
    const DELETE: u32 = 0x0001_0000;
    let opened = std::fs::OpenOptions::new()
        .access_mode(DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_DELETE_ON_CLOSE)
        .open(path);
    drop(opened);
    std::fs::symlink_metadata(path).is_err()
}

fn recover_one(source: &Path, name: &str, base: &Path) -> Result<PathBuf, &'static str> {
    let expected = format!("\\\\?\\{}", source.to_string_lossy()).to_lowercase();
    let mut file = open_no_follow(source).map_err(|_| "open")?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: valid handle and out struct.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
        return Err("open");
    }
    if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | 0x10) != 0 {
        return Err("link");
    }
    // A second name of a file kept elsewhere: only this name goes (the file and its other names stay), never copied.
    if info.nNumberOfLinks != 1 {
        delete_through(&file);
        drop(file);
        return if std::fs::symlink_metadata(source).is_err() { Ok(PathBuf::new()) } else { Err("link") };
    }
    if final_path(&file).as_deref() != Some(expected.as_str()) {
        return Err("link");
    }
    std::fs::create_dir_all(base).map_err(|_| "folder")?;
    let (stem, ext) = name.split_once('.').unwrap_or((name, ""));
    let (mut out, target) = (1..1000)
        .find_map(|i| {
            let file_name = if i == 1 { name.to_string() } else { format!("{stem} ({i}).{ext}") };
            let p = base.join(file_name);
            std::fs::OpenOptions::new().write(true).create_new(true).open(&p).ok().map(|f| (f, p))
        })
        .ok_or("exists")?;
    let copied = std::io::copy(&mut file, &mut out).and_then(|_| out.flush());
    drop(out);
    let mut zone = target.clone().into_os_string();
    zone.push(":Zone.Identifier");
    if copied.is_err() || std::fs::write(&zone, "[ZoneTransfer]\r\nZoneId=3\r\n").is_err() {
        let _ = std::fs::remove_file(&target);
        return Err("copy");
    }
    delete_through(&file);
    Ok(target)
}

pub fn setup_message() -> Value {
    let p = prefs();
    json!({ "type": "capture-setup", "replay": p.replay, "seconds": 30, "lang": if p.lang == "en" { "en" } else { "es" } })
}

fn check_dir(dir: Option<String>) -> Result<Option<PathBuf>, String> {
    match dir.filter(|d| !d.trim().is_empty()) {
        None => Ok(None),
        Some(d) => {
            let p = PathBuf::from(d);
            if p.is_absolute() && p.is_dir() { Ok(Some(p)) } else { Err("That folder doesn't exist.".into()) }
        }
    }
}

#[tauri::command]
pub fn set_capture_prefs(replay: bool, shots_dir: Option<String>, videos_dir: Option<String>, lang: String) -> Result<(), String> {
    let next = Prefs { replay, shots: check_dir(shots_dir)?, videos: check_dir(videos_dir)?, lang };
    *PREFS.lock().unwrap_or_else(|e| e.into_inner()) = Some(next);
    crate::viewer::broadcast(&setup_message());
    Ok(())
}

pub fn windows_decodes(fourcc: &[u8; 4]) -> bool {
    use windows_sys::core::GUID;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    #[repr(C)]
    struct TypeInfo { major: GUID, sub: GUID }
    #[link(name = "mfplat")]
    extern "system" {
        fn MFTEnumEx(category: GUID, flags: u32, input: *const TypeInfo, output: *const TypeInfo, activates: *mut *mut *mut core::ffi::c_void, count: *mut u32) -> i32;
    }
    // MFT_CATEGORY_VIDEO_DECODER, MFMediaType_Video, and the format's FOURCC GUID (MFVideoFormat_HEVC = 'HEVC').
    let category = GUID { data1: 0xd6c02d4b, data2: 0x6833, data3: 0x45b4, data4: [0x97, 0x1a, 0x05, 0xa4, 0xb0, 0x4b, 0xab, 0x91] };
    let base = [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71];
    let video = GUID { data1: 0x73646976, data2: 0, data3: 0x10, data4: base };
    let input = TypeInfo { major: video, sub: GUID { data1: u32::from_le_bytes(*fourcc), data2: 0, data3: 0x10, data4: base } };
    let mut list: *mut *mut core::ffi::c_void = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: MFTEnumEx fills a CoTaskMem array of IMFActivate pointers; each is released and the array freed.
    unsafe {
        let hr = MFTEnumEx(category, 0x3f /* MFT_ENUM_FLAG_ALL */, &input, std::ptr::null(), &mut list, &mut count);
        if hr != 0 || list.is_null() {
            return false;
        }
        for i in 0..count as usize {
            let item = *list.add(i);
            if !item.is_null() {
                // IUnknown::Release, the third entry of the vtable.
                let vtbl = *(item as *const *const usize);
                let release: extern "system" fn(*mut core::ffi::c_void) -> u32 = std::mem::transmute(*vtbl.add(2));
                release(item);
            }
        }
        CoTaskMemFree(list as _);
    }
    count > 0
}

#[tauri::command]
pub fn capture_folders() -> Value {
    json!({
        "shots": folder(false).map(|p| p.to_string_lossy().to_string()),
        "videos": folder(true).map(|p| p.to_string_lossy().to_string()),
        "hevc": windows_decodes(b"HEVC"),
        "av1": windows_decodes(b"AV01"),
    })
}

#[tauri::command]
pub fn capture_get_hevc() -> Result<(), String> {
    shell_open(Path::new("ms-windows-store://pdp/?ProductId=9NMZLZ57R3T7"))
}

fn shell_open(target: &Path) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let verb = wide("open".as_ref());
    let file = wide(target.as_os_str());
    // SAFETY: NUL-terminated strings that live through the call.
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
    if r as isize > 32 { Ok(()) } else { Err("Couldn't open it.".into()) }
}

fn recent(path: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(path);
    if RECENT.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|r| r == &p) && p.is_file() {
        Ok(p)
    } else {
        Err("That file is no longer there.".into())
    }
}

#[tauri::command]
pub fn capture_open(path: String) -> Result<(), String> {
    shell_open(&recent(&path)?)
}

#[tauri::command]
pub fn capture_reveal(path: String) -> Result<(), String> {
    let p = recent(&path)?;
    let explorer = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows")).join("explorer.exe");
    use std::os::windows::process::CommandExt;
    // Explorer reads `/select,"path"`; the usual quoting of the whole argument opens Documents instead.
    let mut arg = std::ffi::OsString::from("/select,\"");
    arg.push(p.as_os_str());
    arg.push("\"");
    std::process::Command::new(explorer).raw_arg(arg).spawn().map(|_| ()).map_err(|_| "Couldn't open File Explorer.".into())
}

#[tauri::command]
pub fn capture_open_folder(video: bool) -> Result<(), String> {
    let dir = folder(video).ok_or("The folder wasn't found.")?;
    std::fs::create_dir_all(&dir).map_err(|_| "Couldn't create the folder.".to_string())?;
    shell_open(&dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(parse_name("shot-20261118-210413-1.png").map(|n| n.1), Some("2026-11-18 21.04.13".into()));
        assert!(parse_name("clip-20261118-210413-12.mp4").is_some());
        assert!(parse_name("replay-20261118-210413-9999.mp4").is_some());
        for bad in ["shot-20261118-210413-1.mp4", "clip-20261118-210413-1.png", "..\\x.png", "shot-2026111-210413-1.png",
                    "shot-20261118-210413-1.png.part", "shot-20261118-210413-12345.png", "shot-20261118-210413-1-2.png",
                    "shot-2026111a-210413-1.png", "C:\\x\\shot-20261118-210413-1.png", "shot-20261118-210413-.png"] {
            assert!(parse_name(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn machine_names() {
        assert_eq!(safe_name("win11-pruebas"), "win11-pruebas");
        assert_eq!(safe_name("a/b:c*"), "abc");
        assert_eq!(safe_name(".."), "GpuVM");
        assert_eq!(safe_name("  "), "GpuVM");
    }

    #[test]
    fn decoders() {
        assert!(windows_decodes(b"H264"));
        let _ = windows_decodes(b"HEVC");
        assert!(!windows_decodes(b"ZZZZ"));
    }

    #[test]
    fn thumbs() {
        assert!(clean_thumb(&json!("data:image/jpeg;base64,/9j/4AAQ==")).is_string());
        assert!(clean_thumb(&json!("data:image/svg+xml;base64,PHN2Zz4=")).is_null());
        assert!(clean_thumb(&json!("data:image/jpeg;base64,\"><script>")).is_null());
        assert!(clean_thumb(&json!(format!("data:image/jpeg;base64,{}", "A".repeat(20000)))).is_null());
    }

    #[test]
    fn captures_left_in_the_shared_folder_are_moved_never_deleted() {
        // The long form of the path: a file is moved only from where its real path says it is.
        let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let temp = PathBuf::from(temp.to_string_lossy().trim_start_matches(r"\\?\"));
        let root = temp.join(format!("gpuvm-recover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (viewer, out) = (root.join("Viewer"), root.join("out"));
        std::fs::create_dir_all(viewer.join("Captures")).unwrap();
        std::fs::create_dir_all(viewer.join("Temp")).unwrap();
        std::fs::write(viewer.join("Captures").join("shot-20261129-101010-1.png"), b"png").unwrap();
        std::fs::write(viewer.join("Temp").join("clip-20261129-101010-2.mp4.part"), b"part").unwrap();
        std::fs::write(viewer.join("Captures").join("notes.txt"), b"x").unwrap();
        std::fs::create_dir_all(out.join("shots")).unwrap();
        std::fs::write(out.join("shots").join("shot-20261129-101010-1.png"), b"older").unwrap();
        let to = |video: bool| Some(out.join(if video { "videos" } else { "shots" }));
        assert!(recover_into(&viewer, &to));
        assert_eq!(std::fs::read(out.join("shots").join("shot-20261129-101010-1 (2).png")).unwrap(), b"png", "a file already there is never replaced");
        assert_eq!(std::fs::read(out.join("shots").join("shot-20261129-101010-1.png")).unwrap(), b"older");
        assert_eq!(std::fs::read(out.join("videos").join("clip-20261129-101010-2.mp4.part")).unwrap(), b"part");
        assert!(std::fs::read_to_string(out.join("videos").join("clip-20261129-101010-2.mp4.part:Zone.Identifier")).unwrap().contains("ZoneId=3"));
        assert!(!viewer.join("Captures").join("shot-20261129-101010-1.png").exists() && !viewer.join("Temp").join("clip-20261129-101010-2.mp4.part").exists());
        assert!(viewer.join("Captures").join("notes.txt").exists(), "only captures are taken");
        // Without a folder to go to, nothing moves and the shared folder is kept.
        std::fs::write(viewer.join("Captures").join("replay-20261129-101010-3.mp4"), b"r").unwrap();
        assert!(!recover_into(&viewer, &|_| None));
        assert!(viewer.join("Captures").join("replay-20261129-101010-3.mp4").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    // Links put in the shared folder (in place of a capture, or of the folder itself) are removed, never followed.
    #[test]
    fn links_in_the_shared_folder_go_and_what_they_point_to_stays() {
        let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let temp = PathBuf::from(temp.to_string_lossy().trim_start_matches(r"\\?\"));
        let root = temp.join(format!("gpuvm-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (viewer, target, out) = (root.join("Viewer"), root.join("target"), root.join("out"));
        std::fs::create_dir_all(viewer.join("Captures")).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep.txt"), b"x").unwrap();
        std::fs::write(target.join("shot-20261129-101010-1.png"), b"png").unwrap();
        let junction = |link: &Path| {
            std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(&target).output().unwrap().status.success()
        };
        // A junction in place of Temp, and one with a capture's name inside Captures.
        assert!(junction(&viewer.join("Temp")));
        assert!(junction(&viewer.join("Captures").join("clip-20261129-101010-2.mp4")));
        // A hard link with a capture's name: a second name of a file kept elsewhere.
        std::fs::hard_link(target.join("shot-20261129-101010-1.png"), viewer.join("Captures").join("shot-20261129-101010-4.png")).unwrap();
        let symlink = std::os::windows::fs::symlink_file(target.join("shot-20261129-101010-1.png"), viewer.join("Captures").join("shot-20261129-101010-3.png")).is_ok();
        let to = |video: bool| Some(out.join(if video { "videos" } else { "shots" }));
        assert!(recover_into(&viewer, &to), "a link kept the shared folder from going");
        assert!(std::fs::symlink_metadata(viewer.join("Temp")).is_err());
        assert!(std::fs::symlink_metadata(viewer.join("Captures").join("clip-20261129-101010-2.mp4")).is_err());
        if symlink {
            assert!(std::fs::symlink_metadata(viewer.join("Captures").join("shot-20261129-101010-3.png")).is_err());
        } else {
            eprintln!("symbolic links aren't allowed here: that case is skipped");
        }
        assert!(std::fs::symlink_metadata(viewer.join("Captures").join("shot-20261129-101010-4.png")).is_err(), "the hard link's name stayed");
        assert!(target.join("keep.txt").exists(), "a link's target was touched");
        assert_eq!(std::fs::read(target.join("shot-20261129-101010-1.png")).unwrap(), b"png", "the hard-linked file lost its data");
        assert!(!out.exists(), "something was copied through a link");
        let _ = std::fs::remove_dir_all(&root);
    }
}

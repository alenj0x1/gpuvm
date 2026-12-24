// Only from the PC to the machines, kept in memory only while a machine is open; copies marked private are skipped.

use base64::Engine;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows_sys::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, HWND_MESSAGE, MSG, WM_CLIPBOARDUPDATE,
    WNDCLASSW,
};

const KEEP: usize = 8;
const MAX_TEXT: usize = 1 << 20;
const MAX_IMAGE: usize = 30 << 20;
const MAX_THUMB: usize = 1 << 20;

enum Payload {
    Text(String),
    Png(Vec<u8>),
    Files(Vec<String>),
}

struct Item {
    id: u64,
    payload: Payload,
    view: Value,
}

static ITEMS: Mutex<Vec<Item>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);
static AUTO: Mutex<Option<String>> = Mutex::new(None);
static APP: Mutex<Option<AppHandle>> = Mutex::new(None);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn start(app: &AppHandle) {
    {
        let mut slot = APP.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return;
        }
        *slot = Some(app.clone());
    }
    std::thread::spawn(listen);
}

// A window that hears of every new copy, on a thread of its own for the app's whole life.
fn listen() {
    let class = wide("GpuVMClipboard");
    let wc = WNDCLASSW { lpfnWndProc: Some(proc_), lpszClassName: class.as_ptr(), ..Default::default() };
    // SAFETY: a class with a name that ends in a NUL, copied by Windows, and a procedure that is always there.
    unsafe { RegisterClassW(&wc) };
    // SAFETY: the class just registered; it belongs to this thread, which receives its messages below.
    let hwnd = unsafe {
        CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
    };
    // SAFETY: this thread's own window.
    if hwnd.is_null() || unsafe { AddClipboardFormatListener(hwnd) } == 0 {
        crate::diag::log_error("clipboard", &format!("what is copied on this PC can't be seen: {}", std::io::Error::last_os_error()));
        return;
    }
    let mut msg = MSG::default();
    // SAFETY: a message of ours to fill, for any window of this thread.
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        // SAFETY: the message just received.
        unsafe { DispatchMessageW(&msg) };
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_CLIPBOARDUPDATE {
        if crate::viewer::any_open() {
            if let Some(payload) = read(hwnd) {
                add(payload);
            }
        }
        return 0;
    }
    // SAFETY: the message as Windows gave it to this procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// The clipboard, open on this thread, which is the one that has to close it: closed on drop.
struct Clipboard(std::marker::PhantomData<*const ()>);

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: opened by this thread (the value can't go to another).
        unsafe { CloseClipboard() };
    }
}

impl Clipboard {
    /// For a window of this thread, or none. Another program can have it open for a moment.
    fn open(window: HWND) -> Option<Clipboard> {
        for _ in 0..10 {
            // SAFETY: a window handle, which Windows checks, or null.
            if unsafe { OpenClipboard(window) } != 0 {
                return Some(Clipboard(std::marker::PhantomData));
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        None
    }

    fn has(&self, format: u32) -> bool {
        // SAFETY: only a number, which Windows checks.
        unsafe { IsClipboardFormatAvailable(format) != 0 }
    }

    fn bytes(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: null, or a block the clipboard keeps while it is open, copied before that ends. Only asked for formats
        // that are memory.
        unsafe { global_bytes(GetClipboardData(format)) }
    }

    fn files(&self) -> Vec<String> {
        // SAFETY: as in bytes().
        unsafe { files_of(GetClipboardData(CF_HDROP as u32)) }
    }

    fn empty(&self) {
        // SAFETY: this thread has the clipboard open.
        unsafe { EmptyClipboard() };
    }

    /// Puts a copy of `bytes` under `format`.
    fn put(&self, format: u32, bytes: &[u8]) -> bool {
        // SAFETY: a new block, freed below unless the clipboard takes it.
        let block = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) };
        // A null one is never passed on: it would mean the data comes later.
        if block.is_null() {
            return false;
        }
        // SAFETY: the block just made.
        let memory = unsafe { GlobalLock(block) } as *mut u8;
        if !memory.is_null() {
            // SAFETY: the block, locked, has at least this length, and nothing else points into it.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), memory, bytes.len()) };
            // SAFETY: locked above, once.
            unsafe { GlobalUnlock(block) };
            // SAFETY: a movable block, unlocked. Taken, it is Windows' and isn't touched here again.
            if !unsafe { SetClipboardData(format, block) }.is_null() {
                return true;
            }
            // SAFETY: refused, so still ours.
            let memory = unsafe { GlobalLock(block) } as *mut u8;
            if !memory.is_null() {
                // SAFETY: the same block, locked, with this many bytes written above.
                wipe(unsafe { std::slice::from_raw_parts_mut(memory, bytes.len()) });
                // SAFETY: locked just above, once.
                unsafe { GlobalUnlock(block) };
            }
        }
        // SAFETY: still ours: the clipboard was never given it or refused it.
        unsafe { GlobalFree(block) };
        false
    }
}

fn format(name: &str) -> u32 {
    // SAFETY: a name that ends in a NUL, alive during the call.
    unsafe { RegisterClipboardFormatW(wide(name).as_ptr()) }
}

// Goes up with every change to the clipboard, of any program.
fn changes() -> u32 {
    // SAFETY: a call without arguments.
    unsafe { GetClipboardSequenceNumber() }
}

fn private(clipboard: &Clipboard) -> bool {
    if ["ExcludeClipboardContentFromMonitorProcessing", "Clipboard Viewer Ignore"].iter().any(|name| clipboard.has(format(name))) {
        return true;
    }
    let history = format("CanIncludeInClipboardHistory");
    clipboard.has(history) && clipboard.bytes(history).is_some_and(|b| b.len() >= 4 && u32::from_le_bytes([b[0], b[1], b[2], b[3]]) == 0)
}

/// # Safety
/// `block` is null or a global block nobody frees or changes during the call.
unsafe fn global_bytes(block: HGLOBAL) -> Option<Vec<u8>> {
    if block.is_null() {
        return None;
    }
    // SAFETY: the caller's block.
    let (size, memory) = unsafe { (GlobalSize(block), GlobalLock(block) as *const u8) };
    if memory.is_null() {
        return None;
    }
    // SAFETY: the block, locked, up to the size Windows says it has.
    let bytes = unsafe { std::slice::from_raw_parts(memory, size) }.to_vec();
    // SAFETY: locked above, once.
    unsafe { GlobalUnlock(block) };
    Some(bytes)
}

fn read(hwnd: HWND) -> Option<Payload> {
    let clipboard = Clipboard::open(hwnd)?;
    if private(&clipboard) {
        return None;
    }
    if clipboard.has(CF_HDROP as u32) {
        let files = clipboard.files();
        return (!files.is_empty()).then_some(Payload::Files(files));
    }
    let png = format("PNG");
    if clipboard.has(png) {
        if let Some(bytes) = clipboard.bytes(png) {
            if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() <= MAX_IMAGE {
                return Some(Payload::Png(bytes));
            }
        }
    }
    if clipboard.has(CF_DIB as u32) {
        if let Some(png) = clipboard.bytes(CF_DIB as u32).and_then(|dib| dib_to_png(&dib)) {
            return Some(Payload::Png(png));
        }
    }
    if clipboard.has(CF_UNICODETEXT as u32) {
        let bytes = clipboard.bytes(CF_UNICODETEXT as u32)?;
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
        let text = String::from_utf16_lossy(&units);
        return (!text.trim().is_empty() && text.len() <= MAX_TEXT).then_some(Payload::Text(text));
    }
    None
}

/// The files a CF_HDROP block lists, at most 1000.
///
/// # Safety
/// `block` is null or a global block nobody frees or changes during the call.
pub(crate) unsafe fn files_of(block: HGLOBAL) -> Vec<String> {
    // SAFETY: the caller's block.
    if !unsafe { global_bytes(block) }.is_some_and(|bytes| whole_file_list(&bytes)) {
        return Vec::new();
    }
    let drop: HDROP = block;
    // SAFETY: a block whose list ends inside it, just checked; no buffer, so it only counts.
    let count = unsafe { DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0) };
    (0..count.min(1000))
        .map(|i| {
            // SAFETY: the same block; no buffer, so it only answers the length without the NUL.
            let len = unsafe { DragQueryFileW(drop, i, std::ptr::null_mut(), 0) } as usize;
            let mut buf = vec![0u16; len + 1];
            // SAFETY: the same block, and a buffer of the length given, in characters.
            unsafe { DragQueryFileW(drop, i, buf.as_mut_ptr(), buf.len() as u32) };
            String::from_utf16_lossy(&buf[..len])
        })
        .collect()
}

// Another program wrote the block, and DragQueryFileW is given no size: it reads names until an empty one, which has
// to come before the block ends.
fn whole_file_list(block: &[u8]) -> bool {
    let number = |at: usize| block.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    // DROPFILES: where the names start, a point and its flag, and whether the names are UTF-16.
    let (Some(start), Some(wide)) = (number(0), number(16)) else { return false };
    let Some(names) = block.get(start as usize..) else { return false };
    let mut after_nul = true;
    for unit in names.chunks_exact(if wide != 0 { 2 } else { 1 }) {
        let nul = unit.iter().all(|&b| b == 0);
        if nul && after_nul {
            return true;
        }
        after_nul = nul;
    }
    false
}

fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |o: usize| dib.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let header = u32_at(0)? as usize;
    let width = u32_at(4)? as i32;
    let height = u32_at(8)? as i32;
    let bpp = u16::from_le_bytes([*dib.get(14)?, *dib.get(15)?]);
    let compression = u32_at(16)?;
    if width <= 0 || height == 0 || width > 16384 || height.unsigned_abs() > 16384 || !(bpp == 24 || bpp == 32) || !(compression == 0 || compression == 3) {
        return None;
    }
    // BI_BITFIELDS with the old header: three masks follow it.
    let masks = if compression == 3 && header == 40 { 12 } else { 0 };
    let start = header + masks;
    let (w, h) = (width as usize, height.unsigned_abs() as usize);
    let stride = (w * bpp as usize / 8 + 3) & !3;
    if dib.len() < start + stride * h {
        return None;
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        // Bottom-up unless the height is negative.
        let row = if height > 0 { h - 1 - y } else { y };
        let line = &dib[start + row * stride..];
        for x in 0..w {
            let p = &line[x * bpp as usize / 8..];
            rgba.extend_from_slice(&[p[2], p[1], p[0], if bpp == 32 && header > 40 { p[3] } else { 255 }]);
        }
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&rgba).ok()?;
    }
    (out.len() <= MAX_IMAGE).then_some(out)
}

fn png_size(png: &[u8]) -> (u32, u32) {
    let at = |o: usize| png.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0);
    (at(16), at(20))
}

fn view_of(id: u64, payload: &Payload) -> Value {
    match payload {
        Payload::Text(text) => {
            let preview: String = text.chars().take(300).collect();
            json!({ "id": id, "kind": "text", "text": preview, "chars": text.chars().count() })
        }
        Payload::Png(png) => {
            let (w, h) = png_size(png);
            let thumb = (png.len() <= MAX_THUMB).then(|| format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)));
            json!({ "id": id, "kind": "image", "width": w, "height": h, "bytes": png.len(), "thumb": thumb })
        }
        Payload::Files(files) => {
            let names: Vec<&str> = files.iter().map(|f| f.rsplit('\\').next().unwrap_or(f)).collect();
            let bytes: u64 = files.iter().filter_map(|f| std::fs::metadata(f).ok()).filter(|m| m.is_file()).map(|m| m.len()).sum();
            json!({ "id": id, "kind": "files", "names": names, "count": files.len(), "bytes": bytes })
        }
    }
}

fn same(a: &Payload, b: &Payload) -> bool {
    match (a, b) {
        (Payload::Text(x), Payload::Text(y)) => x == y,
        (Payload::Png(x), Payload::Png(y)) => x == y,
        (Payload::Files(x), Payload::Files(y)) => x == y,
        _ => false,
    }
}

fn add(payload: Payload) {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let view = view_of(id, &payload);
    let auto = AUTO.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let auto_send = auto.is_some() && !matches!(payload, Payload::Files(_));
    {
        let mut items = ITEMS.lock().unwrap_or_else(|e| e.into_inner());
        items.retain(|i| !same(&i.payload, &payload));
        items.insert(0, Item { id, payload, view });
        items.truncate(KEEP);
    }
    let app = APP.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(app) = app {
        let _ = app.emit("clipboard", list());
        if let (true, Some(vm)) = (auto_send, auto) {
            tauri::async_runtime::spawn(async move {
                let result = send(vm.clone(), id, String::new()).await;
                let _ = app.emit("clipboard-sent", json!({ "id": id, "vm": vm, "error": result.err() }));
            });
        }
    }
}

fn list() -> Vec<Value> {
    ITEMS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|i| i.view.clone()).collect()
}

pub fn clear() {
    ITEMS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    *AUTO.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if let Some(app) = APP.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        let _ = app.emit("clipboard", Vec::<Value>::new());
    }
}

async fn send(vm: String, id: u64, folder: String) -> Result<Value, String> {
    let args = {
        let items = ITEMS.lock().unwrap_or_else(|e| e.into_inner());
        let item = items.iter().find(|i| i.id == id).ok_or("That copy is no longer there.")?;
        match &item.payload {
            Payload::Text(text) => json!({ "Name": vm, "Text": text }),
            Payload::Png(png) => json!({ "Name": vm, "Image": base64::engine::general_purpose::STANDARD.encode(png) }),
            Payload::Files(files) => json!({ "Name": vm, "Files": files, "Folder": if folder.is_empty() { "Received".to_string() } else { folder } }),
        }
    };
    let request = json!({ "id": format!("clip{id}"), "cmd": "Send-GpuVMClipboard", "args": args });
    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut conn = crate::backend::connect()?;
        conn.call(&request, |_| {})
    })
    .await
    .map_err(|e| e.to_string())??;
    crate::into_data(result)
}

#[tauri::command]
pub fn clipboard_items() -> Vec<Value> {
    list()
}

#[tauri::command]
pub async fn clipboard_send(vm: String, id: u64, folder: String) -> Result<Value, String> {
    send(vm, id, folder).await
}

#[tauri::command]
pub fn clipboard_auto(vm: Option<String>) {
    *AUTO.lock().unwrap_or_else(|e| e.into_inner()) = vm.filter(|v| !v.is_empty());
}

#[tauri::command]
pub fn clipboard_clear() {
    clear();
}

const SECRET_KEPT: std::time::Duration = std::time::Duration::from_secs(30);

// After SECRET_KEPT the copy is emptied, only while the clipboard still holds exactly it: Windows counts every change
// to the clipboard, so an unchanged count means nothing was copied since (not even the same text again).
fn clear_secret_later(sequence: u32) {
    std::thread::spawn(move || {
        std::thread::sleep(SECRET_KEPT);
        if changes() != sequence {
            return;
        }
        if let Some(clipboard) = Clipboard::open(std::ptr::null_mut()) {
            if changes() == sequence {
                clipboard.empty();
            }
        }
    });
}

fn wipe(bytes: &mut [u8]) {
    for b in bytes {
        // SAFETY: a byte this function has for itself; volatile, so it isn't left out for a value nobody reads again.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
}

// A secret copied on this PC (a machine's Windows password): marked so GpuVM never sends it into a machine on its own
// and Windows keeps it out of its clipboard history and cloud clipboard; emptied after 30 s if nothing replaced it.
#[tauri::command]
pub fn copy_secret(mut text: String) -> Result<(), String> {
    let mut units: Vec<u8> = text.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect();
    // SAFETY: zeros are valid UTF-8.
    wipe(unsafe { text.as_bytes_mut() });
    // The markers go in first and the text last; if anything fails, the clipboard is emptied before it closes, so the
    // text never shows up unmarked.
    let done = Clipboard::open(std::ptr::null_mut()).is_some_and(|clipboard| {
        clipboard.empty();
        let ok = clipboard.put(format("ExcludeClipboardContentFromMonitorProcessing"), &[0])
            && ["CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"].iter().all(|name| clipboard.put(format(name), &0u32.to_le_bytes()))
            && clipboard.put(CF_UNICODETEXT as u32, &units);
        if !ok {
            clipboard.empty();
        }
        ok
    });
    let sequence = changes();
    wipe(&mut units);
    if !done {
        return Err("Couldn't copy it to the clipboard.".into());
    }
    clear_secret_later(sequence);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_list(start: u32, wide: bool, names: &[u8]) -> Vec<u8> {
        let mut block = start.to_le_bytes().to_vec();
        block.extend([0; 12]);
        block.extend(u32::from(wide).to_le_bytes());
        block.extend(names);
        block
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn a_list_of_files_that_never_ends_is_refused() {
        assert!(whole_file_list(&file_list(20, true, &utf16("C:/a.txt\0C:/b.txt\0\0"))));
        assert!(whole_file_list(&file_list(20, false, b"C:/a.txt\0\0")));
        assert!(whole_file_list(&file_list(20, true, &utf16("\0"))), "no files");
        for (block, why) in [
            (file_list(20, true, &utf16("C:/a.txt\0")), "no empty name at the end"),
            (file_list(20, true, &utf16("C:/a.txt")), "no NUL"),
            (file_list(20, false, b"C:/a.txt\0"), "no empty name at the end, in ANSI"),
            (file_list(20, true, &[]), "no names"),
            (file_list(4096, true, &utf16("C:/a.txt\0\0")), "starts past the end"),
            (file_list(u32::MAX, true, &utf16("C:/a.txt\0\0")), "starts far past the end"),
            (vec![20, 0, 0, 0], "cut short"),
        ] {
            assert!(!whole_file_list(&block), "{why}");
        }
    }

    #[test]
    fn the_files_of_a_block_are_read() {
        use windows_sys::Win32::Foundation::GlobalFree;
        use windows_sys::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};
        let read = |bytes: &[u8]| {
            // SAFETY: a new block, filled up to its size while it is locked, used only here and freed once.
            unsafe {
                let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
                let to = GlobalLock(block) as *mut u8;
                assert!(!to.is_null());
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len());
                GlobalUnlock(block);
                let files = files_of(block);
                GlobalFree(block);
                files
            }
        };
        assert_eq!(read(&file_list(20, true, &utf16("C:/año.txt\0C:/b\0\0"))), ["C:/año.txt", "C:/b"]);
        assert_eq!(read(&file_list(20, false, b"C:/a.txt\0\0")), ["C:/a.txt"]);
        assert!(read(&file_list(20, true, &[b'a'; 400])).is_empty());
        // SAFETY: a null block is refused before it is used.
        assert!(unsafe { files_of(std::ptr::null_mut()) }.is_empty());
    }

    fn dib(width: i32, height: i32, pixels: &[u8]) -> Vec<u8> {
        let mut dib = Vec::new();
        for n in [40, width, height] {
            dib.extend(n.to_le_bytes());
        }
        dib.extend(1u16.to_le_bytes());
        dib.extend(24u16.to_le_bytes());
        dib.extend([0; 24]);
        dib.extend(pixels);
        dib
    }

    #[test]
    fn a_picture_with_an_impossible_height_is_refused() {
        assert_eq!(dib_to_png(&dib(1, 1, &[1, 2, 3, 0])).map(|png| png_size(&png)), Some((1, 1)));
        for height in [i32::MIN, i32::MAX, -16385, 0] {
            assert!(dib_to_png(&dib(1, height, &[1, 2, 3, 0])).is_none(), "{height}");
        }
    }
}

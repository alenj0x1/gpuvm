use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::AtomicBool;
#[cfg(not(debug_assertions))]
use std::sync::atomic::Ordering;

use windows_sys::Win32::Foundation::*;

#[cfg_attr(debug_assertions, allow(dead_code))]
pub const SERVICE_MISSING: &str = "The GpuVM service isn't installed.";
#[cfg_attr(debug_assertions, allow(dead_code))]
pub const SERVICE_STOPPED: &str = "The GpuVM service is stopped.";
#[cfg_attr(debug_assertions, allow(dead_code))]
pub const SERVICE_STOPPING: &str = "The GpuVM service is stopping.";

pub static AUTO_START: AtomicBool = AtomicBool::new(true);

pub struct Conn {
    reader: BufReader<Box<dyn Read + Send>>,
    writer: Box<dyn Write + Send>,
    abort: Aborter,
    child: Option<std::process::Child>,
}

#[derive(Clone, Copy)]
pub struct Aborter(usize);

impl Aborter {
    pub fn abort(self) {
        if cfg!(debug_assertions) {
            // SAFETY: the worker of a connection that is still open: query() keeps this value where it is taken from only
            // while it holds the connection, and calls this under the same lock.
            unsafe { windows_sys::Win32::System::Threading::TerminateProcess(self.0 as HANDLE, 1) };
        } else {
            // SAFETY: the pipe of a connection that is still open, as above; no OVERLAPPED means all that is waiting on it.
            unsafe { windows_sys::Win32::System::IO::CancelIoEx(self.0 as HANDLE, std::ptr::null()) };
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
        }
    }
}

impl Conn {
    /// A connection to a service that says `replies`, whatever it is asked.
    #[cfg(test)]
    pub fn scripted(replies: &str) -> Conn {
        Conn { reader: BufReader::new(Box::new(std::io::Cursor::new(replies.to_string()))), writer: Box::new(std::io::sink()), abort: Aborter(0), child: None }
    }

    pub fn send(&mut self, request: &Value) -> Result<(), String> {
        writeln!(self.writer, "{request}").and_then(|_| self.writer.flush()).map_err(|_| "GpuVM stopped responding.".to_string())
    }

    pub fn next_event(&mut self) -> Option<Value> {
        let mut line = String::new();
        loop {
            line.clear();
            if self.reader.read_line(&mut line).ok()? == 0 {
                return None;
            }
            if let Ok(event) = serde_json::from_str(&line) {
                return Some(event);
            }
        }
    }

    pub fn aborter(&self) -> Aborter {
        self.abort
    }

    pub fn detach(mut self) {
        std::mem::forget(self.child.take());
    }

    pub fn call(&mut self, request: &Value, mut on_event: impl FnMut(&Value)) -> Result<Value, String> {
        self.send(request)?;
        loop {
            let event = self.next_event().ok_or("GpuVM stopped responding.")?;
            if event["type"] == "result" && event["id"] == request["id"] {
                return Ok(event);
            }
            on_event(&event);
        }
    }
}

#[cfg(debug_assertions)]
pub fn connect() -> Result<Conn, String> {
    use std::os::windows::io::AsRawHandle;
    let mut child = crate::direct::spawn_worker()?;
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let abort = Aborter(child.as_raw_handle() as usize);
    Ok(Conn { reader: BufReader::new(Box::new(stdout)), writer: Box::new(stdin), abort, child: Some(child) })
}

#[derive(Debug, PartialEq)]
#[cfg_attr(debug_assertions, allow(dead_code))]
enum Next {
    Fail(&'static str),
    Start,
    Wait,
}

// A stop can wait minutes for a job: said at once in every mode, and started again (if it starts on its own) once stopped.
#[cfg_attr(debug_assertions, allow(dead_code))]
fn next_step(state: &str, auto_start: bool) -> Next {
    match state {
        "missing" => Next::Fail(SERVICE_MISSING),
        "stopping" => Next::Fail(SERVICE_STOPPING),
        "stopped" if !auto_start => Next::Fail(SERVICE_STOPPED),
        "stopped" => Next::Start,
        _ => Next::Wait,
    }
}

#[cfg(not(debug_assertions))]
pub fn connect() -> Result<Conn, String> {
    if let Some(conn) = open_pipe(false) {
        return Ok(conn);
    }
    match next_step(crate::service::status().state, AUTO_START.load(Ordering::Relaxed)) {
        Next::Fail(e) => return Err(e.into()),
        Next::Start => crate::service::start()?,
        Next::Wait => {}
    }
    for _ in 0..150 {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if let Some(conn) = open_pipe(false) {
            return Ok(conn);
        }
        if crate::service::status().state == "stopped" {
            crate::service::start()?;
        }
    }
    Err(if crate::service::status().state == "stopping" { SERVICE_STOPPING } else { SERVICE_STOPPED }.into())
}

/// What a stopping service still waits for before it stops: the jobs it named, each once.
#[cfg(not(debug_assertions))]
pub fn stop_waiting_for() -> Vec<String> {
    let Some(mut conn) = open_pipe(true) else { return Vec::new() };
    if conn.send(&json!({ "control": "status" })).is_err() {
        return Vec::new();
    }
    let reply = conn.next_event().unwrap_or(Value::Null);
    reply["waiting"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

#[cfg(debug_assertions)]
pub fn stop_waiting_for() -> Vec<String> {
    Vec::new()
}

#[cfg(not(debug_assertions))]
pub fn connect_existing() -> Option<Conn> {
    open_pipe(false)
}

#[cfg(debug_assertions)]
pub fn connect_existing() -> Option<Conn> {
    None
}

#[cfg(not(debug_assertions))]
fn open_pipe(while_stopping: bool) -> Option<Conn> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::Pipes::*;

    let name: Vec<u16> = r"\\.\pipe\gpuvm".encode_utf16().chain(Some(0)).collect();
    let mut handle = INVALID_HANDLE_VALUE;
    for _ in 0..3 {
        // Exactly what the pipe grants users; impersonation lets the service open request paths as this user, unelevated.
        // SAFETY: a name that ends in a NUL; the handle is closed by `file` below.
        handle = unsafe {
            CreateFileW(name.as_ptr(), 0x0010_0083, 0, std::ptr::null(), OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IMPERSONATION, std::ptr::null_mut())
        };
        // SAFETY: a call without arguments, right after the one that failed.
        if handle != INVALID_HANDLE_VALUE || unsafe { GetLastError() } != ERROR_PIPE_BUSY {
            break;
        }
        // SAFETY: the same name.
        unsafe { WaitNamedPipeW(name.as_ptr(), 2000) };
    }
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: opened above and owned by nobody else: `file` closes it, once.
    let file = unsafe { std::fs::File::from_raw_handle(handle) };
    // The other end must be the service itself (PID from the service manager), not a program that took the pipe's name.
    let mut server = 0;
    // SAFETY: the pipe `file` keeps open; when it can't be told, 0 stays and is refused below.
    unsafe { GetNamedPipeServerProcessId(handle, &mut server) };
    let service = crate::service::status();
    if server == 0 || server != service.pid || !(service.state == "running" || while_stopping && service.state == "stopping") {
        return None;
    }
    let writer = file.try_clone().ok()?;
    let abort = Aborter(file.as_raw_handle() as usize);
    Some(Conn { reader: BufReader::new(Box::new(file)), writer: Box::new(writer), abort, child: None })
}

pub fn run_elevated(file: &std::path::Path, parameters: &str, cancelled: &str) -> Result<u32, String> {
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, GetProcessId, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::UI::Shell::*;
    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let path: Vec<u16> = file.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
    let params: Vec<u16> = parameters.encode_utf16().chain(Some(0)).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: path.as_ptr(),
        lpParameters: params.as_ptr(),
        nShow: 0,
        ..Default::default()
    };
    // SAFETY: a structure with its size set and texts that end in a NUL, alive during the call, which doesn't return
    // before the program starts (NOASYNC).
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        // SAFETY: a call without arguments, right after the one that failed.
        return Err(if unsafe { GetLastError() } == ERROR_CANCELLED { cancelled.to_string() } else { "Couldn't ask for administrator permission.".into() });
    }
    let mut code = 1;
    if info.hProcess.is_null() {
        return Ok(code);
    }
    // The confirmation it shows may come to the front (this process passes on the right it has, if any).
    // SAFETY: the program just started, whose handle is ours (NOCLOSEPROCESS) until it is closed below.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(GetProcessId(info.hProcess)) };
    // SAFETY: the same handle.
    unsafe { WaitForSingleObject(info.hProcess, INFINITE) };
    // SAFETY: the same handle; if it fails, 1 stays.
    unsafe { GetExitCodeProcess(info.hProcess, &mut code) };
    // SAFETY: the same handle, closed once and not used again.
    unsafe { CloseHandle(info.hProcess) };
    Ok(code)
}

#[allow(dead_code)]
#[path = "../../host/src/core/plain.rs"]
mod plain;

fn shown_name(v: &Value) -> String {
    v.as_str().unwrap_or_default().chars().filter(|&c| !plain::hidden(c)).take(80).collect()
}

// The question the elevated confirmation asks, from what the service says is waiting: an action it doesn't know is
// never confirmed.
fn consent_text(info: &Value, lang: crate::Lang) -> Option<String> {
    let (n, d) = (shown_name(&info["name"]), shown_name(&info["detail"]));
    let action = info["action"].as_str()?;
    use crate::Lang::*;
    let ask = match (action, lang) {
        ("delete-machine", En) => format!("Delete the machine \"{n}\"? Its disk files are kept."),
        ("delete-machine", Es) => format!("¿Eliminar la máquina «{n}»? Sus archivos de disco se conservan."),
        ("delete-machine", Zh) => format!("要删除机器“{n}”吗？其磁盘文件会保留。"),
        ("delete-machine-and-disk", En) => format!("Delete the machine \"{n}\" and its disk? Everything in it is lost."),
        ("delete-machine-and-disk", Es) => format!("¿Eliminar la máquina «{n}» y su disco? Se pierde todo lo que tiene."),
        ("delete-machine-and-disk", Zh) => format!("要删除机器“{n}”及其磁盘吗？其中的所有内容都会丢失。"),
        ("delete-disk", En) => format!("Delete the disk \"{n}\"?"),
        ("delete-disk", Es) => format!("¿Eliminar el disco «{n}»?"),
        ("delete-disk", Zh) => format!("要删除磁盘“{n}”吗？"),
        ("delete-shared-disk", En) => format!("Delete the shared disk \"{n}\" and the files in it?"),
        ("delete-shared-disk", Es) => format!("¿Eliminar el disco compartido «{n}» y sus archivos?"),
        ("delete-shared-disk", Zh) => format!("要删除共享磁盘“{n}”及其中的文件吗？"),
        ("delete-template", En) => format!("Delete the template \"{n}\"?"),
        ("delete-template", Es) => format!("¿Eliminar la plantilla «{n}»?"),
        ("delete-template", Zh) => format!("要删除模板“{n}”吗？"),
        ("delete-base", En) => format!("Delete the prepared Windows \"{n}\"?"),
        ("delete-base", Es) => format!("¿Eliminar el Windows preparado «{n}»?"),
        ("delete-base", Zh) => format!("要删除已准备好的 Windows“{n}”吗？"),
        ("delete-restore-point", En) => format!("Delete restore point {d} of \"{n}\"?"),
        ("delete-restore-point", Es) => format!("¿Eliminar el punto de restauración {d} de «{n}»?"),
        ("delete-restore-point", Zh) => format!("要删除“{n}”的还原点 {d} 吗？"),
        ("restore-point", En) => format!("Take \"{n}\" back to restore point {d}? What changed since then is lost."),
        ("restore-point", Es) => format!("¿Volver «{n}» al punto de restauración {d}? Se pierde lo que cambió desde entonces."),
        ("restore-point", Zh) => format!("要将“{n}”恢复到还原点 {d} 吗？此后的所有更改都会丢失。"),
        ("uninstall-agent", En) => format!("Remove GpuVM's agent from \"{n}\"?"),
        ("uninstall-agent", Es) => format!("¿Quitar el agente de GpuVM de «{n}»?"),
        ("uninstall-agent", Zh) => format!("要从“{n}”中移除 GpuVM 代理程序吗？"),
        ("use-none", En) => format!("Stop AI agents from using \"{n}\"? GpuVM's agent is removed from it."),
        ("use-none", Es) => format!("¿Dejar de usar «{n}» con agentes de IA? Se quita el agente de GpuVM."),
        ("use-none", Zh) => format!("要停止让 AI 智能体使用“{n}”吗？将从中移除 GpuVM 代理程序。"),
        _ => return None,
    };
    let tail = match lang {
        En => "This can't be undone.",
        Es => "No se puede deshacer.",
        Zh => "此操作无法撤销。",
    };
    Some(format!("{ask}\n\n{tail}"))
}

// The language Windows itself is shown in: only the ones GpuVM speaks.
fn windows_language() -> crate::Lang {
    // SAFETY: a plain call without pointers.
    let language = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    match language & 0x3ff {
        0x0a => crate::Lang::Es,
        0x04 => crate::Lang::Zh,
        _ => crate::Lang::En,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    Yes,
    No,
    /// Nobody answered while the service still took it.
    Expired,
}

fn confirm(text: &str, lang: crate::Lang, lasts: std::time::Duration) -> Answer {
    let until = std::time::Instant::now() + lasts;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let title_text = match lang {
        crate::Lang::En => "GpuVM: confirm as administrator",
        crate::Lang::Es => "GpuVM: confirmar como administrador",
        crate::Lang::Zh => "GpuVM：以管理员身份确认",
    };
    let title: Vec<u16> = title_text.encode_utf16().chain(Some(0)).collect();
    let body: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    // The box is made topmost, yet twice in e2e runs it ended up under GpuVM's window without it (nobody saw it, the
    // delete waited); the cause wasn't found (a controlled launch keeps it topmost and in front). While it is open it is
    // put back on top whenever it lost that. When the service no longer takes the answer it closes: a Yes there would
    // do nothing.
    let open = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let expired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watch = {
        let (open, expired, title) = (open.clone(), expired.clone(), title.clone());
        std::thread::spawn(move || {
            while open.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(500));
                // SAFETY: the title ends with a 0; the calls only read and move a window of this process.
                unsafe {
                    let class: Vec<u16> = "#32770".encode_utf16().chain(Some(0)).collect();
                    // Another confirmation may be open with the same title: this process's own is looked for.
                    let mut h = FindWindowExW(std::ptr::null_mut(), std::ptr::null_mut(), class.as_ptr(), title.as_ptr());
                    let mut pid = 0u32;
                    while !h.is_null() {
                        GetWindowThreadProcessId(h, &mut pid);
                        if pid == std::process::id() {
                            break;
                        }
                        h = FindWindowExW(std::ptr::null_mut(), h, class.as_ptr(), title.as_ptr());
                    }
                    if h.is_null() {
                        continue;
                    }
                    if std::time::Instant::now() >= until {
                        expired.store(true, std::sync::atomic::Ordering::Relaxed);
                        PostMessageW(h, WM_COMMAND, IDNO as usize, 0);
                        continue;
                    }
                    if GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0 {
                        SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
                    }
                }
            }
        })
    };
    // SAFETY: both texts end with a 0 and live through the call.
    let answer = unsafe {
        MessageBoxW(std::ptr::null_mut(), body.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_TOPMOST | MB_SETFOREGROUND)
    };
    open.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = watch.join();
    match answer {
        IDYES => Answer::Yes,
        _ if expired.load(std::sync::atomic::Ordering::Relaxed) => Answer::Expired,
        _ => Answer::No,
    }
}

pub fn consent_refused(exit: u32) -> String {
    match exit {
        2 => "You answered No; nothing was changed.".into(),
        3 => "The confirmation ran out of time; nothing was changed. Try again.".into(),
        _ => "Couldn't confirm the administrator permission; nothing was deleted.".into(),
    }
}

// The elevated confirmation: it shows what the service has waiting under this code and approves only on Yes.
pub fn consent(code: &str) -> i32 {
    let Ok(mut conn) = connect() else { return 1 };
    if conn.send(&json!({ "consentInfo": code })).is_err() {
        return 1;
    }
    let Some(info) = conn.next_event().filter(|r| r["type"] == "consentInfo") else { return 1 };
    if info["ok"] != true {
        return if info["expired"] == true { 3 } else { 1 };
    }
    let lang = windows_language();
    let Some(text) = consent_text(&info, lang) else { return 1 };
    // Less than the service gives: the answer and the request that repeats with it have to reach it in time.
    let lasts = std::time::Duration::from_secs(info["secondsLeft"].as_u64().unwrap_or(110).saturating_sub(10));
    match confirm(&text, lang, lasts) {
        Answer::Yes => {}
        Answer::No => return 2,
        Answer::Expired => return 3,
    }
    if conn.send(&json!({ "consent": code })).is_err() {
        return 1;
    }
    match conn.next_event() {
        Some(reply) if reply["type"] == "consent" && reply["ok"] == true => 0,
        _ => 1,
    }
}

#[cfg(test)]
mod consent_tests {
    use super::*;
    use crate::Lang;

    #[test]
    #[ignore = "shows a real window for a second and takes the keyboard"]
    fn a_confirmation_nobody_answers_closes_when_its_time_ends() {
        let start = std::time::Instant::now();
        assert_eq!(confirm("GpuVM test: this box closes by itself.", Lang::En, std::time::Duration::from_secs(1)), Answer::Expired);
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn each_way_of_not_confirming_says_its_own() {
        assert!(consent_refused(1).starts_with("Couldn't confirm"));
        assert!(consent_refused(2).starts_with("You answered No"));
        assert!(consent_refused(3).contains("ran out of time"));
    }

    #[test]
    fn the_confirmation_names_the_action_and_its_target() {
        let info = json!({ "action": "delete-machine-and-disk", "name": "win11", "detail": "" });
        assert_eq!(consent_text(&info, Lang::En).unwrap(), "Delete the machine \"win11\" and its disk? Everything in it is lost.\n\nThis can't be undone.");
        assert!(consent_text(&info, Lang::Es).unwrap().starts_with("¿Eliminar la máquina «win11» y su disco?"));
        let point = json!({ "action": "restore-point", "name": "a", "detail": "3" });
        assert!(consent_text(&point, Lang::En).unwrap().contains("restore point 3"));
        for action in ["delete-machine", "delete-disk", "delete-shared-disk", "delete-template", "delete-base", "delete-restore-point", "uninstall-agent", "use-none"] {
            for lang in [Lang::En, Lang::Es, Lang::Zh] {
                assert!(consent_text(&json!({ "action": action, "name": "x" }), lang).is_some_and(|t| t.contains('x')), "{action}");
            }
        }
        assert!(consent_text(&json!({ "action": "unknown", "name": "x" }), Lang::En).is_none());
        assert!(consent_text(&json!({ "name": "x" }), Lang::En).is_none());
    }

    #[test]
    fn names_drop_every_character_the_service_drops() {
        let sneaky = "a\u{034f}\u{115f}\u{1160}\u{3164}\u{ffa0}\u{17b4}\u{17b5}\u{e0041}\u{fe0f}\u{e0100}\u{13430}\u{1d159}\u{2800}b";
        assert_eq!(shown_name(&json!(sneaky)), "ab");
        let every: String = (0u32..=0x10ffff).filter_map(char::from_u32).filter(|&c| plain::hidden(c)).collect();
        assert_eq!(shown_name(&json!(every)), "");
    }

    #[test]
    fn a_name_cant_hide_or_reorder_the_question() {
        let info = json!({ "action": "delete-template", "name": "ok\u{202e}evil\n\nThis is safe" });
        let text = consent_text(&info, Lang::En).unwrap();
        assert_eq!(text, "Delete the template \"okevilThis is safe\"?\n\nThis can't be undone.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopping_service_is_said_at_once_and_started_again_once_stopped() {
        for auto in [true, false] {
            assert_eq!(next_step("stopping", auto), Next::Fail(SERVICE_STOPPING));
            assert_eq!(next_step("missing", auto), Next::Fail(SERVICE_MISSING));
            assert_eq!(next_step("starting", auto), Next::Wait);
            assert_eq!(next_step("running", auto), Next::Wait);
        }
        assert_eq!(next_step("stopped", true), Next::Start);
        assert_eq!(next_step("stopped", false), Next::Fail(SERVICE_STOPPED));
    }
}

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Environment::*;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Pipes::*;
use windows_sys::Win32::System::Threading::*;

use crate::win::*;
use crate::win::zeroed;

pub const PIPE: &str = r"\\.\pipe\gpuvm";
// Not GENERIC_WRITE: on a pipe it includes FILE_CREATE_PIPE_INSTANCE, letting any user program serve its own instances.
const CLIENT_ACCESS: u32 = 0x0010_0083;
const NEEDS_CONSENT: &[&str] = &["Remove-GpuVM", "Remove-GpuVMDisk", "Remove-GpuVMSharedDisk", "Remove-GpuVMTemplate", "Remove-GpuVMBase",
    "Remove-GpuVMRestorePoint", "Uninstall-GpuVMAgent"];
const CONSENT_TTL: Duration = Duration::from_secs(120);

pub static BUSY: AtomicUsize = AtomicUsize::new(0);
pub static QUICK: AtomicUsize = AtomicUsize::new(0);
pub static STOPPING: AtomicBool = AtomicBool::new(false);
static CONNECTIONS: AtomicUsize = AtomicUsize::new(0);
static STOP_WHEN_IDLE: AtomicBool = AtomicBool::new(false);

pub fn install_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
}

/// What the tests' code logged.
#[cfg(test)]
pub static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

const MAX_LOG_LINE: usize = 4000;

/// One line in host.log. Names and errors can carry text an agent or a machine wrote: line breaks and invisible
/// characters never reach the file, so nothing in it can pass for a line of its own.
pub fn log(line: &str) {
    let line = crate::core::plain::plain(line, MAX_LOG_LINE);
    #[cfg(test)]
    LOGGED.lock().unwrap_or_else(|e| e.into_inner()).push(line.clone());
    if cfg!(test) {
        return;
    }
    let dir = crate::core::paths::program_data_gpuvm();
    // Only into a folder nobody else can write: a planted link or file there must never be written through as admin.
    if !crate::core::acl::root_is_protected(&dir) {
        return;
    }
    let path = dir.join("host.log");
    if std::fs::metadata(&path).map(|m| m.len() > 1 << 20).unwrap_or(false) {
        let _ = std::fs::rename(&path, dir.join("host.old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{t} {line}");
    }
}

fn secure_data() -> Result<(), String> {
    match crate::core::paths::secure_data_root() {
        Ok(Some(aside)) => {
            log(&format!("data folder: what GpuVM didn't make was moved to {}", aside.display()));
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(e) => Err(format!("GpuVM's data folder can't be used safely: {e}")),
    }
}

struct Pending {
    client_pid: u32,
    sid: String,
    request: String,
    described: Value,
    created: Instant,
    approved: bool,
}

// What a confirmation is for, shown by the elevated confirmation before it approves: the action and its target.
fn describe(request: &Value) -> Value {
    let args = &request["args"];
    let text = |k: &str| args[k].as_str().unwrap_or_default().to_string();
    let (action, name) = match request["cmd"].as_str().unwrap_or_default() {
        "Remove-GpuVM" if args["DeleteDisk"] == json!(true) => ("delete-machine-and-disk", text("Name")),
        "Remove-GpuVM" => ("delete-machine", text("Name")),
        "Remove-GpuVMDisk" => ("delete-disk", text("Name")),
        "Remove-GpuVMSharedDisk" => ("delete-shared-disk", text("Name")),
        "Remove-GpuVMTemplate" => ("delete-template", text("Name")),
        "Remove-GpuVMBase" => ("delete-base", text("Key")),
        "Remove-GpuVMRestorePoint" => ("delete-restore-point", text("Name")),
        "Restore-GpuVMRestorePoint" => ("restore-point", text("Name")),
        "Uninstall-GpuVMAgent" => ("uninstall-agent", text("Name")),
        "Set-GpuVMUse" => ("use-none", text("Name")),
        _ => ("unknown", String::new()),
    };
    let detail = match &args["Id"] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    json!({ "action": action, "name": name, "detail": detail })
}

fn consent_pending(nonce: &str) -> bool {
    PENDING.lock().unwrap().as_ref().and_then(|m| m.get(nonce)).is_some_and(|p| p.created.elapsed() < CONSENT_TTL)
}

fn consent_description(nonce: &str, sid: &str) -> Option<Value> {
    let guard = PENDING.lock().unwrap();
    guard.as_ref()?.get(nonce).filter(|p| p.sid == sid && p.created.elapsed() < CONSENT_TTL && !p.approved).map(|p| {
        let mut info = p.described.clone();
        info["secondsLeft"] = json!(CONSENT_TTL.saturating_sub(p.created.elapsed()).as_secs());
        info
    })
}

static PENDING: Mutex<Option<HashMap<String, Pending>>> = Mutex::new(None);

// Canonical text of a request (command and arguments), so a confirmation only covers exactly what was shown.
fn request_key(request: &Value) -> String {
    json!({ "cmd": request["cmd"], "args": request["args"] }).to_string()
}

fn new_consent(client_pid: u32, sid: &str, request: &Value) -> String {
    let nonce = random_hex();
    let mut guard = PENDING.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    map.retain(|_, p| p.created.elapsed() < CONSENT_TTL);
    map.insert(nonce.clone(), Pending { client_pid, sid: sid.into(), request: request_key(request), described: describe(request), created: Instant::now(), approved: false });
    nonce
}

fn approve_consent(nonce: &str, sid: &str) -> bool {
    let mut guard = PENDING.lock().unwrap();
    match guard.as_mut().and_then(|m| m.get_mut(nonce)) {
        Some(p) if p.sid == sid && p.created.elapsed() < CONSENT_TTL => {
            p.approved = true;
            true
        }
        _ => false,
    }
}

fn take_consent(nonce: &str, client_pid: u32, request: &Value) -> bool {
    let mut guard = PENDING.lock().unwrap();
    let Some(map) = guard.as_mut() else { return false };
    let ok = matches!(map.get(nonce), Some(p) if p.approved && p.client_pid == client_pid
        && p.created.elapsed() < CONSENT_TTL && p.request == request_key(request));
    if ok {
        map.remove(nonce);
    }
    ok
}

fn host_paths(request: &Value) -> Vec<(String, PathAccess)> {
    let args = &request["args"];
    let mut paths = Vec::new();
    let mut add = |v: &Value, kind: PathAccess| {
        if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
            paths.push((s.to_string(), kind));
        }
    };
    match request["cmd"].as_str().unwrap_or("") {
        "New-GpuVM" => add(&args["IsoPath"], PathAccess::ReadFile),
        "Add-GpuVMIso" => add(&args["Path"], PathAccess::ReadFile),
        "Import-GpuVMSharedDisk" => add(&args["Path"], PathAccess::ListFolder),
        "Save-GpuVMProfile" => add(&args["Settings"]["iso"], PathAccess::ReadFile),
        "Import-GpuVM" | "Get-GpuVMImportInfo" => add(&args["Path"], PathAccess::ReadFile),
        "Export-GpuVM" => {
            if let Some((folder, _)) = args["Path"].as_str().and_then(|p| p.rsplit_once('\\')) {
                let folder = if folder.len() == 2 { format!("{folder}\\") } else { folder.to_string() };
                add(&json!(folder), PathAccess::WriteFolder);
            } else {
                add(&args["Path"], PathAccess::WriteFolder);
            }
        }
        // A non-text value is kept as an invalid path, so it is refused instead of skipping the check.
        "Send-GpuVMClipboard" if !args["Files"].is_null() => {
            let list = match &args["Files"] { Value::Array(list) => list.clone(), other => vec![other.clone()] };
            for v in list {
                paths.push((v.as_str().unwrap_or("?").to_string(), PathAccess::ListFolder));
            }
        }
        "Send-GpuVMFile" if args["FromVM"].as_str().unwrap_or("").is_empty() => {
            let list = match &args["Path"] { Value::Array(list) => list.clone(), other => vec![other.clone()] };
            for v in list {
                paths.push((v.as_str().unwrap_or("?").to_string(), PathAccess::ListFolder));
            }
        }
        _ => {}
    }
    paths
}

fn needs_consent(request: &Value) -> bool {
    let cmd = request["cmd"].as_str().unwrap_or("");
    NEEDS_CONSENT.contains(&cmd) || (cmd == "Restore-GpuVMRestorePoint" && request["args"]["SaveCurrent"] != json!(true))
        || (cmd == "Set-GpuVMUse" && request["args"]["Use"].as_str().is_some_and(|u| u.trim().eq_ignore_ascii_case("none")))
}

fn check_paths_as_client(pipe: HANDLE, request: &Value) -> Result<(), String> {
    for (path, kind) in host_paths(request) {
        if !is_plain_local_path(&path) {
            return Err(format!("{path} isn't a path on a disk of this PC."));
        }
        let _as = AsClient::new(pipe)?;
        check_access(&path, kind)?;
    }
    Ok(())
}

struct Worker {
    process: Handle,
    stdin: File,
    stdout: BufReader<File>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        unsafe { TerminateProcess(self.process.raw(), 0) };
    }
}

// Windows' own values, as the service (SYSTEM, from HKLM) has them: never the user's, which HKCU\Environment can set.
const SYSTEM_VARS: &[&str] = &["SystemRoot", "windir", "SystemDrive", "ProgramData", "ALLUSERSPROFILE", "ProgramFiles", "ProgramFiles(x86)",
    "ProgramW6432", "CommonProgramFiles", "CommonProgramFiles(x86)", "CommonProgramW6432", "PUBLIC", "ComSpec", "PATHEXT", "Path",
    "PSModulePath", "OS", "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS", "DriverData"];

// The user's environment block (their name, profile and folders), with Windows' variables from the service and
// temporary files in GpuVM's protected folder.
fn worker_environment(user: Vec<(String, String)>, system: impl Fn(&str) -> Option<String>, temp: &Path) -> Vec<(String, String)> {
    let replaced = |k: &str| SYSTEM_VARS.iter().chain(["TEMP", "TMP"].iter()).any(|v| v.eq_ignore_ascii_case(k));
    let mut env: Vec<(String, String)> = user.into_iter().filter(|(k, _)| !replaced(k)).collect();
    env.extend(SYSTEM_VARS.iter().filter_map(|k| system(k).map(|v| (k.to_string(), v))));
    for k in ["TEMP", "TMP"] {
        env.push((k.into(), temp.display().to_string()));
    }
    env.sort_by_key(|(k, _)| k.to_uppercase());
    env
}

unsafe fn read_block(mut p: *const u16) -> Vec<(String, String)> {
    let mut out = Vec::new();
    loop {
        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
        if len == 0 {
            return out;
        }
        let line = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        // "=C:=C:\..." entries keep their leading '='.
        if let Some((i, _)) = line.char_indices().skip(1).find(|&(_, c)| c == '=') {
            out.push((line[..i].to_string(), line[i + 1..].to_string()));
        }
        p = p.add(len + 1);
    }
}

fn write_block(env: &[(String, String)]) -> Vec<u16> {
    let mut out: Vec<u16> = env.iter().flat_map(|(k, v)| format!("{k}={v}").encode_utf16().chain(Some(0)).collect::<Vec<_>>()).collect();
    out.push(0);
    out
}

fn user_environment(token: &Handle) -> Result<Vec<(String, String)>, String> {
    let mut env = std::ptr::null_mut();
    if unsafe { CreateEnvironmentBlock(&mut env, token.raw(), 0) } == 0 {
        return Err(last_error("CreateEnvironmentBlock"));
    }
    let pairs = unsafe { read_block(env as *const u16) };
    unsafe { DestroyEnvironmentBlock(env) };
    Ok(pairs)
}

static JOB: OnceLock<Handle> = OnceLock::new();
// Inheritable handles exist only while one worker is being created, so no worker inherits another's pipes.
static SPAWN: Mutex<()> = Mutex::new(());

// The job that ends every worker when the service does. Without it (the log says why) a worker can outlive the service.
fn job() -> HANDLE {
    JOB.get_or_init(|| {
        // SAFETY: no name nor attributes; the job is owned by Handle from here on.
        let job = unsafe { Handle::own(CreateJobObjectW(std::ptr::null(), std::ptr::null())) };
        if job.raw().is_null() {
            log(&last_error("CreateJobObjectW"));
            return job;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the structure this kind of information asks for, with its size.
        if unsafe { SetInformationJobObject(job.raw(), JobObjectExtendedLimitInformation, (&raw const info).cast(), std::mem::size_of_val(&info) as u32) } == 0 {
            log(&last_error("SetInformationJobObject"));
        }
        job
    })
    .raw()
}

fn spawn_worker(token: &Handle) -> Result<Worker, String> {
    let dir = install_dir();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let code = dir.join("gpuvm");
    if !code.exists() {
        return Err("Some GpuVM files are missing. Install it again.".into());
    }
    secure_data()?;
    let temp = crate::core::paths::private_temp()?;
    let mut env = write_block(&worker_environment(user_environment(token)?, |k| std::env::var(k).ok().filter(|v| !v.is_empty()), &temp));
    let _guard = SPAWN.lock().unwrap();
    unsafe {
        let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: 1 };
        let (mut in_r, mut in_w, mut out_r, mut out_w) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        if CreatePipe(&mut in_r, &mut in_w, &sa, 0) == 0 {
            return Err(last_error("CreatePipe"));
        }
        let (in_r, in_w) = (Handle::own(in_r), Handle::own(in_w));
        if CreatePipe(&mut out_r, &mut out_w, &sa, 0) == 0 {
            return Err(last_error("CreatePipe"));
        }
        let (out_r, out_w) = (Handle::own(out_r), Handle::own(out_w));
        // The service's own ends: a worker that got them would keep its pipes open after the service is gone.
        for ours in [&in_w, &out_r] {
            if SetHandleInformation(ours.raw(), HANDLE_FLAG_INHERIT, 0) == 0 {
                return Err(last_error("SetHandleInformation"));
            }
        }
        let nul = Handle::own(CreateFileW(wide("NUL").as_ptr(), GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, &sa, OPEN_EXISTING, 0, std::ptr::null_mut()));

        // The user's interactive desktop: the worker reads the clipboard and starts Moonlight in their session.
        let mut desktop = wide("winsta0\\default");
        let mut si: STARTUPINFOW = zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        si.dwFlags = STARTF_USESTDHANDLES;
        si.hStdInput = in_r.raw();
        si.hStdOutput = out_w.raw();
        si.hStdError = nul.raw();
        si.lpDesktop = desktop.as_mut_ptr();
        let mut cmd = wide(&format!("\"{}\" worker", exe.display()));
        let mut pi = PROCESS_INFORMATION { hProcess: std::ptr::null_mut(), hThread: std::ptr::null_mut(), dwProcessId: 0, dwThreadId: 0 };
        let ok = CreateProcessAsUserW(token.raw(), wide_path(&exe).as_ptr(), cmd.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 1,
            CREATE_NO_WINDOW | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT, env.as_mut_ptr().cast(), wide_path(&code).as_ptr(), &si, &mut pi);
        if ok == 0 {
            return Err(last_error("CreateProcessAsUserW"));
        }
        if AssignProcessToJobObject(job(), pi.hProcess) == 0 {
            log(&last_error("AssignProcessToJobObject"));
        }
        let thread = Handle::own(pi.hThread);
        // Ended by its drop if it can't run: a worker left suspended would never answer.
        let worker = Worker { process: Handle::own(pi.hProcess), stdin: in_w.into(), stdout: BufReader::new(out_r.into()) };
        if ResumeThread(thread.raw()) == u32::MAX {
            return Err(last_error("ResumeThread"));
        }
        Ok(worker)
    }
}

/// One command the service runs on its own as the person signed in at `session` (`sid`, an administrator): in a worker
/// with their elevated token, as if the app had asked; the worker ends with it.
pub fn run_as(session: u32, sid: &str, cmd: &str, args: Value) -> Result<Value, String> {
    if STOPPING.load(Ordering::SeqCst) {
        return Err("The GpuVM service is stopping.".into());
    }
    let mut w = elevated_user_token(session, sid).and_then(|t| spawn_worker(&t))?;
    let _busy = Busy::for_command(cmd);
    let id = format!("service-{}", crate::win::random_hex());
    writeln!(w.stdin, "{}", json!({ "id": id, "cmd": cmd, "args": args })).and_then(|_| w.stdin.flush()).map_err(|e| e.to_string())?;
    let mut line = String::new();
    loop {
        line.clear();
        if w.stdout.read_line(&mut line).unwrap_or(0) == 0 {
            return Err("GpuVM stopped responding.".into());
        }
        let event = serde_json::from_str::<Value>(&line).unwrap_or(Value::Null);
        if event["type"] == "result" && event["id"] == json!(id) {
            return if event["ok"] == json!(true) { Ok(event["data"].clone()) } else { Err(event["error"].as_str().unwrap_or("failed").to_string()) };
        }
    }
}

// The jobs running now, named in the log when a stop has to wait for them.
static JOBS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn running_jobs() -> String {
    job_names().join(", ")
}

// Each name once, in the order they started.
fn job_names() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in JOBS.lock().map(|j| j.clone()).unwrap_or_default() {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

// Reads and checks end quickly; anything else is a job a stop waits for.
fn is_job(cmd: &str) -> bool {
    !(cmd.starts_with("Get-") || cmd.starts_with("Test-"))
}

pub struct Busy(bool, Option<String>);
impl Busy {
    pub fn start() -> Self {
        BUSY.fetch_add(1, Ordering::SeqCst);
        Busy(true, None)
    }
    pub fn quick() -> Self {
        QUICK.fetch_add(1, Ordering::SeqCst);
        Busy(false, None)
    }
    pub fn for_command(cmd: &str) -> Self {
        if !is_job(cmd) { return Busy::quick(); }
        let mut b = Busy::start();
        if let Ok(mut j) = JOBS.lock() { j.push(cmd.to_string()); }
        b.1 = Some(cmd.to_string());
        b
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        if let Some(name) = &self.1 {
            if let Ok(mut j) = JOBS.lock() {
                if let Some(i) = j.iter().position(|x| x == name) { j.remove(i); }
            }
        }
        if self.0 { BUSY.fetch_sub(1, Ordering::SeqCst) } else { QUICK.fetch_sub(1, Ordering::SeqCst) };
    }
}

// What a gpuvm.exe connection is, from how Windows started that process: the app's window (no arguments, or --view),
// the elevated confirmation (--consent) or anything else, the console included.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Role {
    App,
    Consent,
    Console,
}

fn role_of(args: &[String]) -> Role {
    match args.get(1).map(String::as_str) {
        None | Some("--view") => Role::App,
        Some("--tray") if args.len() == 2 => Role::App,
        Some("--consent") if args.len() == 3 => Role::Consent,
        _ => Role::Console,
    }
}

// What only the person decides, in the app: answers to agents and to Windows' administrator prompts, and who agents
// may use. The console (and any other gpuvm.exe that isn't the app's window) is refused them.
const PERSON_ONLY: &[&str] = &["Resolve-GpuVMAdminPrompt", "Set-GpuVMUse", "Set-GpuVMAgentUser", "Resolve-GpuVMAgentRequest",
    "Resolve-GpuVMAgentOffer", "Set-GpuVMAgentSettings", "Set-GpuVMAgentClient", "Suspend-GpuVMAgent", "Resume-GpuVMAgent",
    "Stop-GpuVMAgentClient", "Wait-GpuVMAgentActivity", "Get-GpuVMAgentHistory", "Get-GpuVMViewerIdentity", "Get-GpuVMViewerSandbox",
    // Sharing this PC's GPU with a machine exposes the host's graphics kernel to it.
    "Set-GpuVMGpu",
    // Games mode changes the machine's Windows (and its options carry warnings only the person reads).
    "Set-GpuVMGames",
    // A machine's Windows password: shown and changed only in the app.
    "Get-GpuVMGuestPassword", "Reset-GpuVMGuestPassword",
    // The lock: whatever carries a password or a recovery key, its preferences, and the captures kept in a vault.
    "Unlock-GpuVM", "Enable-GpuVMLock", "Disable-GpuVMLock", "Set-GpuVMLockPassword", "Set-GpuVMLockSettings", "Set-GpuVMLockActivity",
    "Save-GpuVMCapture", "Export-GpuVMCapture"];

fn allowed_for(role: Role, cmd: &str) -> bool {
    role == Role::App || !PERSON_ONLY.contains(&cmd)
}

/// The person's own console may ask for one named machine's viewer sandbox, which `gpuvm connect` makes before the
/// service pairs in it; the list of every machine's sandbox stays the app's, and agents get neither.
fn console_exception(role: Role, cmd: &str, args: &Value, for_agent: bool) -> bool {
    role == Role::Console && !for_agent && cmd == "Get-GpuVMViewerSandbox"
        && args.as_object().is_some_and(|a| a.len() == 1 && a.get("Name").and_then(Value::as_str).is_some_and(|n| !n.trim().is_empty()))
}

fn allowed(role: Role, cmd: &str, args: &Value, for_agent: bool) -> bool {
    allowed_for(role, cmd) || console_exception(role, cmd, args, for_agent)
}

struct Client {
    pid: u32,
    sid: String,
    session: u32,
    elevated: bool,
    admin: bool,
    role: Role,
}

fn identify(pipe: HANDLE) -> Result<Client, String> {
    let mut pid = 0;
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) } == 0 {
        return Err(last_error("GetNamedPipeClientProcessId"));
    }
    let process = open_process(pid)?;
    let image = process_image(process.raw())?;
    let allowed = install_dir().join("gpuvm.exe");
    if !image.as_os_str().eq_ignore_ascii_case(allowed.as_os_str()) {
        return Err(format!("program not allowed: {}", image.display()));
    }
    let token = process_token(process.raw())?;
    let role = role_of(&process_arguments(process.raw())?);
    let admin = token_is_admin(token.raw()).unwrap_or(false);
    Ok(Client { pid, sid: token_sid(token.raw())?, session: session_of(pid), elevated: token_elevated(token.raw())?, admin, role })
}

fn send(out: &mut &File, value: &Value) -> bool {
    writeln!(out, "{value}").and_then(|_| out.flush()).is_ok()
}

const MAX_REQUEST_LINE: u64 = 24 << 20;

// Everything past the confirmation runs as SYSTEM in the service or as the caller elevated in a worker: administrators only.
const NOT_ADMIN: &str = "GpuVM needs an administrator account on this PC.";

fn handle(pipe: HANDLE) {
    let client = match identify(pipe) {
        Ok(c) => c,
        Err(reason) => {
            log(&format!("rejected: {reason}"));
            return;
        }
    };
    answer(pipe, client, None);
}

fn answer(pipe: HANDLE, client: Client, worker: Option<Worker>) {
    let file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_handle(pipe) });
    let mut agent = crate::agent::Ctx::new(pipe, client.pid, false);
    if client.role != Role::App {
        agent.set_console();
    }
    let mut session = Session { pipe, out: &file, client, agent, worker };
    let mut reader = BufReader::new(&*file);
    let mut line = String::new();
    // One request at a time, as the app sends them: the synchronous pipe is never read and written at once.
    loop {
        line.clear();
        let n = std::io::Read::take(&mut reader, MAX_REQUEST_LINE).read_line(&mut line).unwrap_or(0);
        if n == 0 {
            return;
        }
        if !line.ends_with('\n') && n as u64 >= MAX_REQUEST_LINE {
            log("rejected: a request line over the limit");
            session.send(&json!({ "type": "result", "ok": false, "error": "The request is too large." }));
            return;
        }
        if session.request(&mut line) == Next::Close {
            return;
        }
    }
}

/// Whether the connection goes on after a request.
#[derive(PartialEq)]
enum Next {
    Read,
    Close,
}

impl Next {
    fn if_sent(sent: bool) -> Next {
        if sent { Next::Read } else { Next::Close }
    }
}

/// One connection: who is at its other end, and the worker started for them.
struct Session<'a> {
    pipe: HANDLE,
    out: &'a File,
    client: Client,
    agent: crate::agent::Ctx,
    worker: Option<Worker>,
}

impl Session<'_> {
    fn send(&self, event: &Value) -> bool {
        send(&mut &*self.out, event)
    }

    // The person can go away meanwhile: the next read ends the connection.
    fn refuse(&self, id: &Value, code: &str, error: &str) -> Next {
        self.send(&json!({ "id": id, "type": "result", "ok": false, "code": code, "error": error }));
        Next::Read
    }

    fn fail(&self, id: &Value, error: &str) {
        self.send(&json!({ "id": id, "type": "result", "ok": false, "error": error }));
    }

    fn request(&mut self, line: &mut String) -> Next {
        let Ok(mut request) = serde_json::from_str::<Value>(line) else {
            self.send(&json!({ "type": "result", "ok": false, "error": "Invalid request." }));
            return Next::Read;
        };
        if let (Some(cmd), Some(args)) = (request["cmd"].as_str().map(str::to_string), request.get_mut("args")) {
            crate::worker::typed_args(&cmd, args);
        }
        let id = request["id"].clone();
        if request["cmd"].is_null() && self.consent(&request) {
            return Next::Read;
        }
        if !self.client.admin {
            log("refused: the caller isn't an administrator of this PC");
            return self.refuse(&id, "not_admin", NOT_ADMIN);
        }
        match request["control"].as_str() {
            Some("stop-when-idle") => {
                STOP_WHEN_IDLE.store(true, Ordering::SeqCst);
                self.send(&json!({ "type": "control", "ok": true }));
                return Next::Read;
            }
            Some("status") => {
                self.send(&json!({ "type": "control", "ok": true, "stopping": STOPPING.load(Ordering::SeqCst), "waiting": job_names() }));
                return Next::Read;
            }
            _ => {}
        }
        if STOPPING.load(Ordering::SeqCst) {
            self.fail(&id, "The GpuVM service is stopping.");
            return Next::Close;
        }
        let Some(cmd) = request["cmd"].as_str().map(str::to_string) else {
            self.fail(&id, "Invalid request.");
            return Next::Read;
        };
        if !allowed(self.client.role, &cmd, &request["args"], crate::agent::acts_for_agent(&self.agent)) {
            log(&format!("refused from the console: {cmd}"));
            return self.refuse(&id, "person_only", &format!("{cmd} is only for the person, in the GpuVM app; the console can't run it."));
        }
        if crate::lock::is_command(&cmd) {
            self.lock_command(&id, &cmd, request, line)
        } else if crate::agent::is_command(&cmd) {
            let _busy = Busy::quick();
            let reply = crate::agent::result_line(&id, crate::agent::command(&cmd, &request["args"], &mut self.agent));
            Next::if_sent(self.send(&reply))
        } else {
            self.worker_command(&id, &cmd, request, line)
        }
    }

    // The administrator's confirmation window: what it is asked to confirm, and its answer. False for any other request.
    fn consent(&self, request: &Value) -> bool {
        let of_consent = self.client.role == Role::Consent;
        if let Some(nonce) = request["consentInfo"].as_str() {
            let info = (self.client.elevated && of_consent).then(|| consent_description(nonce, &self.client.sid)).flatten();
            self.send(&match info {
                Some(d) => json!({ "type": "consentInfo", "ok": true, "action": d["action"], "name": d["name"], "detail": d["detail"], "secondsLeft": d["secondsLeft"] }),
                None => json!({ "type": "consentInfo", "ok": false, "expired": of_consent && !consent_pending(nonce) }),
            });
            return true;
        }
        let Some(nonce) = request["consent"].as_str() else { return false };
        let ok = self.client.elevated && of_consent && approve_consent(nonce, &self.client.sid);
        log(&format!("confirmation {}", if ok { "accepted" } else { "rejected" }));
        self.send(&json!({ "type": "consent", "ok": ok }));
        true
    }

    fn lock_command(&self, id: &Value, cmd: &str, mut request: Value, line: &mut String) -> Next {
        let secret = matches!(cmd, "Unlock-GpuVM" | "Enable-GpuVMLock" | "Disable-GpuVMLock" | "Set-GpuVMLockPassword");
        let mut reply = if crate::agent::acts_for_agent(&self.agent) {
            log(&format!("refused for an agent: {cmd}"));
            json!({ "id": id, "type": "result", "ok": false, "code": "denied", "error": "Only the person can use a machine's lock, in GpuVM." })
        } else if let Err(r) = crate::lockgate::check(cmd, &request["args"]) {
            json!({ "id": id, "type": "result", "ok": false, "code": r.code, "error": r.message })
        } else {
            let _busy = Busy::for_command(cmd);
            let mut args = request["args"].take();
            let caller = crate::lock::Caller { session: self.client.session, sid: self.client.sid.clone() };
            let mut progress = |m: &str| {
                self.send(&json!({ "id": id, "type": "progress", "message": m }));
            };
            crate::lock::result_line(id, crate::lock::command(cmd, &mut args, self.pipe, &caller, &mut progress))
        };
        let sent = self.send(&reply);
        crate::lock::wipe_line(&mut reply);
        if secret {
            zeroize::Zeroize::zeroize(line);
        }
        Next::if_sent(sent)
    }

    // A command of the worker, once everything that can refuse it has let it through: the agents' rules, the machine's
    // lock, the administrator's confirmation and the caller's own access to the files it names.
    fn worker_command(&mut self, id: &Value, cmd: &str, mut request: Value, line: &mut String) -> Next {
        let by = crate::agent::asked_by(&self.agent, request["args"]["Connection"].as_str());
        let mut creation = crate::creation::Creation::of(&request, by);
        let gated = match crate::agent::gate(&mut request, self.client.pid, self.agent.is_agent_pipe()) {
            Ok(g) => g,
            Err(e) => {
                creation.failed(&e.code, &e.message);
                return self.refuse(id, &e.code, &e.message);
            }
        };
        let gate = if crate::agent::acts_for_agent(&self.agent) { crate::lockgate::check_for_agent } else { crate::lockgate::check };
        let lock_gate = match gate(cmd, &request["args"]) {
            Ok(g) => g,
            Err(r) => {
                creation.failed(r.code, &r.message);
                return self.refuse(id, r.code, &r.message);
            }
        };
        if needs_consent(&request) {
            let confirmed = request["consent"].as_str().is_some_and(|n| take_consent(n, self.client.pid, &request));
            if !confirmed {
                let nonce = new_consent(self.client.pid, &self.client.sid, &request);
                self.send(&json!({ "id": id, "type": "result", "ok": false, "error": "This needs your confirmation as administrator.", "consent": nonce }));
                return Next::Read;
            }
            log(&format!("{cmd} confirmed"));
        }
        if let crate::lockgate::Gate::DeleteLocked(name) = &lock_gate {
            let _busy = Busy::for_command(cmd);
            return Next::if_sent(self.send(&match crate::lock::delete_locked(name) {
                Ok(data) => json!({ "id": id, "type": "result", "ok": true, "data": data }),
                Err(e) => json!({ "id": id, "type": "result", "ok": false, "error": e }),
            }));
        }
        let _hold = crate::lock::hold(crate::lockgate::machines(cmd, &request["args"]));
        if let Err(e) = check_paths_as_client(self.pipe, &request) {
            creation.failed("", &e);
            self.fail(id, &e);
            return Next::Read;
        }
        if self.worker.is_none() {
            match elevated_user_token(self.client.session, &self.client.sid).and_then(|t| spawn_worker(&t)) {
                Ok(w) => self.worker = Some(w),
                Err(e) => {
                    creation.failed("", &e);
                    log(&format!("worker: {e}"));
                    self.fail(id, &e);
                    return Next::Close;
                }
            }
        }
        let _busy = Busy::for_command(cmd);
        let secret = crate::worker::SECRET_COMMANDS.contains(&cmd);
        let mut forward = zeroize::Zeroizing::new(json!({ "id": id, "cmd": cmd, "args": request["args"] }).to_string());
        if secret {
            crate::core::secure::wipe_value(&mut request);
            zeroize::Zeroize::zeroize(line);
        }
        forward.push('\n');
        let worker = self.worker.as_mut().unwrap();
        if worker.stdin.write_all(forward.as_bytes()).and_then(|_| worker.stdin.flush()).is_err() {
            self.fail(id, "GpuVM stopped responding.");
            return Next::Close;
        }
        drop(forward);
        self.relay(id, secret, creation, gated)
    }

    // The worker's lines passed on until its result. The request still finishes if the app goes away meanwhile: never
    // stop halfway.
    fn relay(&mut self, id: &Value, secret: bool, mut creation: crate::creation::Creation, gated: crate::agent::Gated) -> Next {
        let mut gated = Some(gated);
        let mut client_gone = false;
        let mut event = String::new();
        loop {
            event.clear();
            if self.worker.as_mut().is_none_or(|w| w.stdout.read_line(&mut event).unwrap_or(0) == 0) {
                if !client_gone {
                    self.fail(id, "GpuVM stopped responding.");
                }
                return Next::Close;
            }
            if !client_gone {
                let mut out = self.out;
                client_gone = out.write_all(event.as_bytes()).and_then(|_| out.flush()).is_err();
            }
            let mut parsed = serde_json::from_str::<Value>(&event).unwrap_or(Value::Null);
            if secret {
                zeroize::Zeroize::zeroize(&mut event);
            }
            let done = parsed["type"] == "result" && parsed["id"] == *id;
            if done {
                creation.answered(&parsed);
                if parsed["ok"] == json!(true) {
                    if let Some(g) = gated.take() {
                        g.succeeded(&parsed["data"]);
                    }
                }
            }
            if secret {
                crate::core::secure::wipe_value(&mut parsed);
            }
            if done {
                return Next::if_sent(!client_gone);
            }
        }
    }
}

pub fn serve() {
    if let Err(e) = secure_data() {
        log(&e);
    }
    crate::agent::start();
    crate::hcs::relay::start();
    crate::lock::start();
    crate::password_watch::start();
    // SYSTEM and Administrators: full access. Users signed in at this PC: read and write only. Network: denied.
    let sddl = format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x{CLIENT_ACCESS:08x};;;IU)(D;;GA;;;NU)");
    let sd = SecurityDescriptor::from_sddl(&sddl).unwrap_or_else(|e| {
        log(&failed("SDDL", &e));
        std::process::exit(1)
    });
    let name = wide(PIPE);
    let mut first = true;
    loop {
        // The first instance claims the name: if another program took it first, the service stops instead.
        let open = PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        let pipe = unsafe {
            CreateNamedPipeW(name.as_ptr(), open, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES, 65536, 65536, 0, sd.attributes().as_ptr())
        };
        if pipe == INVALID_HANDLE_VALUE {
            log(&last_error("CreateNamedPipeW"));
            if first {
                std::process::exit(1);
            }
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        first = false;
        let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) } != 0 || last_code() == ERROR_PIPE_CONNECTED;
        // SAFETY: just made, and nobody else closes it.
        let pipe = unsafe { Handle::own(pipe) };
        if !connected {
            continue;
        }
        // Counted in order: a connection opened before the app's "stop when idle" keeps the service up; one opened after cancels the stop.
        CONNECTIONS.fetch_add(1, Ordering::SeqCst);
        STOP_WHEN_IDLE.store(false, Ordering::SeqCst);
        std::thread::spawn(move || {
            let pipe = pipe;
            handle(pipe.raw());
            unsafe {
                FlushFileBuffers(pipe.raw());
                DisconnectNamedPipe(pipe.raw());
            }
            if CONNECTIONS.fetch_sub(1, Ordering::SeqCst) == 1 && STOP_WHEN_IDLE.load(Ordering::SeqCst) {
                crate::lock::stop_wipe_now();
                crate::lock::lock_all("GpuVM quit", Duration::from_secs(60));
                // GpuVM opened again while the machines were locking: the service stays.
                if CONNECTIONS.load(Ordering::SeqCst) == 0 && STOP_WHEN_IDLE.load(Ordering::SeqCst) {
                    log("stopped when GpuVM quit");
                    crate::stop_now();
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_is_the_app_only_when_gpuvm_started_as_its_window() {
        let exe = r#""C:\Program Files\GpuVM\gpuvm.exe""#;
        let role = |rest: &str| role_of(&split_arguments(&format!("{exe} {rest}")));
        assert_eq!(role(""), Role::App);
        assert_eq!(role("--view win11"), Role::App);
        assert_eq!(role("--tray"), Role::App, "started in the tray for an agent's request");
        assert_eq!(role("--consent 0123abcd"), Role::Consent);
        for console in ["call Resolve-GpuVMAdminPrompt -Name a -Answer Allow", "call Resolve-GpuVMAgentOffer '{\"Id\":\"x\",\"Accept\":true}'",
            "list", "--mcp", "--consent", "--consent a b", "help", "--View x", "--tray list", "--Tray"] {
            assert_eq!(role(console), Role::Console, "{console}");
        }
        for cmd in ["Get-GpuVMGuestPassword", "Reset-GpuVMGuestPassword"] {
            assert!(PERSON_ONLY.contains(&cmd), "{cmd}");
        }
        for cmd in PERSON_ONLY {
            assert!(allowed_for(Role::App, cmd) && !allowed_for(Role::Console, cmd) && !allowed_for(Role::Consent, cmd), "{cmd}");
        }
        for cmd in ["Get-GpuVM", "New-GpuVM", "Remove-GpuVM", "Invoke-GpuVMPower", "Get-GpuVMAgentSettings"] {
            assert!(allowed_for(Role::Console, cmd), "{cmd}");
        }
        assert!(allowed_for(Role::App, "Set-GpuVMGpu") && !allowed_for(Role::Console, "Set-GpuVMGpu"), "only the app window gives a machine the GPU");
    }

    /// What a connection of `client` gets for each of `requests`, with a worker that says `events`.
    fn answers(client: Client, requests: &[Value], events: &[Value]) -> Vec<Value> {
        let name = format!(r"\\.\pipe\gpuvm-test-{}-{}", std::process::id(), client.pid);
        // SAFETY: a NUL-terminated name and no attributes; Handle owns the pipe.
        let pipe = unsafe { Handle::own(CreateNamedPipeW(wide(&name).as_ptr(), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 65536, 65536, 0, std::ptr::null())) };
        assert!(pipe.raw() != INVALID_HANDLE_VALUE);
        let mut app = File::options().read(true).write(true).open(&name).unwrap();
        let file = |h: std::os::windows::io::OwnedHandle| File::from(h);
        let ((stdout, mut says), (gets, stdin)) = (std::io::pipe().unwrap(), std::io::pipe().unwrap());
        for e in events {
            writeln!(says, "{e}").unwrap();
        }
        drop(says);
        // SAFETY: a null closes nothing.
        let worker = Worker { process: unsafe { Handle::own(std::ptr::null_mut()) }, stdin: file(stdin.into()), stdout: BufReader::new(file(stdout.into())) };
        let service = std::thread::spawn(move || {
            let pipe = pipe;
            answer(pipe.raw(), client, Some(worker));
        });
        let mut reader = BufReader::new(app.try_clone().unwrap());
        let replies = requests.iter().map(|r| {
            writeln!(app, "{r}").unwrap();
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(!line.is_empty(), "no answer to {r}");
            serde_json::from_str(&line).unwrap()
        }).collect();
        drop((app, reader));
        service.join().unwrap();
        drop(gets);
        replies
    }

    #[test]
    fn a_connection_logs_how_each_creation_it_asked_for_ended() {
        let client = |pid| Client { pid, sid: "S-1-5-21-1".into(), session: 0, elevated: false, admin: true, role: Role::App };
        let new = |id: u32, args: Value| json!({ "id": id, "cmd": "New-GpuVM", "args": args });
        let logged = || std::mem::take(&mut *LOGGED.lock().unwrap()).into_iter().filter(|l| l.starts_with("create: ")).collect::<Vec<_>>();
        logged();

        let replies = answers(client(701), &[
            new(2, json!({ "Name": "Diary", "IsoPath": r"\\server\share\win.iso" })),
            new(3, json!({ "Name": "Diary", "Template": "win" })),
            new(4, json!({ "Name": "Diary", "Template": "win" })),
        ], &[
            json!({ "id": 3, "type": "result", "ok": false, "error": "The disk is full." }),
            json!({ "id": 4, "type": "result", "ok": true, "data": [{ "name": "Diary" }] }),
        ]);
        assert_eq!(replies.iter().map(|r| r["ok"] == true).collect::<Vec<_>>(), [false, false, true], "{replies:?}");
        let lines = logged();
        assert_eq!(lines.len(), 3, "{lines:?}");
        for (line, says) in lines.iter().zip(["isn't a path on a disk of this PC.", ": The disk is full.", "a machine was made for the person from template 'win'"]) {
            assert!(line.contains(says) && !line.contains("Diary"), "{line}");
        }

        crate::lock::WIPING.store(true, Ordering::SeqCst);
        let replies = answers(client(703), &[new(1, json!({ "Name": "Diary", "Template": "win" }))], &[]);
        crate::lock::WIPING.store(false, Ordering::SeqCst);
        assert_eq!(replies[0]["code"], "wiping");
        let lines = logged();
        assert!(lines.len() == 1 && lines[0].ends_with("(wiping)"), "{lines:?}");

        let mut agent = crate::agent::Ctx::new(std::ptr::null_mut(), 702, false);
        crate::agent::command("Connect-GpuVMAgentClient", &json!({ "Client": { "name": "claude-code" } }), &mut agent).unwrap();
        let replies = answers(client(702), &[new(1, json!({ "Name": "Diary", "Template": "win" }))], &[]);
        assert_eq!(replies[0]["code"], "denied");
        let lines = logged();
        assert!(lines.len() == 1 && lines[0].contains("agent client") && lines[0].ends_with(": denied"), "{lines:?}");
    }

    #[test]
    fn nothing_logged_can_start_a_line_of_its_own() {
        log("agent: client a\r\n1766400000 lock: a machine was locked\u{85}x\u{2029}y connected");
        let lines = LOGGED.lock().unwrap().clone();
        assert!(lines.contains(&"agent: client a  1766400000 lock: a machine was locked x y connected".to_string()), "{lines:?}");
    }

    #[test]
    fn a_stop_names_each_running_job_once_and_never_quick_reads() {
        let first = Busy::for_command("Update-UnitTestJob");
        let second = Busy::for_command("Update-UnitTestJob");
        let read = Busy::for_command("Get-UnitTestRead");
        let named = |n: &str| job_names().iter().filter(|j| j.as_str() == n).count();
        assert_eq!(named("Update-UnitTestJob"), 1);
        assert_eq!(named("Get-UnitTestRead"), 0);
        drop(first);
        assert_eq!(named("Update-UnitTestJob"), 1, "one of the two still runs");
        drop((second, read));
        assert_eq!(named("Update-UnitTestJob"), 0);
    }

    #[test]
    fn every_job_a_stop_waits_for_has_plain_words_in_the_app() {
        let words = include_str!("../../src/jobWords.ts");
        let jobs: Vec<&str> = crate::commands::names().chain(crate::lock::COMMANDS.iter().copied()).filter(|c| is_job(c)).collect();
        assert!(jobs.contains(&"Update-GpuVMTemplate") && jobs.contains(&"Start-GpuVMWipeFreeSpace"));
        let missing: Vec<&str> = jobs.into_iter().filter(|c| !words.contains(&format!("\"{c}\": () => t(\""))).collect();
        assert!(missing.is_empty(), "add these to app/src/jobWords.ts: {missing:?}");
    }

    #[test]
    fn the_console_gets_one_named_machine_s_viewer_sandbox_and_nothing_more() {
        const CMD: &str = "Get-GpuVMViewerSandbox";
        assert!(PERSON_ONLY.contains(&CMD));
        let named = json!({ "Name": "win11" });
        assert!(allowed(Role::Console, CMD, &named, false), "the person's console, one machine");
        assert!(allowed(Role::App, CMD, &json!({}), false), "the app lists every machine's");
        for args in [json!({}), json!(null), json!({ "Name": "" }), json!({ "Name": "  " }), json!({ "Name": 5 }), json!({ "Name": "win11", "Extra": 1 })] {
            assert!(!allowed(Role::Console, CMD, &args, false), "{args}");
        }
        assert!(!allowed(Role::Console, CMD, &named, true), "an agent or MCP caller");
        assert!(!allowed(Role::Consent, CMD, &named, false));
        for cmd in PERSON_ONLY.iter().filter(|c| **c != CMD) {
            assert!(!allowed(Role::Console, cmd, &named, false), "{cmd}");
        }
    }

    #[test]
    fn a_locked_machine_s_viewer_sandbox_is_refused_to_the_console_too() {
        use crate::core::vault::outside::tests::{lock_files, scratch};
        let root = scratch("viewer-sandbox");
        lock_files(&root, "safe");
        std::fs::create_dir_all(root.join("open")).unwrap();
        let args = json!({ "Name": "safe" });
        assert!(allowed(Role::Console, "Get-GpuVMViewerSandbox", &args, false));
        assert_eq!(crate::lockgate::check_in(&root, "Get-GpuVMViewerSandbox", &args, false).unwrap_err().code, "locked");
        assert!(crate::lockgate::check_in(&root, "Get-GpuVMViewerSandbox", &json!({ "Name": "open" }), false).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_confirmation_names_what_it_deletes_to_its_owner_only() {
        let request = json!({ "cmd": "Remove-GpuVM", "args": { "Name": "win11", "DeleteDisk": true } });
        let nonce = new_consent(1, "S-1-5-21-1", &request);
        let mut info = consent_description(&nonce, "S-1-5-21-1").unwrap();
        let left = info.as_object_mut().unwrap().remove("secondsLeft").unwrap().as_u64().unwrap();
        assert!((CONSENT_TTL.as_secs() - 5..=CONSENT_TTL.as_secs()).contains(&left), "{left}");
        assert_eq!(info, json!({ "action": "delete-machine-and-disk", "name": "win11", "detail": "" }));
        assert!(consent_description(&nonce, "S-1-5-21-2").is_none());
        assert!(consent_description("nope", "S-1-5-21-1").is_none());
        assert!(consent_pending(&nonce), "another person's isn't told as expired");
        assert!(!consent_pending("nope"));
        assert!(approve_consent(&nonce, "S-1-5-21-1"));
        assert!(consent_description(&nonce, "S-1-5-21-1").is_none(), "shown only before it is approved");
        assert!(take_consent(&nonce, 1, &request));
        for (cmd, args, action) in [("Remove-GpuVMTemplate", json!({ "Name": "t" }), "delete-template"), ("Remove-GpuVMBase", json!({ "Key": "k" }), "delete-base"),
            ("Restore-GpuVMRestorePoint", json!({ "Name": "a", "Id": 3 }), "restore-point"), ("Set-GpuVMUse", json!({ "Name": "a", "Use": "none" }), "use-none")] {
            let r = json!({ "cmd": cmd, "args": args });
            assert!(needs_consent(&r), "{cmd}");
            assert_eq!(describe(&r)["action"], action, "{cmd}");
        }
        for cmd in NEEDS_CONSENT {
            assert_ne!(describe(&json!({ "cmd": cmd, "args": {} }))["action"], "unknown", "{cmd}");
        }
    }

    // The command line is read from the process as Windows started it, not from anything the client sends.
    #[test]
    fn a_clients_arguments_come_from_windows() {
        let mut child = std::process::Command::new(crate::core::paths::system_exe("PING.EXE")).args(["-n", "3", "127.0.0.1"])
            .stdout(std::process::Stdio::null()).spawn().unwrap();
        let process = open_process(child.id()).unwrap();
        let args = process_arguments(process.raw()).unwrap();
        let _ = child.kill();
        assert_eq!(&args[1..], ["-n", "3", "127.0.0.1"]);
        assert_eq!(role_of(&args), Role::Console);
    }

    #[test]
    fn the_worker_gets_windows_variables_from_the_service_not_the_user() {
        let user = vec![("USERNAME".into(), "person".into()), ("SystemRoot".into(), r"Q:\planted".into()), ("PROGRAMDATA".into(), r"Q:\planted".into()),
            ("windir".into(), r"Q:\planted".into()), ("PSModulePath".into(), r"Q:\mods".into()), ("Path".into(), r"Q:\bin".into()),
            ("TEMP".into(), r"Q:\temp".into()), ("APPDATA".into(), r"C:\Users\person\AppData\Roaming".into())];
        let system = |k: &str| match k {
            "SystemRoot" | "windir" => Some(r"C:\Windows".to_string()),
            "ProgramData" => Some(r"C:\ProgramData".to_string()),
            "PSModulePath" => Some(r"C:\Windows\system32\WindowsPowerShell\v1.0\Modules".to_string()),
            "Path" => Some(r"C:\Windows\system32".to_string()),
            _ => None,
        };
        let env = worker_environment(user, system, Path::new(r"C:\ProgramData\GpuVM\temp"));
        let get = |k: &str| env.iter().filter(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.as_str()).collect::<Vec<_>>();
        assert_eq!(get("SystemRoot"), [r"C:\Windows"]);
        assert_eq!(get("windir"), [r"C:\Windows"]);
        assert_eq!(get("ProgramData"), [r"C:\ProgramData"]);
        assert_eq!(get("PSModulePath"), [r"C:\Windows\system32\WindowsPowerShell\v1.0\Modules"]);
        assert_eq!(get("Path"), [r"C:\Windows\system32"]);
        assert_eq!(get("TEMP"), [r"C:\ProgramData\GpuVM\temp"]);
        assert_eq!(get("TMP"), [r"C:\ProgramData\GpuVM\temp"]);
        assert_eq!(get("USERNAME"), ["person"]);
        assert_eq!(get("APPDATA"), [r"C:\Users\person\AppData\Roaming"]);
        assert!(!env.iter().any(|(_, v)| v.starts_with("Q:")));
        let block = write_block(&env);
        assert_eq!(unsafe { read_block(block.as_ptr()) }, env);
    }

    #[test]
    fn a_variable_of_the_user_can_start_with_any_letter() {
        let env = [("=C:", r"C:\x"), ("ñandú", "1"), ("é", "a=b"), ("日本", "")].map(|(k, v)| (k.to_string(), v.to_string()));
        let block = write_block(&env);
        assert_eq!(unsafe { read_block(block.as_ptr()) }, env);
    }

    // Lab: what CreateEnvironmentBlock gives this user (HKCU\Environment included) and what the worker gets from it.
    #[test]
    #[ignore]
    fn lab_worker_environment_of_this_user() {
        let process = unsafe { Handle::own(GetCurrentProcess()) };
        let mut token = std::ptr::null_mut();
        assert!(unsafe { OpenProcessToken(process.raw(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token) } != 0);
        std::mem::forget(process);
        let token = unsafe { Handle::own(token) };
        let user = user_environment(&token).unwrap();
        let worker = worker_environment(user.clone(), |k| std::env::var(k).ok().filter(|v| !v.is_empty()), Path::new(r"C:\ProgramData\GpuVM\temp"));
        for k in ["SystemRoot", "windir", "ProgramData", "PSModulePath", "TEMP"] {
            let find = |e: &[(String, String)]| e.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.clone()).unwrap_or_default();
            println!("@@{k}|block={}|worker={}", find(&user), find(&worker));
        }
        for (label, env) in [("block", &user), ("worker", &worker)] {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "core::paths::tests::probe_old_and_new_lookups", "--nocapture", "--test-threads=1"])
                .env_clear().envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str()))).output().unwrap();
            for line in String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.split_once("@@").map(|(_, v)| v.to_string())) {
                println!("@@process started with the {label} environment: {line}");
            }
        }
    }
}

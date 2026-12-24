// What an agent asks reaches the person through the app's Windows notification. With GpuVM closed nobody would know, so
// this process (the person's own, never the service) starts the app in the tray, where it notifies as always.

use std::ptr::{null, null_mut};

use serde_json::Value;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, HANDLE};
use windows_sys::Win32::Security::{DuplicateTokenEx, SecurityImpersonation, TokenPrimary, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID,
    TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::Threading::{CreateProcessW, CreateProcessWithTokenW, GetCurrentProcess, OpenMutexW, OpenProcess, OpenProcessToken,
    CREATE_BREAKAWAY_FROM_JOB, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOW,
    SYNCHRONIZATION_SYNCHRONIZE};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

// tauri-plugin-single-instance's mutex: the app's id and "-sim".
const APP_MUTEX: &str = "dev.alenj0x1.gpuvm-sim";

/// The person's desktop, as `person` needs it.
pub trait Desktop {
    fn app_runs(&self) -> bool;
    fn start_app(&self) -> Result<(), String>;
}

/// After the service took `op`: with no GpuVM running, starts it in the tray when `op` waits for the person. `pending`
/// says whether a request still waits ("Allow for this task" answers some at once). A failure is only logged: the
/// request stands, and shows when the person opens GpuVM.
pub fn person(op: &str, reply: &Value, desktop: &dyn Desktop, pending: &dyn Fn(&str) -> bool) {
    let waits = match op {
        "offer.create" | "human.request" => true,
        "approval.request" => !desktop.app_runs() && reply["requestId"].as_str().is_some_and(pending),
        _ => false,
    };
    if !waits || desktop.app_runs() {
        return;
    }
    if let Err(e) = desktop.start_app() {
        super::server::log(&format!("couldn't start GpuVM to tell the person: {e}"));
    }
}

pub struct Windows;

impl Desktop for Windows {
    fn app_runs(&self) -> bool {
        let name = wide(APP_MUTEX);
        // SAFETY: a NUL-terminated name; the handle, if any, is closed.
        unsafe {
            let mutex = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr());
            if mutex.is_null() {
                // One of an elevated GpuVM can't be opened from here, and still means it runs.
                return GetLastError() == ERROR_ACCESS_DENIED;
            }
            CloseHandle(mutex);
            true
        }
    }

    fn start_app(&self) -> Result<(), String> {
        launch(&std::env::current_exe().map_err(|e| e.to_string())?, crate::TRAY_ARG)
    }
}

/// Opens GpuVM on `machine` (a valid name). Closed, it starts as the person would start it: never with the administrator
/// rights an elevated agent has. Open, a second one tells it and ends, with this process's own rights: without them,
/// Windows wouldn't let it talk to a GpuVM the person runs as administrator. Says whether it was closed.
pub fn view(machine: &str) -> Result<bool, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if Windows.app_runs() {
        return std::process::Command::new(exe).args(["--view", machine]).spawn().map(|_| false).map_err(|e| e.to_string());
    }
    // A GpuVM that didn't end well left this machine as shown to the person.
    crate::viewer::forget_state(machine);
    launch(&exe, &format!("--view {machine}")).map(|()| true)
}

// Runs `exe` as the desktop's user, on its own: outside the agent's job, with none of its handles, its variables or its
// administrator rights.
fn launch(exe: &std::path::Path, args: &str) -> Result<(), String> {
    let folder = exe.parent().ok_or("no folder")?;
    let mut line = wide(&format!("\"{}\" {args}", exe.display()));
    let (exe, folder) = (wide(&exe.to_string_lossy()), wide(&folder.to_string_lossy()));
    // SAFETY: a call with no arguments.
    let shell = unsafe { GetShellWindow() };
    if shell.is_null() {
        return Err("nobody is signed in on this desktop".into());
    }
    let elevated = crate::elevated();
    let token = if elevated { shell_token(shell)? } else { own_token()? };
    let mut env = null_mut();
    // SAFETY: a valid token; the block is freed by Environment.
    if unsafe { CreateEnvironmentBlock(&mut env, token.0, 0) } == 0 {
        return Err(last("CreateEnvironmentBlock"));
    }
    let env = Environment(env);
    let startup = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut made = PROCESS_INFORMATION::default();
    // No handle is inherited, so the app never holds the agent's pipes open.
    let ok = if elevated {
        // SAFETY: a primary token, texts that end in a NUL (the command line in memory Windows may write), an environment
        // in UTF-16, as the flag says, and structures of ours; all alive during the call.
        unsafe { CreateProcessWithTokenW(token.0, 0, exe.as_ptr(), line.as_mut_ptr(), CREATE_UNICODE_ENVIRONMENT, env.0, folder.as_ptr(), &startup, &mut made) != 0 }
    } else {
        // SAFETY: as above, without a token.
        let mut create = |flags| unsafe {
            CreateProcessW(exe.as_ptr(), line.as_mut_ptr(), null(), null(), 0, CREATE_UNICODE_ENVIRONMENT | flags, env.0, folder.as_ptr(), &startup, &mut made) != 0
        };
        // Out of the agent's job when it allows it: closing the agent must not close GpuVM.
        create(CREATE_BREAKAWAY_FROM_JOB) || std::io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) && create(0)
    };
    if !ok {
        return Err(last("CreateProcess"));
    }
    drop((Handle(made.hThread), Handle(made.hProcess)));
    Ok(())
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: an owned handle, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

struct Environment(*mut std::ffi::c_void);

impl Drop for Environment {
    fn drop(&mut self) {
        // SAFETY: a block from CreateEnvironmentBlock, freed once.
        unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn last(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

fn own_token() -> Result<Handle, String> {
    let mut token = null_mut();
    // SAFETY: this process's own token; the handle is owned by Handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token) } == 0 {
        return Err(last("OpenProcessToken"));
    }
    Ok(Handle(token))
}

// The desktop's own user, without administrator rights: an elevated GpuVM hidden in the tray couldn't be opened from the
// Start menu (Windows keeps programs without them from talking to it).
fn shell_token(shell: windows_sys::Win32::Foundation::HWND) -> Result<Handle, String> {
    let mut pid = 0;
    // SAFETY: a window handle, which Windows checks: gone, it leaves 0, which can't be opened.
    unsafe { GetWindowThreadProcessId(shell, &mut pid) };
    // SAFETY: only a process id; the handle is owned below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(last("OpenProcess"));
    }
    let process = Handle(process);
    let mut token = null_mut();
    // SAFETY: the process just opened, and a pointer of ours for the token, owned below.
    if unsafe { OpenProcessToken(process.0, TOKEN_DUPLICATE, &mut token) } == 0 {
        return Err(last("OpenProcessToken"));
    }
    let token = Handle(token);
    let access = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT | TOKEN_ADJUST_SESSIONID;
    let mut copy = null_mut();
    // SAFETY: the token just opened, and a pointer of ours for its copy, owned below.
    if unsafe { DuplicateTokenEx(token.0, access, null(), SecurityImpersonation, TokenPrimary, &mut copy) } == 0 {
        return Err(last("DuplicateTokenEx"));
    }
    Ok(Handle(copy))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::Cell;

    struct Fake {
        runs: bool,
        started: Cell<u32>,
    }

    impl Desktop for Fake {
        fn app_runs(&self) -> bool {
            self.runs
        }
        fn start_app(&self) -> Result<(), String> {
            self.started.set(self.started.get() + 1);
            Err("the test starts nothing".into())
        }
    }

    fn starts(runs: bool, op: &str, pending: bool) -> u32 {
        let desktop = Fake { runs, started: Cell::new(0) };
        person(op, &json!({ "requestId": "r1", "offerId": "o1" }), &desktop, &|id| id == "r1" && pending);
        desktop.started.get()
    }

    #[test]
    fn with_gpuvm_closed_what_waits_for_the_person_starts_it_once() {
        for op in ["approval.request", "offer.create", "human.request"] {
            assert_eq!(starts(false, op, true), 1, "{op}");
            assert_eq!(starts(true, op, true), 0, "{op}: the running app already notifies");
        }
    }

    #[test]
    fn nothing_else_starts_it() {
        assert_eq!(starts(false, "approval.request", false), 0, "allowed for the task: nothing to answer");
        for op in ["approval.get", "offer.get", "offers.list", "request.revoke", "machine.take", "agent.invoke", "client.connect"] {
            assert_eq!(starts(false, op, true), 0, "{op}");
        }
    }

    #[test]
    fn the_app_is_found_by_its_own_single_instance_mutex() {
        let config: Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        assert_eq!(APP_MUTEX, format!("{}-sim", config["identifier"].as_str().unwrap()));
    }
}

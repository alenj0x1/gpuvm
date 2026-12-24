#![windows_subsystem = "windows"]

#[cfg(all(feature = "fake-platform", not(debug_assertions)))]
compile_error!("fake-platform replaces Hyper-V with an in-memory fake: it is for tests, never a release build");

mod agent;
mod agent_log;
mod agent_pipe;
mod commands;
mod core;
mod creation;
mod fault;
mod hcs;
mod hv;
mod lock;
mod lockgate;
// The viewers' sandboxes, shared with the app: a machine's pairing runs in the same AppContainer as its streams.
#[path = "../../src-tauri/src/lowbox.rs"]
#[allow(dead_code)]
mod lowbox;
mod offer;
mod password_watch;
mod server;
mod win;
mod wire;
mod worker;

use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::Duration;

use windows_sys::core::PWSTR;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;
use windows_sys::Win32::System::Services::*;

use win::{failed, last_error, open_process_for, wide, SecurityDescriptor};
use crate::win::zeroed;

const SERVICE: &str = "GpuVM";

static STATUS: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

fn set_state(state: SERVICE_STATUS_CURRENT_STATE, checkpoint: u32) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_SESSIONCHANGE | SERVICE_ACCEPT_POWEREVENT } else { 0 },
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: checkpoint,
        dwWaitHint: if state == SERVICE_STOP_PENDING { 30_000 } else { 0 },
    };
    // SAFETY: what Windows gave the service to say its state, valid while the process lives; a null is refused.
    unsafe { SetServiceStatus(STATUS.load(Ordering::SeqCst), &status) };
}

pub fn stop_now() -> ! {
    within(Duration::from_secs(1), agent::expire_unanswered);
    set_state(SERVICE_STOPPED, 0);
    std::thread::sleep(Duration::from_millis(100));
    std::process::exit(0);
}

// Runs `f` on its own thread and waits for it at most `limit`: the control handler must answer Windows in time.
fn within(limit: Duration, f: impl FnOnce() + Send + 'static) {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        f();
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(limit);
}

// Windows calls it on the dispatcher's thread, with data that depends on the control and is valid during the call.
unsafe extern "system" fn control(code: u32, event: u32, data: *mut c_void, _: *mut c_void) -> u32 {
    if code == SERVICE_CONTROL_SESSIONCHANGE {
        let note = data as *const windows_sys::Win32::System::RemoteDesktop::WTSSESSION_NOTIFICATION;
        // SAFETY: with this control the data is that structure, valid during the call.
        let session = unsafe { note.as_ref() }.map(|n| n.dwSessionId);
        lock::on_session_change(event, session);
    } else if code == SERVICE_CONTROL_POWEREVENT {
        within(Duration::from_secs(10), move || lock::on_power_event(event));
    } else if code == SERVICE_CONTROL_SHUTDOWN {
        // Windows gives services a few seconds at shutdown: the machines are turned off and their vaults locked.
        std::thread::spawn(|| {
            within(Duration::from_secs(4), || lock::lock_all("PC shutdown", Duration::ZERO));
            stop_now()
        });
    } else if code == SERVICE_CONTROL_STOP {
        server::STOPPING.store(true, Ordering::SeqCst);
        agent_log::release_waiters();
        lock::stop_wipe_now();
        let long = 600;
        std::thread::spawn(move || {
            let start = std::time::Instant::now();
            let jobs = server::running_jobs();
            if !jobs.is_empty() {
                server::log(&format!("stopping: waiting for {jobs}"));
            }
            let mut checkpoint = 1;
            let mut wait = |counter: &std::sync::atomic::AtomicUsize, limit: u64| {
                let since = std::time::Instant::now();
                while counter.load(Ordering::SeqCst) > 0 && since.elapsed() < Duration::from_secs(limit) {
                    set_state(SERVICE_STOP_PENDING, checkpoint);
                    checkpoint += 1;
                    std::thread::sleep(Duration::from_millis(250));
                }
            };
            wait(&server::BUSY, long);
            wait(&server::QUICK, 5);
            let (busy, quick) = (server::BUSY.load(Ordering::SeqCst), server::QUICK.load(Ordering::SeqCst));
            if busy + quick > 0 {
                server::log(&format!("stopping after {:.1} s with {busy} job(s) ({}) and {quick} request(s) still running: ended", start.elapsed().as_secs_f64(), server::running_jobs()));
            }
            set_state(SERVICE_STOP_PENDING, checkpoint);
            within(Duration::from_secs(25), || lock::lock_all("service stop", Duration::from_secs(15)));
            stop_now();
        });
    }
    NO_ERROR
}

unsafe extern "system" fn service_main(_: u32, _: *mut PWSTR) {
    let name = wide(SERVICE);
    // SAFETY: a NUL-terminated name, and a function with the shape Windows calls, which uses no context.
    let status = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), std::ptr::null()) };
    if status.is_null() {
        // It could never say it runs nor hear a stop.
        server::log(&last_error("RegisterServiceCtrlHandlerExW"));
        std::process::exit(1);
    }
    STATUS.store(status, Ordering::SeqCst);
    set_state(SERVICE_RUNNING, 0);
    std::thread::spawn(server::serve);
}

/// The service manager or a service, open: never null, and closed when dropped.
struct ScHandle(SC_HANDLE);
impl Drop for ScHandle {
    fn drop(&mut self) {
        // SAFETY: owned by this value and closed once.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager() -> Result<ScHandle, String> {
    // SAFETY: this PC's own manager, so no names.
    let h = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ALL_ACCESS) };
    if h.is_null() { Err(last_error("OpenSCManagerW")) } else { Ok(ScHandle(h)) }
}

fn open_service(scm: &ScHandle) -> Option<ScHandle> {
    // SAFETY: the open manager and a NUL-terminated name.
    let h = unsafe { OpenServiceW(scm.0, wide(SERVICE).as_ptr(), SERVICE_ALL_ACCESS) };
    if h.is_null() { None } else { Some(ScHandle(h)) }
}

fn ask_to_stop(svc: &ScHandle) {
    let mut status: SERVICE_STATUS = zeroed();
    // SAFETY: an open service and a structure of ours to fill.
    unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut status) };
}


fn stop_and_wait(svc: &ScHandle) {
    let process_info = || {
        let mut info: SERVICE_STATUS_PROCESS = zeroed();
        let mut needed = 0;
        // SAFETY: an open service, and the structure this kind of information asks for, with its size.
        let ok = unsafe {
            QueryServiceStatusEx(svc.0, SC_STATUS_PROCESS_INFO, (&raw mut info).cast(), std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32, &mut needed)
        };
        (ok != 0).then_some(info)
    };
    let asked = process_info().map(|i| i.dwProcessId).unwrap_or(0);
    ask_to_stop(svc);
    for _ in 0..300 {
        match process_info() {
            Some(i) if i.dwCurrentState == SERVICE_STOPPED || i.dwProcessId != asked => return,
            None => return,
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let info = process_info().filter(|i| i.dwProcessId == asked && i.dwCurrentState != SERVICE_STOPPED);
    if let Some(info) = info.filter(|i| i.dwProcessId != 0) {
        end_process(info.dwProcessId);
        server::log(&format!("the service didn't stop in 30 s (state {}); its process {} was ended", info.dwCurrentState, info.dwProcessId));
    }
    // Windows' recovery restarts a service whose process was ended (2 s later): stop that instance too, or the installer can't replace the exe.
    let mut other: Option<(u32, std::time::Instant)> = None;
    for _ in 0..450 {
        match process_info() {
            Some(i) if i.dwCurrentState == SERVICE_STOPPED => return,
            None => return,
            Some(i) if i.dwProcessId != asked && i.dwProcessId != 0 => {
                let since = match other {
                    Some((pid, t)) if pid == i.dwProcessId => t,
                    _ => {
                        let t = std::time::Instant::now();
                        other = Some((i.dwProcessId, t));
                        t
                    }
                };
                if i.dwCurrentState == SERVICE_RUNNING {
                    ask_to_stop(svc);
                }
                if since.elapsed() > Duration::from_secs(5) {
                    end_process(i.dwProcessId);
                    server::log(&format!("the restarted service (process {}) didn't stop in 5 s; it was ended", i.dwProcessId));
                    other = None;
                }
            }
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    server::log("the service is still running after 75 s of stopping it; its files may not be replaced");
}

fn end_process(pid: u32) {
    use windows_sys::Win32::System::Threading::{TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
    let Ok(process) = open_process_for(pid, PROCESS_TERMINATE | PROCESS_SYNCHRONIZE) else { return };
    // SAFETY: an open process, with the right to end it.
    unsafe { TerminateProcess(process.raw(), 1) };
    // SAFETY: the same, with the right to wait for it.
    unsafe { WaitForSingleObject(process.raw(), 10_000) };
}

fn install() -> Result<(), String> {
    let scm = manager()?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bin = wide(&format!("\"{}\" service", exe.display()));
    let svc = match open_service(&scm) {
        Some(svc) => {
            stop_and_wait(&svc);
            // SAFETY: an open service and NUL-terminated texts; a null leaves its part as it is.
            if unsafe { ChangeServiceConfigW(svc.0, SERVICE_WIN32_OWN_PROCESS, SERVICE_NO_CHANGE, SERVICE_ERROR_NORMAL, bin.as_ptr(),
                std::ptr::null(), std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), wide("GpuVM").as_ptr()) } == 0
            {
                return Err(last_error("ChangeServiceConfigW"));
            }
            svc
        }
        None => {
            // LocalSystem: it needs to start each user's bridge with their own elevated token.
            // SAFETY: the open manager and NUL-terminated texts; the rest takes its default.
            let h = unsafe {
                CreateServiceW(scm.0, wide(SERVICE).as_ptr(), wide("GpuVM").as_ptr(), SERVICE_ALL_ACCESS, SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_DEMAND_START, SERVICE_ERROR_NORMAL, bin.as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null(),
                    std::ptr::null(), std::ptr::null())
            };
            if h.is_null() {
                return Err(last_error("CreateServiceW"));
            }
            ScHandle(h)
        }
    };
    let mut description = wide("Runs the virtual machines for the GpuVM app, which opens without administrator rights.");
    let info = SERVICE_DESCRIPTIONW { lpDescription: description.as_mut_ptr() };
    // SAFETY: an open service, and the structure of this kind of setting, whose text is alive.
    if unsafe { ChangeServiceConfig2W(svc.0, SERVICE_CONFIG_DESCRIPTION, (&raw const info).cast()) } == 0 {
        server::log(&last_error("the service's description: ChangeServiceConfig2W"));
    }
    let mut actions = [
        SC_ACTION { Type: SC_ACTION_RESTART, Delay: 2000 },
        SC_ACTION { Type: SC_ACTION_RESTART, Delay: 10000 },
        SC_ACTION { Type: SC_ACTION_RESTART, Delay: 10000 },
    ];
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 86400,
        lpRebootMsg: std::ptr::null_mut(),
        lpCommand: std::ptr::null_mut(),
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
    };
    // SAFETY: the same, with as many actions as it says.
    if unsafe { ChangeServiceConfig2W(svc.0, SERVICE_CONFIG_FAILURE_ACTIONS, (&raw const failure).cast()) } == 0 {
        server::log(&last_error("the service's restart after a failure: ChangeServiceConfig2W"));
    }
    // Signed-in users may start and stop it (no UAC from the app), nothing more.
    let sd = SecurityDescriptor::from_sddl("D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWRPWPLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)")
        .map_err(|e| failed("SetServiceObjectSecurity", &e))?;
    // SAFETY: an open service and a descriptor that is alive.
    if unsafe { SetServiceObjectSecurity(svc.0, DACL_SECURITY_INFORMATION, sd.as_ptr()) } == 0 {
        return Err(last_error("SetServiceObjectSecurity"));
    }
    agent::register_service_id()?;
    Ok(())
}

fn startup(mode: Option<&str>) -> Result<(), String> {
    let start = match mode {
        Some("auto") => SERVICE_AUTO_START,
        Some("demand") => SERVICE_DEMAND_START,
        _ => return Err("usage: gpuvm-host startup auto|demand".into()),
    };
    let svc = open_service(&manager()?).ok_or("The GpuVM service isn't installed.")?;
    let n = std::ptr::null();
    // SAFETY: an open service; only its start changes.
    if unsafe { ChangeServiceConfigW(svc.0, SERVICE_NO_CHANGE, start, SERVICE_NO_CHANGE, n, n, std::ptr::null_mut(), n, n, n, n) } == 0 {
        return Err(last_error("ChangeServiceConfigW"));
    }
    Ok(())
}

fn stop() -> Result<(), String> {
    if let Some(svc) = open_service(&manager()?) {
        stop_and_wait(&svc);
    }
    Ok(())
}

fn uninstall() -> Result<(), String> {
    if let Some(svc) = open_service(&manager()?) {
        stop_and_wait(&svc);
        // SAFETY: an open service.
        if unsafe { DeleteService(svc.0) } == 0 {
            return Err(last_error("DeleteService"));
        }
    }
    agent::unregister_service_id();
    Ok(())
}

fn main() {
    let result = match std::env::args().nth(1).as_deref() {
        Some("service") => {
            let mut name = wide(SERVICE);
            let table = [
                SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(service_main) },
                SERVICE_TABLE_ENTRYW { lpServiceName: std::ptr::null_mut(), lpServiceProc: None },
            ];
            // SAFETY: a table that ends in nulls; it and its name stay alive until the call returns, when the service has stopped.
            if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 { Err(last_error("StartServiceCtrlDispatcherW")) } else { Ok(()) }
        }
        Some("install") => install(),
        Some("stop") => stop(),
        Some("startup") => startup(std::env::args().nth(2).as_deref()),
        Some("uninstall") => uninstall(),
        Some("worker") => worker::main(),
        Some("hcs") => hcs::cli::main(&std::env::args().skip(2).collect::<Vec<_>>()),
        Some("sweep-agents") => {
            for vm in agent::sweep_registrations() {
                server::log(&format!("sweep-agents: {vm}"));
            }
            Ok(())
        }
        #[cfg(debug_assertions)]
        Some("broker") => {
            agent::start();
            hcs::relay::start();
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
        _ => Err("usage: gpuvm-host install | stop | uninstall".into()),
    };
    if let Err(e) = result {
        // A mistyped command line belongs to whoever typed it, not to the service's log.
        if e.starts_with("usage:") {
            eprintln!("{e}");
            std::process::exit(1);
        }
        server::log(&e);
        std::process::exit(1);
    }
}

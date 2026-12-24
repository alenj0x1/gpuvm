use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Services::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

struct Sc(SC_HANDLE);

impl Sc {
    fn new(handle: SC_HANDLE) -> Option<Sc> {
        (!handle.is_null()).then_some(Sc(handle))
    }
}

impl Drop for Sc {
    fn drop(&mut self) {
        // SAFETY: an open handle of this value alone, closed once.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn open(access: u32) -> Option<Sc> {
    // SAFETY: no names: this PC and its only database.
    let scm = Sc::new(unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) })?;
    // SAFETY: the manager just opened, and a name that ends in a NUL, alive during the call.
    Sc::new(unsafe { OpenServiceW(scm.0, wide("GpuVM").as_ptr(), access) })
}

fn last_error() -> u32 {
    // SAFETY: a call without arguments.
    unsafe { GetLastError() }
}

pub struct Status {
    pub state: &'static str,
    #[cfg_attr(debug_assertions, allow(dead_code))]
    pub pid: u32,
    pub with_windows: bool,
}

pub fn status() -> Status {
    let missing = Status { state: "missing", pid: 0, with_windows: false };
    let Some(svc) = open(SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG) else { return missing };
    let mut s = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0;
    // SAFETY: an open service, and the structure this kind of question fills, with its size.
    if unsafe { QueryServiceStatusEx(svc.0, SC_STATUS_PROCESS_INFO, (&raw mut s).cast(), std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32, &mut needed) } == 0 {
        return missing;
    }
    // The most a configuration takes (8 KiB), aligned for its structure.
    let mut buf = vec![0u64; 1024];
    let config: *mut QUERY_SERVICE_CONFIGW = buf.as_mut_ptr().cast();
    // SAFETY: an open service, and a buffer of the size given, in bytes.
    let known = unsafe { QueryServiceConfigW(svc.0, config, std::mem::size_of_val(&buf[..]) as u32, &mut needed) } != 0;
    // SAFETY: `config` is the start of `buf`, still alive, which the call filled.
    let with_windows = known && unsafe { (*config).dwStartType } == SERVICE_AUTO_START;
    let state = match s.dwCurrentState {
        SERVICE_RUNNING => "running",
        SERVICE_START_PENDING => "starting",
        SERVICE_STOP_PENDING => "stopping",
        _ => "stopped",
    };
    Status { state, pid: if matches!(state, "running" | "stopping") { s.dwProcessId } else { 0 }, with_windows }
}

pub fn start() -> Result<(), String> {
    let svc = open(SERVICE_START).ok_or("Couldn't start the GpuVM service. Choose “Repair”.")?;
    // SAFETY: an open service, started without arguments.
    if unsafe { StartServiceW(svc.0, 0, std::ptr::null()) } != 0 {
        return Ok(());
    }
    match last_error() {
        ERROR_SERVICE_ALREADY_RUNNING => Ok(()),
        error => Err(format!("Couldn't start the GpuVM service (error {error}).")),
    }
}

pub fn stop() -> Result<(), String> {
    let svc = open(SERVICE_STOP).ok_or("Couldn't stop the GpuVM service.")?;
    let mut s = SERVICE_STATUS::default();
    // SAFETY: an open service, and a structure of ours to fill.
    if unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut s) } != 0 {
        return Ok(());
    }
    match last_error() {
        ERROR_SERVICE_NOT_ACTIVE => Ok(()),
        error => Err(format!("Couldn't stop the GpuVM service (error {error}).")),
    }
}

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Services::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

struct Sc(SC_HANDLE);
impl Drop for Sc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseServiceHandle(self.0) };
        }
    }
}

fn open(access: u32) -> Option<Sc> {
    let scm = Sc(unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) });
    if scm.0.is_null() {
        return None;
    }
    let svc = unsafe { OpenServiceW(scm.0, wide("GpuVM").as_ptr(), access) };
    (!svc.is_null()).then_some(Sc(svc))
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
    let mut s: SERVICE_STATUS_PROCESS = unsafe { std::mem::zeroed() };
    let mut needed = 0;
    if unsafe { QueryServiceStatusEx(svc.0, SC_STATUS_PROCESS_INFO, &mut s as *mut _ as *mut u8,
        std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32, &mut needed) } == 0
    {
        return missing;
    }
    let mut buf = vec![0u64; 1024];
    let with_windows = unsafe { QueryServiceConfigW(svc.0, buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf[..]) as u32, &mut needed) } != 0
        && unsafe { (*(buf.as_ptr() as *const QUERY_SERVICE_CONFIGW)).dwStartType } == SERVICE_AUTO_START;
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
    if unsafe { StartServiceW(svc.0, 0, std::ptr::null()) } == 0 && unsafe { GetLastError() } != ERROR_SERVICE_ALREADY_RUNNING {
        return Err(format!("Couldn't start the GpuVM service (error {}).", unsafe { GetLastError() }));
    }
    Ok(())
}

pub fn stop() -> Result<(), String> {
    let svc = open(SERVICE_STOP).ok_or("Couldn't stop the GpuVM service.")?;
    let mut s: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut s) } == 0 && unsafe { GetLastError() } != ERROR_SERVICE_NOT_ACTIVE {
        return Err(format!("Couldn't stop the GpuVM service (error {}).", unsafe { GetLastError() }));
    }
    Ok(())
}

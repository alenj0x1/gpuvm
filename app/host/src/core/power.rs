// One GPU machine changes power at a time: overlapping transitions on one GPU hung a guest into a 0x9F blue screen.
// The mutex is the one the module takes too, so Rust and PowerShell callers wait for each other.

use std::io::Write;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::Threading::{CreateMutexW, OpenMutexW, ReleaseMutex, WaitForSingleObject, MUTEX_MODIFY_STATE};

use crate::win::wide;

const MUTEX: &str = r"Global\GpuVM.GpuPower";
pub const WAIT: Duration = Duration::from_secs(300);
pub const UP: Duration = Duration::from_secs(90);

pub fn log(message: &str) {
    let dir = std::path::PathBuf::from(std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into())).join("GpuVM");
    if !dir.exists() {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("power.log")) {
        let _ = writeln!(f, "{} {message}", super::time::local_iso(std::time::SystemTime::now()));
    }
}

// SYSTEM and Administrators only; None when it can't be had, and the transition then goes on unserialized.
fn mutex() -> Option<HANDLE> {
    unsafe {
        let name = wide(MUTEX);
        let h = OpenMutexW(SYNCHRONIZE | MUTEX_MODIFY_STATE, 0, name.as_ptr());
        if !h.is_null() {
            return Some(h);
        }
        let mut sd = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(wide("D:P(A;;GA;;;SY)(A;;GA;;;BA)").as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) != 0 {
            let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
            let h = CreateMutexW(&sa, 0, name.as_ptr());
            windows_sys::Win32::Foundation::LocalFree(sd);
            if !h.is_null() {
                return Some(h);
            }
        }
        let h = OpenMutexW(SYNCHRONIZE | MUTEX_MODIFY_STATE, 0, name.as_ptr());
        (!h.is_null()).then_some(h)
    }
}

pub struct Turn {
    handle: Option<HANDLE>,
    held: bool,
}

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(h) = self.handle {
            unsafe {
                if self.held {
                    ReleaseMutex(h);
                }
                CloseHandle(h);
            }
        }
    }
}

// Waits for the GPU's power turn. `warn` hears when the wait ran out and this machine goes ahead anyway.
pub fn turn(name: &str, warn: &mut dyn FnMut(&str)) -> Turn {
    let Some(h) = mutex() else { return Turn { handle: None, held: false } };
    let start = Instant::now();
    let r = unsafe { WaitForSingleObject(h, WAIT.as_millis() as u32) };
    let held = r == WAIT_OBJECT_0 || r == WAIT_ABANDONED;
    let waited = start.elapsed().as_secs();
    if waited >= 5 {
        log(&format!("{name} waited {waited} s for another GPU machine's power change"));
    }
    if !held {
        log(&format!("{name} went ahead after waiting {} s for another GPU machine's power change", WAIT.as_secs()));
        warn(&format!("Another machine on the GPU kept changing power for {} s; '{name}' goes ahead anyway.", WAIT.as_secs()));
    }
    Turn { handle: Some(h), held }
}

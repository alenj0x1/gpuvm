// One GPU machine changes power at a time: overlapping transitions on one GPU hung a guest into a 0x9F blue screen.
// The mutex is global, so the service's workers wait for each other.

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
const OFF_WAIT: Duration = Duration::from_secs(120);

pub fn log(message: &str) {
    let dir = super::paths::program_data_gpuvm();
    if !dir.exists() {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("power.log")) {
        let _ = writeln!(f, "{} {message}", super::time::local_iso(std::time::SystemTime::now()));
    }
}

// SYSTEM and Administrators only; None when it can't be had, and the transition then goes on unserialized.
fn mutex(name: &str) -> Option<HANDLE> {
    unsafe {
        let name = wide(name);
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
    turn_on(MUTEX, WAIT, name, warn)
}

/// The same, waiting at most `wait` (a lock before the PC sleeps can't wait minutes).
pub fn turn_within(name: &str, wait: Duration, warn: &mut dyn FnMut(&str)) -> Turn {
    turn_on(MUTEX, wait.min(WAIT), name, warn)
}

fn hold(mutex_name: &str, wait: Duration) -> Turn {
    let Some(h) = mutex(mutex_name) else { return Turn { handle: None, held: false } };
    let r = unsafe { WaitForSingleObject(h, wait.as_millis() as u32) };
    Turn { handle: Some(h), held: r == WAIT_OBJECT_0 || r == WAIT_ABANDONED }
}

/// One power-off of a machine at a time, across the service's workers: turning off a disposable machine and its
/// deletion once it is off otherwise both tear down what it held.
pub fn off_turn(system_id: &str) -> Turn {
    let turn = hold(&format!(r"Global\GpuVM.PowerOff.{system_id}"), OFF_WAIT);
    if turn.handle.is_some() && !turn.held {
        log(&format!("{system_id}'s power-off went ahead after waiting {} s for another one", OFF_WAIT.as_secs()));
    }
    turn
}

fn turn_on(mutex_name: &str, wait: Duration, name: &str, warn: &mut dyn FnMut(&str)) -> Turn {
    let start = Instant::now();
    let turn = hold(mutex_name, wait);
    if turn.handle.is_none() {
        return turn;
    }
    let held = turn.held;
    let waited = start.elapsed().as_secs();
    if waited >= 5 {
        log(&format!("{name} waited {waited} s for another GPU machine's power change"));
    }
    if !held {
        log(&format!("{name} went ahead after waiting {} s for another GPU machine's power change", wait.as_secs()));
        warn(&format!("Another machine on the GPU kept changing power for {} s; '{name}' goes ahead anyway.", wait.as_secs()));
    }
    turn
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn held_elsewhere(mutex_name: String, for_how_long: Duration) -> std::thread::JoinHandle<()> {
        let (tx, rx) = mpsc::channel();
        let t = std::thread::spawn(move || {
            let turn = turn_on(&mutex_name, WAIT, "first", &mut |_| {});
            assert!(turn.held);
            tx.send(()).unwrap();
            std::thread::sleep(for_how_long);
        });
        rx.recv().unwrap();
        t
    }

    #[test]
    fn a_second_machine_waits_while_another_holds_the_turn() {
        let name = format!(r"Local\GpuVM.PowerTest.{}.wait", std::process::id());
        let first = held_elsewhere(name.clone(), Duration::from_millis(400));
        let start = Instant::now();
        let mut warned = Vec::new();
        let turn = turn_on(&name, WAIT, "second", &mut |w| warned.push(w.to_string()));
        assert!(turn.held && warned.is_empty());
        assert!(start.elapsed() >= Duration::from_millis(300), "it waited {:?}", start.elapsed());
        first.join().unwrap();
    }

    #[test]
    fn a_machine_goes_ahead_with_a_warning_when_the_wait_runs_out() {
        let name = format!(r"Local\GpuVM.PowerTest.{}.timeout", std::process::id());
        let first = held_elsewhere(name.clone(), Duration::from_millis(1500));
        let mut warned = Vec::new();
        let turn = turn_on(&name, Duration::from_millis(200), "second", &mut |w| warned.push(w.to_string()));
        assert!(!turn.held);
        assert!(warned.len() == 1 && warned[0].contains("'second' goes ahead anyway"), "{warned:?}");
        drop(turn);
        first.join().unwrap();
    }
}

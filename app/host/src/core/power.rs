// One GPU machine changes power at a time: overlapping transitions on one GPU hung a guest into a 0x9F blue screen.
// The mutex is global, so the service's workers wait for each other.

use std::io::Write;
use std::marker::PhantomData;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::Threading::{CreateMutexW, OpenMutexW, ReleaseMutex, WaitForSingleObject, MUTEX_MODIFY_STATE};

use crate::win::{wide, Handle, SecurityDescriptor};

const MUTEX: &str = r"Global\GpuVM.GpuPower";
pub const WAIT: Duration = Duration::from_secs(300);
pub const UP: Duration = Duration::from_secs(90);
const OFF_WAIT: Duration = Duration::from_secs(120);

const MAX_LINE: usize = 1000;

/// One line in power.log about the machine called `name`.
pub fn log(name: &str, says: &str) {
    write(&line(crate::agent::id_of(name).as_deref(), name, says));
}

// By its id, as in host.log: a lock taken later hides the name. `says` can carry an error from inside the machine.
fn line(id: Option<&str>, name: &str, says: &str) -> String {
    super::plain::plain(&format!("VM {} {}", id.unwrap_or("without an id yet"), crate::creation::without(says, name)), MAX_LINE)
}

fn write(line: &str) {
    let dir = super::paths::program_data_gpuvm();
    // As host.log: only into a folder nobody else can write. The tests' machines never go into this PC's log.
    if cfg!(test) || !super::acl::root_is_protected(&dir) {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("power.log")) {
        let _ = writeln!(f, "{} {line}", super::time::local_iso(std::time::SystemTime::now()));
    }
}

// SYSTEM and Administrators only; None when it can't be had, and the transition then goes on unserialized.
fn mutex(name: &str) -> Option<Handle> {
    // Opened again at the end: another worker can make it in between, for itself alone.
    open_mutex(name).or_else(|| create_mutex(name)).or_else(|| open_mutex(name))
}

fn open_mutex(name: &str) -> Option<Handle> {
    // SAFETY: a NUL-terminated name; Handle owns the handle, or the null of a failure.
    let h = unsafe { Handle::own(OpenMutexW(SYNCHRONIZE | MUTEX_MODIFY_STATE, 0, wide(name).as_ptr())) };
    (!h.raw().is_null()).then_some(h)
}

fn create_mutex(name: &str) -> Option<Handle> {
    let sd = SecurityDescriptor::from_sddl("D:P(A;;GA;;;SY)(A;;GA;;;BA)").ok()?;
    // SAFETY: attributes that live through the call and a NUL-terminated name; Handle owns the handle, or the null of a failure.
    let h = unsafe { Handle::own(CreateMutexW(sd.attributes().as_ptr(), 0, wide(name).as_ptr())) };
    (!h.raw().is_null()).then_some(h)
}

pub struct Turn {
    handle: Option<Handle>,
    held: bool,
    // Windows lets only the thread that took the mutex release it.
    _thread: PhantomData<*const ()>,
}

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(h) = self.handle.as_ref().filter(|_| self.held) {
            // SAFETY: an open mutex this thread holds: `Turn` can't leave the thread that took it.
            unsafe { ReleaseMutex(h.raw()) };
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
    let handle = mutex(mutex_name);
    // SAFETY: an open mutex, alive through the wait.
    let r = handle.as_ref().map(|h| unsafe { WaitForSingleObject(h.raw(), wait.as_millis() as u32) });
    Turn { handle, held: matches!(r, Some(WAIT_OBJECT_0 | WAIT_ABANDONED)), _thread: PhantomData }
}

/// One power-off of a machine at a time, across the service's workers: turning off a disposable machine and its
/// deletion once it is off otherwise both tear down what it held.
pub fn off_turn(system_id: &str, name: &str) -> Turn {
    let turn = hold(&format!(r"Global\GpuVM.PowerOff.{system_id}"), OFF_WAIT);
    if turn.handle.is_some() && !turn.held {
        log(name, &format!("turns off after waiting {} s for another power-off of it", OFF_WAIT.as_secs()));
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
        log(name, &format!("waited {waited} s for another GPU machine's power change"));
    }
    if !held {
        log(name, &format!("went ahead after waiting {} s for another GPU machine's power change", wait.as_secs()));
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
    fn a_line_names_the_machine_by_its_id_and_stays_one_line() {
        assert_eq!(line(Some("0afb"), "taxes", "didn't take the shutdown (Taxes: busy\n2026-12-23 VM x)"), "VM 0afb didn't take the shutdown (…: busy 2026-12-23 VM x)");
        assert_eq!(line(None, "taxes", "waited 5 s"), "VM without an id yet waited 5 s");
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

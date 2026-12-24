// One GPU machine changes power at a time: overlapping transitions on one GPU hung a guest into a 0x9F blue screen.
// The service's workers wait for each other with a lock file.

use std::io::Write;
use std::time::{Duration, Instant};

use super::filelock::FileLock;

const GPU: &str = "gpu-power.lock";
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

pub enum Turn {
    Held(#[allow(dead_code)] FileLock),
    /// Somebody else still had it when the wait ran out.
    RanOut,
    /// It can't be had, and the transition goes on without waiting for others.
    Missing,
}

// Waits for the GPU's power turn. `warn` hears when the wait ran out and this machine goes ahead anyway.
pub fn turn(name: &str, warn: &mut dyn FnMut(&str)) -> Turn {
    turn_on(FileLock::take, GPU, WAIT, name, warn)
}

/// The same, waiting at most `wait` (a lock before the PC sleeps can't wait minutes).
pub fn turn_within(name: &str, wait: Duration, warn: &mut dyn FnMut(&str)) -> Turn {
    turn_on(FileLock::take, GPU, wait.min(WAIT), name, warn)
}

type Take = fn(&str, Duration) -> std::io::Result<Option<FileLock>>;

fn hold(take: Take, lock: &str, wait: Duration, name: &str) -> Turn {
    match take(lock, wait) {
        Ok(Some(held)) => Turn::Held(held),
        Ok(None) => Turn::RanOut,
        Err(e) => {
            log(name, &format!("changes power without waiting for others: {lock}: {e}"));
            Turn::Missing
        }
    }
}

// Not with the id itself: an old machine's carries its name, which a power cut would leave in the file's.
fn off_lock(system_id: &str) -> String {
    let id = system_id.to_lowercase().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    format!("power-off-{id:016x}.lock")
}

/// One power-off of a machine at a time, across the service's workers: turning off a disposable machine and its
/// deletion once it is off otherwise both tear down what it held.
pub fn off_turn(system_id: &str, name: &str) -> Turn {
    let turn = hold(FileLock::take, &off_lock(system_id), OFF_WAIT, name);
    if matches!(turn, Turn::RanOut) {
        log(name, &format!("turns off after waiting {} s for another power-off of it", OFF_WAIT.as_secs()));
    }
    turn
}

fn turn_on(take: Take, lock: &str, wait: Duration, name: &str, warn: &mut dyn FnMut(&str)) -> Turn {
    let start = Instant::now();
    let turn = hold(take, lock, wait, name);
    let waited = start.elapsed().as_secs();
    if waited >= 5 {
        log(name, &format!("waited {waited} s for another GPU machine's power change"));
    }
    if matches!(turn, Turn::RanOut) {
        log(name, &format!("went ahead after waiting {} s for another GPU machine's power change", wait.as_secs()));
        warn(&format!("Another machine on the GPU kept changing power for {} s; '{name}' goes ahead anyway.", wait.as_secs()));
    }
    turn
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    // In the person's own temporary folder, with permissions the tests' process has.
    fn take(lock: &str, wait: Duration) -> std::io::Result<Option<FileLock>> {
        FileLock::take_at(&std::env::temp_dir().join(lock), &format!("D:P(A;;FA;;;{})", crate::win::own_sid().unwrap()), wait)
    }

    fn held_elsewhere(lock: String, for_how_long: Duration) -> std::thread::JoinHandle<()> {
        let (tx, rx) = mpsc::channel();
        let t = std::thread::spawn(move || {
            let turn = turn_on(take, &lock, WAIT, "first", &mut |_| {});
            assert!(matches!(turn, Turn::Held(_)));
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
        let name = format!("gpuvm-power-test-{}-wait.lock", std::process::id());
        let first = held_elsewhere(name.clone(), Duration::from_millis(400));
        let start = Instant::now();
        let mut warned = Vec::new();
        let turn = turn_on(take, &name, WAIT, "second", &mut |w| warned.push(w.to_string()));
        assert!(matches!(turn, Turn::Held(_)) && warned.is_empty());
        assert!(start.elapsed() >= Duration::from_millis(300), "it waited {:?}", start.elapsed());
        first.join().unwrap();
    }

    #[test]
    fn a_machine_goes_ahead_with_a_warning_when_the_wait_runs_out() {
        let name = format!("gpuvm-power-test-{}-timeout.lock", std::process::id());
        let first = held_elsewhere(name.clone(), Duration::from_millis(1500));
        let mut warned = Vec::new();
        let turn = turn_on(take, &name, Duration::from_millis(200), "second", &mut |w| warned.push(w.to_string()));
        assert!(matches!(turn, Turn::RanOut));
        assert!(warned.len() == 1 && warned[0].contains("'second' goes ahead anyway"), "{warned:?}");
        drop(turn);
        first.join().unwrap();
    }

    #[test]
    fn a_power_off_s_lock_never_carries_the_machine_s_name() {
        assert_eq!(off_lock("gpuvm-Taxes"), off_lock("gpuvm-taxes"));
        assert_ne!(off_lock("gpuvm-taxes"), off_lock("gpuvm-taxis"));
        assert!(!off_lock("gpuvm-taxes").contains("taxes"));
    }
}

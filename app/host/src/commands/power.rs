// Power for GpuVM's machines: start, shut down, turn off, restart, pause and resume, one GPU machine at a time.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::machines::network_isolation;
use crate::core::{broker, gb, json as js, paths, power, state, sys, time};
use crate::hcs::machine::{self, Machine};
use crate::worker::{only, Args, Ctx};

fn not_found(name: &str) -> String {
    crate::fault::not_found(name)
}

fn load(root: &Path, name: &str) -> Result<Machine, String> {
    if !paths::valid_name(name) {
        return Err(not_found(name));
    }
    machine::load(root, name).map_err(|_| not_found(name))
}

pub fn power_state(m: &Machine) -> &'static str {
    match machine::running(m).and_then(|s| s.state().ok().flatten()).as_deref() {
        None => "Off",
        Some("Paused") => "Paused",
        Some(_) => "Running",
    }
}

fn has_gpu(m: &Machine) -> bool {
    m.gpu.as_deref() != Some(crate::hcs::cli::NO_GPU)
}

fn agent_up(name: &str) -> bool {
    broker::agent(name, "sys.info", json!({}), 10).is_ok()
}

/// The PC doesn't have the memory a machine needs free: rounded against it, so the two never read as equal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MemoryShort {
    pub needed_gb: f64,
    pub free_gb: f64,
    fits_gb: i64,
}

impl MemoryShort {
    fn of(required_gb: f64, free_gb: f64) -> Option<MemoryShort> {
        (free_gb < required_gb + 0.3).then(|| MemoryShort {
            needed_gb: ((required_gb + 0.3) * 10.0).ceil() / 10.0,
            free_gb: (free_gb * 10.0).floor() / 10.0,
            fits_gb: (free_gb - 0.3).floor() as i64,
        })
    }

    pub fn numbers(&self) -> String {
        format!("needs {:.1} GB free and there are {:.1} GB", self.needed_gb, self.free_gb)
    }
}

impl std::fmt::Display for MemoryShort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "The VM {}. Close programs", self.numbers())?;
        if self.fits_gb >= 4 { write!(f, " or lower its memory to {} GB in Options.", self.fits_gb) } else { f.write_str(".") }
    }
}

pub fn memory_short(required_gb: f64) -> Option<MemoryShort> {
    MemoryShort::of(required_gb, gb(sys::memory().free))
}

pub fn assert_free_memory(required_gb: f64, extra_free_gb: f64) -> Result<(), String> {
    match MemoryShort::of(required_gb, gb(sys::memory().free) + extra_free_gb) {
        Some(short) => Err(short.to_string()),
        None => Ok(()),
    }
}

// The machine's record follows its isolation setting; a running machine changes network only when it starts again.
pub fn sync_isolation(root: &Path, name: &str, saved: Option<&Value>, ctx: &mut Ctx) -> Result<(), String> {
    let want = saved.map(network_isolation).unwrap_or(true);
    let Ok(mut m) = machine::load(root, name) else { return Ok(()) };
    if m.isolated == want {
        return Ok(());
    }
    if machine::running(&m).is_some() {
        if want {
            return Err(format!("The VM '{name}' is running without network isolation; turn it off and start it again to isolate it."));
        }
        ctx.warning(&format!("The VM '{name}' is running: it keeps network isolation until it starts again."));
        return Ok(());
    }
    machine::set(&mut m, None, None, None, Some(want)).map(drop)
}

// The machine's record follows its GPU setting while it is off; a running machine changes when it starts again.
pub fn sync_gpu(root: &Path, name: &str, saved: &Value) -> Result<(), String> {
    let Ok(mut m) = machine::load(root, name) else { return Ok(()) };
    let want = crate::core::gpu_share::shared(saved);
    if want == has_gpu(&m) || machine::running(&m).is_some() {
        return Ok(());
    }
    let gpu = if want {
        crate::hcs::cli::gpu_choice(super::transfer::gpu_choice(&saved["config"]), &crate::hcs::ops::partitionable_gpus())?
    } else {
        Some(crate::hcs::cli::NO_GPU.to_string())
    };
    machine::set(&mut m, None, None, Some(gpu), None).map(drop)
}

// A power change: with the GPU's turn when the machine has the GPU, and (when asked) until Windows answers.
pub fn transition<T>(m: &Machine, until_up: bool, ctx: &mut Ctx, f: impl FnOnce(&mut Ctx) -> Result<T, String>) -> Result<T, String> {
    let steps = Steps {
        gpu: has_gpu(m),
        until_up,
        turn: |ctx: &mut Ctx| power::turn(&m.name, &mut |w| ctx.warning(w)),
        coming_up: || power_state(m) == "Running" && !agent_up(&m.name),
        up: power::UP,
        every: Duration::from_secs(1),
    };
    steps.run(ctx, f)
}

// A transition's parts, apart so its order can be tested: the GPU's turn is taken only for a GPU machine and is
// held until Windows answers (or `up` runs out) when asked.
struct Steps<G, Turn: FnOnce(&mut Ctx) -> G, Up: FnMut() -> bool> {
    gpu: bool,
    until_up: bool,
    turn: Turn,
    coming_up: Up,
    up: Duration,
    every: Duration,
}

impl<G, Turn: FnOnce(&mut Ctx) -> G, Up: FnMut() -> bool> Steps<G, Turn, Up> {
    fn run<T>(mut self, ctx: &mut Ctx, f: impl FnOnce(&mut Ctx) -> Result<T, String>) -> Result<T, String> {
        if !self.gpu {
            return f(ctx);
        }
        let _turn = (self.turn)(ctx);
        let out = f(ctx)?;
        if self.until_up {
            let deadline = Instant::now() + self.up;
            while Instant::now() < deadline && (self.coming_up)() {
                std::thread::sleep(self.every);
            }
        }
        Ok(out)
    }
}

// A machine whose agent is older than the one this GpuVM ships gets the new one before it starts: its disk is written
// only with it off. Machines made before an agent version learn its new methods this way.
fn refresh_agent_if_old(root: &Path, name: &str, saved: Option<&Value>, ctx: &mut Ctx) {
    let Some(channel) = saved.map(|s| &s["agentChannel"]).filter(|c| c.is_object()) else { return };
    let Ok((exe, Some(bundled))) = super::transfer::agent_package() else { return };
    if !super::agent_setup::older(channel["version"].as_str().unwrap_or_default(), &bundled) {
        return;
    }
    ctx.progress("Updating GpuVM's agent in the machine");
    let done = load(root, name).and_then(|m| machine::refresh_agent(&m, &exe)).and_then(|_| {
        let mut s = state::load(root, name)?;
        s["agentChannel"]["version"] = json!(bundled);
        s["agentChannel"]["updatedAt"] = json!(super::transfer::now());
        state::save(root, name, &s)
    });
    if let Err(e) = done {
        ctx.warning(&format!("Couldn't update GpuVM's agent in the machine: {e}"));
    }
}

// A machine with games mode's files gets the ones this GpuVM ships when its Windows has others (or ones it didn't
// record).
fn refresh_games_files_if_old(root: &Path, name: &str, saved: Option<&Value>, ctx: &mut Ctx) {
    use crate::core::games;
    let Some(saved) = saved else { return };
    let Ok(files) = games::Files::of(&games::of(saved)) else { return };
    if !files.any() || saved["gamesFiles"].as_str() == Some(&files.hash()) {
        return;
    }
    ctx.progress("Updating games mode's files in the machine");
    let done = load(root, name).and_then(|m| machine::place_games_files(&m, &files)).and_then(|_| {
        let mut s = state::load(root, name)?;
        files.record(&mut s);
        state::save(root, name, &s)
    });
    if let Err(e) = done {
        ctx.warning(&format!("Couldn't update games mode's files in the machine: {e}"));
    }
}

pub fn start_machine(root: &Path, name: &str, ctx: &mut Ctx) -> Result<(), String> {
    let saved = state::load(root, name).ok();
    refresh_agent_if_old(root, name, saved.as_ref(), ctx);
    refresh_games_files_if_old(root, name, saved.as_ref(), ctx);
    sync_isolation(root, name, saved.as_ref(), ctx)?;
    if let Some(s) = &saved {
        sync_gpu(root, name, s)?;
    }
    let mut m = load(root, name)?;
    let started = machine::start(&mut m)?;
    if let Err(gpu) = &started.gpu {
        if !gpu.starts_with("no GPU") {
            ctx.warning(&format!("The machine '{name}' started without the GPU: {gpu}"));
        }
    }
    Ok(())
}

pub fn stop_machine(root: &Path, name: &str, turn_off: bool) -> Result<(), String> {
    if !turn_off && broker::agent(name, "sys.power", json!({ "action": "shutdown" }), 15).is_ok() {
        let deadline = Instant::now() + Duration::from_secs(120);
        while Instant::now() < deadline && load(root, name).map(|m| power_state(&m) != "Off").unwrap_or(false) {
            std::thread::sleep(Duration::from_secs(2));
        }
    }
    let mut m = load(root, name)?;
    machine::power_off(&mut m)
}

fn guest_update_pending(name: &str) -> bool {
    [r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending", r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired"]
        .iter()
        .any(|key| {
            broker::agent(name, "sys.exec", json!({ "file": "reg.exe", "args": ["query", key], "timeoutMs": 15000 }), 30)
                .is_ok_and(|r| r["exitCode"] == json!(0))
        })
}

// Windows installs its waiting updates as it shuts down: the machine's state remembers they are on their way.
pub fn register_update_before_shutdown(root: &Path, m: &Machine) -> bool {
    let Ok(mut saved) = state::load(root, &m.name) else { return false };
    if !js::truthy(&saved["guest"]) || power_state(m) != "Running" || !guest_update_pending(&m.name) {
        return false;
    }
    saved["updatesPending"] = json!(true);
    state::save(root, &m.name, &saved).is_ok()
}

pub fn mark_disposable_started(root: &Path, name: &str) -> Result<(), String> {
    let Ok(mut saved) = state::load(root, name) else { return Ok(()) };
    if !saved["disposable"].is_object() || js::truthy(&saved["disposable"]["startedAt"]) {
        return Ok(());
    }
    saved["disposable"]["startedAt"] = json!(time::local_iso(std::time::SystemTime::now()));
    state::save(root, name, &saved)
}

pub fn restart_machine(root: &Path, name: &str, ctx: &mut Ctx) -> Result<(), String> {
    let saved = state::load(root, name).ok();
    let want = saved.as_ref().map(network_isolation).unwrap_or(true);
    let m = load(root, name)?;
    let again = m.isolated != want;
    let asked = if again { Err("network change".to_string()) } else { broker::agent(name, "sys.power", json!({ "action": "restart" }), 15).map(|_| ()) };
    if let Err(why) = asked {
        power::log(name, &format!("restarts by turning off and on: {why}"));
        transition(&m, true, ctx, |ctx| {
            stop_machine(root, name, !again)?;
            start_machine(root, name, ctx)
        })?;
    }
    Ok(())
}

pub fn invoke(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Action"])?;
    let name = args.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or("Cannot bind argument to parameter 'Name' because it is an empty string.")?;
    let action = args.get("Action").and_then(Value::as_str).unwrap_or_default();
    let root = paths::default_root()?;
    let m = load(&root, name)?;
    match action {
        "Start" => {
            if power_state(&m) == "Off" {
                assert_free_memory(gb(m.memory_mb << 20), 0.0)?;
            }
            let saved = state::load(&root, name).ok();
            if saved.is_some() {
                sync_isolation(&root, name, saved.as_ref(), ctx)?;
            }
            transition(&m, true, ctx, |ctx| start_machine(&root, name, ctx))?;
            mark_disposable_started(&root, name)?;
        }
        "Shutdown" => {
            ctx.progress(if register_update_before_shutdown(&root, &m) { "Installing updates" } else { "Shutting down" });
            transition(&m, false, ctx, |_| stop_machine(&root, name, false))?;
        }
        "TurnOff" => transition(&m, false, ctx, |_| stop_machine(&root, name, true))?,
        "Restart" => restart_machine(&root, name, ctx)?,
        "Pause" | "Resume" => machine::pause(&m, action == "Pause")?,
        _ => return Err(format!("Cannot validate argument on parameter 'Action'. The argument \"{action}\" does not belong to the set \"Start,Shutdown,TurnOff,Restart,Pause,Resume\" specified by the ValidateSet attribute. Supply an argument that is in the set and then try the command again.")),
    }
    let now = load(&root, name)?;
    Ok(vec![json!({ "name": name, "state": power_state(&now) })])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Held<'a>(&'a RefCell<Vec<&'static str>>);
    impl Drop for Held<'_> {
        fn drop(&mut self) {
            self.0.borrow_mut().push("turn released");
        }
    }

    fn ctx_run<T>(f: impl FnOnce(&mut Ctx) -> T) -> T {
        let id = json!(1);
        let mut out = Vec::new();
        f(&mut Ctx::new(&id, &mut out))
    }

    #[test]
    fn a_memory_shortage_never_reads_as_enough_and_advises_less_only_when_it_helps() {
        let short = MemoryShort::of(8.0, 8.29).unwrap();
        assert_eq!((short.needed_gb, short.free_gb), (8.3, 8.2));
        assert_eq!(short.numbers(), "needs 8.3 GB free and there are 8.2 GB");
        assert_eq!(short.to_string(), "The VM needs 8.3 GB free and there are 8.2 GB. Close programs or lower its memory to 7 GB in Options.");
        assert_eq!(MemoryShort::of(4.0, 3.65).unwrap().to_string(), "The VM needs 4.3 GB free and there are 3.6 GB. Close programs.");
        assert_eq!(MemoryShort::of(8.0, 8.31), None);
    }

    #[test]
    fn a_machine_without_the_gpu_doesnt_wait_for_the_turn() {
        let log = RefCell::new(Vec::new());
        let steps = Steps { gpu: false, until_up: true, turn: |_: &mut Ctx| { log.borrow_mut().push("turn"); Held(&log) }, coming_up: || true, up: Duration::from_secs(60), every: Duration::from_millis(1) };
        let t = Instant::now();
        ctx_run(|ctx| steps.run(ctx, |_| { log.borrow_mut().push("started"); Ok(()) })).unwrap();
        assert_eq!(*log.borrow(), vec!["started"]);
        assert!(t.elapsed() < Duration::from_secs(1), "nor for Windows");
    }

    #[test]
    fn a_start_keeps_the_turn_until_windows_answers() {
        let log = RefCell::new(Vec::new());
        let mut polls = 0;
        let steps = Steps {
            gpu: true,
            until_up: true,
            turn: |_: &mut Ctx| { log.borrow_mut().push("turn taken"); Held(&log) },
            coming_up: || { polls += 1; log.borrow_mut().push("asked Windows"); polls < 3 },
            up: Duration::from_secs(60),
            every: Duration::from_millis(1),
        };
        ctx_run(|ctx| steps.run(ctx, |_| { log.borrow_mut().push("started"); Ok(()) })).unwrap();
        assert_eq!(*log.borrow(), vec!["turn taken", "started", "asked Windows", "asked Windows", "asked Windows", "turn released"]);
    }

    #[test]
    fn the_turn_is_let_go_when_windows_never_answers_or_the_change_fails() {
        let log = RefCell::new(Vec::new());
        let steps = Steps { gpu: true, until_up: true, turn: |_: &mut Ctx| Held(&log), coming_up: || true, up: Duration::from_millis(50), every: Duration::from_millis(5) };
        let t = Instant::now();
        ctx_run(|ctx| steps.run(ctx, |_| Ok(()))).unwrap();
        assert!(t.elapsed() < Duration::from_secs(2));
        let steps = Steps { gpu: true, until_up: true, turn: |_: &mut Ctx| Held(&log), coming_up: || panic!("not asked after a failed start"), up: Duration::from_secs(60), every: Duration::from_millis(1) };
        assert_eq!(ctx_run(|ctx| steps.run(ctx, |_| Err::<(), _>("no memory".to_string()))).unwrap_err(), "no memory");
        assert_eq!(*log.borrow(), vec!["turn released", "turn released"]);
        let steps = Steps { gpu: true, until_up: false, turn: |_: &mut Ctx| Held(&log), coming_up: || panic!("a shutdown doesn't wait for Windows"), up: Duration::from_secs(60), every: Duration::from_millis(1) };
        ctx_run(|ctx| steps.run(ctx, |_| Ok(()))).unwrap();
    }
}

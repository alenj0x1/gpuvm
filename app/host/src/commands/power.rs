// Power for GpuVM's machines: start, shut down, turn off, restart, pause and resume, one GPU machine at a time.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::machines::network_isolation;
use crate::core::{broker, gb, json as js, paths, power, state, sys, time};
use crate::hcs::machine::{self, Machine};
use crate::worker::{only, Args, Ctx};

fn not_found(name: &str) -> String {
    format!("GpuVM was unable to find a virtual machine with name \"{name}\".")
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

pub fn assert_free_memory(required_gb: f64, extra_free_gb: f64) -> Result<(), String> {
    let free = gb(sys::memory().free) + extra_free_gb;
    if free < required_gb + 0.3 {
        let need = ((required_gb + 0.3) * 10.0).ceil() / 10.0;
        let have = (free * 10.0).floor() / 10.0;
        let message = format!("The VM needs {need:.1} GB free and there are {have:.1} GB. Close programs");
        let fit = (free - 0.3).floor();
        return Err(if fit >= 4.0 { format!("{message} or lower its memory to {} GB in Options.", fit as i64) } else { format!("{message}.") });
    }
    Ok(())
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
    machine::set(&mut m, None, None, None, Some(want))
}

// A power change: with the GPU's turn when the machine has the GPU, and (when asked) until Windows answers.
pub fn transition<T>(m: &Machine, until_up: bool, ctx: &mut Ctx, f: impl FnOnce(&mut Ctx) -> Result<T, String>) -> Result<T, String> {
    if !has_gpu(m) {
        return f(ctx);
    }
    let _turn = power::turn(&m.name, &mut |w| ctx.warning(w));
    let out = f(ctx)?;
    if until_up {
        let deadline = Instant::now() + power::UP;
        while Instant::now() < deadline && power_state(m) == "Running" && !agent_up(&m.name) {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    Ok(out)
}

pub fn start_machine(root: &Path, name: &str, ctx: &mut Ctx) -> Result<(), String> {
    let saved = state::load(root, name).ok();
    sync_isolation(root, name, saved.as_ref(), ctx)?;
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
        power::log(&format!("{name} restarts by turning off and on: {why}"));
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

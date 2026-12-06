// A machine's settings: processors, memory, GPU and disk size, from an override or another profile.

use std::path::Path;

use serde_json::{json, Map, Value};

use super::lifecycle;
use super::power::{self, power_state};
use crate::core::{broker, games, gb, gpu_share, json as js, paths, profile, round, state, sys, time};
use crate::hcs::{cli, disk, machine, ops};
use crate::worker::{only, pattern_error, Args, Ctx};

fn gpu_choice(config: &Value) -> &'static str {
    let m = config["gpu"]["match"].as_str().unwrap_or_default().to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| m.contains(w));
    if any(&["nvidia", "geforce", "rtx", "gtx", "quadro"]) {
        "nvidia"
    } else if any(&["intel", "arc", "uhd", "iris"]) {
        "intel"
    } else if any(&["amd", "radeon"]) {
        "amd"
    } else {
        "default"
    }
}

pub fn resolve(saved: &Value, profile_name: Option<&str>, over: Option<&Value>) -> Result<Value, String> {
    let config = match profile_name {
        Some(p) => {
            let mut c = profile::resolve(p, over)?;
            c["vm"]["disk"] = saved["config"]["vm"]["disk"].clone();
            if js::truthy(&saved["config"]["streaming"]) && js::truthy(&c["streaming"]) {
                c["streaming"]["client"] = saved["config"]["streaming"]["client"].clone();
            }
            c
        }
        None => {
            let mut c = js::merge(&saved["config"], &profile::clean_override(over.unwrap_or(&json!({}))));
            c["vm"]["root"] = json!(crate::core::paths::default_root()?.display().to_string());
            c
        }
    };
    let problems = profile::problems(&config, sys::logical_processors(), gb(sys::memory().total));
    if !problems.is_empty() {
        return Err(problems.join(" "));
    }
    let current = saved["config"]["vm"]["disk"]["sizeGB"].as_f64().unwrap_or(0.0) as i64;
    if (config["vm"]["disk"]["sizeGB"].as_f64().unwrap_or(0.0) as i64) < current {
        return Err(format!("The disk is {current} GB and can't be shrunk."));
    }
    Ok(config)
}

fn expand_disk(root: &Path, path: &Path, size_gb: u64, ctx: &mut Ctx) -> Result<(), String> {
    let (size, _) = disk::size_of(path)?;
    let target = size_gb << 30;
    if target < size {
        ctx.warning(&format!("The disk is already {} GB; a disk can't be shrunk.", round(gb(size), 0)));
        return Ok(());
    }
    if target == size {
        return Ok(());
    }
    if disk::parent_of(path)?.is_some() {
        return Err("The disk of a machine created from a template is the same size as the template and can't be enlarged.".into());
    }
    let owner = path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
    let budget = super::machines::fresh_budget(root, path, owner.as_deref());
    let max = budget["maxGB"].as_f64().unwrap_or(0.0);
    if size_gb as f64 > max {
        return Err(format!(
            "There's no room for a {size_gb} GB disk: {} has {} GB free and {} GB are already set aside for other machines' disks. {max} GB at most.",
            budget["drive"].as_str().unwrap_or_default(),
            budget["freeGB"].as_f64().unwrap_or(0.0).floor(),
            budget["promisedGB"].as_f64().unwrap_or(0.0).ceil()
        ));
    }
    ctx.progress(&format!("Enlarging the disk to {size_gb} GB"));
    disk::resize(path, target)
}

// What the HCS backend's Apply does: the record's memory, processors and GPU, then the disk's size.
pub(super) fn apply(root: &Path, name: &str, config: &Value, ctx: &mut Ctx) -> Result<(), String> {
    let mut m = machine::load(root, name)?;
    if machine::running(&m).is_some() {
        return Err(format!("{name} is running; its settings change with it off"));
    }
    let memory = (config["vm"]["memoryGB"].as_f64().unwrap_or(0.0) as u64) * 1024;
    let cpus = config["vm"]["cpu"]["count"].as_u64().unwrap_or(0) as u32;
    let shared = state::load(root, name).map(|s| crate::core::gpu_share::shared(&s)).unwrap_or(true);
    let gpu = if shared { cli::gpu_choice(gpu_choice(config), &ops::partitionable_gpus())? } else { Some(cli::NO_GPU.to_string()) };
    if let Some(w) = machine::set(&mut m, Some(memory), Some(cpus), Some(gpu), None)? {
        ctx.warning(&w);
    }
    if let Some(size) = config["vm"]["disk"]["sizeGB"].as_u64().filter(|s| *s > 0) {
        expand_disk(root, &root.join(name).join("disk.vhdx"), size, ctx)?;
    }
    Ok(())
}

fn load(root: &Path, name: &str) -> Result<(machine::Machine, Value), String> {
    let m = machine::load(root, name).map_err(|_| format!("GpuVM was unable to find a virtual machine with name \"{name}\"."))?;
    Ok((m, state::load(root, name)?))
}

pub fn set(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Profile", "Override", "Confirm", "WhatIf"])?;
    let name = args.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or("Cannot bind argument to parameter 'Name' because it is an empty string.")?;
    let profile_name = args.get("Profile").and_then(Value::as_str).filter(|p| !p.is_empty());
    if let Some(p) = profile_name {
        if !p.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
            return Err(pattern_error("Profile", p, r"^[\w-]+$"));
        }
    }
    let root = paths::default_root()?;
    let (_, mut saved) = load(&root, name)?;
    let config = resolve(&saved, profile_name, args.get("Override").filter(|o| o.is_object()))?;
    if args.get("WhatIf").is_some_and(js::truthy) {
        return Ok(Vec::new());
    }
    apply(&root, name, &config, ctx)?;
    saved["profile"] = config["name"].clone();
    saved["config"] = config;
    saved["updatedAt"] = json!(time::local_iso(std::time::SystemTime::now()));
    state::save(&root, name, &saved)?;
    lifecycle::list(&Map::from_iter([("Name".to_string(), json!(name))]), ctx)
}

pub fn update(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Override"])?;
    let name = args.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or("Cannot bind argument to parameter 'Name' because it is an empty string.")?;
    let over = args.get("Override").filter(|o| o.is_object()).ok_or("Cannot bind argument to parameter 'Override' because it is null.")?;
    let root = paths::default_root()?;
    let (m, saved) = load(&root, name)?;
    resolve(&saved, None, Some(over))?;
    let previous = saved["config"].clone();
    let was_running = power_state(&m) == "Running";
    if was_running {
        let new_memory = over["vm"]["memoryGB"].as_f64().filter(|v| *v != 0.0).or_else(|| saved["config"]["vm"]["memoryGB"].as_f64()).unwrap_or(0.0);
        power::assert_free_memory(new_memory, gb(m.memory_mb << 20))?;
        ctx.progress("Shutting down");
        power::transition(&m, false, ctx, |_| power::stop_machine(&root, name, false))?;
    }
    ctx.progress("Applying");
    let applied = set(&Map::from_iter([("Name".to_string(), json!(name)), ("Override".to_string(), over.clone())]), ctx);
    if was_running {
        ctx.progress("Starting");
        let m = machine::load(&root, name)?;
        if let Err(e) = power::transition(&m, true, ctx, |ctx| power::start_machine(&root, name, ctx)) {
            ctx.warning(&format!("The VM didn't turn on with the new settings ({e}); the previous ones were restored."));
            apply(&root, name, &previous, ctx)?;
            let mut restored = state::load(&root, name)?;
            restored["config"] = previous;
            state::save(&root, name, &restored)?;
            let m = machine::load(&root, name)?;
            power::transition(&m, true, ctx, |ctx| power::start_machine(&root, name, ctx))?;
        }
    }
    applied?;
    let now = machine::load(&root, name)?;
    Ok(vec![json!({ "name": name, "state": power_state(&now) })])
}

// Set-GpuVMGpu: whether the machine shares this PC's GPU, changed with it off. Turning it on copies the GPU driver
// when the machine doesn't have this PC's.
pub fn set_gpu(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Shared", "ShutdownIfRunning", "Override"])?;
    let name = args.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or("Cannot bind argument to parameter 'Name' because it is an empty string.")?;
    let shared = match args.get("Shared") {
        Some(Value::Bool(b)) => *b,
        _ => return Err("Cannot process argument transformation on parameter 'Shared'.".into()),
    };
    if shared {
        if let Some(why) = gpu_share::host_block() {
            return Err(why);
        }
    }
    let root = paths::default_root()?;
    let (m, saved) = load(&root, name)?;
    // Other settings changed in the same shutdown, so the machine restarts once.
    let over = args.get("Override").filter(|o| o.is_object());
    if let Some(o) = over {
        resolve(&saved, None, Some(o))?;
    }
    let running = power_state(&m) != "Off";
    let restart = running && args.get("ShutdownIfRunning").is_some_and(js::truthy);
    if running && !restart {
        return Err(format!("{name} is running; its GPU changes with it off."));
    }
    super::agent_setup::holding(&root, name, restart, || {
        if restart {
            ctx.progress("Shutting down");
            power::transition(&m, false, ctx, |_| power::stop_machine(&root, name, false))?;
        }
        let applied = (|| {
            if power_state(&machine::load(&root, name)?) != "Off" {
                return Err(format!("{name} didn't turn off; its GPU changes with it off."));
            }
            // Read again: the hold on a disposable machine is in its file now.
            let mut changed = state::load(&root, name)?;
            changed["gpuShared"] = json!(shared);
            power::sync_gpu(&root, name, &changed)?;
            state::save(&root, name, &changed)?;
            if let Some(o) = over {
                set(&Map::from_iter([("Name".to_string(), json!(name)), ("Override".to_string(), o.clone())]), ctx)?;
            }
            let host = shared.then(|| sys::host_gpu(changed["config"]["gpu"]["match"].as_str().unwrap_or_default())).flatten();
            if host.is_some_and(|g| !js::truthy(&changed["gpu"]) || changed["gpu"]["driverVersion"].as_str() != Some(g.driver_version.as_str())) {
                ctx.progress("Copying the GPU driver to the machine");
                let a = Map::from_iter([("Name".to_string(), json!(name)), ("Confirm".to_string(), json!(false))]);
                if let Err(e) = super::maintenance::sync_driver(&a, ctx) {
                    ctx.warning(&format!("The GPU driver couldn't be copied to {name} ({e}); it is copied the next time you open it."));
                }
            }
            Ok(())
        })();
        if restart {
            ctx.progress("Starting");
            let mut start = |ctx: &mut Ctx| {
                let m = machine::load(&root, name)?;
                power::transition(&m, true, ctx, |ctx| power::start_machine(&root, name, ctx))
            };
            let mut restore = |ctx: &mut Ctx| {
                let back = restored(&saved, &state::load(&root, name)?);
                state::save(&root, name, &back)?;
                power::sync_gpu(&root, name, &back)?;
                apply(&root, name, &back["config"], ctx)
            };
            start_or_restore(ctx, &mut start, &mut restore)?;
        }
        applied
    })?;
    Ok(vec![json!({ "name": name, "gpuShared": shared })])
}

// Set-GpuVMGames: the machine's games mode. What changes how Windows sets up the GPU is written on the machine's disk
// with it off, so a running machine restarts once (with ShutdownIfRunning).
pub fn set_games(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Games", "ShutdownIfRunning", "Override"])?;
    let name = args.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or("Cannot bind argument to parameter 'Name' because it is an empty string.")?;
    let asked = args.get("Games").ok_or("Cannot bind argument to parameter 'Games' because it is null.")?;
    let root = paths::default_root()?;
    let (m, saved) = load(&root, name)?;
    // Other settings changed in the same shutdown, so the machine restarts once.
    let over = args.get("Override").filter(|o| o.is_object());
    if let Some(o) = over {
        resolve(&saved, None, Some(o))?;
    }
    let before = games::of(&saved);
    let after = games::changed(&before, asked)?;
    let disk_changes = games::on_disk(&before, &after);
    let running = power_state(&m) != "Off";
    if !disk_changes {
        if over.is_some() {
            return Err("Override goes with a games mode change made with the machine off.".into());
        }
        if running {
            to_running_guest(name, &after, ctx)?;
        } else {
            machine::write_agent_file(&m, games::GUEST_FILE, &games::guest_file(&after))?;
        }
        let mut changed = state::load(&root, name)?;
        changed["games"] = after.clone();
        state::save(&root, name, &changed)?;
        return Ok(vec![json!({ "name": name, "games": after })]);
    }
    let restart = running && args.get("ShutdownIfRunning").is_some_and(js::truthy);
    if running && !restart {
        return Err(format!("{name} is running; games mode changes with it off."));
    }
    super::agent_setup::holding(&root, name, restart, || apply_games(&root, name, &m, &saved, (&before, &after), over, restart, ctx))
}

#[allow(clippy::too_many_arguments)]
fn apply_games(root: &Path, name: &str, m: &machine::Machine, saved: &Value, (before, after): (&Value, &Value), over: Option<&Value>, restart: bool, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    if restart {
        ctx.progress("Shutting down");
        power::transition(m, false, ctx, |_| power::stop_machine(root, name, false))?;
    }
    let write = |games: &Value| -> Result<(), String> {
        let m = machine::load(root, name)?;
        if power_state(&m) != "Off" {
            return Err(format!("{name} didn't turn off; games mode changes with it off."));
        }
        let files = games::Files::of(games)?;
        machine::place_games_files(&m, &files)?;
        machine::set_gpu_paired(&m, games::paired(games))?;
        machine::write_agent_file(&m, games::GUEST_FILE, &games::guest_file(games))?;
        let mut changed = state::load(root, name)?;
        changed["games"] = games.clone();
        files.record(&mut changed);
        state::save(root, name, &changed)
    };
    ctx.progress("Setting up Windows for games");
    // A change that stops halfway leaves the machine's Windows as it was.
    let mut applied = write(after).inspect_err(|_| {
        let _ = write(before);
    });
    if let (Ok(()), Some(o)) = (&applied, over) {
        applied = set(&Map::from_iter([("Name".to_string(), json!(name)), ("Override".to_string(), o.clone())]), ctx).map(|_| ());
    }
    if restart {
        ctx.progress("Starting");
        let mut start = |ctx: &mut Ctx| {
            let m = machine::load(root, name)?;
            power::transition(&m, true, ctx, |ctx| power::start_machine(root, name, ctx))
        };
        let mut restore = |ctx: &mut Ctx| {
            write(before)?;
            if over.is_none() {
                return Ok(());
            }
            let back = restored(saved, &state::load(root, name)?);
            state::save(root, name, &back)?;
            apply(root, name, &back["config"], ctx)
        };
        start_or_restore(ctx, &mut start, &mut restore)?;
    }
    applied?;
    Ok(vec![json!({ "name": name, "games": after })])
}

// Games mode's choices for the agent of a running machine, applied now as the agent applies them at every start.
// Once the file is in, the choice is the machine's: if the agent can't apply it now, it does at the next start.
fn to_running_guest(name: &str, games: &Value, ctx: &mut Ctx) -> Result<(), String> {
    let reach = |e: String| format!("Couldn't reach Windows in {name} to change games mode ({e}). Nothing changed.");
    broker::agent_blob(name, "sys.write", json!({ "path": games::GUEST_PATH }), Some(&games::guest_file(games)), 60).map_err(reach)?;
    let ran = broker::agent(name, "sys.exec", json!({ "file": games::AGENT_EXE, "args": ["games"], "timeoutMs": 60000 }), 75);
    match ran {
        Ok(r) if r["exitCode"] == json!(0) => {}
        Ok(r) => ctx.warning(&format!("Windows in {name} didn't take games mode now (exit {}); it is applied at its next start.", r["exitCode"])),
        Err(e) => ctx.warning(&format!("Windows in {name} didn't take games mode now ({e}); it is applied at its next start.")),
    }
    Ok(())
}

// The state a failed start goes back to: the GPU setting and settings from before the change, keeping what the change
// recorded besides them (a driver copied meanwhile).
fn restored(before: &Value, now: &Value) -> Value {
    let mut back = now.clone();
    back["config"] = before["config"].clone();
    match before.get("gpuShared") {
        Some(v) => back["gpuShared"] = v.clone(),
        None => {
            if let Some(o) = back.as_object_mut() {
                o.shift_remove("gpuShared");
            }
        }
    }
    back
}

// Starts the machine with what was applied; if it doesn't start, the previous settings come back and it starts with them.
fn start_or_restore(ctx: &mut Ctx, start: &mut dyn FnMut(&mut Ctx) -> Result<(), String>, restore: &mut dyn FnMut(&mut Ctx) -> Result<(), String>) -> Result<(), String> {
    if let Err(e) = start(ctx) {
        ctx.warning(&format!("The VM didn't turn on with the new settings ({e}); the previous ones were restored."));
        restore(ctx)?;
        start(ctx)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gpu_change_that_doesnt_start_goes_back_to_the_previous_gpu_and_settings() {
        let before = json!({ "gpuShared": true, "config": { "vm": { "memoryGB": 8, "cpu": { "count": 4 } } } });
        let now = json!({ "gpuShared": false, "config": { "vm": { "memoryGB": 16, "cpu": { "count": 8 } } }, "gpu": { "driverVersion": "2" } });
        assert_eq!(restored(&before, &now), json!({ "gpuShared": true, "config": { "vm": { "memoryGB": 8, "cpu": { "count": 4 } } }, "gpu": { "driverVersion": "2" } }));
        let older = json!({ "config": { "vm": { "memoryGB": 8 } } });
        assert!(restored(&older, &now).get("gpuShared").is_none(), "a machine from before the setting goes back to having none");

        let id = json!(1);
        let mut out = Vec::new();
        let log = std::cell::RefCell::new(Vec::new());
        let tries = std::cell::Cell::new(0);
        let mut start = |_: &mut Ctx| { log.borrow_mut().push("start"); tries.set(tries.get() + 1); if tries.get() == 1 { Err("no memory".to_string()) } else { Ok(()) } };
        let mut restore = |_: &mut Ctx| { log.borrow_mut().push("restore"); Ok(()) };
        start_or_restore(&mut Ctx::new(&id, &mut out), &mut start, &mut restore).unwrap();
        assert_eq!(*log.borrow(), ["start", "restore", "start"]);

        log.borrow_mut().clear();
        let mut fine = |_: &mut Ctx| { log.borrow_mut().push("start"); Ok(()) };
        let mut never = |_: &mut Ctx| -> Result<(), String> { panic!("nothing to restore after a good start") };
        start_or_restore(&mut Ctx::new(&id, &mut out), &mut fine, &mut never).unwrap();
        assert_eq!(*log.borrow(), ["start"]);

        let mut broken = |_: &mut Ctx| -> Result<(), String> { Err("still no memory".into()) };
        let mut restore = |_: &mut Ctx| Ok(());
        assert_eq!(start_or_restore(&mut Ctx::new(&id, &mut out), &mut broken, &mut restore).unwrap_err(), "still no memory");
    }

    #[test]
    fn switching_profile_keeps_disk_folder_and_viewer_preferences() {
        let mut config = profile::resolve("max-performance", None).unwrap();
        config["vm"]["disk"]["type"] = json!("Fixed");
        config["streaming"]["client"]["fps"] = json!(120);
        let new = resolve(&json!({ "config": config }), Some("balanced"), None).unwrap();
        let balanced = profile::resolve("balanced", None).unwrap();
        assert_eq!(new["vm"]["disk"]["type"], json!("Fixed"));
        assert_eq!(new["streaming"]["client"]["fps"], json!(120));
        assert_eq!(new["vm"]["cpu"]["count"], balanced["vm"]["cpu"]["count"]);
        assert_eq!(new["vm"]["root"], config["vm"]["root"]);
    }

    #[test]
    fn an_override_keeps_earlier_settings_and_memory_leaves_the_host_room() {
        let saved = json!({ "config": profile::resolve("balanced", Some(&json!({ "vm": { "memoryGB": 6 } }))).unwrap() });
        let new = resolve(&saved, None, Some(&json!({ "vm": { "cpu": { "count": 2 } } }))).unwrap();
        assert_eq!((new["vm"]["cpu"]["count"].clone(), new["vm"]["memoryGB"].clone()), (json!(2), json!(6)));
        let all = gb(sys::memory().total).ceil();
        assert!(resolve(&saved, None, Some(&json!({ "vm": { "memoryGB": all } }))).is_err());
    }

    // A state file with another folder (an old -Override) and a new override naming one both end at base.json's folder.
    #[test]
    fn a_machines_folder_is_always_the_one_base_json_names() {
        let mut config = profile::resolve("balanced", None).unwrap();
        config["vm"]["root"] = json!(r"C:\Windows\System32");
        let saved = json!({ "config": config });
        let root = crate::core::paths::default_root().unwrap().display().to_string();
        for over in [None, Some(json!({ "vm": { "root": r"C:\Users" } }))] {
            assert_eq!(resolve(&saved, None, over.as_ref()).unwrap()["vm"]["root"], json!(root));
            assert_eq!(resolve(&saved, Some("balanced"), over.as_ref()).unwrap()["vm"]["root"].as_str().map(|r| r.trim_end_matches('\\')), Some(root.as_str()));
        }
    }
}

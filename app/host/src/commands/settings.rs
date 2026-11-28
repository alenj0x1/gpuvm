// A machine's settings: processors, memory, GPU and disk size, from an override or another profile.

use std::path::Path;

use serde_json::{json, Map, Value};

use super::lifecycle;
use super::power::{self, power_state};
use crate::core::{gb, json as js, paths, profile, round, state, sys, time};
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
    let gpu = cli::gpu_choice(gpu_choice(config), &ops::partitionable_gpus())?;
    machine::set(&mut m, Some(memory), Some(cpus), Some(gpu), None)?;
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

#[cfg(test)]
mod tests {
    use super::*;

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

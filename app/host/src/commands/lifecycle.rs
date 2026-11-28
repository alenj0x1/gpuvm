// A machine's life: listing, renaming and removing it, and sweeping disposable machines once they are done.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::machines::{self, Vm};
use super::power::power_state;
use crate::core::{broker, gb, json as js, paths, round, state, sys};
use crate::hcs::{disk, machine};
use crate::worker::{only, Args, Ctx};

fn name_arg<'a>(args: &'a Args, key: &str) -> Result<&'a str, String> {
    args.get(key).and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or_else(|| format!("Cannot bind argument to parameter '{key}' because it is an empty string."))
}

fn agent_root() -> PathBuf {
    PathBuf::from(std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into())).join("GpuVM").join("agents")
}

fn info(vm: &Vm) -> Option<Value> {
    let s = vm.state.as_ref()?;
    let host = s["config"]["gpu"]["match"].as_str().and_then(sys::host_gpu);
    let driver = &s["gpu"]["driverVersion"];
    Some(json!({
        "Name": vm.m.name,
        "State": match (vm.running, vm.paused) { (false, _) => "Off", (true, true) => "Paused", _ => "Running" },
        "Profile": s["profile"],
        "Backend": s["backend"],
        "CPU": vm.m.cpus,
        "MemoryGB": round(gb(vm.m.memory_mb << 20), 0),
        "Gpu": s["gpu"]["name"],
        "DriverVersion": driver,
        "DriverInSync": host.is_some_and(|h| driver.as_str() == Some(h.driver_version.as_str())),
        "Edition": s["edition"],
    }))
}

// PowerShell's -like with only * and ? (Get-GpuVM's -Name), any case.
fn like(text: &str, pattern: &str) -> bool {
    fn go(t: &[char], p: &[char]) -> bool {
        match (p.first(), t.first()) {
            (None, _) => t.is_empty(),
            (Some('*'), _) => go(t, &p[1..]) || (!t.is_empty() && go(&t[1..], p)),
            (Some('?'), Some(_)) => go(&t[1..], &p[1..]),
            (Some(a), Some(b)) => a == b && go(&t[1..], &p[1..]),
            _ => false,
        }
    }
    let (t, p): (Vec<char>, Vec<char>) = (text.to_lowercase().chars().collect(), pattern.to_lowercase().chars().collect());
    go(&t, &p)
}

pub fn list(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name"])?;
    let pattern = args.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()).unwrap_or("*");
    let root = paths::default_root()?;
    Ok(machines::vms(&root).iter().filter(|v| like(&v.m.name, pattern)).filter_map(info).collect())
}

fn unregister_agent(vm_id: &str, ctx: &mut Ctx) {
    let id = vm_id.to_lowercase();
    if !agent_root().join(&id).exists() {
        return;
    }
    if let Err(e) = broker::call("Remove-GpuVMAgentRegistration", json!({ "VmId": id })) {
        ctx.warning(&format!("GpuVM's service couldn't remove the agent registration of {vm_id} now ({e}); it is removed within the hour once the machine no longer exists."));
    }
}

// What the module's HCS backend does to remove a machine: off, then its folder or only its record.
pub(super) fn remove_machine(root: &Path, name: &str, delete_disk: bool, ctx: &mut Ctx) -> Result<(), String> {
    let dir = root.join(name);
    let Ok(mut m) = machine::load(root, name) else {
        if delete_disk && paths::valid_name(name) && dir.join("disk.vhdx").exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        return Ok(());
    };
    let _ = if delete_disk { machine::power_off_to_delete(&mut m) } else { machine::power_off(&mut m) };
    if delete_disk {
        machine::delete(&m)?;
    } else {
        std::fs::remove_file(dir.join("hcs-machine.json")).map_err(|e| format!("{}: {e}", dir.display()))?;
        if let Some(id) = &m.vm_id {
            unregister_agent(id, ctx);
        }
    }
    Ok(())
}

fn whatif(args: &Args) -> bool {
    args.get("WhatIf").is_some_and(js::truthy)
}

pub fn remove(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "DeleteDisk", "Confirm", "WhatIf"])?;
    let name = name_arg(args, "Name")?;
    let root = paths::default_root()?;
    if !paths::valid_name(name) || machine::load(&root, name).is_err() {
        return Err(format!("GpuVM was unable to find a virtual machine with name \"{name}\"."));
    }
    state::load(&root, name)?;
    if whatif(args) {
        return Ok(Vec::new());
    }
    remove_machine(&root, name, args.get("DeleteDisk").is_some_and(js::truthy), ctx)?;
    Ok(Vec::new())
}

fn rename_iso_use(name: &str, new_name: &str) -> Result<(), String> {
    let path = paths::data_root().join("isos.json");
    let Ok(mut library) = js::read(&path) else { return Ok(()) };
    let mut changed = false;
    if let Some(entries) = library["isos"].as_array_mut() {
        for entry in entries.iter_mut().filter(|e| e.is_object()) {
            let used: Vec<String> = entry["usedBy"].as_array().map(|a| a.iter().filter_map(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).collect()).unwrap_or_default();
            if !used.iter().any(|u| u.eq_ignore_ascii_case(name)) {
                continue;
            }
            let mut renamed: Vec<String> = Vec::new();
            for u in used {
                let v = if u.eq_ignore_ascii_case(name) { new_name.to_string() } else { u };
                if !renamed.iter().any(|r| r.eq_ignore_ascii_case(&v)) {
                    renamed.push(v);
                }
            }
            entry["usedBy"] = json!(renamed);
            changed = true;
        }
    }
    if changed { state::write(&path, &library) } else { Ok(()) }
}

fn update_agent_registration(root: &Path, name: &str) -> Result<(), String> {
    let Ok(m) = machine::load(root, name) else { return Ok(()) };
    let Some(id) = &m.vm_id else { return Ok(()) };
    let file = agent_root().join(id.to_lowercase()).join("agent.json");
    if !file.exists() {
        return Ok(());
    }
    let mut registration = js::read(&file)?;
    registration["name"] = json!(name);
    registration["folder"] = json!(root.join(name));
    state::write(&file, &registration)
}

pub fn rename(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "NewName", "Confirm", "WhatIf"])?;
    let name = name_arg(args, "Name")?;
    let new_name = name_arg(args, "NewName")?;
    if !paths::valid_name(new_name) {
        return Err(format!("Cannot validate argument on parameter 'NewName'. The argument \"{new_name}\" does not match the \"^[\\w-]{{1,40}}$\" pattern. Supply an argument that matches \"^[\\w-]{{1,40}}$\" and try the command again."));
    }
    let root = paths::default_root()?;
    let m = machine::load(&root, name).map_err(|_| format!("GpuVM was unable to find a virtual machine with name \"{name}\"."))?;
    let mut saved = state::load(&root, name)?;
    if new_name == name {
        return list(&serde_json::Map::from_iter([("Name".to_string(), json!(name))]), ctx);
    }
    if power_state(&m) != "Off" {
        return Err(format!("Turn off the VM '{name}' to rename it."));
    }
    if machines::vms(&root).iter().any(|v| v.m.name.eq_ignore_ascii_case(new_name) && v.m.vm_id != m.vm_id) {
        return Err(format!("There's already a VM called '{new_name}'."));
    }
    if !new_name.eq_ignore_ascii_case(name) && root.join(new_name).exists() {
        return Err(format!("The folder {} already exists. Choose another name or delete it.", root.join(new_name).display()));
    }
    if whatif(args) {
        return Ok(Vec::new());
    }
    ctx.progress(&format!("Renaming the machine to '{new_name}'"));
    machine::rename(&root, name, new_name)?;
    let dir = root.join(new_name);
    saved["name"] = json!(new_name);
    saved["vmDir"] = json!(dir);
    saved["vhdPath"] = json!(dir.join("disk.vhdx"));
    state::save(&root, new_name, &saved)?;
    if let Err(e) = rename_iso_use(name, new_name) {
        ctx.warning(&format!("Couldn't update the ISO list: {e}"));
    }
    if let Err(e) = update_agent_registration(&root, new_name) {
        ctx.warning(&format!("Couldn't update the agent's registration: {e}"));
    }
    ctx.progress(&format!("The VM is now called '{new_name}'."));
    list(&serde_json::Map::from_iter([("Name".to_string(), json!(new_name))]), ctx)
}

const MARGIN_GB: f64 = 20.0;

pub fn remove_disposables(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Confirm", "WhatIf"])?;
    let dry = whatif(args);
    let root = paths::default_root()?;
    // A machine HCS can't be asked about looks turned off: nothing is deleted until it answers.
    if let Err(e) = crate::hcs::ops::enumerate() {
        ctx.warning(&format!("The Host Compute Service didn't answer ({e}); no disposable machine is deleted now."));
        return Ok(Vec::new());
    }
    if let Some(name) = args.get("Name").and_then(Value::as_str) {
        if !paths::valid_name(name) {
            return Err(format!("Cannot validate argument on parameter 'Name'. The argument \"{name}\" does not match the \"^[\\w-]{{1,40}}$\" pattern. Supply an argument that matches \"^[\\w-]{{1,40}}$\" and try the command again."));
        }
        let m = machine::load(&root, name).map_err(|_| format!("There's no machine called '{name}'."))?;
        if !state::load(&root, name).is_ok_and(|s| s["disposable"].is_object()) {
            return Err(format!("'{name}' isn't a disposable machine; it isn't deleted this way."));
        }
        let now = power_state(&m);
        if now != "Off" {
            return Err(format!("'{name}' is {}: turn it off first.", now.to_lowercase()));
        }
        if dry {
            return Ok(Vec::new());
        }
        ctx.progress(&format!("Deleting the disposable machine '{name}'"));
        remove_machine(&root, name, true, ctx)?;
        return Ok(vec![json!(name)]);
    }
    // A dry run asks before every step of the sweep, so nothing happens and nothing is listed.
    if dry {
        return Ok(Vec::new());
    }
    let vms = machines::vms(&root);
    if sys::drive_free_gb(&root) < MARGIN_GB {
        for vm in vms.iter().filter(|v| v.running && !v.paused && v.state.as_ref().is_some_and(|s| s["disposable"].is_object())) {
            ctx.warning(&format!("{} is running out of space: the disposable machine '{}' shuts down and is deleted.", sys::drive_of(&root), vm.m.name));
            if let Err(e) = broker::agent(&vm.m.name, "sys.power", json!({ "action": "shutdown" }), 15) {
                crate::core::power::log(&format!("{}'s agent didn't take the shutdown ({e})", vm.m.name));
            }
        }
    }
    let mut removed = Vec::new();
    for vm in &vms {
        let Some(s) = vm.state.as_ref() else { continue };
        if !machines::disposable_done(s, if vm.running { if vm.paused { "Paused" } else { "Running" } } else { "Off" }) {
            continue;
        }
        ctx.progress(&format!("Deleting the disposable machine '{}'", vm.m.name));
        match remove_machine(&root, &vm.m.name, true, ctx) {
            Ok(()) => removed.push(json!(vm.m.name)),
            Err(e) => ctx.warning(&format!("Couldn't delete the disposable machine '{}': {e}", vm.m.name)),
        }
    }
    for dir in machines::orphan_disposables(&root, &vms) {
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        ctx.progress(&format!("Deleting what was left of the disposable machine '{name}'"));
        for vhdx in disks_under(&dir) {
            disk::detach(&vhdx);
        }
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => removed.push(json!(name)),
            Err(e) => ctx.warning(&format!("Couldn't delete {}: {e}", dir.display())),
        }
    }
    Ok(removed)
}

// The .vhdx files in a folder and its subfolders, without following links.
fn disks_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    for e in entries.flatten() {
        let Ok(kind) = e.file_type() else { continue };
        let p = e.path();
        if kind.is_dir() {
            out.extend(disks_under(&p));
        } else if kind.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vhdx")) {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_takes_wildcards_in_any_case() {
        assert!(like("Juegos-2", "*"));
        assert!(like("Juegos-2", "juegos*"));
        assert!(like("Juegos-2", "j?egos-2"));
        assert!(!like("Juegos-2", "juegos"));
    }
}

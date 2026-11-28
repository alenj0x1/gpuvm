// Shared disks: deleting one, and moving it between machines; a running machine prepares it inside (its drive
// letter, Steam's library) or closes it before it leaves.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::inside;
use super::machines;
use super::power::power_state;
use crate::core::{json as js, paths, state};
use crate::hcs::machine;
use crate::worker::{only, pattern_error, Args, Ctx, PASS};

struct Shared {
    name: String,
    path: PathBuf,
}

fn read(root: &Path, args: &Args) -> Result<Shared, String> {
    let name = args.get("Name").and_then(Value::as_str).unwrap_or_default();
    if !paths::valid_name(name) {
        return Err(pattern_error("Name", name, r"^[\w-]{1,40}$"));
    }
    let path = root.join(".shared").join(format!("{name}.vhdx"));
    if !path.exists() {
        return Err(format!("The shared disk '{name}' doesn't exist."));
    }
    Ok(Shared { name: name.to_string(), path })
}

// The disk's purpose, from the .json next to it (general when there is none).
fn purpose(disk: &Path) -> String {
    js::read(&disk.with_extension("json")).ok().map(|m| inside::ps_string(&m["purpose"])).unwrap_or_else(|| "general".into())
}

// The machine the disk is attached to, if any.
fn attachment(root: &Path, disk: &Path) -> Option<machine::Machine> {
    machines::vms(root).into_iter().map(|v| v.m).find(|m| m.disks.iter().any(|d| d.path.to_string_lossy().eq_ignore_ascii_case(&disk.to_string_lossy())))
}

pub fn remove(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Confirm", "WhatIf"])?;
    let root = paths::default_root()?;
    let disk = read(&root, args)?;
    if let Some(m) = attachment(&root, &disk.path) {
        return Err(format!("The disk '{}' is connected to '{}'; disconnect it first.", disk.name, m.name));
    }
    if args.get("WhatIf").is_some_and(js::truthy) {
        return Err(PASS.into());
    }
    let _ = std::fs::remove_file(&disk.path);
    let _ = std::fs::remove_file(disk.path.with_extension("json"));
    ctx.progress(&format!("Disk '{}' deleted", disk.name));
    Ok(Vec::new())
}

pub fn connect(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "VMName"])?;
    let root = paths::default_root()?;
    let disk = read(&root, args)?;
    let vm_name = args.get("VMName").and_then(Value::as_str).unwrap_or_default();
    let mut target = machine::load(&root, vm_name).map_err(|_| format!("GpuVM was unable to find a virtual machine with name \"{vm_name}\"."))?;
    let saved = state::load(&root, vm_name)?;
    let mut attached = attachment(&root, &disk.path);
    if let Some(other) = attached.as_mut().filter(|m| !m.name.eq_ignore_ascii_case(vm_name)) {
        if power_state(other) != "Off" {
            return Err(format!("The disk '{}' is connected to '{}', which is on. Disconnect it there first.", disk.name, other.name));
        }
        ctx.progress(&format!("Removing the disk from '{}'", other.name));
        machine::detach_disk(other, &disk.path)?;
        attached = None;
    }
    if attached.is_none() {
        ctx.progress(&format!("Connecting the disk '{}' to '{vm_name}'", disk.name));
        machine::attach_disk(&mut target, &disk.path)?;
    }
    let mut letter = Value::Null;
    if power_state(&target) == "Running" && js::truthy(&saved["guest"]) {
        letter = json!(inside::init_shared_disk(vm_name, &disk.name, &purpose(&disk.path), ctx)?);
    }
    Ok(vec![json!({ "name": disk.name, "vm": vm_name, "letter": letter })])
}

pub fn disconnect(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name"])?;
    let root = paths::default_root()?;
    let disk = read(&root, args)?;
    let Some(mut m) = attachment(&root, &disk.path) else {
        ctx.progress(&format!("The disk '{}' isn't connected", disk.name));
        return Ok(vec![json!({ "name": disk.name, "vm": null })]);
    };
    if power_state(&m) == "Running" {
        let saved = state::load(&root, &m.name)?;
        if !js::truthy(&saved["guest"]) {
            return Err(format!("Save the Windows password for '{}' or turn it off to remove the disk.", m.name));
        }
        ctx.progress(&format!("Closing the disk inside '{}'", m.name));
        if !inside::close_shared_disk(&m.name, &disk.name)? {
            return Err(format!("Programs are using the disk '{}' inside '{}' (a game, for example). Close them and try again.", disk.name, m.name));
        }
    }
    ctx.progress(&format!("Removing the disk '{}' from '{}'", disk.name, m.name));
    machine::detach_disk(&mut m, &disk.path)?;
    Ok(vec![json!({ "name": disk.name, "vm": null })])
}

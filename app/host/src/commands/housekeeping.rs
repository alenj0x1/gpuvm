// Smaller machine commands: deleting templates, loose disks and Windows bases, shutting everything down, keeping a
// disposable machine and changing network isolation.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::machines;
use super::power::{self, power_state};
use super::templates;
use crate::core::{broker, json as js, paths, state, time};
use crate::hcs::machine;
use crate::worker::{only, pattern_error, Args, Ctx};

fn name(args: &Args, key: &str) -> Result<String, String> {
    let n = args.get(key).and_then(Value::as_str).unwrap_or_default();
    if !paths::valid_name(n) {
        return Err(pattern_error(key, n, r"^[\w-]{1,40}$"));
    }
    Ok(n.to_string())
}

fn whatif(args: &Args) -> bool {
    args.get("WhatIf").is_some_and(js::truthy)
}

fn clear_read_only(path: &Path) {
    if let Ok(md) = std::fs::metadata(path) {
        let mut p = md.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        p.set_readonly(false);
        let _ = std::fs::set_permissions(path, p);
    }
}

fn is_link(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & 0x400 != 0)
}

pub fn remove_template(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Confirm", "WhatIf"])?;
    let n = name(args, "Name")?;
    let root = paths::default_root()?;
    let t = templates::read(&root, &n)?;
    let users = templates::children_of(&root, &t.layers);
    if !users.is_empty() {
        return Err(format!("The template '{n}' is used by {}; delete those machines first.", users.join(", ")));
    }
    if templates::updating(&t.dir) {
        return Err(format!("The template '{n}' is being updated; try again when it is done."));
    }
    if whatif(args) {
        return Ok(Vec::new());
    }
    for layer in &t.layers {
        clear_read_only(layer);
    }
    std::fs::remove_dir_all(&t.dir).map_err(|e| format!("{}: {e}", t.dir.display()))?;
    ctx.progress(&format!("Template '{n}' deleted"));
    Ok(Vec::new())
}

pub fn remove_disk(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Confirm", "WhatIf"])?;
    let n = name(args, "Name")?;
    let root = paths::default_root()?;
    let dir = root.join(&n);
    if !dir.is_dir() {
        return Err(format!("There's no disk called '{n}' in {}.", root.display()));
    }
    let prefix = format!("{}\\", dir.to_string_lossy().to_lowercase());
    let vms = machines::vms(&root);
    if let Some(user) = vms.iter().find(|v| v.disk_paths().iter().any(|d| d.to_string_lossy().to_lowercase().starts_with(&prefix))) {
        return Err(format!("The VM '{}' uses the disk; delete the VM first.", user.m.name));
    }
    if let Some(owner) = vms.iter().find(|v| v.m.name.eq_ignore_ascii_case(&n)) {
        return Err(format!("The folder belongs to the VM '{}'; delete the VM first.", owner.m.name));
    }
    if is_link(&dir) {
        return Err(format!("{} is a link; it won't be deleted.", dir.display()));
    }
    if whatif(args) {
        return Ok(Vec::new());
    }
    std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(Vec::new())
}

pub fn bases(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &[])?;
    let root = paths::default_root()?.join(".bases");
    let Ok(entries) = std::fs::read_dir(&root) else { return Ok(Vec::new()) };
    let mut keys: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|k| k.len() == 16 && k.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        .collect();
    keys.sort();
    Ok(keys
        .into_iter()
        .filter_map(|key| {
            let dir = root.join(&key);
            let len = std::fs::metadata(dir.join("base.vhdx")).ok()?.len();
            let meta = js::read(&dir.join("base.json")).unwrap_or(json!({}));
            Some(json!({ "key": key, "edition": meta["edition"], "language": meta["language"], "createdAt": meta["createdAt"], "fileGB": crate::core::round(crate::core::gb(len), 1) }))
        })
        .collect())
}

// Whether anything has the file open: an open that shares nothing fails while any other handle exists (the base is
// read-only, so asking for write access would always fail and prove nothing).
fn in_use(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).share_mode(0).open(path).is_err_and(|e| e.raw_os_error() == Some(32))
}

pub fn remove_base(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Key", "Confirm", "WhatIf"])?;
    let key = args.get("Key").and_then(Value::as_str).unwrap_or_default();
    if key.len() != 16 || !key.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(pattern_error("Key", key, "^[0-9a-f]{16}$"));
    }
    let dir = paths::default_root()?.join(".bases").join(key);
    let vhd = dir.join("base.vhdx");
    if !vhd.exists() {
        return Err("That prepared Windows no longer exists.".into());
    }
    if in_use(&vhd) {
        return Err("It's being used to create a machine; wait for it to finish.".into());
    }
    if whatif(args) {
        return Ok(Vec::new());
    }
    clear_read_only(&vhd);
    std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    ctx.progress("Prepared Windows deleted");
    Ok(Vec::new())
}

pub fn stop_all(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["TimeoutSec"])?;
    let timeout = match args.get("TimeoutSec") {
        None | Some(Value::Null) => 180,
        Some(v) => v.as_u64().ok_or_else(|| format!("-TimeoutSec takes a whole number of seconds, not {v}."))?,
    };
    let root = paths::default_root()?;
    let running: Vec<machine::Machine> = machines::vms(&root).into_iter().filter(|v| v.running && !v.paused && v.state.is_some()).map(|v| v.m).collect();
    if running.is_empty() {
        return Ok(Vec::new());
    }
    ctx.progress(&format!("Shutting down {}", running.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ")));
    for m in &running {
        power::register_update_before_shutdown(&root, m);
    }
    for m in &running {
        if let Err(e) = broker::agent(&m.name, "sys.power", json!({ "action": "shutdown" }), 15) {
            crate::core::power::log(&format!("{}'s agent didn't take the shutdown ({e})", m.name));
        }
    }
    let deadline = Instant::now() + Duration::from_secs(timeout);
    while Instant::now() < deadline && running.iter().any(|m| power_state(m) != "Off") {
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(running.iter().map(|m| json!({ "name": m.name, "state": power_state(m) })).collect())
}

pub fn keep_disposable(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Keep", "Confirm", "WhatIf"])?;
    let n = name(args, "Name")?;
    let root = paths::default_root()?;
    machine::load(&root, &n).map_err(|_| format!("GpuVM was unable to find a virtual machine with name \"{n}\"."))?;
    if !state::load(&root, &n)?["disposable"].is_object() {
        return Ok(vec![json!({ "name": n, "disposable": false })]);
    }
    if whatif(args) {
        return Ok(Vec::new());
    }
    let mut kept = false;
    state::update(&root, &n, |saved| {
        let map = saved.as_object_mut().ok_or("The machine's state isn't an object.")?;
        kept = map.shift_remove("disposable").is_some();
        if kept {
            map.insert("keptAt".into(), json!(time::local_iso(std::time::SystemTime::now())));
        }
        Ok(kept)
    })?;
    if kept {
        ctx.progress(&format!("The machine '{n}' is kept"));
    }
    Ok(vec![json!({ "name": n, "disposable": false })])
}

pub fn network_isolation(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Enabled"])?;
    let n = args.get("Name").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("Cannot bind argument to parameter 'Name' because it is an empty string.")?;
    let enabled = match args.get("Enabled") {
        Some(Value::Bool(b)) => *b,
        _ => return Err("Cannot process argument transformation on parameter 'Enabled'.".into()),
    };
    let root = paths::default_root()?;
    machine::load(&root, n).map_err(|_| format!("GpuVM was unable to find a virtual machine with name \"{n}\"."))?;
    let mut saved = state::load(&root, n)?;
    if !saved["config"]["vm"]["network"].is_object() {
        saved["config"]["vm"]["network"] = json!({});
    }
    saved["config"]["vm"]["network"]["isolation"] = json!(enabled);
    state::save(&root, n, &saved)?;
    power::sync_isolation(&root, n, Some(&saved), ctx)?;
    Ok(vec![json!({ "name": n, "networkIsolation": enabled })])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_all_refuses_a_timeout_that_isnt_a_number() {
        let id = json!(1);
        let mut out = Vec::new();
        let args: Args = serde_json::from_value(json!({ "TimeoutSec": "abc" })).unwrap();
        let e = stop_all(&args, &mut Ctx::new(&id, &mut out)).unwrap_err();
        assert!(e.contains("whole number"), "{e}");
    }

    #[test]
    fn a_read_only_base_held_open_counts_as_in_use() {
        let dir = std::env::temp_dir().join(format!("gpuvm-base-use-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let vhd = dir.join("base.vhdx");
        std::fs::write(&vhd, b"base").unwrap();
        let mut p = std::fs::metadata(&vhd).unwrap().permissions();
        p.set_readonly(true);
        std::fs::set_permissions(&vhd, p).unwrap();
        assert!(!in_use(&vhd));
        let reader = std::fs::File::open(&vhd).unwrap();
        assert!(in_use(&vhd), "a copy reading the base");
        drop(reader);
        assert!(!in_use(&vhd));
        clear_read_only(&vhd);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

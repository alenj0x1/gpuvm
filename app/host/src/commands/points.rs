// Restore points are differencing disks: the machine's disk becomes the point and a new, empty disk on top of it takes
// its place (the machine's record names the disk by its path, which doesn't change).

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::power::{self, power_state};
use crate::core::{acl, gb, json as js, paths, round, state, sys, time};
use crate::hcs::{disk, machine};
use crate::worker::{only, pattern_error, Args, Ctx};

const MAX_POINTS: usize = 10;
const POINT_FREE_GB: f64 = 10.0;
const MARGIN_GB: f64 = 20.0;
const STATE_KEYS: &[&str] = &["guest", "streaming", "installedApps", "pendingApps", "pendingRename", "gpu", "cleanup", "edition", "games", "gamesFiles"];
const ID_PATTERN: &str = "^[0-9]{8}-[0-9]{6}-[0-9a-f]{4}$";

fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() == 20
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 15 => *c == b'-',
            0..=7 | 9..=14 => c.is_ascii_digit(),
            _ => c.is_ascii_digit() || (b'a'..=b'f').contains(c),
        })
}

fn same(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

fn vhd(saved: &Value) -> PathBuf {
    PathBuf::from(saved["vhdPath"].as_str().unwrap_or_default())
}

fn point_dir(saved: &Value) -> PathBuf {
    vhd(saved).parent().map(|p| p.join("points")).unwrap_or_default()
}

fn point_path(saved: &Value, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err(format!("That restore point isn't valid: {id}"));
    }
    Ok(point_dir(saved).join(format!("{id}.vhdx")))
}

fn list_of(saved: &Value) -> Vec<Value> {
    saved["restorePoints"].as_array().cloned().unwrap_or_default()
}

// Every disk in the points folder counts, listed or not: a merged point whose next disk stayed in use is a parent
// that no longer has an entry.
fn children(saved: &Value, of: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![vhd(saved)];
    candidates.extend(list_of(saved).iter().filter_map(|p| p["id"].as_str().and_then(|id| point_path(saved, id).ok())));
    if let Ok(entries) = std::fs::read_dir(point_dir(saved)) {
        for p in entries.flatten().map(|e| e.path()) {
            if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("vhdx")) && !candidates.iter().any(|c| same(c, &p)) {
                candidates.push(p);
            }
        }
    }
    candidates.into_iter().filter(|c| c.exists() && disk::parent_of(c).ok().flatten().is_some_and(|p| same(&p, of))).collect()
}

fn load(root: &Path, name: &str) -> Result<(machine::Machine, Value), String> {
    if !paths::valid_name(name) {
        return Err(pattern_error("Name", name, r"^[\w-]{1,40}$"));
    }
    let m = machine::load(root, name).map_err(|_| format!("GpuVM was unable to find a virtual machine with name \"{name}\"."))?;
    Ok((m, state::load(root, name)?))
}

fn not_disposable(saved: &Value, action: &str) -> Result<(), String> {
    if saved["disposable"].is_object() { Err(format!("A disposable machine can't {action}. Keep it first to do that.")) } else { Ok(()) }
}

fn in_place(m: &machine::Machine, saved: &Value) -> Result<(), String> {
    let want = vhd(saved);
    if same(&m.disk(), &want) || m.disks.iter().any(|d| same(&d.path, &want)) {
        Ok(())
    } else {
        Err(format!("The disk of '{}' isn't where GpuVM expects it ({}).", m.name, want.display()))
    }
}

fn set_read_only(path: &Path, value: bool) -> Result<(), String> {
    let mut perms = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(value);
    std::fs::set_permissions(path, perms).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_only(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly())
}

fn rename(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::rename(from, to).map_err(|e| format!("{} → {}: {e}", from.display(), to.display()))
}

pub(super) fn stop_for_disk(root: &Path, m: &machine::Machine, shutdown: bool, action: &str, ctx: &mut Ctx) -> Result<bool, String> {
    match power_state(m) {
        "Off" => Ok(false),
        "Running" if shutdown => {
            ctx.progress("Shutting the machine down");
            power::transition(m, false, ctx, |_| power::stop_machine(root, &m.name, false))?;
            Ok(true)
        }
        _ => Err(format!("Shut down the machine '{}' to {action}.", m.name)),
    }
}

pub(super) fn start_again(root: &Path, m: &machine::Machine, ctx: &mut Ctx) {
    ctx.progress("Starting");
    if let Err(e) = power::transition(m, true, ctx, |ctx| power::start_machine(root, &m.name, ctx)) {
        ctx.warning(&format!("Couldn't turn {} back on: {e}", m.name));
    }
}

fn now_iso() -> String {
    time::local_iso(std::time::SystemTime::now())
}

fn new_id() -> String {
    let t = now_iso();
    let digits: String = t.chars().filter(|c| c.is_ascii_digit()).take(14).collect();
    format!("{}-{}-{}", &digits[..8], &digits[8..14], &crate::win::random_hex()[..4])
}

fn new_core(m: &machine::Machine, saved: &mut Value, label: Option<&str>, ctx: &mut Ctx) -> Result<Value, String> {
    in_place(m, saved)?;
    let points = list_of(saved);
    if points.len() >= MAX_POINTS {
        return Err(format!("The machine already has {} restore points, the most it can keep. Delete one to create another.", points.len()));
    }
    let current = vhd(saved);
    let free = sys::drive_free_gb(&current);
    let need = MARGIN_GB + POINT_FREE_GB;
    if free < need {
        return Err(format!("There's no room for a restore point: {free} GB free and {need} GB needed."));
    }
    let id = new_id();
    let point = point_path(saved, &id)?;
    let dir = point_dir(saved);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    {
        use std::os::windows::fs::MetadataExt;
        if std::fs::symlink_metadata(&dir).is_ok_and(|md| md.file_attributes() & 0x400 != 0) {
            return Err(format!("{} is a link; GpuVM doesn't use it.", dir.display()));
        }
    }
    ctx.progress("Saving the restore point");
    rename(&current, &point)?;
    let made = (|| {
        disk::create_differencing(&current, &point)?;
        acl::copy_allow_entries(&point, &current)?;
        set_read_only(&point, true)
    })();
    if let Err(e) = made {
        if current.exists() {
            let _ = std::fs::remove_file(&current);
        }
        let _ = set_read_only(&point, false);
        rename(&point, &current)?;
        return Err(e);
    }
    let mut snapshot = Map::new();
    for key in STATE_KEYS {
        if let Some(v) = saved.get(*key) {
            snapshot.insert(key.to_string(), v.clone());
        }
    }
    let label = label.map(str::trim).filter(|l| !l.is_empty());
    let entry = json!({ "id": id, "label": label, "createdAt": now_iso(), "state": snapshot });
    let mut all = points;
    all.push(entry.clone());
    saved["restorePoints"] = json!(all);
    state::save(&paths::default_root()?, &m.name, saved)?;
    Ok(entry)
}

fn restore_core(m: &machine::Machine, saved: &mut Value, id: &str, ctx: &mut Ctx) -> Result<Value, String> {
    in_place(m, saved)?;
    let point = list_of(saved).into_iter().find(|p| p["id"].as_str() == Some(id)).ok_or_else(|| format!("The restore point '{id}' doesn't exist."))?;
    let point_file = point_path(saved, id)?;
    if !point_file.exists() {
        return Err(format!("The restore point's disk is missing ({}).", point_file.display()));
    }
    let current = vhd(saved);
    if disk::parent_of(&current)?.is_none() {
        return Err(format!("The disk of '{}' isn't on a restore point.", m.name));
    }
    let folder = current.parent().map(Path::to_path_buf).unwrap_or_default();
    let fresh = folder.join(format!(".restore-{id}.vhdx"));
    ctx.progress("Going back to the restore point");
    disk::create_differencing(&fresh, &point_file)?;
    let aside = folder.join(format!(".before-restore-{id}.vhdx"));
    let mut set_aside = false;
    let swapped = (|| {
        acl::copy_allow_entries(&current, &fresh)?;
        rename(&current, &aside)?;
        set_aside = true;
        rename(&fresh, &current)
    })();
    if let Err(e) = swapped {
        if set_aside && !current.exists() {
            let _ = rename(&aside, &current);
        }
        let _ = std::fs::remove_file(&fresh);
        return Err(e);
    }
    let _ = std::fs::remove_file(&aside);
    let root = paths::default_root()?;
    if let Err(e) = machine::disk_replaced(&root, &m.name) {
        ctx.warning(&format!("Couldn't mark the boot configuration to be checked again: {e}"));
    }
    let map = saved.as_object_mut().ok_or("The machine's state isn't an object.")?;
    for key in STATE_KEYS {
        match point["state"].get(*key) {
            Some(v) => {
                map.insert(key.to_string(), v.clone());
            }
            None => {
                map.shift_remove(*key);
            }
        }
    }
    map.insert("restoredPoint".into(), json!({ "id": id, "at": now_iso() }));
    state::save(&root, &m.name, saved)?;
    Ok(point)
}

// Reparenting onto the merged disk skips the identity check on purpose: the content is the same.
fn remove_core(m: &machine::Machine, saved: &mut Value, id: &str, ctx: &mut Ctx) -> Result<(), String> {
    let points = list_of(saved);
    if !points.iter().any(|p| p["id"].as_str() == Some(id)) {
        return Err(format!("The restore point '{id}' doesn't exist."));
    }
    let point_file = point_path(saved, id)?;
    let kids = if point_file.exists() { children(saved, &point_file) } else { Vec::new() };
    if kids.len() > 1 {
        return Err("Two other points start from this one; delete one of them first.".into());
    }
    let off = power_state(m) == "Off";
    if !point_file.exists() {
        ctx.warning(&format!("The point's disk was already gone ({}).", point_file.display()));
    } else if kids.is_empty() {
        ctx.progress("Deleting the restore point");
        set_read_only(&point_file, false)?;
        std::fs::remove_file(&point_file).map_err(|e| format!("{}: {e}", point_file.display()))?;
    } else {
        let child = &kids[0];
        let child_is_vm = same(child, &vhd(saved));
        if child_is_vm && !off {
            return Err(format!("Shut down the machine '{}' to delete this point.", m.name));
        }
        let grandchildren = if child_is_vm { Vec::new() } else { children(saved, child) };
        if !grandchildren.is_empty() && !off {
            return Err(format!("Shut down the machine '{}' to delete this point.", m.name));
        }
        let child_gb = round(gb(std::fs::metadata(child).map(|md| md.len()).unwrap_or(0)), 1);
        ctx.progress(&format!("Merging the point with what came after it ({child_gb} GB)"));
        set_read_only(&point_file, false)?;
        let child_ro = read_only(child);
        set_read_only(child, false)?;
        acl::copy_allow_entries(child, &point_file)?;
        let merged = match disk::merge_into_parent(child) {
            Ok(m) => m,
            Err(e) => {
                if child.exists() {
                    let _ = set_read_only(child, child_ro);
                }
                let _ = set_read_only(&point_file, true);
                return Err(e);
            }
        };
        let left = merged.child_left.is_some() && disk::remove_retrying(child, CHILD_GONE_WAIT).is_err();
        let mut relink_error = None;
        if left {
            // The child stays as an empty layer on the merged file, which keeps the point's file name but is no
            // longer a point.
            ctx.warning(&format!("{} was still in use; it stays as an empty layer on the merged disk.", child.display()));
            if !merged.relinked {
                relink_error = disk::set_parent(child, &point_file).err();
            }
            let _ = set_read_only(&point_file, true);
            if child_ro {
                let _ = set_read_only(child, true);
            }
        } else {
            rename(&point_file, child)?;
            if child_ro {
                set_read_only(child, true)?;
            }
            for g in &grandchildren {
                let ro = read_only(g);
                set_read_only(g, false)?;
                let r = disk::set_parent(g, child);
                if ro {
                    set_read_only(g, true)?;
                }
                r?;
            }
        }
        forget(m, saved, points, id)?;
        return match relink_error {
            Some(e) => Err(format!("The point was merged, but {} couldn't be linked to it again: {e}", child.display())),
            None => Ok(()),
        };
    }
    forget(m, saved, points, id)
}

const CHILD_GONE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

fn forget(m: &machine::Machine, saved: &mut Value, points: Vec<Value>, id: &str) -> Result<(), String> {
    saved["restorePoints"] = json!(points.into_iter().filter(|p| p["id"].as_str() != Some(id)).collect::<Vec<_>>());
    state::save(&paths::default_root()?, &m.name, saved)
}

fn flag(args: &Args, key: &str) -> bool {
    args.get(key).is_some_and(js::truthy)
}

fn id_arg(args: &Args) -> Result<String, String> {
    let id = args.get("Id").and_then(Value::as_str).unwrap_or_default();
    if !valid_id(id) {
        return Err(pattern_error("Id", id, ID_PATTERN));
    }
    Ok(id.to_string())
}

pub fn view(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name"])?;
    let root = paths::default_root()?;
    let (_, saved) = load(&root, args.get("Name").and_then(Value::as_str).unwrap_or_default())?;
    let current = vhd(&saved);
    let (mut on, mut top_bytes) = (None, 0u64);
    if current.exists() {
        if let Ok((_, file)) = disk::size_of(&current) {
            top_bytes = file;
            on = disk::parent_of(&current).ok().flatten();
        }
    }
    let points: Vec<Value> = list_of(&saved)
        .iter()
        .map(|p| {
            let path = p["id"].as_str().and_then(|id| point_path(&saved, id).ok()).unwrap_or_default();
            let exists = path.exists();
            json!({
                "id": p["id"], "label": p["label"], "createdAt": p["createdAt"],
                "sizeGB": if exists { json!(round(gb(std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0)), 2)) } else { Value::Null },
                "missing": !exists,
                "current": exists && on.as_ref().is_some_and(|o| same(o, &path)),
            })
        })
        .collect();
    Ok(vec![json!({
        "points": points,
        "max": MAX_POINTS,
        "changesGB": if on.is_some() { json!(round(gb(top_bytes), 2)) } else { Value::Null },
        "restoredFrom": saved.get("restoredPoint").cloned().unwrap_or(Value::Null),
    })])
}

/// A point as the caller sees it: the machine state it keeps (sealed secrets included) stays in the machine's file.
fn shown(mut point: Value) -> Value {
    if let Some(map) = point.as_object_mut() {
        map.shift_remove("state");
    }
    point
}

pub fn create(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Label", "ShutdownIfRunning", "Confirm", "WhatIf"])?;
    let label = args.get("Label").and_then(Value::as_str);
    if let Some(l) = label.filter(|l| l.chars().count() > 60) {
        return Err(format!("Cannot validate argument on parameter 'Label'. The character length of the {} argument is too long. Shorten the character length of the argument so it is fewer than or equal to \"60\" characters, and then try the command again.", l.chars().count()));
    }
    let root = paths::default_root()?;
    let (m, mut saved) = load(&root, args.get("Name").and_then(Value::as_str).unwrap_or_default())?;
    not_disposable(&saved, "keep restore points")?;
    if flag(args, "WhatIf") {
        return Ok(Vec::new());
    }
    let restart = stop_for_disk(&root, &m, flag(args, "ShutdownIfRunning"), "create a restore point", ctx)?;
    let point = new_core(&m, &mut saved, label, ctx);
    if restart {
        start_again(&root, &m, ctx);
    }
    Ok(vec![shown(point?)])
}

pub fn restore(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Id", "SaveCurrent", "ShutdownIfRunning", "Confirm", "WhatIf"])?;
    let root = paths::default_root()?;
    let name = args.get("Name").and_then(Value::as_str).unwrap_or_default();
    let id = id_arg(args)?;
    let (m, mut saved) = load(&root, name)?;
    not_disposable(&saved, "go back to a restore point")?;
    if flag(args, "WhatIf") {
        return Ok(Vec::new());
    }
    let restart = stop_for_disk(&root, &m, flag(args, "ShutdownIfRunning"), "go back to a restore point", ctx)?;
    let result = (|| {
        if flag(args, "SaveCurrent") {
            new_core(&m, &mut saved, Some("Before going back"), ctx)?;
        }
        restore_core(&m, &mut saved, &id, ctx)
    })();
    if restart {
        start_again(&root, &m, ctx);
    }
    Ok(vec![shown(result?)])
}

pub fn remove(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Id", "ShutdownIfRunning", "Confirm", "WhatIf"])?;
    let root = paths::default_root()?;
    let name = args.get("Name").and_then(Value::as_str).unwrap_or_default();
    let id = id_arg(args)?;
    let (m, mut saved) = load(&root, name)?;
    not_disposable(&saved, "change its restore points")?;
    if flag(args, "WhatIf") {
        return Ok(Vec::new());
    }
    let point_file = point_path(&saved, &id)?;
    let restart = if point_file.exists() && !children(&saved, &point_file).is_empty() {
        stop_for_disk(&root, &m, flag(args, "ShutdownIfRunning"), "delete this restore point", ctx)?
    } else {
        false
    };
    let result = remove_core(&m, &mut saved, &id, ctx);
    if restart {
        start_again(&root, &m, ctx);
    }
    result.map(|_| Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_ids_are_checked() {
        assert!(valid_id("20261118-101500-a1b2"));
        assert!(!valid_id("20261118-101500-A1B2"));
        assert!(!valid_id("2026111-101500-a1b2"));
        assert!(!valid_id("..\\x"));
        assert_eq!(new_id().len(), 20);
        assert!(valid_id(&new_id()));
    }
}

#[cfg(test)]
mod rules {
    use super::*;

    #[test]
    fn a_disposable_machine_gets_no_restore_points() {
        assert!(not_disposable(&json!({ "disposable": { "createdAt": "x" } }), "have restore points").is_err());
        assert!(not_disposable(&json!({ "name": "a" }), "have restore points").is_ok());
        let p = shown(json!({ "id": "p1", "label": null, "createdAt": "x", "state": { "sunshine": "sealed" } }));
        assert!(p.get("state").is_none(), "a point's kept state never leaves the machine's file");
        assert_eq!(p["id"], json!("p1"));
    }
}

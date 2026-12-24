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
    paths::program_data_gpuvm().join("agents")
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
    let vms = if pattern == "*" { machines::listed(&root) } else { machines::vms(&root) };
    let mut out: Vec<Value> = vms.iter().filter(|v| like(&v.m.name, pattern)).filter_map(info).collect();
    out.extend(machines::locked(&root).into_iter().filter(|m| like(&m.name, pattern)).map(locked_info));
    Ok(out)
}

// A locked machine: its name, its icon and that it is locked; nothing else is readable.
pub(super) fn locked_info(m: crate::core::vault::outside::Meta) -> Value {
    json!({ "Name": m.name, "State": "Locked", "Locked": true, "Icon": m.icon })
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
    let mut off = |m: &mut machine::Machine| {
        let _ = if delete_disk { machine::power_off_to_delete(m) } else { machine::power_off(m) };
    };
    remove_machine_with(root, name, delete_disk, ctx, &mut off, &mut unregister_agent)
}

fn remove_machine_with(root: &Path, name: &str, delete_disk: bool, ctx: &mut Ctx, off: &mut dyn FnMut(&mut machine::Machine), unregister: &mut dyn FnMut(&str, &mut Ctx)) -> Result<(), String> {
    let dir = root.join(name);
    let Ok(mut m) = machine::load(root, name) else {
        if delete_disk && paths::valid_name(name) && dir.join("disk.vhdx").exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        return Ok(());
    };
    off(&mut m);
    if delete_disk {
        machine::delete(&m)?;
        super::connect::forget_viewer_sandbox(&m);
    } else {
        super::connect::forget_viewer_sandbox(&m);
        // The record goes whatever the agent's registration does: that one is swept later.
        std::fs::remove_file(dir.join("hcs-machine.json")).map_err(|e| format!("{}: {e}", dir.display()))?;
        if let Some(id) = &m.vm_id {
            unregister(id, ctx);
        }
    }
    Ok(())
}

fn whatif(args: &Args) -> bool {
    args.get("WhatIf").is_some_and(js::truthy)
}

// A machine without its state is one whose creation was cut short (the PC lost power): it can only go whole, and only
// once nobody is making it. Holding its name keeps a new creation out meanwhile.
fn removable(root: &Path, name: &str, delete_disk: bool) -> Result<Option<state::Creation>, String> {
    if delete_disk && !root.join(name).join("gpuvm.json").exists() {
        return state::Creation::begin(root, name).map(Some);
    }
    state::load(root, name).map(|_| None)
}

pub fn remove(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "DeleteDisk", "Confirm", "WhatIf"])?;
    let name = name_arg(args, "Name")?;
    let root = paths::default_root()?;
    if !paths::valid_name(name) || machine::load(&root, name).is_err() {
        return Err(crate::fault::not_found(name));
    }
    let delete_disk = args.get("DeleteDisk").is_some_and(js::truthy);
    let _creation = removable(&root, name, delete_disk)?;
    if whatif(args) {
        return Ok(Vec::new());
    }
    remove_machine(&root, name, delete_disk, ctx)?;
    Ok(Vec::new())
}

fn rename_iso_use(name: &str, new_name: &str) -> Result<(), String> {
    rename_iso_use_in(&paths::data_root().join("isos.json"), name, new_name)
}

fn rename_iso_use_in(path: &Path, name: &str, new_name: &str) -> Result<(), String> {
    let Ok(mut library) = js::read(path) else { return Ok(()) };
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
    if changed { state::write(path, &library) } else { Ok(()) }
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
    let m = machine::load(&root, name).map_err(|_| crate::fault::not_found(name))?;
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

pub(super) struct Listed {
    pub name: String,
    pub power: &'static str,
    pub state: Option<Value>,
}

// What the disposable sweep asks of this PC, so its rules can be tested without HCS.
pub(super) trait Disposables {
    fn hcs(&self) -> Result<(), String>;
    fn machines(&self) -> Vec<Listed>;
    // The drive's name when it is running out of space.
    fn low_on_space(&self) -> Option<String>;
    fn shut_down(&self, name: &str);
    fn remove(&mut self, name: &str, ctx: &mut Ctx) -> Result<(), String>;
    fn orphans(&self) -> Vec<PathBuf>;
    fn remove_orphan(&mut self, dir: &Path) -> Result<(), String>;
}

struct Live(PathBuf);

impl Disposables for Live {
    fn hcs(&self) -> Result<(), String> {
        crate::hcs::ops::enumerate().map(|_| ()).map_err(|e| e.to_string())
    }
    fn machines(&self) -> Vec<Listed> {
        machines::vms(&self.0).into_iter().map(|v| Listed {
            power: if !v.running { "Off" } else if v.paused { "Paused" } else { "Running" },
            name: v.m.name,
            state: v.state,
        }).collect()
    }
    fn low_on_space(&self) -> Option<String> {
        (sys::drive_free_gb(&self.0) < MARGIN_GB).then(|| sys::drive_of(&self.0))
    }
    fn shut_down(&self, name: &str) {
        if let Err(e) = broker::agent(name, "sys.power", json!({ "action": "shutdown" }), 15) {
            crate::core::power::log(name, &format!("didn't take the shutdown ({e})"));
        }
    }
    fn remove(&mut self, name: &str, ctx: &mut Ctx) -> Result<(), String> {
        remove_machine(&self.0, name, true, ctx)
    }
    fn orphans(&self) -> Vec<PathBuf> {
        machines::orphan_disposables(&self.0, &machines::vms(&self.0))
    }
    fn remove_orphan(&mut self, dir: &Path) -> Result<(), String> {
        for vhdx in disks_under(dir) {
            disk::detach(&vhdx);
        }
        std::fs::remove_dir_all(dir).map_err(|e| format!("Couldn't delete {}: {e}", dir.display()))?;
        Ok(())
    }
}

pub fn remove_disposables(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Confirm", "WhatIf"])?;
    sweep(args, ctx, &mut Live(paths::default_root()?))
}

pub(super) fn sweep(args: &Args, ctx: &mut Ctx, pc: &mut dyn Disposables) -> Result<Vec<Value>, String> {
    let dry = whatif(args);
    let named = args.get("Name").and_then(Value::as_str);
    // A machine HCS can't be asked about looks turned off: nothing is deleted until it answers.
    if let Err(e) = pc.hcs() {
        if let Some(name) = named {
            return Err(format!("The Host Compute Service didn't answer ({e}); '{name}' isn't deleted now."));
        }
        ctx.warning(&format!("The Host Compute Service didn't answer ({e}); no disposable machine is deleted now."));
        return Ok(Vec::new());
    }
    let listed = pc.machines();
    if let Some(name) = named {
        if !paths::valid_name(name) {
            return Err(format!("Cannot validate argument on parameter 'Name'. The argument \"{name}\" does not match the \"^[\\w-]{{1,40}}$\" pattern. Supply an argument that matches \"^[\\w-]{{1,40}}$\" and try the command again."));
        }
        let m = listed.iter().find(|m| m.name.eq_ignore_ascii_case(name)).ok_or_else(|| crate::fault::not_called(name))?;
        if !m.state.as_ref().is_some_and(|s| s["disposable"].is_object()) {
            return Err(format!("'{name}' isn't a disposable machine; it isn't deleted this way."));
        }
        if m.power != "Off" {
            return Err(format!("'{name}' is {}: turn it off first.", m.power.to_lowercase()));
        }
        if dry {
            return Ok(Vec::new());
        }
        ctx.progress(&format!("Deleting the disposable machine '{name}'"));
        pc.remove(&m.name, ctx)?;
        return Ok(vec![json!(name)]);
    }
    // A dry run asks before every step of the sweep, so nothing happens and nothing is listed.
    if dry {
        return Ok(Vec::new());
    }
    if let Some(drive) = pc.low_on_space() {
        for m in listed.iter().filter(|m| m.power == "Running" && m.state.as_ref().is_some_and(|s| s["disposable"].is_object())) {
            ctx.warning(&format!("{drive} is running out of space: the disposable machine '{}' shuts down and is deleted.", m.name));
            pc.shut_down(&m.name);
        }
    }
    let mut removed = Vec::new();
    for m in &listed {
        let Some(s) = m.state.as_ref() else { continue };
        if !machines::disposable_done(s, m.power) {
            continue;
        }
        ctx.progress(&format!("Deleting the disposable machine '{}'", m.name));
        match pc.remove(&m.name, ctx) {
            Ok(()) => removed.push(json!(m.name)),
            Err(e) => ctx.warning(&format!("Couldn't delete the disposable machine '{}': {e}", m.name)),
        }
    }
    for dir in pc.orphans() {
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        ctx.progress(&format!("Deleting what was left of the disposable machine '{name}'"));
        match pc.remove_orphan(&dir) {
            Ok(()) => removed.push(json!(name)),
            Err(e) => ctx.warning(&e),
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

    #[derive(Default)]
    struct Fake {
        down: bool,
        machines: Vec<(&'static str, &'static str, Option<Value>)>,
        low: bool,
        shut: std::cell::RefCell<Vec<String>>,
        removed: Vec<String>,
        orphans: Vec<PathBuf>,
    }

    impl Disposables for Fake {
        fn hcs(&self) -> Result<(), String> {
            if self.down { Err("0x80070005".into()) } else { Ok(()) }
        }
        fn machines(&self) -> Vec<Listed> {
            self.machines.iter().map(|(n, p, s)| Listed { name: n.to_string(), power: p, state: s.clone() }).collect()
        }
        fn low_on_space(&self) -> Option<String> {
            self.low.then(|| "C:".to_string())
        }
        fn shut_down(&self, name: &str) {
            self.shut.borrow_mut().push(name.into());
        }
        fn remove(&mut self, name: &str, _: &mut Ctx) -> Result<(), String> {
            self.removed.push(name.into());
            Ok(())
        }
        fn orphans(&self) -> Vec<PathBuf> {
            self.orphans.clone()
        }
        fn remove_orphan(&mut self, dir: &Path) -> Result<(), String> {
            self.removed.push(dir.file_name().unwrap().to_string_lossy().into_owned());
            Ok(())
        }
    }

    fn used() -> Option<Value> {
        Some(json!({ "disposable": { "createdAt": "2026-11-01T10:00:00Z", "startedAt": "2026-11-01T10:01:00Z" } }))
    }

    fn run(pc: &mut Fake, args: Value) -> (Result<Vec<Value>, String>, String) {
        let mut out = Vec::new();
        let id = json!(1);
        let r = sweep(args.as_object().unwrap(), &mut Ctx::new(&id, &mut out), pc);
        (r, String::from_utf8(out).unwrap())
    }

    #[test]
    fn the_sweep_deletes_nothing_while_hcs_doesnt_answer() {
        let mut pc = Fake { down: true, machines: vec![("d1", "Off", used())], ..Default::default() };
        let (r, events) = run(&mut pc, json!({}));
        assert_eq!(r.unwrap(), Vec::<Value>::new());
        assert!(events.contains("didn't answer") && pc.removed.is_empty());
        let (r, _) = run(&mut pc, json!({ "Name": "d1" }));
        assert!(r.unwrap_err().contains("isn't deleted now"), "a named machine isn't reported as done");
        assert!(pc.removed.is_empty());
    }

    #[test]
    fn a_named_disposable_is_deleted_at_once_and_nothing_else_is() {
        let fresh = Some(json!({ "disposable": { "createdAt": "2999-01-01T00:00:00Z" } }));
        let mut pc = Fake { machines: vec![("d1", "Off", fresh), ("keep", "Off", Some(json!({}))), ("on", "Running", used())], ..Default::default() };
        assert_eq!(run(&mut pc, json!({ "Name": "D1" })).0.unwrap(), vec![json!("D1")], "even one just made, in any case");
        assert_eq!(pc.removed, vec!["d1"]);
        assert!(run(&mut pc, json!({ "Name": "keep" })).0.unwrap_err().contains("isn't a disposable machine"));
        assert!(run(&mut pc, json!({ "Name": "on" })).0.unwrap_err().contains("is running: turn it off first"));
        assert!(run(&mut pc, json!({ "Name": "ghost" })).0.unwrap_err().contains("no machine called 'ghost'"));
        assert!(run(&mut pc, json!({ "Name": "..\\x" })).0.unwrap_err().contains("Cannot validate"));
        assert!(run(&mut pc, json!({ "Name": "d1", "WhatIf": true })).0.unwrap().is_empty());
        assert_eq!(pc.removed, vec!["d1"]);
    }

    #[test]
    fn the_sweep_takes_used_disposables_and_leftovers_and_shuts_down_on_low_space() {
        let mut pc = Fake {
            machines: vec![("used", "Off", used()), ("on", "Running", used()), ("mine", "Off", Some(json!({}))), ("bare", "Off", None)],
            orphans: vec![PathBuf::from(r"C:\GpuVM\gone")],
            low: true,
            ..Default::default()
        };
        assert_eq!(run(&mut pc, json!({ "WhatIf": true })).0.unwrap(), Vec::<Value>::new());
        assert!(pc.removed.is_empty() && pc.shut.borrow().is_empty(), "a dry run does nothing");
        let (r, events) = run(&mut pc, json!({}));
        assert_eq!(r.unwrap(), vec![json!("used"), json!("gone")]);
        assert_eq!(*pc.shut.borrow(), vec!["on".to_string()]);
        assert!(events.contains("running out of space"));
    }

    fn temp_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("gpuvm-life-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn removing_a_machine_but_keeping_its_disk_forgets_it_even_when_the_agent_registration_stays() {
        let root = temp_root("keep");
        let dir = root.join("m1");
        std::fs::create_dir_all(&dir).unwrap();
        let m = machine::Machine { name: "m1".into(), dir: dir.clone(), memory_mb: 4096, cpus: 2, mac: "00-15-5D-01-02-03".into(), gpu: None, services: Vec::new(),
            isolated: true, ip: None, endpoint: None, vm_id: Some("C4DB4891-B8BD-52A3-8E0F-C1831F1A6050".into()), system: None, disks: Vec::new(), repair_off: false };
        m.save().unwrap();
        std::fs::write(dir.join("disk.vhdx"), b"disk").unwrap();
        let (mut offs, mut asked) = (0, Vec::new());
        let id = json!(1);
        let mut out = Vec::new();
        let r = remove_machine_with(&root, "m1", false, &mut Ctx::new(&id, &mut out), &mut |_| offs += 1, &mut |vm, ctx| {
            asked.push(vm.to_string());
            ctx.warning("GpuVM's service couldn't remove the agent registration now");
        });
        assert!(r.is_ok());
        assert_eq!((offs, asked), (1, vec!["C4DB4891-B8BD-52A3-8E0F-C1831F1A6050".to_string()]));
        assert!(machine::load(&root, "m1").is_err(), "the machine is gone");
        assert!(dir.join("disk.vhdx").exists(), "its disk stays");
        assert!(remove_machine_with(&root, "m1", false, &mut Ctx::new(&id, &mut out), &mut |_| panic!("nothing to turn off"), &mut |_, _| panic!()).is_ok());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_renamed_machine_keeps_its_isos_and_new_names_are_checked_first() {
        let root = temp_root("isos");
        let list = root.join("isos.json");
        state::write(&list, &json!({ "isos": [
            { "path": r"D:\w10.iso", "usedBy": ["old", "other"] },
            { "path": r"D:\w11.iso", "usedBy": ["OLD", "new"] },
            { "path": r"D:\x.iso", "usedBy": ["other"] },
        ] })).unwrap();
        rename_iso_use_in(&list, "old", "new").unwrap();
        let isos = js::read(&list).unwrap();
        assert_eq!(isos["isos"][0]["usedBy"], json!(["new", "other"]));
        assert_eq!(isos["isos"][1]["usedBy"], json!(["new"]), "no name twice");
        assert_eq!(isos["isos"][2]["usedBy"], json!(["other"]));
        assert!(rename_iso_use_in(&root.join("none.json"), "a", "b").is_ok(), "no list, nothing to do");
        std::fs::remove_dir_all(&root).unwrap();

        let id = json!(1);
        let mut out = Vec::new();
        let args = json!({ "Name": "old", "NewName": "a b" });
        assert!(rename(args.as_object().unwrap(), &mut Ctx::new(&id, &mut out)).unwrap_err().contains("NewName"));
        let args = json!({ "Name": "old", "NewName": "" });
        assert!(rename(args.as_object().unwrap(), &mut Ctx::new(&id, &mut out)).unwrap_err().contains("empty string"));
    }

    #[test]
    fn a_half_made_machine_goes_with_its_disk_once_nobody_is_making_it() {
        let root = temp_root("half-made");
        std::fs::create_dir_all(root.join("m1")).unwrap();
        let making = state::Creation::begin(&root, "m1").unwrap();
        assert_eq!(removable(&root, "m1", true).err().unwrap(), "The machine 'm1' is still being created.");
        drop(making);
        assert!(removable(&root, "m1", true).unwrap().is_some());
        assert!(removable(&root, "m1", false).is_err(), "without its state its disk can't be used again");
        state::save(&root, "m1", &json!({ "name": "m1" })).unwrap();
        assert!(removable(&root, "m1", true).unwrap().is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn like_takes_wildcards_in_any_case() {
        assert!(like("Juegos-2", "*"));
        assert!(like("Juegos-2", "juegos*"));
        assert!(like("Juegos-2", "j?egos-2"));
        assert!(!like("Juegos-2", "juegos"));
    }
}

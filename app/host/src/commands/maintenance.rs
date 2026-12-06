// Work on one machine's Windows and its record: cleaning Windows up, copying this PC's GPU driver into it, making a
// machine again around a kept disk and rebuilding a lost gpuvm.json.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::driver::{self, FileSet};
use super::inside::{self, load_state, load_vm, name_arg, ps_string};
use super::power::{self, power_state};
use super::transfer::{install_agent, machine_from_disk, now, TOOL_VERSION};
use super::{lifecycle, machines, settings};
use crate::core::{guest, json as js, paths, profile, secure, state, sys, time};
use crate::hcs::{disk, machine, safe};
use crate::worker::{only, pattern_error, Args, Ctx};

const CLEANUP_APPLY: &str = include_str!("../../../../guest/run/cleanup-apply.ps1");
const LEVELS: [&str; 4] = ["none", "privacy", "apps", "minimal"];

fn flag(args: &Args, key: &str) -> bool {
    args.get(key).is_some_and(js::truthy)
}

fn listed(name: &str, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    lifecycle::list(&Map::from_iter([("Name".to_string(), json!(name))]), ctx)
}

// Invoke-WithMountedWindows: the disk attached without a drive letter, its Windows volume handed to `work`.
fn with_windows<T>(vhd: &Path, read_only: bool, work: impl FnOnce(&Path) -> Result<T, String>) -> Result<T, String> {
    let attached = disk::attach(vhd, read_only)?;
    let vol = attached.windows_volume(Duration::from_secs(15)).ok_or_else(|| format!("The Windows partition wasn't found in {}.", vhd.display()))?;
    let root = PathBuf::from(&vol);
    if !safe::is_dir(&root, Path::new(r"Windows\System32")) {
        return Err(format!("The partition in {} doesn't contain Windows.", vhd.display()));
    }
    work(&root)
}

const HOST_STORE: &str = r"Windows\System32\HostDriverStore\FileRepository";
const HOST_STORE_STAGING: &str = r"Windows\System32\HostDriverStore\FileRepository.gpuvm-new";

// Copy-GpuDriverToWindows: DriverStore folders go to HostDriverStore (where GPU-P looks for them), staged first so a
// copy that fails halfway leaves the driver the machine had. The guest's volume is written by handle only (any local
// user can reach it while it is attached, and the guest set its ACLs): a link on the way stops the copy, and links
// inside the old store are deleted as links.
pub(super) fn copy_driver(set: &FileSet, win: &Path) -> Result<(usize, usize), String> {
    let (store, staging) = (Path::new(HOST_STORE), Path::new(HOST_STORE_STAGING));
    let loose: Vec<(PathBuf, PathBuf)> = set.files.iter().filter(|f| Path::new(f).is_file() && f.len() > 3).map(|f| (PathBuf::from(f), PathBuf::from(&f[3..]))).collect();
    safe::remove_tree(win, staging)?;
    safe::make_folder(win, staging, None)?;
    for folder in &set.folders {
        let src = Path::new(folder);
        if src.is_dir() {
            safe::copy_tree(src, win, &staging.join(src.file_name().unwrap_or_default()), &mut |_| {})?;
        }
    }
    safe::remove_tree(win, store)?;
    safe::rename(win, staging, store)?;
    let mut copied = 0;
    for (src, target) in &loose {
        safe::copy_file(src, win, target)?;
        copied += 1;
    }
    Ok((set.folders.len(), copied))
}

pub fn set_cleanup(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Level"])?;
    let name = name_arg(args, "Name")?;
    let level = name_arg(args, "Level")?;
    if !LEVELS.iter().any(|l| l.eq_ignore_ascii_case(level)) {
        return Err(format!("Cannot validate argument on parameter 'Level'. The argument \"{level}\" does not belong to the set \"{}\" specified by the ValidateSet attribute. Supply an argument that is in the set and then try the command again.", LEVELS.join(",")));
    }
    let root = paths::default_root()?;
    let saved = load_state(&root, name)?;
    if !js::truthy(&saved["guest"]) {
        return Err("Save the VM's Windows password so GpuVM can clean up Windows.".into());
    }
    if power_state(&load_vm(&root, name)?) == "Off" {
        inside::start(&root, name, ctx)?;
    }
    inside::wait_ready(&root, name, ctx, 1800, "Waiting for Windows")?;
    ctx.progress("Cleaning up Windows");
    let path = paths::repo_root().join("guest").join("cleanup.ps1");
    let code = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let results = guest::run(name, CLEANUP_APPLY, &[json!(code.trim_start_matches('\u{feff}')), json!(level)], 585)?;
    let failed: Vec<&Value> = results.iter().filter(|r| !js::truthy(&r["ok"])).collect();
    for item in &failed {
        ctx.warning(&format!("Couldn't apply {}: {}", ps_string(&item["name"]), ps_string(&item["detail"])));
    }
    let mut saved = load_state(&root, name)?;
    saved["config"]["guest"]["cleanup"] = json!(level);
    state::save(&root, name, &saved)?;
    ctx.progress(if failed.is_empty() { "Cleanup applied" } else { "Cleanup applied with warnings" });
    Ok(vec![json!({ "name": name, "cleanup": level, "failed": failed.iter().map(|f| f["name"].clone()).collect::<Vec<_>>() })])
}

pub fn sync_driver(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "ShutdownIfRunning", "Confirm", "WhatIf"])?;
    let name = name_arg(args, "Name")?;
    let root = paths::default_root()?;
    let saved = load_state(&root, name)?;
    if flag(args, "WhatIf") {
        return Ok(Vec::new());
    }
    let m = load_vm(&root, name)?;
    let matching = ps_string(&saved["config"]["gpu"]["match"]);
    let gpu = sys::host_gpu(&matching);
    let restart = power_state(&m) == "Running" && flag(args, "ShutdownIfRunning");
    super::agent_setup::holding(&root, name, restart, || {
        if restart {
            ctx.progress("Shutting down");
            power::transition(&m, false, ctx, |_| power::stop_machine(&root, name, false))?;
        }
        let synced = (|| {
            if power_state(&m) != "Off" {
                return Err(format!("Turn off the VM '{name}' before syncing the driver."));
            }
            let Some(g) = &gpu else { return Err(format!("The GPU '{matching}' wasn't found on the host.")) };
            ctx.progress(&format!("Reading the files of driver {} for {}", g.driver_version, g.name));
            let set = driver::file_set(&g.pnp_id, &g.driver_version)?;
            // The driver brings NVIDIA's nvapi64.dll: DLSS's proxy goes back over it, keeping the new one beside it.
            let proxy = if crate::core::games::dlss(&crate::core::games::of(&saved)) { Some(crate::core::games::nvapi_proxy()?) } else { None };
            let (folders, files) = with_windows(&m.disk(), false, |win| {
                let copied = copy_driver(&set, win)?;
                if let Some(p) = &proxy {
                    crate::hcs::offline::place_nvapi(win, Some(p))?;
                }
                Ok(copied)
            })?;
            // Read again: the hold on a disposable machine is in its file now.
            let mut saved = load_state(&root, name)?;
            if proxy.is_some() {
                crate::core::games::record_proxy(&mut saved, proxy.as_deref());
            }
            ctx.progress(&format!("Driver copied: {folders} DriverStore folders and {files} files"));
            saved["gpu"] = json!({ "name": g.name, "pnpDeviceId": g.pnp_id, "driverVersion": g.driver_version, "syncedAt": now() });
            state::save(&root, name, &saved)
        })();
        if restart {
            ctx.progress("Starting");
            power::transition(&m, true, ctx, |ctx| power::start_machine(&root, name, ctx))?;
        }
        synced
    })?;
    listed(name, ctx)
}

pub fn restore(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Confirm", "WhatIf"])?;
    let name = name_arg(args, "Name")?;
    if !paths::valid_name(name) {
        return Err(pattern_error("Name", name, r"^[\w-]{1,40}$"));
    }
    let root = paths::default_root()?;
    if machine::load(&root, name).is_ok() {
        return Err(format!("There's already a VM called '{name}'."));
    }
    let vm_dir = root.join(name);
    let state_path = vm_dir.join("gpuvm.json");
    if !state_path.exists() {
        return Err(format!("There's no GpuVM disk called '{name}' in {}.", root.display()));
    }
    let mut saved = js::read(&state_path)?;
    let disk_path = vm_dir.join("disk.vhdx");
    // Disks kept by GpuVM before 1.2 are where Hyper-V had them: the machine's disk is always disk.vhdx now.
    let older = vm_dir.join("Virtual Hard Disks").join(format!("{name}.vhdx"));
    let found = if !disk_path.exists() && older.exists() { older.clone() } else { disk_path.clone() };
    if !found.exists() {
        return Err(format!("The disk {} is missing.", found.display()));
    }
    if let Some(user) = machines::vms(&root).iter().find(|v| v.disk_paths().iter().any(|p| p.to_string_lossy().eq_ignore_ascii_case(&found.to_string_lossy()))) {
        return Err(format!("The VM '{}' already uses the disk.", user.m.name));
    }
    if flag(args, "WhatIf") {
        return Ok(Vec::new());
    }
    let config = saved["config"].clone();
    ctx.progress(&format!("Registering the VM '{name}' with its disk"));
    if found == older {
        std::fs::rename(&older, &disk_path).map_err(|e| format!("{}: {e}", older.display()))?;
    }
    machine_from_disk(&root, name, &config, machine::DiskSource::InPlace, crate::core::gpu_share::shared(&saved))?;
    let made = (|| {
        saved["agentChannel"] = install_agent(&root, name, ctx)?;
        saved["backend"] = json!("hcs");
        settings::apply(&root, name, &config, ctx)
    })();
    if let Err(e) = made {
        // The disk stays; only the machine made around it goes.
        let _ = std::fs::remove_file(vm_dir.join("hcs-machine.json"));
        return Err(e);
    }
    saved["name"] = json!(name);
    saved["vmDir"] = json!(vm_dir);
    saved["vhdPath"] = json!(disk_path);
    saved["statePath"] = json!(state_path);
    saved["restoredAt"] = json!(now());
    state::write(&state_path, &saved)?;
    ctx.progress(&format!("VM '{name}' is ready. If the GPU driver changed, it updates on its own when you open it."));
    listed(name, ctx)
}

// The guest's own Sunshine login, while its first start hasn't erased it yet.
fn guest_streaming(win: &Path) -> Result<Option<Value>, String> {
    // Read by handle with a size limit: the guest's own disk could hold a link to this PC's files, or a huge file.
    let read = safe::read_json(win, Path::new(r"GpuVM\streaming\streaming-config.json"), 1 << 20);
    match read {
        Ok(v) => Ok(v.filter(Value::is_object)),
        Err(e) if e.contains("link") => Err(e),
        Err(_) => Ok(None),
    }
}

pub fn repair(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Profile", "Override", "Confirm", "WhatIf"])?;
    let name = name_arg(args, "Name")?;
    let root = paths::default_root()?;
    let m = load_vm(&root, name)?;
    if state::load(&root, name).is_ok() {
        ctx.progress(&format!("The VM '{name}' already has its state; there's nothing to repair."));
        return Ok(Vec::new());
    }
    if power_state(&m) != "Off" {
        return Err(format!("Turn off the VM '{name}' before repairing it."));
    }
    let profile_name = args.get("Profile").map(ps_string).filter(|p| !p.is_empty()).unwrap_or_else(|| "balanced".into());
    let mut config = profile::resolve(&profile_name, args.get("Override").filter(|o| o.is_object()))?;
    let vhd = m.disk();
    let (size, _) = disk::size_of(&vhd)?;
    let kind = if disk::parent_of(&vhd)?.is_some() { "Differencing" } else { "Dynamic" };
    config["vm"]["disk"] = json!({ "sizeGB": crate::core::round(crate::core::gb(size), 0) as i64, "type": kind });
    let guest = with_windows(&vhd, true, guest_streaming)?;
    let streaming = match &guest {
        Some(g) => json!({ "provider": g["provider"], "user": g["user"], "password": secure::protect(&ps_string(&g["password"]))?, "pairedClient": null }),
        None => {
            let s = &config["streaming"];
            if js::truthy(s) && !ps_string(&s["provider"]).eq_ignore_ascii_case("none") {
                ctx.warning("The guest already started and erased its Sunshine credentials; connect can't pair until they're restored.");
            }
            Value::Null
        }
    };
    let gpu = sys::host_gpu(&ps_string(&config["gpu"]["match"]));
    // The machine's own folder: the module wrote the file one level up, where no machine reads it.
    let vm_dir = root.join(name);
    let state_path = vm_dir.join("gpuvm.json");
    let created = std::fs::metadata(&vm_dir).and_then(|md| md.created()).map(time::local_iso).unwrap_or_else(|_| now());
    let rebuilt = json!({
        "name": name,
        "backend": config["backend"],
        "profile": config["name"],
        "config": config,
        "vmDir": vm_dir,
        "vhdPath": vhd,
        "gpu": { "name": gpu.as_ref().map(|g| g.name.clone()), "pnpDeviceId": gpu.as_ref().map(|g| g.pnp_id.clone()), "driverVersion": gpu.as_ref().map(|g| g.driver_version.clone()), "syncedAt": null },
        "edition": null,
        "streaming": streaming,
        "createdAt": created,
        "repairedAt": now(),
        "toolVersion": TOOL_VERSION,
        "statePath": state_path,
    });
    if flag(args, "WhatIf") {
        return Ok(Vec::new());
    }
    state::write(&state_path, &rebuilt)?;
    let version = gpu.map(|g| g.driver_version).unwrap_or_default();
    ctx.progress(&format!("State rebuilt. Assuming the host's driver {version}; if in doubt, run sync-driver."));
    listed(name, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_on_the_machine_disk_are_never_followed() {
        let dir = std::env::temp_dir().join(format!("gpuvm-nolink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let win = dir.join("win");
        let outside = dir.join("outside");
        std::fs::create_dir_all(win.join(r"Windows\System32")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let junction = |link: &Path| assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(&outside).output().unwrap().status.success());
        std::fs::write(outside.join("host.dll"), b"host").unwrap();
        // A link inside the old store is deleted as a link when the store is replaced.
        std::fs::create_dir_all(win.join(r"Windows\System32\HostDriverStore\FileRepository")).unwrap();
        junction(&win.join(r"Windows\System32\HostDriverStore\FileRepository\planted"));
        let set = FileSet { folders: vec![], files: vec![] };
        copy_driver(&set, &win).unwrap();
        assert!(outside.join("host.dll").exists() && !win.join(r"Windows\System32\HostDriverStore\FileRepository\planted").exists());
        std::fs::remove_dir_all(win.join(r"Windows\System32\HostDriverStore")).unwrap();
        junction(&win.join(r"Windows\System32\HostDriverStore"));
        assert!(copy_driver(&set, &win).unwrap_err().contains("is a link"));
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1, "nothing written behind the link");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_driver_is_staged_then_swapped_in() {
        let dir = std::env::temp_dir().join(format!("gpuvm-driver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let win = dir.join("win");
        let store = win.join(r"Windows\System32\HostDriverStore\FileRepository");
        std::fs::create_dir_all(store.join("old.inf_x")).unwrap();
        let source = dir.join("nv.inf_amd64_1");
        std::fs::create_dir_all(source.join("sub")).unwrap();
        std::fs::write(source.join("sub").join("a.dll"), "a").unwrap();
        let set = FileSet { folders: vec![source.to_string_lossy().into_owned()], files: vec![] };
        assert_eq!(copy_driver(&set, &win).unwrap(), (1, 0));
        assert!(store.join(r"nv.inf_amd64_1\sub\a.dll").is_file());
        assert!(!store.join("old.inf_x").exists());
        assert!(!win.join(r"Windows\System32\HostDriverStore\FileRepository.gpuvm-new").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

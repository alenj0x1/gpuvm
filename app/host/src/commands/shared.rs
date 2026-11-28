// Shared disks: deleting one, and moving it between machines; a running machine prepares it inside (its drive
// letter, Steam's library) or closes it before it leaves.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::inside;
use super::machines;
use super::power::power_state;
use crate::core::volume::{self, Part};
use crate::core::{acl, gb, json as js, paths, round, state, time};
use crate::hcs::{disk, machine};
use crate::worker::{only, pattern_error, Args, Ctx};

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

// NTFS labels allow 32 characters.
fn label(name: &str) -> String {
    name.chars().take(32).collect()
}

pub fn create(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "SizeGB", "Purpose", "Confirm", "WhatIf"])?;
    let name = args.get("Name").and_then(Value::as_str).unwrap_or_default();
    if !paths::valid_name(name) {
        return Err(pattern_error("Name", name, r"^[\w-]{1,40}$"));
    }
    let size_gb = match args.get("SizeGB") {
        None | Some(Value::Null) => 256,
        Some(v) => v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(-1),
    };
    if !(8..=65536).contains(&size_gb) {
        return Err(format!("Cannot validate argument on parameter 'SizeGB'. The {size_gb} argument is {} than the {} allowed range of {}. Supply an argument that is {} than or equal to {} and then try the command again.",
            if size_gb < 8 { "less" } else { "greater" }, if size_gb < 8 { "minimum" } else { "maximum" }, if size_gb < 8 { 8 } else { 65536 },
            if size_gb < 8 { "greater" } else { "less" }, if size_gb < 8 { 8 } else { 65536 }));
    }
    let purpose = args.get("Purpose").and_then(Value::as_str).unwrap_or("games");
    let purpose = match ["games", "general"].iter().find(|p| p.eq_ignore_ascii_case(purpose)) {
        Some(p) => *p,
        None => return Err(format!("Cannot validate argument on parameter 'Purpose'. The argument \"{purpose}\" does not belong to the set \"games,general\" specified by the ValidateSet attribute. Supply an argument that is in the set and then try the command again.")),
    };
    let root = paths::default_root()?;
    let dir = root.join(".shared");
    let path = dir.join(format!("{name}.vhdx"));
    if path.exists() {
        return Err(format!("There's already a shared disk called '{name}'."));
    }
    if args.get("WhatIf").is_some_and(js::truthy) {
        return Ok(Vec::new());
    }
    acl::init_root(&root)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    acl::protect_shared(&dir)?;
    let meta = path.with_extension("json");
    let made = (|| {
        ctx.progress(&format!("Creating the disk '{name}' of {size_gb} GB"));
        disk::create_dynamic(&path, (size_gb as u64) << 30)?;
        let attached = disk::attach(&path, false)?;
        let starts = volume::partition_gpt(attached.number, [Part { kind: volume::GPT_MSR, bytes: Some(16 << 20) }, Part { kind: volume::GPT_BASIC, bytes: None }])?;
        let vol = volume::volume_at(attached.number, starts[1], Duration::from_secs(30))?;
        volume::format(&vol, "NTFS", &label(name))?;
        drop(attached);
        state::write(&meta, &json!({ "purpose": purpose, "createdAt": time::local_iso(std::time::SystemTime::now()) }))
    })();
    if let Err(e) = made {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&meta);
        return Err(e);
    }
    ctx.progress(&format!("Disk '{name}' is ready"));
    Ok(super::machines::shared_disks(&Args::new(), ctx)?.into_iter().filter(|d| d["name"] == json!(name)).collect())
}

// Assert-ImportableFolder: never a whole drive, GpuVM's or Windows' folders, nor a folder that holds them.
fn importable(source: &str, root: &Path) -> Result<(), String> {
    // "C:" alone would resolve to the current folder on C:; it names the whole drive here.
    let whole_drive = |s: &str| s.trim_end_matches('\\').chars().count() <= 3;
    if whole_drive(source) {
        return Err("A whole drive can't be imported; choose a folder.".into());
    }
    let source = &full(source).trim_end_matches('\\').to_string();
    if whole_drive(source) {
        return Err("A whole drive can't be imported; choose a folder.".into());
    }
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let inside: Vec<String> = [Some(root.to_string_lossy().into_owned()), Some(paths::data_root().to_string_lossy().into_owned()), env("SystemRoot")].into_iter().flatten().collect();
    let user_parent = env("USERPROFILE").and_then(|u| Path::new(&u).parent().map(|p| p.to_string_lossy().into_owned()));
    let mut not_above = inside.clone();
    not_above.extend([env("ProgramFiles"), env("ProgramFiles(x86)"), env("ProgramData"), user_parent].into_iter().flatten());
    let lower = |s: &str| format!("{}\\", s.to_lowercase());
    for protected in not_above {
        let p = full(&protected).trim_end_matches('\\').to_string();
        let above = lower(&p).starts_with(&lower(source));
        let within = inside.iter().any(|i| i.eq_ignore_ascii_case(&p)) && lower(source).starts_with(&lower(&p));
        if above || within {
            return Err(format!("{source} can't be imported: it contains or is inside {p}."));
        }
    }
    Ok(())
}

fn full(p: &str) -> String {
    paths::full(p)
}

// The bytes of the files under a folder, links skipped (robocopy /XJ doesn't copy them either).
fn folder_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries.flatten().map(|e| {
        let p = e.path();
        if volume::is_link(&p) {
            0
        } else if p.is_dir() {
            folder_bytes(&p)
        } else {
            std::fs::symlink_metadata(&p).map(|m| m.len()).unwrap_or(0)
        }
    }).sum()
}

// Fails closed: a folder that can't be listed (a guest can deny access) or any link stops the copy.
fn no_link_below(root: &Path, dir: &Path) -> Result<(), String> {
    let rel = |p: &Path| p.to_string_lossy()[root.to_string_lossy().len()..].to_string();
    let entries = std::fs::read_dir(dir).map_err(|_| format!("Couldn't check {} on the disk; nothing is copied into it.", rel(dir)))?;
    for e in entries {
        let e = e.map_err(|_| format!("Couldn't check {} on the disk; nothing is copied into it.", rel(dir)))?;
        let p = e.path();
        if volume::is_link(&p) {
            return Err(format!("The disk has a link at {}; nothing is copied into it.", rel(&p)));
        }
        if p.is_dir() {
            no_link_below(root, &p)?;
        }
    }
    Ok(())
}

fn copy_into(name: &str, source: &Path, folder: &str, total: u64, disk_path: &Path, ctx: &mut Ctx) -> Result<(), String> {
    let attached = disk::attach(disk_path, false)?;
    // Its volume appears a moment after attaching (right after a machine let go of the disk, a few seconds).
    let no_data = || format!("The disk '{name}' has no data partition.");
    let (start, _, _) = volume::largest_basic(attached.number).map_err(|_| no_data())?;
    let vol = volume::volume_at(attached.number, start, Duration::from_secs(30)).map_err(|_| no_data())?;
    let mount = volume::FolderMount::new(&vol)?;
    let free = mount.free_bytes();
    if total + (1 << 30) > free {
        return Err(format!("It doesn't fit: the folder takes {} GB and the disk has {} GB free.", gb(total).ceil(), gb(free).floor()));
    }
    let target = mount.path.join(folder);
    let mut cur = mount.path.clone();
    for part in Path::new(folder).components() {
        cur.push(part);
        if volume::is_link(&cur) {
            return Err(format!("The VM's disk has a link at {}; nothing is written through it so nothing lands outside the VM.", cur.display()));
        }
        if !cur.exists() {
            break;
        }
    }
    if target.exists() {
        no_link_below(&mount.path, &target)?;
    }
    ctx.progress(&format!("Copying to {folder}"));
    let log = std::env::temp_dir().join(format!("gpuvm-import-{}.log", crate::win::random_hex()));
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    use std::os::windows::process::CommandExt;
    let mut robocopy = std::process::Command::new(Path::new(&system).join(r"System32\robocopy.exe"))
        .raw_arg(format!("\"{}\" \"{}\" /E /XJ /COPY:DAT /DCOPY:DAT /R:1 /W:1 /MT:8 /NP /NFL /NDL \"/LOG:{}\"", source.display(), target.display(), log.display()))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn()
        .map_err(|e| format!("Couldn't start robocopy: {e}"))?;
    let code = loop {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut done = None;
        while Instant::now() < deadline {
            if let Some(s) = robocopy.try_wait().map_err(|e| e.to_string())? {
                done = Some(s);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if let Some(s) = done {
            break s.code().unwrap_or(16);
        }
        let copied = free.saturating_sub(mount.free_bytes());
        if total > 0 {
            ctx.progress(&format!("Copying {} %", (100 * copied / total).min(99)));
        }
    };
    if code >= 8 {
        let text = std::fs::read(&log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let tail = lines[lines.len().saturating_sub(5)..].join(" ");
        return Err(format!("Some files weren't copied (robocopy {code}). {tail}"));
    }
    let _ = std::fs::remove_file(&log);
    ctx.progress(&format!("Copied: {} GB in {folder}", (round(gb(total), 1))));
    Ok(())
}

pub fn import(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Path"])?;
    let root = paths::default_root()?;
    let disk = read(&root, args)?;
    let path = args.get("Path").and_then(Value::as_str).filter(|p| !p.is_empty()).ok_or("Cannot bind argument to parameter 'Path' because it is an empty string.")?;
    let mut source = full(path).trim_end_matches('\\').to_string();
    if !Path::new(&source).is_dir() {
        return Err(format!("The folder {source} doesn't exist."));
    }
    importable(&source, &root)?;
    let mut attached = attachment(&root, &disk.path);
    if let Some(m) = &attached {
        if power_state(m) != "Off" {
            return Err(format!("Disconnect the disk '{}' from '{}' or turn it off before importing.", disk.name, m.name));
        }
    }
    let mut folder = Path::new(&source).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    if folder.is_empty() || folder.contains([':', '\\']) {
        folder = "Importado".into();
    }
    if Path::new(&source).join("steamapps").is_dir() {
        source = format!("{source}\\steamapps");
        folder = r"SteamLibrary\steamapps".into();
    }
    ctx.progress("Measuring the folder");
    let total = folder_bytes(Path::new(&source));
    if let Some(m) = attached.as_mut() {
        machine::detach_disk(m, &disk.path)?;
    }
    let copied = copy_into(&disk.name, Path::new(&source), &folder, total, &disk.path, ctx);
    if let Some(m) = attached.as_mut() {
        if let Err(e) = machine::attach_disk(m, &disk.path) {
            return Err(copied.err().unwrap_or(e));
        }
    }
    copied?;
    Ok(vec![json!({ "name": disk.name, "folder": folder, "copiedGB": (round(gb(total), 1)) })])
}

pub fn remove(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Confirm", "WhatIf"])?;
    let root = paths::default_root()?;
    let disk = read(&root, args)?;
    if let Some(m) = attachment(&root, &disk.path) {
        return Err(format!("The disk '{}' is connected to '{}'; disconnect it first.", disk.name, m.name));
    }
    if args.get("WhatIf").is_some_and(js::truthy) {
        return Ok(Vec::new());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_fit_ntfs() {
        assert_eq!(label("juegos"), "juegos");
        assert_eq!(label(&"a".repeat(40)).len(), 32);
    }

    #[test]
    fn refuses_to_import_gpuvm_windows_or_anything_that_contains_them() {
        let root = Path::new(r"C:\GpuVM");
        let users = std::env::var("USERPROFILE").map(|u| Path::new(&u).parent().unwrap().to_string_lossy().into_owned()).unwrap();
        for bad in [r"C:\".to_string(), r"C:\GpuVM\win10".into(), std::env::var("SystemRoot").unwrap(), users] {
            assert!(importable(bad.trim_end_matches('\\'), root).is_err(), "{bad}");
        }
        assert!(importable(r"D:\Juegos\SteamLibrary", root).is_ok());
        assert!(importable(&format!(r"{}\Steam", std::env::var("ProgramFiles(x86)").unwrap()), root).is_ok());
    }

    #[test]
    fn stops_an_import_at_any_link_below_the_target_however_deep() {
        let dir = std::env::temp_dir().join(format!("gpuvm-shared-links-{}", std::process::id()));
        let deep = dir.join(r"shared\SteamLibrary\steamapps\common\Foo");
        std::fs::create_dir_all(&deep).unwrap();
        let root = dir.join("shared");
        assert!(no_link_below(&root, &root.join("SteamLibrary")).is_ok());
        let outside = dir.join("host-startup");
        std::fs::create_dir_all(&outside).unwrap();
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(deep.join("bin")).arg(&outside).output().map(|o| o.status.success()).unwrap_or(false);
        assert!(made);
        assert!(no_link_below(&root, &root.join("SteamLibrary")).unwrap_err().starts_with("The disk has a link at"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

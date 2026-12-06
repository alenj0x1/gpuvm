// Moving a machine between PCs as one .gpuvm file: exporting (its disk with points and template merged in, without its
// agent's secret) and importing (checked against the fingerprint in the file, made a new machine with its own agent).

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::points;
use super::power::{self, power_state};
use crate::core::{acl, gb, json as js, paths, profile, round, safefile, secure, state, sys, time, zip};
use crate::hcs::{cli, disk, machine, ops, safe};
use crate::worker::{only, pattern_error, Args, Ctx};

const FORMAT: i64 = 1;
const EXTENSION: &str = ".gpuvm";
const MARGIN_GB: f64 = 20.0;
const NOT_A_MACHINE: &str = "The file isn't a GpuVM machine.";
pub const TOOL_VERSION: &str = "1.5.1";

fn str_arg<'a>(args: &'a Args, key: &str) -> Result<&'a str, String> {
    args.get(key).and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or_else(|| format!("Cannot bind argument to parameter '{key}' because it is an empty string."))
}

fn flag(args: &Args, key: &str) -> bool {
    args.get(key).is_some_and(js::truthy)
}

fn full_path(p: &str) -> String {
    paths::full(p)
}

pub(super) fn now() -> String {
    time::local_iso(std::time::SystemTime::now())
}

// A guest-or-file value checked against a pattern made of these character classes (PowerShell's -match, where $ also
// accepts one final line feed).
fn fits(v: &Value, min: usize, max: usize, ok: impl Fn(char) -> bool) -> Option<String> {
    let s = v.as_str()?;
    let body = s.strip_suffix('\n').unwrap_or(s);
    let n = body.chars().count();
    ((min..=max).contains(&n) && body.chars().all(ok)).then(|| s.to_string())
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn integer(v: &Value) -> Option<i64> {
    v.as_i64().filter(|_| v.is_i64() || v.is_u64())
}

struct Manifest {
    format: i64,
    name: Option<String>,
    exported_at: Option<String>,
    tool_version: Option<String>,
    edition: Option<String>,
    profile: Option<String>,
    user: Option<String>,
    installed_apps: Vec<String>,
    pending_apps: Vec<String>,
    cleanup: Option<String>,
    driver_version: Option<String>,
    disk_size_bytes: Option<i64>,
    disk_bytes: i64,
    disk_sha256: String,
}

fn ids(v: &Value) -> Vec<String> {
    let items: Vec<Value> = match v {
        Value::Array(a) => a.clone(),
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    };
    items.iter().filter_map(|i| fits(i, 1, 64, |c| word(c) || c == '.' || c == '-')).take(200).collect()
}

// Read-TransferManifest: from a file of unknown origin, each value checked and only known fields kept.
fn read_manifest(text: &str) -> Result<Manifest, String> {
    if text.encode_utf16().count() > 64 * 1024 {
        return Err(NOT_A_MACHINE.into());
    }
    let m: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| NOT_A_MACHINE)?;
    if !m.is_object() || m["kind"].as_str().map(|k| k.to_lowercase()) != Some("gpuvm-machine".into()) {
        return Err(NOT_A_MACHINE.into());
    }
    let format = integer(&m["format"]).ok_or(NOT_A_MACHINE)?;
    if format > FORMAT {
        return Err("The machine was exported with a newer GpuVM. Update GpuVM to import it.".into());
    }
    let d = &m["disk"];
    let sha = d["sha256"].as_str().unwrap_or_default();
    let bytes = integer(&d["bytes"]);
    let sha_ok = sha.strip_suffix('\n').unwrap_or(sha).len() == 64 && sha.trim_end_matches('\n').bytes().all(|b| b.is_ascii_hexdigit());
    if !d.is_object() || !sha_ok || bytes.is_none_or(|b| b <= 0) {
        return Err("The file is incomplete: its disk or its fingerprint is missing.".into());
    }
    Ok(Manifest {
        format,
        name: fits(&m["name"], 1, 40, |c| word(c) || c == '-'),
        exported_at: fits(&m["exportedAt"], 10, 40, |c| c.is_ascii_digit() || "-T:.+Z".contains(c)),
        tool_version: fits(&m["toolVersion"], 1, 20, |c| word(c) || c == '.' || c == '-'),
        edition: fits(&m["edition"], 1, 60, |c| word(c) || " .()-".contains(c)),
        profile: fits(&m["profile"], 1, 40, |c| word(c) || c == '-'),
        user: fits(&m["user"], 1, 20, |c| word(c) || c == '.' || c == '-'),
        installed_apps: ids(&m["installedApps"]),
        pending_apps: ids(&m["pendingApps"]),
        cleanup: fits(&m["cleanup"], 1, 20, |c| word(c) || c == '-'),
        driver_version: fits(&m["driverVersion"], 1, 30, |c| c.is_ascii_digit() || c == '.'),
        disk_size_bytes: integer(&m["diskSizeBytes"]),
        disk_bytes: bytes.unwrap(),
        disk_sha256: sha.to_string(),
    })
}

struct Archive {
    file: File,
    manifest: Manifest,
    disk: zip::Entry,
    length: u64,
}

fn open_archive(path: &str) -> Result<Archive, String> {
    let mut file = safefile::open_read(&full_path(path))?;
    let length = file.metadata().map(|m| m.len()).unwrap_or(0);
    let list = zip::entries(&mut file, 4096).map_err(|_| NOT_A_MACHINE)?;
    let find = |n: &str| list.iter().find(|e| e.name == n).cloned();
    let (Some(manifest_entry), Some(disk)) = (find("manifest.json"), find("disk.vhdx")) else { return Err(NOT_A_MACHINE.into()) };
    let mut text = Vec::new();
    zip::open(&mut file, &manifest_entry)?.take(1 << 20).read_to_end(&mut text).map_err(|_| NOT_A_MACHINE)?;
    let manifest = read_manifest(&String::from_utf8_lossy(&text))?;
    if disk.size != manifest.disk_bytes as u64 {
        return Err("The file is damaged: the disk isn't the size it says.".into());
    }
    Ok(Archive { file, manifest, disk, length })
}

// Get-FreeGpuVMName: the name, or name-2, name-3... that no machine or folder has.
pub(super) fn free_name(root: &Path, base: &str) -> Result<String, String> {
    let taken = |n: &str| machine::load(root, n).is_ok() || root.join(n).exists();
    for i in 1..100 {
        let candidate = if i == 1 {
            base.to_string()
        } else {
            let suffix = format!("-{i}");
            let keep = base.chars().count().min(40 - suffix.len());
            format!("{}{suffix}", base.chars().take(keep).collect::<String>())
        };
        if !taken(&candidate) {
            return Ok(candidate);
        }
    }
    Err(format!("There's no free name for '{base}'."))
}

pub fn import_info(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Path"])?;
    let path = str_arg(args, "Path")?;
    let a = open_archive(path)?;
    let root = paths::default_root()?;
    let m = &a.manifest;
    Ok(vec![json!({
        "path": full_path(path),
        "name": m.name,
        "freeName": free_name(&root, m.name.as_deref().unwrap_or("importada"))?,
        "edition": m.edition,
        "user": m.user,
        "installedApps": m.installed_apps,
        "exportedAt": m.exported_at,
        "diskGB": (round(gb(m.disk_bytes as u64), 1)),
        "fileGB": (round(gb(a.length), 1)),
        "freeGB": (sys::drive_free_gb(&root)),
    })])
}

// Copy-StreamWithHash's progress: "<label> N %" at most once a second.
fn progress<'a, 'c>(ctx: &'a mut Ctx<'c>, label: &'a str, length: u64) -> impl FnMut(u64) + use<'a, 'c> {
    let mut last = Instant::now();
    move |done| {
        if last.elapsed() >= Duration::from_secs(1) {
            let percent = if length > 0 { (done * 100 / length).min(99) } else { 0 };
            ctx.progress(&format!("{label} {percent} %"));
            last = Instant::now();
        }
    }
}

// Assert-GpuVMExportPath: written as administrator, never into Windows, program folders, ProgramData or GpuVM's own,
// nor through a link.
fn export_path(full: &str, root: &Path) -> Result<String, String> {
    let b = full.as_bytes();
    if !(b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\') {
        return Err("Choose a folder on a drive of this PC.".into());
    }
    let protected: Vec<String> = [paths::windows_dir(), paths::program_files(), paths::program_files_x86(), paths::program_data(), root.to_path_buf()]
        .into_iter()
        .map(|d| full_path(&d.to_string_lossy()).trim_end_matches('\\').to_string())
        .collect();
    for dir in protected {
        if full.to_lowercase().starts_with(&format!("{}\\", dir.to_lowercase())) {
            return Err(format!("It can't be saved in {dir}. Choose another folder, such as Documents."));
        }
    }
    let mut cur = Path::new(full).parent();
    while let Some(dir) = cur {
        let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(format!("{} is a link to another folder; choose another one.", dir.display()));
        }
        cur = dir.parent();
    }
    Ok(full.to_string())
}

// Remove-GuestAgentSecret: on a copy of a machine's disk, the agent's secret, id, staging and logs go. Walked by
// handle: a link the guest left there is deleted as a link, never followed.
pub(super) fn remove_agent_secret(volume: &Path) -> Result<(), String> {
    let dir = Path::new(r"ProgramData\GpuVM\Agent");
    let Some(items) = safe::list(volume, dir)? else { return Ok(()) };
    for (name, kind) in items {
        let lower = name.to_lowercase();
        if !(["secret", "vmid", "staging"].contains(&lower.as_str()) || lower.ends_with(".log")) {
            continue;
        }
        let path = dir.join(&name);
        match kind {
            safe::Entry::Link => safe::delete_link(volume, &path),
            safe::Entry::Folder => safe::remove_tree(volume, &path),
            safe::Entry::File => safe::delete_file(volume, &path),
        }
        .map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(())
}

/// Where Windows Setup keeps the answer file it ran with; GpuVM's holds the Windows password in plain text.
const ANSWER_FILES: [&str; 4] = [r"Windows\Panther\unattend.xml", r"Windows\Panther\Unattend\unattend.xml", r"Windows\Panther\Unattend\autounattend.xml", r"Windows\System32\Sysprep\unattend.xml"];

/// What a copy of a machine's disk (a template, an export, a template's copy) must not carry: the agent's secret
/// and the answer file with the Windows password, if the guest's own setup didn't delete it yet.
pub(super) fn clean_copy(volume: &Path) -> Result<(), String> {
    remove_agent_secret(volume)?;
    for f in ANSWER_FILES {
        safe::delete_file(volume, Path::new(f))?;
    }
    Ok(())
}

// New-TransferManifest: what the file says about the machine, never a password or a pairing.
fn new_manifest(s: &Value, size: u64) -> Value {
    json!({
        "format": FORMAT,
        "kind": "gpuvm-machine",
        "name": s["name"],
        "exportedAt": now(),
        "toolVersion": TOOL_VERSION,
        "edition": s["edition"],
        "profile": s["profile"],
        "user": if js::truthy(&s["guest"]) { s["guest"]["user"].clone() } else { Value::Null },
        "installedApps": s["installedApps"].as_array().cloned().unwrap_or_default(),
        "pendingApps": s["pendingApps"].as_array().cloned().unwrap_or_default(),
        "cleanup": if js::truthy(&s["config"]) && js::truthy(&s["config"]["guest"]) { s["config"]["guest"]["cleanup"].clone() } else { Value::Null },
        "driverVersion": if js::truthy(&s["gpu"]) { s["gpu"]["driverVersion"].clone() } else { Value::Null },
        "diskSizeBytes": size,
        "disk": null,
    })
}

pub(super) fn chain_bytes(path: &Path, depth: usize) -> u64 {
    let mut total = 0;
    let mut cur = Some(path.to_path_buf());
    for _ in 0..depth {
        let Some(p) = cur else { break };
        let Ok((_, file)) = disk::size_of(&p) else { break };
        total += file;
        cur = disk::parent_of(&p).ok().flatten();
    }
    total
}

fn export_core(args: &Args, ctx: &mut Ctx, name: &str, target: &str, file: &mut File, staging: &Path, root: &Path, saved: &Value) -> Result<(Value, u64, u64), String> {
    let m = machine::load(root, name).map_err(|_| format!("GpuVM was unable to find a virtual machine with name \"{name}\"."))?;
    let restart = points::stop_for_disk(root, &m, flag(args, "ShutdownIfRunning"), "export it", ctx)?;
    let temp = staging.join("disk.vhdx");
    ctx.progress("Copying the machine's disk");
    let copied = disk::flatten(&m.disk(), &temp);
    if restart {
        points::start_again(root, &m, ctx);
    }
    copied?;
    {
        let attached = disk::attach(&temp, false)?;
        let volume = attached.windows_volume(Duration::from_secs(15)).ok_or_else(|| format!("The Windows partition wasn't found in {}.", temp.display()))?;
        clean_copy(Path::new(&volume))?;
    }
    let before = std::fs::metadata(&temp).map(|m| m.len()).unwrap_or(0);
    ctx.progress("Giving back the space Windows no longer uses");
    disk::compact(&temp)?;
    let length = std::fs::metadata(&temp).map(|m| m.len()).unwrap_or(0);
    let freed = before.saturating_sub(length);
    let (size, _) = disk::size_of(&temp)?;
    let mut manifest = new_manifest(saved, size);
    let method = if args.get("Compression").and_then(Value::as_str).is_some_and(|c| c.eq_ignore_ascii_case("Fastest")) { zip::Method::Deflate } else { zip::Method::Store };
    let mut w = zip::Writer::new(&mut *file);
    let mut source = File::open(&temp).map_err(|e| format!("{}: {e}", temp.display()))?;
    let (bytes, sha) = {
        let mut step = progress(ctx, "Exportando", length);
        w.add("disk.vhdx", method, &mut source, u64::MAX, &mut step)?
    };
    drop(source);
    manifest["disk"] = json!({ "bytes": bytes, "sha256": sha });
    let text = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?.replace('\n', "\r\n");
    w.add("manifest.json", zip::Method::Deflate, &mut text.as_bytes(), u64::MAX, &mut |_| {})?;
    w.finish()?;
    file.flush().map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    let _ = target;
    Ok((manifest, freed, file.metadata().map(|m| m.len()).unwrap_or(0)))
}

fn exportable(saved: &Value) -> Result<(), String> {
    if saved["disposable"].is_object() {
        return Err("A disposable machine can't be exported. Keep it first to do that.".into());
    }
    Ok(())
}

pub fn export(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Path", "ShutdownIfRunning", "Compression", "Confirm", "WhatIf"])?;
    let name = args.get("Name").and_then(Value::as_str).unwrap_or_default();
    if !paths::valid_name(name) {
        return Err(pattern_error("Name", name, r"^[\w-]{1,40}$"));
    }
    let path = str_arg(args, "Path")?;
    if let Some(c) = args.get("Compression").and_then(Value::as_str) {
        if !["NoCompression", "Fastest"].iter().any(|v| v.eq_ignore_ascii_case(c)) {
            return Err(format!("Cannot validate argument on parameter 'Compression'. The argument \"{c}\" does not belong to the set \"NoCompression,Fastest\" specified by the ValidateSet attribute. Supply an argument that is in the set and then try the command again."));
        }
    }
    let root = paths::default_root()?;
    machine::load(&root, name).map_err(|_| format!("GpuVM was unable to find a virtual machine with name \"{name}\"."))?;
    let saved = state::load(&root, name)?;
    exportable(&saved)?;
    let mut target = full_path(path);
    if !Path::new(&target).extension().is_some_and(|e| format!(".{}", e.to_string_lossy()).eq_ignore_ascii_case(EXTENSION)) {
        target.push_str(EXTENSION);
    }
    let dir = Path::new(&target).parent().map(Path::to_path_buf).unwrap_or_default();
    if !dir.is_dir() {
        return Err(format!("The folder {} doesn't exist.", dir.display()));
    }
    let target = export_path(&target, &root)?;
    let m = machine::load(&root, name).map_err(|_| format!("The machine '{name}' has no disk."))?;
    let chain = chain_bytes(&m.disk(), 32);
    let chain_gb = (gb(chain)).ceil() + 5.0;
    let same_drive = sys::drive_of(&root) == sys::drive_of(Path::new(&target));
    for (at, need) in [(root.clone(), if same_drive { 2.0 * chain_gb } else { chain_gb }), (PathBuf::from(&target), chain_gb)] {
        if same_drive && at == Path::new(&target) {
            continue;
        }
        let free = sys::drive_free_gb(&at);
        if need > free {
            return Err(format!("There's no room on {} to export: up to {need} GB are needed and {free} GB are free.", sys::drive_of(&at)));
        }
    }
    if flag(args, "WhatIf") {
        return Ok(Vec::new());
    }
    let mut file = safefile::create_new(&target)?;
    acl::init_root(&root)?;
    let staging = root.join(".staging").join(format!("export-{}", crate::win::random_hex()));
    std::fs::create_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let watch = Instant::now();
    let outcome = export_core(args, ctx, name, &target, &mut file, &staging, &root, &saved);
    if outcome.is_err() {
        safefile::discard(&file);
    }
    drop(file);
    let _ = std::fs::remove_dir_all(&staging);
    let (manifest, freed, size) = outcome?;
    ctx.progress(&format!("Machine exported ({} GB)", (round(gb(size), 1))));
    Ok(vec![json!({
        "name": name,
        "path": target,
        "sizeGB": (round(gb(size), 2)),
        "diskGB": (round(gb(manifest["disk"]["bytes"].as_u64().unwrap_or(0)), 2)),
        "freedGB": (round(gb(freed), 2)),
        "sha256": manifest["disk"]["sha256"],
        "seconds": (round(watch.elapsed().as_secs_f64(), 0)),
    })])
}

// Get-AgentPackage: the agent this GpuVM ships, and its version.
pub fn agent_package() -> Result<(PathBuf, Option<String>), String> {
    let root = paths::repo_root().join("guest").join("agent");
    let dist = root.join("dist");
    let exe = dist.join("gpuvm-agent.exe");
    if !root.join("install.ps1").exists() || !exe.exists() {
        return Err(format!("The guest agent isn't in this GpuVM build ({}; a developer's copy builds it with guest\\agent\\build.ps1).", dist.display()));
    }
    let version = std::fs::read_to_string(dist.join("VERSION")).ok().map(|v| v.trim().to_string());
    Ok((exe, version))
}

// Install-HcsAgent: the agent goes in offline, with its own secret.
pub fn install_agent(root: &Path, name: &str, ctx: &mut Ctx) -> Result<Value, String> {
    let (exe, version) = agent_package()?;
    ctx.progress("Installing GpuVM's agent (how GpuVM reaches Windows in the machine)");
    let mut m = machine::load(root, name)?;
    let vm_id = machine::install_agent(&mut m, &exe)?;
    Ok(json!({ "vmId": vm_id, "version": version, "installedAt": now(), "offline": true }))
}

pub fn gpu_choice(config: &Value) -> &'static str {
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

// New-HcsMachineFromDisk -Own: the machine is made around a disk file that moves into its folder.
pub fn machine_from_disk(root: &Path, name: &str, config: &Value, source: machine::DiskSource, gpu_shared: bool) -> Result<PathBuf, String> {
    let memory = (config["vm"]["memoryGB"].as_f64().unwrap_or(0.0) as u64) * 1024;
    let cpus = config["vm"]["cpu"]["count"].as_u64().unwrap_or(0) as u32;
    let gpu = if gpu_shared { cli::gpu_choice(gpu_choice(config), &ops::partitionable_gpus())? } else { Some(cli::NO_GPU.to_string()) };
    machine::create_from(root, name, source, memory, cpus, gpu, Vec::new())?;
    Ok(root.join(name))
}

#[allow(clippy::too_many_arguments)]
fn import_core(args: &Args, ctx: &mut Ctx, a: &mut Archive, root: &Path, vm_name: &str, config: &Value, staging: &Path, gpu: bool) -> Result<(), String> {
    let disk_bytes = a.manifest.disk_bytes as u64;
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let (bytes, sha) = {
        let mut sha = zip::Sha256::new();
        let mut reader = zip::open(&mut a.file, &a.disk)?;
        let mut buf = vec![0u8; 4 << 20];
        let mut done = 0u64;
        let mut step = progress(ctx, "Importando", disk_bytes);
        loop {
            let n = reader.read(&mut buf).map_err(|_| "The file's disk doesn't match its fingerprint: the file is damaged or was changed. It isn't imported.")?;
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > disk_bytes {
                return Err("The file holds more data than it says; it isn't imported.".into());
            }
            sha.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            step(done);
        }
        (done, sha.hex())
    };
    drop(out);
    if bytes != disk_bytes || !sha.eq_ignore_ascii_case(&a.manifest.disk_sha256) {
        return Err("The file's disk doesn't match its fingerprint: the file is damaged or was changed. It isn't imported.".into());
    }
    ctx.progress("Disk fingerprint checked");
    if disk::parent_of(staging).map_err(|_| "The file's disk depends on another disk; it isn't imported.")?.is_some() {
        return Err("The file's disk depends on another disk; it isn't imported.".into());
    }
    let web_password = secure::random_password();
    ctx.progress(&format!("Registering the machine '{vm_name}'"));
    let vm_dir = machine_from_disk(root, vm_name, config, machine::DiskSource::Own(staging), gpu)?;
    let agent = install_agent(root, vm_name, ctx)?;
    super::settings::apply(root, vm_name, config, ctx)?;
    let m = &a.manifest;
    let provider = if js::truthy(&config["streaming"]) { config["streaming"]["provider"].clone() } else { json!("sunshine") };
    let cred = args.get("Credential").cloned().unwrap_or(Value::Null);
    let state = json!({
        "name": vm_name,
        "backend": config["backend"],
        "profile": config["name"],
        "config": config,
        "vmDir": vm_dir,
        "vhdPath": vm_dir.join("disk.vhdx"),
        "gpu": { "name": null, "pnpDeviceId": null, "driverVersion": m.driver_version, "syncedAt": null },
        "gpuShared": gpu,
        "createdAt": now(),
        "importedAt": now(),
        "importedFrom": { "name": m.name, "exportedAt": m.exported_at, "toolVersion": m.tool_version },
        "toolVersion": TOOL_VERSION,
        "edition": m.edition,
        "streaming": { "provider": provider, "user": "gpuvm", "password": secure::protect(&web_password)?, "pairedClient": null },
        "pendingIdentityReset": true,
        "pendingRename": true,
        "pendingApps": m.pending_apps,
        "installedApps": m.installed_apps,
        "agentChannel": agent,
        "guest": super::guest_password::record(root, cred["user"].as_str().unwrap_or_default(), cred["password"].as_str().unwrap_or_default())?,
    });
    let _ = a.manifest.format;
    let _ = &a.manifest.profile;
    state::save(root, vm_name, &state)?;
    power::sync_gpu(root, vm_name, &state)
}

fn in_set<'a>(param: &str, value: &'a str, set: &[&'static str]) -> Result<&'static str, String> {
    set.iter().find(|s| s.eq_ignore_ascii_case(value)).copied().ok_or_else(|| {
        format!("Cannot validate argument on parameter '{param}'. The argument \"{value}\" does not belong to the set \"{}\" specified by the ValidateSet attribute. Supply an argument that is in the set and then try the command again.", set.join(","))
    })
}

// -Use agent and -AgentUser: the account the agent signs in with, when the machine is for the agent.
fn agent_use_args(args: &Args) -> Result<Option<&'static str>, String> {
    let user = match args.get("AgentUser").map(super::inside::ps_string) {
        Some(u) if !u.is_empty() => in_set("AgentUser", &u, &["agent", "own"])?,
        _ => "agent",
    };
    match args.get("Use").map(super::inside::ps_string) {
        Some(u) if !u.is_empty() => {
            in_set("Use", &u, &["agent"])?;
            Ok(Some(user))
        }
        _ => Ok(None),
    }
}

// Initialize-GpuVMAgentUse: the machine is for the agent; it gets it now if it runs, or at its next start.
pub fn initialize_agent_use(root: &Path, name: &str, user: &str, ctx: &mut Ctx) {
    let outcome = (|| {
        let mut saved = state::load(root, name)?;
        saved["agent"] = json!({ "pending": true, "signInAs": user });
        saved["use"] = json!("agent");
        state::save(root, name, &saved)?;
        if power_state(&machine::load(root, name)?) == "Running" && js::truthy(&saved["guest"]) {
            super::inside::wait_ready(root, name, ctx, 1800, "Waiting for Windows")?;
        }
        let use_args: Args = Map::from_iter([("Name".to_string(), json!(name)), ("Use".to_string(), json!("agent"))]);
        super::inside::set_use(&use_args, ctx).map(|_| ())
    })();
    if let Err(e) = outcome {
        ctx.warning(&format!("The machine is ready, but GpuVM's agent isn't installed yet: {e}"));
    }
}

pub fn import(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Path", "Name", "Profile", "Override", "Credential", "Start", "Use", "AgentUser", "Gpu", "Confirm", "WhatIf"])?;
    let agent_user = agent_use_args(args)?;
    let asked = match args.get("Gpu") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("Cannot process argument transformation on parameter 'Gpu'.".into()),
    };
    let gpu = super::create::decide_gpu(asked, crate::core::gpu_share::default_for(false, agent_user.is_some()), crate::core::gpu_share::host_block())?;
    let path = str_arg(args, "Path")?;
    if let Some(n) = args.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()) {
        if !paths::valid_name(n) {
            return Err(pattern_error("Name", n, r"^[\w-]{1,40}$"));
        }
    }
    let cred = args.get("Credential").filter(|c| c["user"].is_string() && c["password"].is_string())
        .ok_or("Cannot process argument transformation on parameter 'Credential'. A credential with a user and a password is needed.")?;
    let _ = cred;
    let profile_name = args.get("Profile").and_then(Value::as_str).unwrap_or("balanced");
    let over = args.get("Override").filter(|o| o.is_object());
    let mut a = open_archive(path)?;
    let root = paths::default_root()?;
    let vm_name = match args.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()) {
        Some(n) => {
            if machine::load(&root, n).is_ok() {
                return Err(format!("There's already a VM called '{n}'."));
            }
            if root.join(n).exists() {
                return Err(format!("The folder {} already exists. Choose another name or delete it.", root.join(n).display()));
            }
            n.to_string()
        }
        None => free_name(&root, a.manifest.name.as_deref().unwrap_or("importada"))?,
    };
    let disk_bytes = a.manifest.disk_bytes as u64;
    let size_gb = 64f64.max(gb(disk_bytes.max(a.manifest.disk_size_bytes.unwrap_or(0).max(0) as u64)).ceil());
    let disk_over = json!({ "vm": { "disk": { "type": "Dynamic", "sizeGB": size_gb as i64 } } });
    let check_over = match over { Some(o) => js::merge(o, &disk_over), None => disk_over };
    let mut config = profile::resolve(profile_name, Some(&check_over))?;
    if let Some(c) = &a.manifest.cleanup {
        config["guest"]["cleanup"] = json!(c);
    }
    if let Some(u) = &a.manifest.user {
        config["guest"]["userName"] = json!(u);
    }
    if let Some(map) = config.as_object_mut() {
        map.shift_remove("iso");
    }
    let free = sys::drive_free_gb(&root);
    let need = gb(disk_bytes).ceil() + MARGIN_GB;
    if need > free {
        return Err(format!("There's no room to import: the disk takes {} GB and {free} GB are free.", gb(disk_bytes).ceil()));
    }
    super::hostcheck::assert_passes(profile_name, Some(&check_over))?;
    if flag(args, "WhatIf") {
        return Ok(Vec::new());
    }
    acl::init_root(&root)?;
    let vm_dir = root.join(&vm_name);
    if vm_dir.exists() {
        return Err(format!("The folder {} already exists. Choose another name or delete it.", vm_dir.display()));
    }
    let staging = root.join(format!(".staging-import-{vm_name}.vhdx"));
    let _ = std::fs::remove_file(&staging);
    if let Err(e) = import_core(args, ctx, &mut a, &root, &vm_name, &config, &staging, gpu) {
        ctx.progress("The import failed; cleaning up what was made");
        if let Ok(m) = machine::load(&root, &vm_name) {
            let _ = machine::delete(&m);
        }
        let _ = std::fs::remove_dir_all(&vm_dir);
        let _ = std::fs::remove_file(&staging);
        return Err(e);
    }
    drop(a);
    ctx.progress(&format!("Machine '{vm_name}' imported"));
    if flag(args, "Start") {
        let started = (|| {
            let m = machine::load(&root, &vm_name)?;
            if power_state(&m) == "Off" {
                power::assert_free_memory(gb(m.memory_mb << 20), 0.0)?;
            }
            power::transition(&m, true, ctx, |ctx| power::start_machine(&root, &vm_name, ctx))
        })();
        if let Err(e) = started {
            ctx.warning(&format!("The machine was imported but couldn't turn on: {e}"));
        }
    }
    if let Some(user) = agent_user {
        initialize_agent_use(&root, &vm_name, user, ctx);
    }
    let mut list_args = Map::new();
    list_args.insert("Name".into(), json!(vm_name));
    super::lifecycle::list(&list_args, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_export_and_templates_refuse_a_disposable_machine() {
        let disposable = json!({ "disposable": { "createdAt": "x", "startedAt": null } });
        assert!(exportable(&disposable).unwrap_err().contains("can't be exported"));
        assert!(super::super::template_make::templatable(&disposable).unwrap_err().contains("can't be saved as a template"));
        assert!(exportable(&json!({ "name": "a", "keptAt": "x" })).is_ok());
        assert!(super::super::template_make::templatable(&json!({ "name": "a" })).is_ok());
    }

    fn manifest(extra: &str) -> String {
        format!(r#"{{"format":1,"kind":"gpuvm-machine","name":"win10","exportedAt":"2026-11-28T10:00:00.1234567-05:00","toolVersion":"1.1.0","edition":"Windows 10 Pro","profile":"balanced","user":"gpuvm","installedApps":["7zip","bad app",3],"pendingApps":"vlc","cleanup":"balanced","driverVersion":"32.0.15.6094","diskSizeBytes":137438953472,"disk":{{"bytes":5,"sha256":"{}"}}{extra}}}"#, "a".repeat(64))
    }

    #[test]
    fn a_manifest_keeps_only_checked_values() {
        let m = read_manifest(&manifest("")).unwrap();
        assert_eq!(m.name.as_deref(), Some("win10"));
        assert_eq!(m.installed_apps, ["7zip"]);
        assert_eq!(m.pending_apps, ["vlc"]);
        assert_eq!(m.disk_bytes, 5);
        assert_eq!(m.exported_at.as_deref(), Some("2026-11-28T10:00:00.1234567-05:00"));
        let utc = read_manifest(&manifest("").replace("2026-11-28T10:00:00.1234567-05:00", "2026-11-28T15:00:00Z")).unwrap();
        assert_eq!(utc.exported_at.as_deref(), Some("2026-11-28T15:00:00Z"));
        let odd = read_manifest(&manifest("").replace("2026-11-28T10:00:00.1234567-05:00", "28/11/2026")).unwrap();
        assert!(odd.exported_at.is_none());
        let bad = manifest("").replace("\"user\":\"gpuvm\"", "\"user\":\"a\\\\b\"").replace("\"edition\":\"Windows 10 Pro\"", "\"edition\":\"<script>\"");
        let m = read_manifest(&bad).unwrap();
        assert!(m.user.is_none() && m.edition.is_none());
    }

    #[test]
    fn the_agent_use_is_read_as_the_module_binds_it() {
        let a = |v: Value| agent_use_args(v.as_object().unwrap());
        assert_eq!(a(json!({})).unwrap(), None);
        assert_eq!(a(json!({ "AgentUser": "own" })).unwrap(), None);
        assert_eq!(a(json!({ "Use": "Agent" })).unwrap(), Some("agent"));
        assert_eq!(a(json!({ "Use": "agent", "AgentUser": "OWN" })).unwrap(), Some("own"));
        assert!(a(json!({ "Use": "none" })).unwrap_err().contains("does not belong to the set \"agent\""));
        assert!(a(json!({ "Use": "agent", "AgentUser": "x" })).unwrap_err().contains("\"agent,own\""));
    }

    #[test]
    fn manifests_that_are_not_machines_are_refused() {
        assert_eq!(read_manifest("[]").err().unwrap(), NOT_A_MACHINE);
        assert_eq!(read_manifest("{").err().unwrap(), NOT_A_MACHINE);
        assert_eq!(read_manifest(&manifest("").replace("\"format\":1", "\"format\":2")).err().unwrap(), "The machine was exported with a newer GpuVM. Update GpuVM to import it.");
        assert_eq!(read_manifest(&manifest("").replace("\"bytes\":5", "\"bytes\":0")).err().unwrap(), "The file is incomplete: its disk or its fingerprint is missing.");
        assert_eq!(read_manifest(&manifest(&format!(",\"pad\":\"{}\"", "x".repeat(70000)))).err().unwrap(), NOT_A_MACHINE);
    }

    #[test]
    fn drops_values_that_are_not_what_they_claim() {
        let bad = manifest("").replace("\"name\":\"win10\"", "\"name\":\"..\\\\..\\\\Windows\"").replace("\"user\":\"gpuvm\"", "\"user\":\"a b;c\"")
            .replace("[\"7zip\",\"bad app\",3]", "[\"ok\",\"../x\",{\"a\":1}]");
        let m = read_manifest(&bad).unwrap();
        assert!(m.name.is_none() && m.user.is_none());
        assert_eq!(m.installed_apps, ["ok"]);
    }

    #[test]
    fn a_new_manifest_carries_no_secrets() {
        let state = json!({ "name": "w", "edition": "e", "profile": "balanced", "guest": { "user": "gpuvm", "password": "BLOB" },
            "streaming": { "password": "BLOB2", "pairedClient": "x" }, "config": { "guest": { "cleanup": "none" } }, "gpu": { "driverVersion": "1.2" } });
        let text = new_manifest(&state, 10).to_string();
        assert!(!text.contains("BLOB") && !text.contains("pairedClient") && !text.contains("password"));
        let keys: Vec<String> = new_manifest(&state, 10).as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["format", "kind", "name", "exportedAt", "toolVersion", "edition", "profile", "user", "installedApps", "pendingApps", "cleanup", "driverVersion", "diskSizeBytes", "disk"]);
    }

    #[test]
    fn exports_accept_a_plain_folder_of_the_user() {
        let root = Path::new(r"C:\GpuVM");
        for var in ["ProgramFiles", "ProgramData"] {
            assert!(export_path(&format!(r"{}\x.gpuvm", std::env::var(var).unwrap()), root).is_err(), "{var}");
        }
        let p = std::env::temp_dir().join("x.gpuvm").to_string_lossy().into_owned();
        assert_eq!(export_path(&p, root).unwrap(), p);
    }

    #[test]
    fn exports_never_go_to_system_folders_or_shares() {
        let root = Path::new(r"C:\GpuVM");
        assert_eq!(export_path(r"\\server\share\a.gpuvm", root).unwrap_err(), "Choose a folder on a drive of this PC.");
        let windir = std::env::var("SystemRoot").unwrap();
        assert!(export_path(&format!(r"{windir}\Temp\a.gpuvm"), root).unwrap_err().starts_with("It can't be saved in"));
        assert!(export_path(r"C:\GpuVM\x\a.gpuvm", root).unwrap_err().starts_with(r"It can't be saved in C:\GpuVM"));
    }

    #[test]
    fn the_agent_secret_and_logs_leave_the_copy() {
        let vol = std::env::temp_dir().join(format!("gpuvm-export-secret-{}", std::process::id()));
        let agent = vol.join(r"ProgramData\GpuVM\Agent");
        std::fs::create_dir_all(agent.join("staging")).unwrap();
        for f in ["secret", "vmid", "agent.log", "winget"] {
            std::fs::write(agent.join(f), b"x").unwrap();
        }
        std::fs::write(agent.join(r"staging\part"), b"x").unwrap();
        remove_agent_secret(&vol).unwrap();
        let left: Vec<String> = std::fs::read_dir(&agent).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["winget"]);
        let outside = vol.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(agent.join("staging")).unwrap();
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(agent.join(r"staging\in")).arg(&outside).output().map(|o| o.status.success()).unwrap_or(false);
        assert!(made);
        std::fs::write(outside.join("keep"), b"x").unwrap();
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(agent.join("secret")).arg(&outside).output().map(|o| o.status.success()).unwrap_or(false);
        assert!(made);
        // Links are deleted as links: what they point at stays.
        remove_agent_secret(&vol).unwrap();
        assert!(!agent.join("staging").exists() && std::fs::symlink_metadata(agent.join("secret")).is_err());
        assert!(outside.join("keep").exists());
        // The guest made the agent's folder itself a link: nothing is listed or deleted through it.
        std::fs::remove_dir_all(&agent).unwrap();
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&agent).arg(&outside).output().map(|o| o.status.success()).unwrap_or(false);
        assert!(made);
        std::fs::write(outside.join("secret"), b"host").unwrap();
        assert!(remove_agent_secret(&vol).is_err());
        assert!(outside.join("secret").exists());
        let _ = std::fs::remove_dir_all(&vol);
    }

    #[test]
    fn a_copy_loses_the_answer_file_with_the_windows_password() {
        let vol = std::env::temp_dir().join(format!("gpuvm-answer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vol);
        std::fs::create_dir_all(vol.join(r"Windows\Panther\Unattend")).unwrap();
        std::fs::write(vol.join(r"Windows\Panther\unattend.xml"), b"<Password>").unwrap();
        std::fs::write(vol.join(r"Windows\Panther\Unattend\unattend.xml"), b"<Password>").unwrap();
        std::fs::write(vol.join(r"Windows\Panther\setupact.log"), b"log").unwrap();
        clean_copy(&vol).unwrap();
        assert!(!vol.join(r"Windows\Panther\unattend.xml").exists() && !vol.join(r"Windows\Panther\Unattend\unattend.xml").exists());
        assert!(vol.join(r"Windows\Panther\setupact.log").exists());
        let _ = std::fs::remove_dir_all(&vol);
    }
}

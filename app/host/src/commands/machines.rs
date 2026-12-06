// Read-only commands about the machines: the overview the app polls, the home screen, host limits and the disks.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::core::vault::outside;
use crate::core::{broker, gb, guest, json as js, paths, procs, round, sys, time};
use crate::hcs::{disk, machine};
use crate::worker::{only, Args, Ctx};

const MARGIN_GB: f64 = 20.0;
const DISPOSABLE_RESERVE_GB: f64 = 20.0;

pub struct Vm {
    pub m: machine::Machine,
    pub running: bool,
    pub paused: bool,
    pub state: Option<Value>,
}

impl Vm {
    fn power(&self) -> &'static str {
        if !self.running { "Off" } else if self.paused { "Paused" } else { "Running" }
    }
    fn memory(&self) -> u64 {
        self.m.memory_mb << 20
    }
    fn has_gpu(&self) -> bool {
        self.m.gpu.as_deref() != Some(crate::hcs::cli::NO_GPU)
    }
    fn disposable(&self) -> bool {
        self.state.as_ref().is_some_and(|s| s["disposable"].is_object())
    }
    pub fn disk_paths(&self) -> Vec<PathBuf> {
        std::iter::once(self.m.disk()).chain(self.m.disks.iter().map(|d| d.path.clone())).collect()
    }
}

pub fn vms(root: &Path) -> Vec<Vm> {
    machine::list(root)
        .into_iter()
        .map(|m| {
            let state = machine::running(&m).and_then(|s| s.state().ok().flatten());
            let file = root.join(&m.name).join("gpuvm.json");
            let saved = if file.exists() { js::read(&file).ok() } else { None };
            Vm { running: state.is_some(), paused: state.as_deref() == Some("Paused"), state: saved, m }
        })
        .collect()
}

// The machines the person sees: without the copies a template update is working in.
pub fn listed(root: &Path) -> Vec<Vm> {
    let copies = super::templates::update_copies(root);
    vms(root).into_iter().filter(|v| !copies.iter().any(|c| c.eq_ignore_ascii_case(&v.m.name))).collect()
}

/// Machines whose vault is closed: listed by name and icon only (everything else of them is in the vault).
pub fn locked(root: &Path) -> Vec<outside::Meta> {
    outside::names(root).into_iter().filter(|n| outside::is_locked(root, n)).map(|n| outside::read_meta(root, &n)).map(|m| outside::Meta { shared_disks: Vec::new(), agent: false, ..m }).collect()
}

#[derive(Clone)]
struct DiskUse {
    vm: String,
    drive: String,
    size_gb: f64,
    file_gb: f64,
    growth_gb: f64,
}

static DISKS: Mutex<Option<(Instant, Vec<DiskUse>)>> = Mutex::new(None);

// Every machine disk with what it may still grow; cached 30 s, since each read opens the disk.
fn disk_usage(vms: &[Vm]) -> Vec<DiskUse> {
    let mut cache = DISKS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, disks)) = cache.as_ref() {
        if at.elapsed() < Duration::from_secs(30) {
            return disks.clone();
        }
    }
    let mut out = Vec::new();
    for vm in vms {
        for path in vm.disk_paths() {
            let Ok((size, file)) = disk::size_of(&path) else { continue };
            let (size_gb, file_gb) = (round(gb(size), 1), round(gb(file), 1));
            let growth_gb = if vm.disposable() {
                whole_max0(round(DISPOSABLE_RESERVE_GB - gb(file), 1))
            } else {
                whole_max0(round(gb(size.saturating_sub(file)), 1))
            };
            out.push(DiskUse { vm: vm.m.name.clone(), drive: sys::drive_of(&path), size_gb, file_gb, growth_gb });
        }
    }
    *cache = Some((Instant::now(), out.clone()));
    out
}

fn budget(root: &Path, vm_name: Option<&str>, vms: &[Vm]) -> Value {
    let drive = sys::drive_of(root);
    let free = round(gb(sys::drive_free(root)), 1);
    let all: Vec<DiskUse> = disk_usage(vms).into_iter().filter(|d| d.drive == drive).collect();
    let others: Vec<&DiskUse> = all.iter().filter(|d| Some(d.vm.as_str()) != vm_name).collect();
    let own = vm_name.and_then(|n| all.iter().find(|d| d.vm == n));
    let promised = round(others.iter().map(|d| d.growth_gb).sum(), 1);
    let available = f64::max(0.0, (free - promised - own.map(|d| d.growth_gb).unwrap_or(0.0) - MARGIN_GB).floor());
    let mut grouped: Vec<(String, f64)> = Vec::new();
    for d in &others {
        match grouped.iter_mut().find(|(vm, _)| vm.eq_ignore_ascii_case(&d.vm)) {
            Some((_, total)) => *total += d.growth_gb,
            None => grouped.push((d.vm.clone(), d.growth_gb)),
        }
    }
    json!({
        "drive": drive, "freeGB": free, "promisedGB": promised, "marginGB": MARGIN_GB,
        "availableGB": available,
        "sizeGB": own.map(|d| json!(d.size_gb)).unwrap_or(Value::Null),
        "usedGB": own.map(|d| json!(d.file_gb)).unwrap_or(Value::Null),
        "maxGB": own.map(|d| (d.size_gb + available).floor()).unwrap_or(available),
        "others": grouped.into_iter().map(|(vm, p)| (vm, round(p, 1))).filter(|(_, p)| *p > 0.0)
            .map(|(vm, p)| json!({ "vm": vm, "promisedGB": p })).collect::<Vec<_>>(),
    })
}

// The module's [math]::Max(0, x) picks the integer overload: x ends up rounded to a whole number.
fn whole_max0(x: f64) -> f64 {
    f64::max(0.0, round(x, 0))
}

// The budget for a disk that is about to grow: read again, not from the 30 s cache.
pub fn fresh_budget(root: &Path, disk: &Path, owner: Option<&str>) -> Value {
    *DISKS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    budget(disk, owner, &vms(root))
}

fn fitting_gb(free_gb: f64) -> i64 {
    let fit = (free_gb - 0.3).floor();
    if fit < 4.0 { 0 } else { fit as i64 }
}

pub fn network_isolation(state: &Value) -> bool {
    if state["use"].as_str() == Some("agent") {
        return true;
    }
    state["config"]["vm"]["network"]["isolation"] != json!(false)
}

fn cleanup_of(state: &Value) -> Value {
    let c = &state["config"]["guest"]["cleanup"];
    if js::truthy(c) { c.clone() } else { json!("none") }
}

fn address(vm: &Vm) -> Value {
    if vm.power() != "Running" {
        return Value::Null;
    }
    let Ok(info) = broker::agent(&vm.m.name, "sys.info", json!({}), 10) else { return Value::Null };
    info["ipv4"]
        .as_array()
        .and_then(|ips| {
            ips.iter().filter_map(Value::as_str).find(|ip| {
                let parts: Vec<&str> = ip.split('.').collect();
                parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) && !ip.starts_with("169.254.")
            })
        })
        .map(|ip| json!(ip))
        .unwrap_or(Value::Null)
}

fn admin_prompt(vm: &Vm) -> Value {
    let Ok(reply) = broker::agent(&vm.m.name, "sys.kvp", json!({ "op": "get", "key": "GpuVMAdminPrompt" }), 5) else { return Value::Null };
    let text = reply["value"].as_str().unwrap_or_default();
    if text.is_empty() || text.encode_utf16().count() > 2048 {
        return Value::Null;
    }
    let Ok(field) = serde_json::from_str::<Value>(text) else { return Value::Null };
    if field["open"] != json!(true) {
        return Value::Null;
    }
    let id = match &field["id"] {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    };
    let Some(id) = id.filter(|&i| i > 0 && i <= i32::MAX as i64) else { return Value::Null };
    json!({ "id": id, "app": guest::text(&field["app"], 80), "publisher": guest::text(&field["publisher"], 80), "reading": field["reading"] == json!(true) })
}

// The worker process (vmwp.exe) of each running machine, by the machine's id in its command line.
fn worker_pids() -> HashMap<String, u32> {
    let mut out = HashMap::new();
    for p in procs::list().into_iter().filter(|p| p.name.eq_ignore_ascii_case("vmwp.exe")) {
        let Some(cmd) = procs::command_line(p.pid) else { continue };
        if let Some(id) = find_guid(&cmd) {
            out.insert(id.to_lowercase(), p.pid);
        }
    }
    out
}

fn find_guid(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    (0..(b.len() + 1).saturating_sub(36))
        .find(|&i| b[i..i + 36].iter().enumerate().all(|(j, ch)| if [8, 13, 18, 23].contains(&j) { *ch == b'-' } else { ch.is_ascii_hexdigit() }))
        .map(|i| &s[i..i + 36])
}

struct HostGpus(HashMap<String, Option<sys::Gpu>>);
impl HostGpus {
    fn get(&mut self, matching: &str) -> Option<&sys::Gpu> {
        self.0.entry(matching.to_string()).or_insert_with(|| sys::host_gpu(matching)).as_ref()
    }
}

fn str_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn overview(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &[])?;
    let root = paths::default_root()?;
    let vms = listed(&root);
    let free_gb = gb(sys::memory().free);
    let any_running = vms.iter().any(|v| v.power() == "Running");
    let gpu_by_pid = if any_running { procs::gpu_by_process() } else { HashMap::new() };
    let workers = if any_running { worker_pids() } else { HashMap::new() };
    let mut host_gpus = HostGpus(HashMap::new());
    let gpu_block = crate::core::gpu_share::host_block();
    let gpu_block_kind = crate::core::gpu_share::host_block_kind();
    let shared_passwords = super::guest_password::shared_names(&root, vms.iter().filter_map(|v| v.state.as_ref().map(|s| (v.m.name.as_str(), s))));
    let mut out = Vec::new();
    for vm in &vms {
        let s = vm.state.as_ref();
        let id = vm.m.vm_id.clone().unwrap_or_else(|| "00000000-0000-0000-0000-000000000000".into());
        let worker = workers.get(&id.to_lowercase());
        let host_gpu = s.and_then(|s| s["config"]["gpu"]["match"].as_str().map(str::to_string)).and_then(|m| host_gpus.get(&m).map(|g| g.driver_version.clone()));
        let mem_gb = gb(vm.memory());
        let off = vm.power() == "Off";
        let field = |k: &str| s.map(|s| s[k].clone()).unwrap_or(Value::Null);
        let mut o = Map::new();
        o.insert("id".into(), json!(id));
        o.insert("name".into(), json!(vm.m.name));
        o.insert("state".into(), json!(vm.power()));
        o.insert("managed".into(), json!(s.is_some()));
        o.insert("backend".into(), json!("hcs"));
        o.insert("profile".into(), field("profile"));
        o.insert("edition".into(), field("edition"));
        o.insert("generation".into(), json!(2));
        o.insert("processorCount".into(), json!(vm.m.cpus));
        o.insert("cpuPercent".into(), json!(0));
        o.insert("memoryStartupGB".into(), json!(round(mem_gb, 1)));
        o.insert("memoryAssignedGB".into(), json!(if vm.running { round(mem_gb, 1) } else { 0.0 }));
        o.insert("memoryDemandGB".into(), json!(if vm.running { round(mem_gb, 1) } else { 0.0 }));
        o.insert("uptimeSeconds".into(), json!(0));
        o.insert("fits".into(), json!(!off || free_gb >= mem_gb + 0.3));
        o.insert("fitGB".into(), json!(fitting_gb(free_gb)));
        o.insert("missingGB".into(), json!(if off { whole_max0(round(mem_gb + 0.3 - free_gb, 1)) } else { 0.0 }));
        o.insert("hasGpu".into(), json!(vm.has_gpu() && gpu_block.is_none()));
        o.insert("gpuName".into(), match s {
            Some(s) => s["gpu"]["name"].clone(),
            None if vm.has_gpu() => json!("GPU-P"),
            None => Value::Null,
        });
        o.insert("gpuPercent".into(), json!(worker.and_then(|p| gpu_by_pid.get(p)).map(|v| round(*v, 0) as i64).unwrap_or(0)));
        o.insert("driverInSync".into(), match (s, &host_gpu) {
            (Some(s), Some(d)) if crate::core::gpu_share::shared(s) => json!(*d == str_of(&s["gpu"]["driverVersion"])),
            _ => Value::Null,
        });
        o.insert("streaming".into(), json!(s.is_some_and(|s| js::truthy(&s["streaming"]))));
        o.insert("paired".into(), json!(s.is_some_and(|s| js::truthy(&s["streaming"]) && js::truthy(&s["streaming"]["pairedClient"]))));
        o.insert("guestCredential".into(), json!(s.is_some_and(|s| js::truthy(&s["guest"]))));
        o.insert("guestPasswordPending".into(), json!(vm.power() == "Running" && s.is_some_and(super::guest_password::pending)));
        o.insert("guestPasswordShared".into(), json!(shared_passwords.contains(&vm.m.name)));
        o.insert("disposable".into(), json!(vm.disposable()));
        o.insert("use".into(), field("use"));
        o.insert("agentUser".into(), s.map(|s| js::or_null(&s["agent"]["signInAs"])).unwrap_or(Value::Null));
        o.insert("restorePoints".into(), json!(match s.and_then(|s| s.get("restorePoints")) {
            None => 0,
            Some(Value::Array(a)) => a.len(),
            Some(_) => 1,
        }));
        o.insert("address".into(), address(vm));
        o.insert("adminPrompt".into(), if s.is_some_and(|s| js::truthy(&s["streaming"])) && vm.power() == "Running" { admin_prompt(vm) } else { Value::Null });
        o.insert("client".into(), match s {
            Some(s) if js::truthy(&s["config"]["streaming"]) => s["config"]["streaming"]["client"].clone(),
            _ => Value::Null,
        });
        o.insert("options".into(), match s {
            Some(s) => {
                let vm_root = PathBuf::from(s["config"]["vm"]["root"].as_str().unwrap_or_default());
                json!({
                    "cpu": s["config"]["vm"]["cpu"]["count"],
                    "memoryGB": s["config"]["vm"]["memoryGB"],
                    "diskGB": s["config"]["vm"]["disk"]["sizeGB"],
                    "diskType": s["config"]["vm"]["disk"]["type"],
                    "diskFreeGB": sys::drive_free_gb(&vm_root),
                    "diskBudget": budget(&vm_root, Some(&vm.m.name), &vms),
                    "networkIsolation": network_isolation(s),
                    "cleanup": cleanup_of(s),
                    "gpuShared": crate::core::gpu_share::shared(s),
                    "games": crate::core::games::of(s),
                    "gpuBlocked": gpu_block,
                    "gpuBlockedKind": gpu_block_kind,
                })
            }
            None => Value::Null,
        });
        out.push(Value::Object(o));
    }
    out.extend(locked(&root).into_iter().map(|m| json!({ "name": m.name, "state": "Locked", "locked": true, "icon": m.icon })));
    Ok(out)
}

const SKIP: &[&str] = &["vmmem", "vmwp", "Memory Compression", "System", "Registry", "Idle", "MsMpEng", "dwm", "csrss", "svchost", "lsass", "explorer"];

fn top_processes() -> Vec<Value> {
    let mut groups: Vec<(String, u64)> = Vec::new();
    for p in procs::list() {
        if p.pid == 0 {
            continue;
        }
        let name = p.name.strip_suffix(".exe").or_else(|| p.name.strip_suffix(".EXE")).unwrap_or(&p.name).to_string();
        if SKIP.iter().any(|s| s.eq_ignore_ascii_case(&name)) {
            continue;
        }
        let ws = procs::working_set(p.pid);
        match groups.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&name)) {
            Some((_, total)) => *total += ws,
            None => groups.push((name, ws)),
        }
    }
    let mut sized: Vec<(String, f64)> = groups.into_iter().map(|(n, b)| (n, round(gb(b), 1))).collect();
    sized.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    sized.into_iter().take(3).filter(|(_, g)| *g >= 0.3).map(|(n, g)| json!({ "name": n, "gb": g })).collect()
}

fn issue(vm: &str, kind: &str, text: String, label: &str, cmd: Value, args: Value) -> Value {
    json!({ "vm": vm, "kind": kind, "text": text, "label": label, "cmd": cmd, "args": args })
}

pub fn home(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &[])?;
    let mem = sys::memory();
    let free_gb = round(gb(mem.free), 1);
    let total_gb = round(gb(mem.total), 1);
    let root = paths::default_root()?;
    let disk_free_gb = sys::drive_free_gb(&root);
    let catalog = js::read(&paths::repo_root().join("apps").join("catalog.json")).map(|c| c["apps"].clone()).unwrap_or(Value::Null);
    let mut host_gpus = HostGpus(HashMap::new());
    let mut machines = Vec::new();
    let mut attention = Vec::new();
    let mut last: Option<(String, Value, i64)> = None;
    for vm in listed(&root) {
        let mem_gb = gb(vm.memory());
        let need = round(mem_gb + 0.3, 1);
        machines.push(json!({
            "name": vm.m.name, "state": vm.power(), "memoryGB": round(mem_gb, 1), "needGB": need,
            "fits": vm.power() != "Off" || free_gb >= need, "fitGB": fitting_gb(free_gb),
        }));
        let Some(s) = vm.state.as_ref() else { continue };
        let name = vm.m.name.as_str();
        if let Some(at) = s["lastOpenedAt"].as_str().filter(|a| !a.is_empty()) {
            if let Some(t) = time::utc_ticks(at) {
                if last.as_ref().is_none_or(|(_, _, best)| t > *best) {
                    last = Some((name.to_string(), json!(at), t));
                }
            }
        }
        if let Some(gpu_match) = s["config"]["gpu"]["match"].as_str().filter(|_| crate::core::gpu_share::shared(s)) {
            if let Some(host) = host_gpus.get(gpu_match) {
                let why = if !js::truthy(&s["gpu"]) {
                    Some("Its Windows doesn't have the GPU driver yet".to_string())
                } else if host.driver_version != str_of(&s["gpu"]["driverVersion"]) {
                    Some(format!("Its GPU driver isn't the one on this PC ({})", host.driver_version))
                } else {
                    None
                };
                if let Some(why) = why {
                    attention.push(issue(name, "driver", why, "Update driver",
                        json!("Sync-GpuVMDriver"), json!({ "Name": name, "Confirm": false, "ShutdownIfRunning": true })));
                }
            }
        }
        if !js::truthy(&s["guest"]) {
            attention.push(issue(name, "password", "Its Windows password is missing, so things inside it can't be fixed".into(), "Save password", Value::Null, Value::Null));
        } else if js::truthy(&s["streaming"]) && !js::truthy(&s["streaming"]["pairedClient"]) && s["use"].as_str() != Some("agent") && !vm.disposable() {
            attention.push(issue(name, "pairing", "The viewer isn't paired with it yet".into(), "Pair", json!("Connect-GpuVM"), json!({ "Name": name, "Pair": true })));
        }
        let pending: Vec<Value> = s["pendingApps"].as_array().map(|a| a.iter().filter(|x| js::truthy(x)).cloned().collect()).unwrap_or_default();
        if !pending.is_empty() {
            let names: Vec<String> = pending.iter().map(|id| {
                let id = str_of(id);
                catalog[&id]["name"].as_str().map(str::to_string).unwrap_or(id)
            }).collect();
            attention.push(issue(name, "apps", format!("Still to install: {}", names.join(", ")), if vm.power() == "Off" { "Start and install" } else { "Install" },
                json!("Install-GpuVMApp"), json!({ "Name": name, "App": pending })));
        }
    }
    machines.extend(locked(&root).into_iter().map(|m| json!({ "name": m.name, "state": "Locked", "locked": true, "icon": m.icon })));
    if disk_free_gb < 40.0 {
        attention.push(json!({ "vm": null, "kind": "disk", "text": format!("{} GB left on the machines' disk", disk_free_gb), "label": "See disks", "cmd": null, "args": null }));
    }
    Ok(vec![json!({
        "lastOpened": last.map(|(name, at, _)| json!({ "name": name, "at": at })).unwrap_or(Value::Null),
        "host": { "memoryTotalGB": total_gb, "memoryFreeGB": free_gb, "diskFreeGB": disk_free_gb, "topProcesses": top_processes() },
        "machines": machines,
        "attention": attention,
    })])
}

pub fn host_info(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["GpuMatch"])?;
    let matching = args.get("GpuMatch").and_then(Value::as_str).unwrap_or("NVIDIA");
    let root = paths::default_root();
    let disk = match &root {
        Ok(r) => budget(r, None, &vms(r)),
        Err(_) => Value::Null,
    };
    Ok(vec![json!({
        "logicalProcessors": sys::logical_processors(),
        "memoryGB": gb(sys::memory().total).floor() as i64,
        "gpuName": sys::host_gpu(matching).map(|g| json!(g.name)).unwrap_or(Value::Null),
        "gpuBlocked": crate::core::gpu_share::host_block(),
        "gpuBlockedKind": crate::core::gpu_share::host_block_kind(),
        "disk": disk,
    })])
}

fn created_iso(path: &Path) -> String {
    std::fs::metadata(path).and_then(|m| m.created()).map(time::local_iso).unwrap_or_default()
}

pub fn admin_prompts(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["WithWatched"])?;
    let root = paths::default_root()?;
    let mut watched = 0;
    let mut prompts = Vec::new();
    for vm in vms(&root).iter().filter(|v| v.power() == "Running") {
        if !vm.state.as_ref().is_some_and(|s| js::truthy(&s["streaming"])) {
            continue;
        }
        watched += 1;
        let p = admin_prompt(vm);
        if !p.is_null() {
            prompts.push(json!({ "name": vm.m.name, "id": p["id"], "app": p["app"], "publisher": p["publisher"], "reading": p["reading"] }));
        }
    }
    if args.get("WithWatched").is_some_and(js::truthy) {
        Ok(vec![json!({ "watched": watched, "prompts": prompts })])
    } else {
        Ok(prompts)
    }
}

const DISPOSABLE_GRACE_MINUTES: i64 = 30;

pub fn disposable_done(state: &Value, power: &str) -> bool {
    let d = &state["disposable"];
    if !d.is_object() || power != "Off" {
        return false;
    }
    let now = time::now_ticks();
    if d["cyclingUntil"].as_str().and_then(time::utc_ticks).is_some_and(|until| until > now) {
        return false;
    }
    if js::truthy(&d["startedAt"]) {
        return true;
    }
    d["createdAt"].as_str().and_then(time::utc_ticks).is_some_and(|created| now - created >= DISPOSABLE_GRACE_MINUTES * time::MINUTE)
}

pub(super) fn plain_dir(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
}

// What a disposable machine left behind: a folder with its state and no machine record.
// Folders of disposable machines left behind: no machine record names them, and their state says so. By name, as
// Get-ChildItem lists them.
pub fn orphan_disposables(root: &Path, vms: &[Vm]) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|dir| {
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if name.starts_with('.') || vms.iter().any(|v| v.m.name.eq_ignore_ascii_case(&name)) || !plain_dir(dir) {
                return false;
            }
            js::read(&dir.join("gpuvm.json")).is_ok_and(|s| s["disposable"].is_object() && s["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&name)))
        })
        .collect();
    dirs.sort_by_key(|d| d.file_name().map(|n| n.to_string_lossy().to_uppercase()));
    dirs
}

pub fn shared_disks(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &[])?;
    let root = paths::default_root()?;
    let dir = root.join(".shared");
    let Ok(entries) = std::fs::read_dir(&dir) else { return Ok(Vec::new()) };
    let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vhdx")) && p.file_stem().is_some_and(|s| paths::valid_name(&s.to_string_lossy())))
        .collect();
    files.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_uppercase()));
    let vms = vms(&root);
    let mut out = Vec::new();
    for file in files {
        let name = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let meta_path = file.with_extension("json");
        let meta = if meta_path.exists() { js::read(&meta_path)? } else { json!({ "purpose": "general" }) };
        let size = disk::size_of(&file).map(|(s, _)| s).ok();
        let file_len = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        let full = file.to_string_lossy().to_lowercase();
        let attached = vms.iter().find(|v| v.disk_paths().iter().any(|d| d.to_string_lossy().to_lowercase() == full));
        out.push(json!({
            "name": name,
            "purpose": meta["purpose"],
            "sizeGB": size.map(|s| round(gb(s), 0)).unwrap_or(0.0),
            "fileGB": round(gb(file_len), 1),
            "vm": attached.map(|v| json!(v.m.name)).unwrap_or(Value::Null),
            "vmRunning": attached.is_some_and(|v| v.power() != "Off"),
            "createdAt": meta.get("createdAt").cloned().unwrap_or_else(|| json!(created_iso(&file))),
        }));
    }
    Ok(out)
}

pub fn disks(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &[])?;
    let root = paths::default_root()?;
    let Ok(entries) = std::fs::read_dir(&root) else { return Ok(Vec::new()) };
    let vms = vms(&root);
    let used: HashMap<String, String> = vms.iter().flat_map(|v| v.disk_paths().into_iter().map(|d| (d.to_string_lossy().to_lowercase(), v.m.name.clone()))).collect();
    let free = gb(sys::drive_free(&root)).floor();
    let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_uppercase()));
    let mut out = Vec::new();
    let mut seen = Vec::new();
    for dir in dirs {
        let dir_name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut found = Vec::new();
        if let Ok(files) = std::fs::read_dir(dir.join("Virtual Hard Disks")) {
            let mut files: Vec<PathBuf> = files.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vhdx"))).collect();
            files.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_uppercase()));
            let state_path = dir.join("gpuvm.json");
            let state = if state_path.exists() { js::read(&state_path).ok() } else { None };
            for file in files {
                let size = disk::size_of(&file).ok();
                let parent = disk::parent_of(&file).ok();
                let vm = used.get(&file.to_string_lossy().to_lowercase()).cloned();
                found.push(json!({
                    "name": dir_name,
                    "path": file,
                    "sizeGB": size.map(|(s, _)| round(gb(s), 0)).unwrap_or(0.0),
                    "fileGB": round(gb(std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0)), 1),
                    "type": match (size, parent) { (Some(_), Some(Some(_))) => json!("Differencing"), (Some(_), Some(None)) => json!("Dynamic"), _ => Value::Null },
                    "vm": vm,
                    "restorable": vm.is_none() && state.is_some() && !vms.iter().any(|v| v.m.name.eq_ignore_ascii_case(&dir_name)),
                    "profile": state.as_ref().map(|s| s["profile"].clone()).unwrap_or(Value::Null),
                    "edition": state.as_ref().map(|s| s["edition"].clone()).unwrap_or(Value::Null),
                    "createdAt": state.as_ref().map(|s| s["createdAt"].clone()).unwrap_or_else(|| json!(created_iso(&file))),
                    "hostFreeGB": free,
                }));
            }
        }
        if outside::has_vault(&root, &dir_name) {
            seen.push(dir_name.to_lowercase());
            out.push(vault_disk(&root, &dir_name, &found, free));
        } else {
            out.extend(found);
        }
    }
    for name in outside::names(&root).into_iter().filter(|n| !seen.contains(&n.to_lowercase())) {
        out.push(vault_disk(&root, &name, &[], free));
    }
    Ok(out)
}

/// A machine with a lock takes on this PC what its vault file takes, whatever is inside: one entry for the vault, with
/// the virtual sizes of the disks inside when the vault is open.
fn vault_disk(root: &Path, name: &str, inside: &[Value], free: f64) -> Value {
    let vault = outside::vault_file(root, name);
    let meta = std::fs::metadata(&vault).ok();
    let created = meta.as_ref().and_then(|m| m.created().ok()).map(time::utc_iso);
    let first = inside.first();
    json!({
        "name": name,
        "path": vault,
        "sizeGB": inside.iter().filter_map(|d| d["sizeGB"].as_f64()).sum::<f64>(),
        "fileGB": round(gb(meta.map(|m| m.len()).unwrap_or(0)), 1),
        "type": "Vault",
        "vm": name,
        "locked": outside::is_locked(root, name),
        "restorable": false,
        "profile": first.map(|d| d["profile"].clone()).unwrap_or(Value::Null),
        "edition": first.map(|d| d["edition"].clone()).unwrap_or(Value::Null),
        "createdAt": first.map(|d| d["createdAt"].clone()).unwrap_or_else(|| json!(created)),
        "hostFreeGB": free,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_machine_id_in_a_worker_command_line() {
        let cmd = r#""C:\Windows\System32\vmwp.exe" 6A1B2C3D-4E5F-4A6B-8C7D-9E0F1A2B3C4D 0x7b4"#;
        assert_eq!(find_guid(cmd), Some("6A1B2C3D-4E5F-4A6B-8C7D-9E0F1A2B3C4D"));
        assert_eq!(find_guid("vmwp.exe"), None);
    }

    #[test]
    fn a_machine_with_a_lock_counts_its_vault_file() {
        let root = crate::core::vault::outside::tests::scratch("library");
        crate::core::vault::outside::tests::lock_files(&root, "safe");
        std::fs::write(outside::vault_file(&root, "safe"), vec![0u8; 3 << 20]).unwrap();
        let locked = vault_disk(&root, "safe", &[], 10.0);
        assert_eq!((locked["type"].as_str(), locked["locked"].as_bool(), locked["vm"].as_str()), (Some("Vault"), Some(true), Some("safe")));
        assert_eq!(locked["fileGB"].as_f64(), Some(round(gb(3 << 20), 1)));
        assert_eq!(locked["path"].as_str().map(PathBuf::from), Some(outside::vault_file(&root, "safe")));
        let inside = [json!({ "sizeGB": 128.0, "fileGB": 40.0, "edition": "Windows 11 Pro" }), json!({ "sizeGB": 64.0, "fileGB": 1.0 })];
        let open = vault_disk(&root, "safe", &inside, 10.0);
        assert_eq!((open["sizeGB"].as_f64(), open["edition"].as_str()), (Some(192.0), Some("Windows 11 Pro")));
        assert_eq!(open["fileGB"], locked["fileGB"], "the vault file is what the PC holds, not the disks inside");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn guest_text_is_cleaned_and_cut() {
        assert_eq!(guest::text(&json!("a\u{7}b\nc"), 80), "a b c");
        assert_eq!(guest::text(&json!("Contoso\u{202e}exe.txt\u{2066}"), 80), "Contosoexe.txt");
        assert_eq!(guest::text(&json!("x".repeat(100)), 80).len(), 80);
        assert_eq!(guest::text(&json!({ "a": 1 }), 80), "");
    }
}

#[cfg(test)]
mod rules {
    use super::*;

    fn iso(minutes_ago: u64) -> String {
        time::utc_iso(std::time::SystemTime::now() - std::time::Duration::from_secs(minutes_ago * 60))
    }

    #[test]
    fn network_isolation_is_on_unless_turned_off_and_always_on_for_agents() {
        assert!(network_isolation(&json!({})));
        assert!(network_isolation(&json!({ "config": { "vm": { "network": { "isolation": true } } } })));
        assert!(!network_isolation(&json!({ "config": { "vm": { "network": { "isolation": false } } } })));
        assert!(network_isolation(&json!({ "use": "agent", "config": { "vm": { "network": { "isolation": false } } } })));
    }

    #[test]
    fn only_a_disposable_machine_that_is_off_and_done_goes() {
        assert!(!disposable_done(&json!({ "name": "a" }), "Off"));
        assert!(!disposable_done(&json!({ "disposable": true }), "Off"));
        let ran = json!({ "disposable": { "createdAt": iso(0), "startedAt": iso(0) } });
        assert!(!disposable_done(&ran, "Running"));
        assert!(!disposable_done(&ran, "Paused"));
        assert!(disposable_done(&ran, "Off"));
    }

    #[test]
    fn a_machine_never_started_is_kept_during_its_grace_period() {
        assert!(!disposable_done(&json!({ "disposable": { "createdAt": iso(0), "startedAt": null } }), "Off"));
        assert!(!disposable_done(&json!({ "disposable": { "createdAt": time::local_iso(std::time::SystemTime::now()) } }), "Off"));
        assert!(disposable_done(&json!({ "disposable": { "createdAt": iso(60), "startedAt": null } }), "Off"));
        assert!(!disposable_done(&json!({ "disposable": { "createdAt": "not a date" } }), "Off"));
    }

    #[test]
    fn a_machine_being_turned_off_and_on_is_kept() {
        let until = time::utc_iso(std::time::SystemTime::now() + std::time::Duration::from_secs(600));
        assert!(!disposable_done(&json!({ "disposable": { "createdAt": iso(0), "startedAt": iso(0), "cyclingUntil": until } }), "Off"));
        assert!(disposable_done(&json!({ "disposable": { "createdAt": iso(0), "startedAt": iso(0), "cyclingUntil": iso(1) } }), "Off"));
    }
}

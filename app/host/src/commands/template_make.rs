// Saving a machine as a template, deciding which templates need this GpuVM's Sunshine and agent, and adding that new
// layer through a temporary copy that installs them inside Windows.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::points;
use super::power::{self, power_state};
use super::templates::{self, bundled_stamp, hash_reader, stale, WINGET_KEY};
use super::transfer::{chain_bytes, clean_copy, now};
use crate::core::{acl, gb, json as js, paths, round, state, time};
use crate::hcs::{disk, machine, safe};
use crate::worker::{only, pattern_error, Args, Ctx};

fn flag(args: &Args, key: &str) -> bool {
    args.get(key).is_some_and(js::truthy)
}

fn set_read_only(path: &Path, value: bool) {
    if let Ok(md) = std::fs::metadata(path) {
        let mut p = md.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        p.set_readonly(value);
        let _ = std::fs::set_permissions(path, p);
    }
}

// Get-GuestComponentStamp: each bundled file's hash as found in the copy's Windows (null when it isn't there).
fn guest_stamp(volume: &Path, keys: &[String]) -> Result<Map<String, Value>, String> {
    let mut stamp = Map::new();
    for key in keys {
        // Opened by handle (a link on the way is refused, never followed) and hashed as a stream.
        let hash = match safe::open_file(volume, Path::new(key))? {
            Some(f) => json!(hash_reader(f)),
            None => Value::Null,
        };
        stamp.insert(key.clone(), hash);
    }
    Ok(stamp)
}

fn agent_use(saved: &Value) -> (Value, Value) {
    if saved["use"].as_str() != Some("agent") {
        return (Value::Null, Value::Null);
    }
    let own = saved["agent"].is_object() && saved["agent"]["signInAs"].as_str() == Some("own");
    (json!("agent"), json!(if own { "own" } else { "agent" }))
}

fn make(name: &str, vm_name: &str, saved: &Value, source: &Path, dir: &Path, ctx: &mut Ctx) -> Result<std::path::PathBuf, String> {
    let target = dir.join(format!("{name}.vhdx"));
    ctx.progress(&format!("Copying the disk of {vm_name} (it may take a few minutes)"));
    disk::flatten(source, &target)?;
    let keys: Vec<String> = bundled_stamp().keys().cloned().collect();
    let components = {
        let attached = disk::attach(&target, false)?;
        let vol = attached.windows_volume(Duration::from_secs(15)).ok_or_else(|| format!("The Windows partition wasn't found in {}.", target.display()))?;
        let vol = Path::new(&vol);
        clean_copy(vol)?;
        if keys.is_empty() { Value::Null } else { Value::Object(guest_stamp(vol, &keys)?) }
    };
    ctx.progress("Giving back the space Windows no longer uses");
    disk::compact(&target)?;
    set_read_only(&target, true);
    let streaming = match saved["streaming"].as_object() {
        Some(s) => Value::Object(s.iter().filter(|(k, _)| !["pairedClient", "pairedAt", "viewerPairing", "certSha256"].iter().any(|x| x.eq_ignore_ascii_case(k))).map(|(k, v)| (k.clone(), v.clone())).collect()),
        None => Value::Null,
    };
    let (size, _) = disk::size_of(&target)?;
    let (use_, sign_in) = agent_use(saved);
    let meta = json!({
        "fromVM": vm_name,
        "createdAt": now(),
        "edition": saved["edition"],
        "sizeGB": round(gb(size), 0),
        "config": saved["config"],
        "gpu": saved["gpu"],
        "streaming": streaming,
        "guest": saved["guest"],
        "games": saved["games"],
        "gamesFiles": saved["gamesFiles"],
        "pendingApps": saved["pendingApps"].as_array().cloned().unwrap_or_default(),
        "installedApps": saved["installedApps"].as_array().cloned().unwrap_or_default(),
        "use": use_,
        "agentSignInAs": sign_in,
        "layers": [format!("{name}.vhdx")],
        "components": components,
    });
    state::write(&dir.join("template.json"), &meta)?;
    Ok(target)
}

pub(super) fn templatable(saved: &Value) -> Result<(), String> {
    if saved["disposable"].is_object() {
        return Err("A disposable machine can't be saved as a template. Keep it first to do that.".into());
    }
    Ok(())
}

pub fn create(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "VMName", "ShutdownIfRunning", "Confirm", "WhatIf"])?;
    let name = args.get("Name").and_then(Value::as_str).unwrap_or_default();
    if !paths::valid_name(name) {
        return Err(pattern_error("Name", name, r"^[\w-]{1,40}$"));
    }
    let vm_name = args.get("VMName").and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or("Cannot bind argument to parameter 'VMName' because it is an empty string.")?;
    let root = paths::default_root()?;
    machine::load(&root, vm_name).map_err(|_| crate::fault::not_found(vm_name))?;
    let saved = state::load(&root, vm_name)?;
    templatable(&saved)?;
    let m = machine::load(&root, vm_name).map_err(|_| crate::fault::not_found(vm_name))?;
    let power = power_state(&m);
    let was_running = power == "Running";
    if power != "Off" && !(was_running && flag(args, "ShutdownIfRunning")) {
        return Err(format!("Turn off the VM '{vm_name}' before creating the template."));
    }
    let source = m.disk();
    let dir = root.join(".templates").join(name);
    if dir.exists() {
        return Err(format!("There's already a template called '{name}'."));
    }
    let need = gb(chain_bytes(&source, 16)).ceil() + 10.0;
    let free = crate::core::sys::drive_free_gb(&root);
    if need > free {
        return Err(format!("There's no room for the template: about {need} GB are needed and {free} GB are free."));
    }
    if flag(args, "WhatIf") {
        return Ok(Vec::new());
    }
    if was_running {
        // On and online now: the template starts with current definitions (an update later refreshes them).
        let _ = update_defender(vm_name, ctx);
        ctx.progress("Shutting down");
        power::transition(&m, false, ctx, |_| power::stop_machine(&root, vm_name, false))?;
    }
    let made = (|| {
        acl::init_root(&root)?;
        let templates_dir = root.join(".templates");
        std::fs::create_dir_all(&templates_dir).map_err(|e| format!("{}: {e}", templates_dir.display()))?;
        acl::protect_shared(&templates_dir)?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        match make(name, vm_name, &saved, &source, &dir, ctx) {
            Ok(t) => Ok(t),
            Err(e) => {
                set_read_only(&dir.join(format!("{name}.vhdx")), false);
                let _ = std::fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    })();
    if was_running {
        points::start_again(&root, &m, ctx);
    }
    let target = made?;
    let length = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    ctx.progress(&format!("Template '{name}' is ready ({} GB)", round(gb(length), 1)));
    Ok(templates::list(&Args::new(), ctx)?.into_iter().filter(|t| t["name"] == json!(name)).collect())
}

fn component_keys(meta: &Value, bundled: &Map<String, Value>) -> Vec<String> {
    let agent = meta["use"].as_str() == Some("agent");
    let streams = meta["streaming"].is_object() && meta["streaming"]["provider"].as_str() == Some("sunshine");
    bundled.keys().filter(|k| (agent && (k.ends_with(r"\gpuvm-agent.exe") || k.as_str() == WINGET_KEY)) || (streams && k.starts_with(r"Program Files\Sunshine\"))).cloned().collect()
}

// Get-TemplateUpdateFailure: when the last update failed and why.
fn failure(dir: &Path) -> Option<(i64, String)> {
    let data = js::read(&dir.join("update-failed.json")).ok()?;
    let at = data["at"].as_str().and_then(time::utc_ticks)?;
    Some((at, data["message"].as_str().unwrap_or_default().to_string()))
}

#[derive(Debug, PartialEq)]
enum Wait {
    Agents,
    Disposable(String),
    Memory(String),
}

impl Wait {
    fn kind(&self) -> &'static str {
        match self {
            Wait::Agents => "agents",
            Wait::Disposable(_) => "disposable",
            Wait::Memory(_) => "memory",
        }
    }
    fn text(&self) -> String {
        match self {
            Wait::Agents => "an agent session is at work".into(),
            Wait::Disposable(n) => format!("the disposable machine '{n}' is on"),
            Wait::Memory(why) => why.clone(),
        }
    }
}

// An automatic update waits for the PC to be free: no agent session at work and no disposable machine on.
fn busy(agents_at_work: bool, disposable_on: Option<String>) -> Option<Wait> {
    if agents_at_work {
        return Some(Wait::Agents);
    }
    disposable_on.map(Wait::Disposable)
}

fn disposable_on(root: &Path) -> Option<String> {
    machine::list(root).into_iter().find(|m| state::load(root, &m.name).is_ok_and(|s| s["disposable"].is_object()) && machine::running(m).is_some()).map(|m| m.name)
}

const DEFERRED: &str = "update-deferred.json";

// A wait is written to the service's log once, when it starts or its reason changes; the next run that isn't held back clears it.
fn note_wait(root: &Path, wait: Option<&Wait>, ctx: &mut Ctx) {
    let path = root.join(".templates").join(DEFERRED);
    let Some(w) = wait else {
        let _ = std::fs::remove_file(&path);
        return;
    };
    let text = format!("Template updates wait: {}.", w.text());
    ctx.progress(&text);
    if js::read(&path).is_ok_and(|d| d["kind"].as_str() == Some(w.kind())) {
        return;
    }
    let logged = match w {
        Wait::Disposable(n) => crate::creation::without(&text, n),
        _ => text,
    };
    crate::server::log(&format!("templates: {logged} GpuVM tries again later."));
    let _ = state::write(&path, &json!({ "kind": w.kind(), "at": time::utc_iso(std::time::SystemTime::now()), "reason": w.text() }));
}

// Update-GpuVMTemplate: each template that needs it gets a new layer (add_layer); the others are reported as they are.
// Without a name or -Force it runs on its own (from the app), and then it waits instead of taking memory others need.
pub fn update(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Stale", "Force", "Confirm", "WhatIf", "AgentsAtWork"])?;
    let name = args.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty());
    if let Some(n) = name {
        if !paths::valid_name(n) {
            return Err(pattern_error("Name", n, r"^[\w-]{1,40}$"));
        }
    }
    if name.is_none() && !flag(args, "Stale") {
        return Err("Name a template, or use -Stale for every template that needs it.".into());
    }
    let force = flag(args, "Force");
    let root = paths::default_root()?;
    let names: Vec<String> = match name {
        Some(n) => vec![n.to_string()],
        None => {
            let mut v: Vec<String> = std::fs::read_dir(root.join(".templates")).map(|e| e.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| paths::valid_name(n)).collect()).unwrap_or_default();
            v.sort_by_key(|n| n.to_uppercase());
            v
        }
    };
    let automatic = name.is_none() && !force;
    let bundled = bundled_stamp();
    let mut out = Vec::new();
    let mut waited: Option<Wait> = None;
    for n in names {
        let t = match templates::read(&root, &n) {
            Ok(t) => t,
            Err(e) if name.is_some() => return Err(e),
            Err(e) => {
                ctx.warning(&e);
                continue;
            }
        };
        match decide(&n, &t.meta, &t.dir, &bundled, name.is_some(), force) {
            Step::Skip => {}
            Step::Fail(e) => return Err(e),
            Step::Say(text) => ctx.progress(&text),
            Step::Warn(text) => ctx.warning(&text),
            Step::Layer => {
                if flag(args, "WhatIf") {
                    continue;
                }
                if automatic {
                    if let Some(w) = busy(flag(args, "AgentsAtWork"), disposable_on(&root)) {
                        waited = Some(w);
                        break;
                    }
                }
                // The temporary copy turns on like any machine: with the memory it needs free, or not at all.
                if let Some(short) = power::memory_short(super::create::template_copy_memory_gb(&t.meta)?) {
                    let short = short.numbers();
                    if !automatic {
                        return Err(format!("The template '{n}' is updated in a temporary copy that {short}. Close programs or turn a machine off, and try again."));
                    }
                    waited = Some(Wait::Memory(format!("the temporary copy of '{n}' {short}")));
                    continue;
                }
                if automatic {
                    note_wait(&root, None, ctx);
                }
                out.push(add_layer(&root, &t, &bundled, ctx)?);
            }
        }
    }
    if automatic {
        note_wait(&root, waited.as_ref(), ctx);
    }
    Ok(out)
}

const LAYER_IDENTITY: &str = include_str!("../../../../guest/run/layer-identity.ps1");
const DEFENDER_SIGNATURES: &str = include_str!("../../../../guest/run/defender-signatures.ps1");

// Microsoft Defender's definitions brought up to date in a machine that has internet, so the template's copies (often
// isolated, unable to update) don't start out telling the person their protection is out of date. Without internet the
// template keeps the definitions it had: a warning, never an error, and Defender is never turned off.
fn update_defender(name: &str, ctx: &mut Ctx) -> Option<Value> {
    ctx.progress("Updating Microsoft Defender's definitions");
    let answer = crate::core::guest::run(name, DEFENDER_SIGNATURES, &[], 420).map(|out| out.last().cloned().unwrap_or(Value::Null));
    match defender_outcome(answer) {
        Ok(found) => Some(found),
        Err(e) => {
            ctx.warning(&format!("Microsoft Defender's definitions couldn't be updated ({e}); the template keeps the ones it had."));
            None
        }
    }
}

fn defender_outcome(answer: Result<Value, String>) -> Result<Value, String> {
    let r = answer?;
    if r["updated"] != json!(true) {
        let why: String = super::inside::ps_string(&r["error"]).chars().take(300).collect();
        return Err(if why.is_empty() { "no answer".into() } else { why });
    }
    Ok(json!({ "version": r["version"], "updatedAt": r["lastUpdated"] }))
}

// Stop-GuestCleanly: true when Windows shut down by itself; turned off (and false) when it didn't in time.
fn stop_cleanly(root: &Path, name: &str, ctx: &mut Ctx) -> Result<bool, String> {
    let off = |secs: u64| {
        let deadline = std::time::Instant::now() + Duration::from_secs(secs);
        while std::time::Instant::now() < deadline && machine::load(root, name).map(|m| power_state(&m) != "Off").unwrap_or(false) {
            std::thread::sleep(Duration::from_secs(1));
        }
        machine::load(root, name).map(|m| power_state(&m) == "Off").unwrap_or(true)
    };
    if off(0) {
        return Ok(true);
    }
    if let Err(e) = crate::core::broker::agent(name, "sys.power", json!({ "action": "shutdown" }), 15) {
        crate::core::power::log(name, &format!("didn't take the shutdown ({e})"));
    }
    if off(120) {
        return Ok(true);
    }
    ctx.warning(&format!("Windows in '{name}' didn't shut down in 120 s; it is turned off."));
    let mut m = machine::load(root, name)?;
    machine::power_off(&mut m)?;
    if !off(30) {
        return Err(format!("'{name}' couldn't be turned off (it is {}).", power_state(&machine::load(root, name)?)));
    }
    Ok(false)
}

// Clear-GuestIdentityForLayer: the copy's own identity removed inside it, and its components' hashes.
fn clear_identity(name: &str, keys: &[String], ctx: &mut Ctx) -> Result<Map<String, Value>, String> {
    ctx.progress("Removing the temporary copy's own identity");
    let out = crate::core::guest::run(name, LAYER_IDENTITY, &[json!(keys)], 180)
        .map_err(|e| if e.contains("didn't finish") { "The temporary copy didn't answer in 3 minutes.".to_string() } else { e })?;
    let result = out.last().cloned().unwrap_or(Value::Null);
    let mut components = Map::new();
    for key in keys {
        let hash = super::inside::ps_string(&result[key.as_str()]);
        let ok = hash.len() == 64 && hash.chars().all(|c| c.is_ascii_digit() || ('A'..='F').contains(&c));
        components.insert(key.clone(), if ok { json!(hash) } else { Value::Null });
    }
    Ok(components)
}

fn sunshine_unfinished(why: &Value) -> String {
    let why: String = why.as_str().unwrap_or_default().chars().take(300).collect();
    if why.is_empty() {
        return "Sunshine's setup in the temporary copy didn't finish; the template stays as it was.".into();
    }
    format!("Sunshine's setup in the temporary copy didn't finish ({}); the template stays as it was.", why.trim_end_matches('.'))
}

// Add-TemplateLayer: a temporary copy gets the install every copy would otherwise get, is shut down cleanly and its
// disk becomes the template's newest, read-only layer, without the agent's secret or Sunshine's identity.
fn add_layer(root: &Path, t: &templates::Template, bundled: &Map<String, Value>, ctx: &mut Ctx) -> Result<Value, String> {
    let n = t.name.as_str();
    let watch = std::time::Instant::now();
    let copy: String = format!("{n}-update").chars().take(40).collect();
    let run = crate::win::random_hex();
    let marker = t.dir.join("updating.json");
    let failed_path = t.dir.join("update-failed.json");
    let index = t.layers.len();
    let layer_name = format!("{n}.{index}.vhdx");
    let layer = t.dir.join(&layer_name);
    // Windows' disk engine only opens a disk whose name ends in .vhdx.
    let building = t.dir.join(format!("{n}.{index}.building.vhdx"));
    let meta_path = t.dir.join("template.json");
    let mark = json!({ "pid": std::process::id(), "startedAt": time::utc_iso(std::time::SystemTime::now()), "copy": copy, "run": run });
    // Only one update per template: the marker is created, never overwritten (a second run stops here).
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&marker) {
        Ok(mut f) => {
            use std::io::Write;
            f.write_all(serde_json::to_string_pretty(&mark).unwrap_or_default().as_bytes()).map_err(|e| e.to_string())?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if templates::updating(&t.dir) {
                return Err(format!("The template '{n}' is already being updated."));
            }
            state::write(&marker, &mark)?;
        }
        Err(e) => return Err(format!("{}: {e}", marker.display())),
    }
    let agent = t.meta["use"].as_str() == Some("agent");
    let streams = t.meta["streaming"].is_object() && t.meta["streaming"]["provider"].as_str() == Some("sunshine");
    let mut created = false;
    let mut placed = false;
    let made = (|| -> Result<Value, String> {
        if layer.exists() {
            if !templates::children_of(root, std::slice::from_ref(&layer)).is_empty() {
                return Err(format!("The template '{n}' has a disk {layer_name} that it doesn't list and a machine uses; GpuVM leaves it alone."));
            }
            set_read_only(&layer, false);
            std::fs::remove_file(&layer).map_err(|e| format!("{}: {e}", layer.display()))?;
        }
        if !js::truthy(&t.meta["guest"]) {
            return Err(format!("GpuVM doesn't know the Windows account of the template '{n}', so it can't update it."));
        }
        if machine::load(root, &copy).is_ok() {
            let old = state::load(root, &copy).ok();
            let mine = old.as_ref().is_some_and(|o| o["templateUpdate"].is_object() && super::inside::ps_string(&o["templateUpdate"]["template"]) == n);
            if !mine {
                return Err(format!("A machine called '{copy}' exists and isn't an update of '{n}'; rename it so the template can be updated."));
            }
            super::lifecycle::remove_machine(root, &copy, true, ctx)?;
        }
        if building.exists() {
            std::fs::remove_file(&building).map_err(|e| format!("{}: {e}", building.display()))?;
        }
        ctx.progress(&format!("Updating the template '{n}' with this GpuVM's Sunshine{} (a temporary copy, a few minutes)", if agent { " and agent" } else { "" }));
        let mut a = Map::new();
        a.insert("Name".into(), json!(copy));
        a.insert("Template".into(), json!(n));
        super::create::create(&a, ctx)?;
        // The copy was made by this run just now: without its mark no later update would take it as its own.
        let marked = state::load(root, &copy).and_then(|mut s| {
            s["templateUpdate"] = json!({ "template": n, "run": run });
            state::save(root, &copy, &s)
        });
        if let Err(e) = marked {
            if let Err(gone) = super::lifecycle::remove_machine(root, &copy, true, ctx) {
                ctx.warning(&format!("The temporary copy '{copy}' couldn't be deleted: {gone}"));
            }
            return Err(e);
        }
        created = true;
        let m = machine::load(root, &copy)?;
        power::transition(&m, true, ctx, |ctx| power::start_machine(root, &copy, ctx))?;
        let installed = if agent {
            let sign_in = if t.meta["agentSignInAs"].as_str() == Some("own") { "own" } else { "agent" };
            let installed = super::agent_setup::install(root, &copy, sign_in, ctx)?;
            if installed["streaming"] == json!("failed") {
                return Err(sunshine_unfinished(&installed["streamingError"]));
            }
            if streams && installed["streaming"] != json!("ready") {
                super::guestops::install_sunshine_capture(root, &copy, ctx)?;
            }
            installed
        } else {
            let w = std::time::Instant::now();
            super::inside::wait_ready(root, &copy, ctx, 1800, "Waiting for Windows")?;
            super::guestops::install_sunshine_capture(root, &copy, ctx)?;
            super::guestops::capture_mode(&copy, false, ctx)?;
            json!({ "restarted": false, "ms": { "total": w.elapsed().as_millis() as u64 } })
        };
        if streams {
            super::guestops::install_gamepad(&copy, ctx)?;
        }
        // Right after the install Windows shuts down but the machine never turns off; after one more boot it shuts down cleanly.
        if !js::truthy(&installed["restarted"]) {
            super::agent_setup::restart_cold(root, &copy, ctx)?;
        }
        super::inside::wait_ready(root, &copy, ctx, 1800, "Waiting for Windows")?;
        let defender = update_defender(&copy, ctx);
        // Read and cleaned inside the copy, not by mounting its disk on this PC.
        let keys = component_keys(&t.meta, bundled);
        let components = clear_identity(&copy, &keys, ctx)?;
        for key in &keys {
            let have = components.get(key).map(super::inside::ps_string).unwrap_or_default();
            if !have.eq_ignore_ascii_case(&super::inside::ps_string(&bundled[key.as_str()])) {
                let leaf = key.rsplit('\\').next().unwrap_or(key);
                return Err(format!("The temporary copy doesn't have this GpuVM's {leaf}; the template stays as it was."));
            }
        }
        ctx.progress("Shutting the temporary copy down");
        if !stop_cleanly(root, &copy, ctx)? {
            return Err(format!("Windows in the temporary copy '{copy}' didn't shut down cleanly; the template stays as it was."));
        }
        // The agent ran this cleanup, so its secret and machine id go with the copy off, by the service's own writer.
        machine::clear_agent(&machine::load(root, &copy)?)?;
        let mut timing = Map::new();
        timing.insert("install".into(), installed["ms"]["total"].clone());
        timing.insert("ready".into(), json!(watch.elapsed().as_millis() as u64));
        let disk_path = machine::load(root, &copy)?.disk();
        let parent = disk::parent_of(&disk_path).ok().flatten();
        let newest = t.layers.last().cloned().unwrap_or_default();
        if !parent.is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&newest.to_string_lossy())) {
            return Err("The temporary copy's disk isn't on the template's newest layer; the template stays as it was.".into());
        }
        std::fs::rename(&disk_path, &building).map_err(|e| format!("{}: {e}", building.display()))?;
        super::lifecycle::remove_machine(root, &copy, true, ctx)?;
        created = false;
        // The template folder's permissions (Administrators and SYSTEM), not the copy's (it carried the machine's own access).
        if !std::process::Command::new(crate::core::paths::system_exe("icacls.exe")).arg(&building).args(["/reset", "/Q"]).output().is_ok_and(|o| o.status.success()) {
            return Err(format!("Couldn't set the permissions of {}.", building.display()));
        }
        std::fs::rename(&building, &layer).map_err(|e| format!("{}: {e}", layer.display()))?;
        placed = true;
        set_read_only(&layer, true);
        let mut data = js::read(&meta_path)?;
        let mut layers: Vec<Value> = t.layers.iter().map(|p| json!(p.file_name().unwrap_or_default().to_string_lossy())).collect();
        layers.push(json!(layer_name));
        data["layers"] = json!(layers);
        data["components"] = Value::Object(components);
        if streams {
            data["gamepad"] = json!("vigembus");
        }
        if let Some(d) = defender {
            data["defender"] = d;
        }
        data["updatedAt"] = json!(now());
        state::write(&meta_path, &data)?;
        let _ = std::fs::remove_file(&failed_path);
        timing.insert("total".into(), json!(watch.elapsed().as_millis() as u64));
        let mb = std::fs::metadata(&layer).map(|m| m.len()).unwrap_or(0) as f64 / (1u64 << 20) as f64;
        ctx.progress(&format!("Template '{n}' is up to date (layer {index}, {} MB)", round(mb, 0)));
        Ok(json!({ "name": n, "layer": layer_name, "layers": index + 1, "ms": timing }))
    })();
    if let Err(message) = &made {
        // Put there by this run but not recorded (template.json is swapped in whole, so it either lists it or not): not
        // the template's. One that was there before can be a machine's.
        let listed = js::read(&meta_path).ok().and_then(|d| d["layers"].as_array().cloned()).is_some_and(|l| l.iter().any(|x| x.as_str() == Some(layer_name.as_str())));
        if placed && layer.exists() && !listed {
            set_read_only(&layer, false);
            let _ = std::fs::remove_file(&layer);
        }
        let _ = state::write(&failed_path, &json!({ "at": time::utc_iso(std::time::SystemTime::now()), "message": message }));
    }
    // Only the copy this run made (by its mark): never another machine with the same name.
    if created && machine::load(root, &copy).is_ok() {
        let mine = state::load(root, &copy).is_ok_and(|s| super::inside::ps_string(&s["templateUpdate"]["run"]) == run);
        if mine {
            if let Err(e) = super::lifecycle::remove_machine(root, &copy, true, ctx) {
                ctx.warning(&format!("The temporary copy '{copy}' couldn't be deleted: {e}"));
            }
        }
    }
    if building.exists() {
        if let Err(e) = std::fs::remove_file(&building) {
            ctx.warning(&format!("{} couldn't be deleted: {e}", building.display()));
        }
    }
    let _ = std::fs::remove_file(&marker);
    made
}

#[derive(Debug, PartialEq)]
enum Step {
    Skip,
    Fail(String),
    Say(String),
    Warn(String),
    Layer,
}

// What Update-GpuVMTemplate does with one template.
fn decide(n: &str, meta: &Value, dir: &Path, bundled: &Map<String, Value>, named: bool, force: bool) -> Step {
    if component_keys(meta, bundled).is_empty() {
        return if named { Step::Fail(format!("'{n}' has neither streaming nor an agent: there's nothing of GpuVM's in it to update.")) } else { Step::Skip };
    }
    if !force && !stale(meta, bundled) {
        if !named {
            return Step::Skip;
        }
        let agent = if meta["use"].as_str() == Some("agent") { " and agent" } else { "" };
        return Step::Say(format!("The template '{n}' already has this GpuVM's Sunshine{agent}."));
    }
    if !named && !force {
        if let Some((at, message)) = failure(dir) {
            let lower = message.to_lowercase();
            let window = if ["allocate", "insufficient system resources", "memory", "0x800705aa"].iter().any(|w| lower.contains(w)) { 60 } else { 24 * 60 };
            if at > time::now_ticks() - window * time::MINUTE {
                return Step::Skip;
            }
        }
    }
    if templates::updating(dir) {
        return Step::Warn(format!("The template '{n}' is already being updated."));
    }
    Step::Layer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defender_definitions_are_recorded_only_when_updated() {
        let ok = defender_outcome(Ok(json!({ "updated": true, "version": "1.441.12.0", "lastUpdated": "2026-11-29T07:00:00Z", "error": null }))).unwrap();
        assert_eq!(ok, json!({ "version": "1.441.12.0", "updatedAt": "2026-11-29T07:00:00Z" }));
        let offline = defender_outcome(Ok(json!({ "updated": false, "error": "The update source could not be reached." }))).unwrap_err();
        assert!(offline.contains("could not be reached"), "{offline}");
        assert_eq!(defender_outcome(Ok(json!({ "updated": false }))).unwrap_err(), "no answer");
        assert_eq!(defender_outcome(Err("The temporary copy didn't answer.".into())).unwrap_err(), "The temporary copy didn't answer.");
        // The guest step only updates: nothing in it turns Defender or its protection off.
        let script = DEFENDER_SIGNATURES.to_lowercase();
        assert!(script.contains("update-mpsignature") && script.contains("-signatureupdate"));
        assert!(!script.contains("set-mppreference") && !script.contains("disable"), "the guest step must never turn Defender off");
    }

    fn bundled() -> Map<String, Value> {
        let mut b = Map::new();
        b.insert(r"Program Files\Sunshine\sunshine.exe".into(), json!("v"));
        b
    }

    fn failed(dir: &Path, hours_ago: i64, message: &str) {
        let at = time::local_iso(std::time::SystemTime::now() - std::time::Duration::from_secs((hours_ago * 3600) as u64));
        state::write(&dir.join("update-failed.json"), &json!({ "at": at, "message": message })).unwrap();
    }

    #[test]
    fn stale_leaves_current_templates_and_ones_without_streaming_alone() {
        let dir = std::env::temp_dir().join(format!("gpuvm-tpl-decide-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let k = r"Program Files\Sunshine\sunshine.exe";
        let current = json!({ "streaming": { "provider": "sunshine" }, "gamepad": "vigembus", "components": { k: "v" } });
        assert_eq!(decide("tpl", &current, &dir, &bundled(), false, false), Step::Skip);
        assert_eq!(decide("tpl", &current, &dir, &bundled(), true, false), Step::Say("The template 'tpl' already has this GpuVM's Sunshine.".into()));
        let old = json!({ "streaming": { "provider": "sunshine" }, "components": { k: "old" } });
        assert_eq!(decide("tpl", &old, &dir, &bundled(), false, false), Step::Layer);
        assert_eq!(decide("tpl", &json!({ "use": null }), &dir, &bundled(), false, false), Step::Skip);
        assert!(matches!(decide("tpl", &json!({ "use": null }), &dir, &bundled(), true, false), Step::Fail(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_update_waits_a_day_unless_the_template_is_named() {
        let dir = std::env::temp_dir().join(format!("gpuvm-tpl-failed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t = json!({ "streaming": { "provider": "sunshine" } });
        failed(&dir, 2, "x");
        assert_eq!(decide("tpl", &t, &dir, &bundled(), false, false), Step::Skip);
        assert_eq!(decide("tpl", &t, &dir, &bundled(), true, false), Step::Layer);
        failed(&dir, 48, "x");
        assert_eq!(decide("tpl", &t, &dir, &bundled(), false, false), Step::Layer);
        failed(&dir, 2, "Insufficient system resources");
        assert_eq!(decide("tpl", &t, &dir, &bundled(), false, false), Step::Layer, "a lack of memory is tried again after an hour");
        failed(&dir, 2, "0x800705AA start: 'Virtual Machine' failed to start.");
        assert_eq!(decide("tpl", &t, &dir, &bundled(), false, false), Step::Layer, "HCS's no-resources code too");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_automatic_update_waits_for_agents_and_disposables() {
        assert_eq!(busy(true, Some("d1".into())), Some(Wait::Agents));
        assert_eq!(busy(false, Some("d1".into())), Some(Wait::Disposable("d1".into())));
        assert_eq!(busy(false, None), None);
        assert_eq!(Wait::Disposable("d1".into()).text(), "the disposable machine 'd1' is on");
    }

    #[test]
    fn a_wait_is_logged_once_until_a_run_is_not_held_back() {
        let root = std::env::temp_dir().join(format!("gpuvm-tpl-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".templates")).unwrap();
        let marker = root.join(".templates").join(DEFERRED);
        let mut out = Vec::new();
        let id = json!(1);
        let mut ctx = Ctx::new(&id, &mut out);
        note_wait(&root, Some(&Wait::Agents), &mut ctx);
        let first = js::read(&marker).unwrap();
        assert_eq!(first["kind"], "agents");
        note_wait(&root, Some(&Wait::Agents), &mut ctx);
        assert_eq!(js::read(&marker).unwrap()["at"], first["at"], "the same wait isn't written again");
        note_wait(&root, Some(&Wait::Memory("the temporary copy of 't' needs 4.3 GB free and there are 2.0 GB".into())), &mut ctx);
        assert_eq!(js::read(&marker).unwrap()["kind"], "memory", "a new reason is");
        note_wait(&root, None, &mut ctx);
        assert!(!marker.exists());
        assert!(String::from_utf8_lossy(&out).contains("Template updates wait: an agent session is at work."));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unfinished_sunshine_setup_says_why() {
        assert_eq!(sunshine_unfinished(&Value::Null), "Sunshine's setup in the temporary copy didn't finish; the template stays as it was.");
        assert_eq!(sunshine_unfinished(&json!("Sunshine didn't answer in 180 s.")), "Sunshine's setup in the temporary copy didn't finish (Sunshine didn't answer in 180 s); the template stays as it was.");
    }
}

#[cfg(test)]
mod agent_templates {
    use super::*;

    #[test]
    fn a_template_records_the_use_and_who_signs_in() {
        assert_eq!(agent_use(&json!({ "use": "agent", "agent": { "signInAs": "own" } })), (json!("agent"), json!("own")));
        assert_eq!(agent_use(&json!({ "use": "agent" })), (json!("agent"), json!("agent")));
        assert_eq!(agent_use(&json!({ "use": "games" })), (Value::Null, Value::Null));
    }

    #[test]
    fn the_stamp_is_read_from_a_mounted_windows_without_following_a_planted_link() {
        let root = std::env::temp_dir().join(format!("gpuvm-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let vol = root.join("vol");
        std::fs::create_dir_all(vol.join(r"Program Files\GpuVM Agent")).unwrap();
        std::fs::write(vol.join(r"Program Files\GpuVM Agent\gpuvm-agent.exe"), b"abc").unwrap();
        let keys = vec![r"Program Files\GpuVM Agent\gpuvm-agent.exe".to_string(), r"Program Files\Sunshine\sunshine.exe".to_string()];
        let stamp = guest_stamp(&vol, &keys).unwrap();
        assert_eq!(stamp[&keys[0]], json!("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"));
        assert!(stamp[&keys[1]].is_null(), "a file that isn't there");

        let host = root.join("host");
        std::fs::create_dir_all(&host).unwrap();
        std::fs::write(host.join("sunshine.exe"), b"host file").unwrap();
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(vol.join(r"Program Files\Sunshine")).arg(&host).output().map(|o| o.status.success()).unwrap_or(false);
        assert!(made, "the test could not create a junction");
        assert!(guest_stamp(&vol, &keys).unwrap_err().contains("is a link"));
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(all(test, feature = "fake-platform"))]
mod layers {
    use super::*;
    use crate::hcs::fake_platform as fake;

    struct Env {
        root: std::path::PathBuf,
        dir: std::path::PathBuf,
        _fake: fake::Fake,
    }

    // A template with one layer. Its Windows account isn't known, so an update stops before it makes a copy.
    fn env() -> Env {
        let fake = fake::install();
        let root = fake.dir.join("machines");
        let dir = root.join(".templates").join("tpl");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tpl.vhdx"), b"layer").unwrap();
        state::write(&dir.join("template.json"), &json!({ "streaming": { "provider": "sunshine" }, "layers": ["tpl.vhdx"] })).unwrap();
        Env { root, dir, _fake: fake }
    }

    impl Env {
        fn machine(&self, name: &str, parent: &Path) -> machine::Machine {
            let dir = self.root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("disk.vhdx"), b"disk").unwrap();
            fake::set_disk_parent(&dir.join("disk.vhdx"), parent);
            let m = machine::Machine { name: name.into(), dir, memory_mb: 4096, cpus: 2, mac: "00-15-5D-01-02-03".into(), gpu: None, services: Vec::new(), isolated: true,
                ip: None, endpoint: None, vm_id: None, system: Some(machine::new_system_id()), disks: Vec::new(), repair_off: false };
            m.save().unwrap();
            m
        }

        fn update(&self) -> (String, String) {
            let t = templates::read(&self.root, "tpl").unwrap();
            let id = json!(1);
            let mut out = Vec::new();
            let e = add_layer(&self.root, &t, &Map::new(), &mut Ctx::new(&id, &mut out)).unwrap_err();
            (e, String::from_utf8_lossy(&out).into_owned())
        }

        fn failure(&self) -> String {
            failure(&self.dir).expect("the failure is recorded").1
        }
    }

    #[test]
    fn an_update_that_fails_leaves_the_template_as_it_was_and_says_why() {
        let env = env();
        // What an update that was cut short left: its disk half made, and one in place but never listed.
        std::fs::write(env.dir.join("tpl.1.vhdx"), b"unlisted").unwrap();
        set_read_only(&env.dir.join("tpl.1.vhdx"), true);
        std::fs::write(env.dir.join("tpl.1.building.vhdx"), b"half").unwrap();
        state::write(&env.dir.join("updating.json"), &json!({ "pid": std::process::id(), "startedAt": "2020-01-01T00:00:00Z", "copy": "tpl-update" })).unwrap();
        let before = std::fs::read(env.dir.join("template.json")).unwrap();
        let (e, said) = env.update();
        assert_eq!(e, "GpuVM doesn't know the Windows account of the template 'tpl', so it can't update it.");
        assert_eq!(env.failure(), e);
        assert_eq!(said, "", "nothing was started");
        assert_eq!(std::fs::read(env.dir.join("template.json")).unwrap(), before);
        let mut left: Vec<String> = std::fs::read_dir(&env.dir).unwrap().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["template.json", "tpl.vhdx", "update-failed.json"]);
    }

    #[test]
    fn a_machine_with_the_copys_name_that_isnt_an_update_is_left_alone() {
        let env = env();
        let mut meta = js::read(&env.dir.join("template.json")).unwrap();
        meta["guest"] = json!({ "user": "someone" });
        state::write(&env.dir.join("template.json"), &meta).unwrap();
        let m = env.machine("tpl-update", &env.dir.join("tpl.vhdx"));
        for saved in [None, Some(json!({ "name": "tpl-update" })), Some(json!({ "templateUpdate": { "template": "other", "run": "x" } }))] {
            if let Some(saved) = saved {
                state::save(&env.root, "tpl-update", &saved).unwrap();
            }
            let (e, _) = env.update();
            assert_eq!(e, "A machine called 'tpl-update' exists and isn't an update of 'tpl'; rename it so the template can be updated.");
            assert_eq!(env.failure(), e);
            assert!(m.disk().exists() && machine::load(&env.root, "tpl-update").is_ok());
            assert!(!env.dir.join("updating.json").exists());
        }
    }

    #[test]
    fn a_second_update_of_a_template_touches_nothing_of_the_first() {
        let env = env();
        let mark = json!({ "pid": std::process::id(), "startedAt": time::utc_iso(std::time::SystemTime::now()), "copy": "tpl-update", "run": "first" });
        state::write(&env.dir.join("updating.json"), &mark).unwrap();
        std::fs::write(env.dir.join("tpl.1.building.vhdx"), b"the first's").unwrap();
        assert_eq!(env.update().0, "The template 'tpl' is already being updated.");
        assert_eq!(js::read(&env.dir.join("updating.json")).unwrap(), mark);
        assert!(env.dir.join("tpl.1.building.vhdx").exists());
        assert!(!env.dir.join("update-failed.json").exists());
    }

    // template.json put back from a backup no longer lists the newest layer, and a machine made on it is still there.
    #[test]
    fn an_unlisted_disk_a_machine_uses_survives_the_update_that_refuses_it() {
        let env = env();
        let used = env.dir.join("tpl.1.vhdx");
        std::fs::write(&used, b"a machine's Windows").unwrap();
        set_read_only(&used, true);
        env.machine("m1", &used);
        for _ in 0..2 {
            let (e, _) = env.update();
            assert_eq!(e, "The template 'tpl' has a disk tpl.1.vhdx that it doesn't list and a machine uses; GpuVM leaves it alone.");
            assert_eq!(std::fs::read(&used).unwrap(), b"a machine's Windows");
            assert!(std::fs::metadata(&used).unwrap().permissions().readonly());
        }
        set_read_only(&used, false);
    }
}

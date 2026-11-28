// Saving a machine as a template, and deciding which templates need this GpuVM's Sunshine and agent. Adding the new
// layer itself (a temporary copy that installs them inside Windows) still runs in the module.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::points;
use super::power::{self, power_state};
use super::templates::{self, bundled_stamp, file_hash, stale, WINGET_KEY};
use super::transfer::{chain_bytes, now, remove_agent_secret};
use crate::core::{acl, gb, json as js, paths, round, state, time, volume};
use crate::hcs::{disk, machine};
use crate::worker::{only, pattern_error, Args, Ctx, PASS};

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
        let mut cur = volume.to_path_buf();
        for part in Path::new(key).components() {
            cur.push(part);
            if volume::is_link(&cur) {
                return Err(format!("The VM's disk has a link at {}; nothing is written through it so nothing lands outside the VM.", cur.display()));
            }
            if !cur.exists() {
                break;
            }
        }
        let path = volume.join(key);
        stamp.insert(key.clone(), if path.is_file() { json!(file_hash(&path)) } else { Value::Null });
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
        remove_agent_secret(vol)?;
        if keys.is_empty() { Value::Null } else { Value::Object(guest_stamp(vol, &keys)?) }
    };
    ctx.progress("Giving back the space Windows no longer uses");
    disk::compact(&target)?;
    set_read_only(&target, true);
    let streaming = match saved["streaming"].as_object() {
        Some(s) => Value::Object(s.iter().filter(|(k, _)| !["pairedClient", "pairedAt"].iter().any(|x| x.eq_ignore_ascii_case(k))).map(|(k, v)| (k.clone(), v.clone())).collect()),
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

pub fn create(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "VMName", "ShutdownIfRunning", "Confirm", "WhatIf"])?;
    let name = args.get("Name").and_then(Value::as_str).unwrap_or_default();
    if !paths::valid_name(name) {
        return Err(pattern_error("Name", name, r"^[\w-]{1,40}$"));
    }
    let vm_name = args.get("VMName").and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or("Cannot bind argument to parameter 'VMName' because it is an empty string.")?;
    let root = paths::default_root()?;
    machine::load(&root, vm_name).map_err(|_| format!("GpuVM was unable to find a virtual machine with name \"{vm_name}\"."))?;
    let saved = state::load(&root, vm_name)?;
    if saved["disposable"].is_object() {
        return Err("A disposable machine can't be saved as a template. Keep it first to do that.".into());
    }
    let m = machine::load(&root, vm_name).map_err(|_| format!("GpuVM was unable to find a virtual machine with name \"{vm_name}\"."))?;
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
        return Err(PASS.into());
    }
    if was_running {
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

// Update-GpuVMTemplate answers here when there is nothing to add; a template that needs its layer goes to the module.
pub fn update(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Stale", "Force", "Confirm", "WhatIf"])?;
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
    let bundled = bundled_stamp();
    let mut said: Vec<(bool, String)> = Vec::new();
    for n in names {
        let t = match templates::read(&root, &n) {
            Ok(t) => t,
            Err(e) if name.is_some() => return Err(e),
            Err(e) => {
                said.push((true, e));
                continue;
            }
        };
        match decide(&n, &t.meta, &t.dir, &bundled, name.is_some(), force) {
            Step::Skip => {}
            Step::Fail(e) => return Err(e),
            Step::Say(text) => said.push((false, text)),
            Step::Warn(text) => said.push((true, text)),
            // This one gets a new layer: the whole request runs in the module, which says all of the above itself.
            Step::Layer => return Err(PASS.into()),
        }
    }
    for (warning, text) in said {
        if warning { ctx.warning(&text) } else { ctx.progress(&text) }
    }
    Ok(Vec::new())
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
            let window = if ["allocate", "insufficient system resources", "memory"].iter().any(|w| lower.contains(w)) { 60 } else { 24 * 60 };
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
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// Work inside a running machine through GpuVM's agent: catalog apps, the administrator prompt and the machine's
// Windows account. What runs in the machine is the guest\run scripts, embedded here.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::power::{self, power_state};
use crate::core::{broker, gb, guest, json as js, paths, state};
use crate::hcs::machine::{self, Machine};
use crate::worker::{only, Args, Ctx};

const READY: &str = include_str!("../../../../guest/run/ready.ps1");
const RUN_AS_USER: &str = include_str!("../../../../guest/run/run-as-user.ps1");
const APPS_INSTALLED: &str = include_str!("../../../../guest/run/app-installed.ps1");
const APP_INSTALL: &str = include_str!("../../../../guest/run/app-install.ps1");
const APP_UNINSTALL: &str = include_str!("../../../../guest/run/app-uninstall.ps1");
const PROMPT_ANSWER: &str = include_str!("../../../../guest/run/admin-prompt-answer.ps1");
const SHARED_DISK_SETUP: &str = include_str!("../../../../guest/run/shared-disk-setup.ps1");
const SHARED_DISK_CLOSE: &str = include_str!("../../../../guest/run/shared-disk-close.ps1");
const BOOT_TIME: &str = include_str!("../../../../guest/run/boot-time.ps1");
const AGENT_REMOVAL: &str = include_str!("../../../../guest/run/agent-removal.ps1");
const AGENT_INSTALLER: &str = include_str!("../../../../guest/agent/install.ps1");
const FOLDERS: &str = include_str!("../../../../guest/run/folders.ps1");
const EXPLORER_SELECTION: &str = include_str!("../../../../guest/run/explorer-selection.ps1");
const CLIPBOARD: &str = include_str!("../../../../guest/run/clipboard.ps1");
const ADMIN_PROMPT_DIR: &str = r"C:\Program Files\GpuVM\AdminPrompt";
// Invoke-Guest's own limit: the longest a guest script may run.
const GUEST_TIMEOUT: u64 = 585;

pub fn name_arg<'a>(args: &'a Args, key: &str) -> Result<&'a str, String> {
    args.get(key).and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or_else(|| format!("Cannot bind argument to parameter '{key}' because it is an empty string."))
}

pub fn not_found(name: &str) -> String {
    crate::fault::not_found(name)
}

pub fn load_vm(root: &Path, name: &str) -> Result<Machine, String> {
    if !paths::valid_name(name) {
        return Err(not_found(name));
    }
    machine::load(root, name).map_err(|_| not_found(name))
}

// The module's Get-GpuVMState: the machine must exist before its state file is read.
pub fn load_state(root: &Path, name: &str) -> Result<Value, String> {
    load_vm(root, name)?;
    state::load(root, name)
}

// PowerShell's [string] of a value that came from JSON.
pub fn ps_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

// A [string[]] parameter: one text or a list of them.
pub fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a.iter().map(ps_string).collect(),
        Some(Value::Null) | None => Vec::new(),
        Some(one) => vec![ps_string(one)],
    }
}

fn list_of(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::Null => Vec::new(),
        one => vec![one.clone()],
    }
}

// Test-GuestHeartbeat: the agent answers.
pub fn agent_up(name: &str) -> bool {
    broker::agent(name, "sys.info", json!({}), 10).is_ok()
}

fn announce(ctx: &mut Ctx, last: &mut Option<String>, message: &str) {
    if last.as_deref() != Some(message) {
        ctx.progress(message);
        *last = Some(message.to_string());
    }
}

// Wait-GuestReady: Windows answers and its first-time setup is done.
pub fn wait_ready(root: &Path, name: &str, ctx: &mut Ctx, timeout_sec: u64, boot_message: &str) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(timeout_sec);
    let mut announced = None;
    while Instant::now() < deadline {
        if !agent_up(name) {
            // A machine restarting comes back here; one turned off or deleted never answers.
            super::connect::still_on(root, name, false)?;
            announce(ctx, &mut announced, boot_message);
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        let answer = guest::run(name, READY, &[], GUEST_TIMEOUT).unwrap_or_default();
        if answer.len() == 1 && answer[0] == json!(true) {
            return Ok(());
        }
        if answer.len() == 1 && answer[0].as_str().is_some_and(|a| a.eq_ignore_ascii_case("agent")) {
            ctx.warning("GpuVM's agent signs in to this machine, but its first-time setup never finished (the agent took over the sign-in before it did); carrying on without it.");
            return Ok(());
        }
        let message = if answer.is_empty() { boot_message } else { "Windows is finishing its setup (first time only)" };
        announce(ctx, &mut announced, message);
        std::thread::sleep(Duration::from_secs(3));
    }
    ctx.warning("The VM's first-time setup is taking longer than usual; carrying on anyway.");
    Ok(())
}

// Assert-VMCanStart and Start-VM: the memory it needs, its network, and the GPU's power turn until Windows answers.
pub fn start(root: &Path, name: &str, ctx: &mut Ctx) -> Result<(), String> {
    let m = load_vm(root, name)?;
    if power_state(&m) == "Off" {
        power::assert_free_memory(gb(m.memory_mb << 20), 0.0)?;
    }
    if let Ok(saved) = state::load(root, name) {
        power::sync_isolation(root, name, Some(&saved), ctx)?;
    }
    ctx.progress("Starting");
    power::transition(&m, true, ctx, |ctx| power::start_machine(root, name, ctx))
}

fn start_for_app(root: &Path, name: &str, ctx: &mut Ctx) -> Result<(), String> {
    let saved = load_state(root, name)?;
    if !js::truthy(&saved["guest"]) {
        return Err("Save the VM's Windows password so GpuVM can install apps.".into());
    }
    if power_state(&load_vm(root, name)?) == "Off" {
        start(root, name, ctx)?;
    }
    wait_ready(root, name, ctx, 1800, "Waiting for Windows")
}

pub fn catalog_ids() -> Vec<String> {
    catalog().map(|c| c.keys().cloned().collect()).unwrap_or_default()
}

fn catalog() -> Result<Map<String, Value>, String> {
    let c = js::read(&paths::repo_root().join("apps").join("catalog.json"))?;
    Ok(c["apps"].as_object().cloned().unwrap_or_default())
}

// The catalog read with ConvertFrom-Json -AsHashtable matches ids exactly, case included.
fn lookup<'a>(catalog: &'a Map<String, Value>, id: &str) -> Option<&'a Value> {
    catalog.get(id)
}

fn has(list: &[String], id: &str) -> bool {
    list.iter().any(|x| x.eq_ignore_ascii_case(id))
}

fn update_installed(root: &Path, name: &str, installed: &[String], removed: &[String], replace: bool) -> Result<(), String> {
    let mut saved = load_state(root, name)?;
    let next: Vec<String> = if replace {
        installed.to_vec()
    } else {
        let current = list_of(&saved["installedApps"]).into_iter().filter(js::truthy).map(|v| ps_string(&v));
        current.chain(installed.iter().cloned()).filter(|id| !has(removed, id)).collect()
    };
    let mut unique: Vec<String> = Vec::new();
    for id in next {
        if !unique.contains(&id) {
            unique.push(id);
        }
    }
    saved["installedApps"] = json!(unique);
    state::save(root, name, &saved)
}

fn guest_installed(name: &str, catalog: &Map<String, Value>) -> Result<Vec<String>, String> {
    let places: Map<String, Value> = catalog.iter().map(|(id, e)| (id.clone(), json!(list_of(&e["installed"])))).collect();
    let found = guest::run(name, APPS_INSTALLED, &[Value::Object(places)], GUEST_TIMEOUT)?;
    Ok(found.iter().map(ps_string).filter(|id| catalog.keys().any(|k| k.eq_ignore_ascii_case(id))).collect())
}

fn detail_of(result: &Value) -> String {
    ps_string(&result["detail"]).chars().take(200).collect()
}

pub fn install_apps(root: &Path, name: &str, apps: &[String], ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    let catalog = catalog()?;
    let mut out = Vec::new();
    for id in apps {
        let entry = lookup(&catalog, id).ok_or_else(|| format!("The app '{id}' isn't in the catalog."))?;
        if !js::truthy(&entry["signer"]) && !js::truthy(&entry["sha256"]) {
            return Err(format!("The app '{id}' has no signer or hash: it can't be verified."));
        }
        let app = ps_string(&entry["name"]);
        ctx.progress(&format!("Installing {app}"));
        let result = guest::run(name, APP_INSTALL, &[entry.clone(), json!(RUN_AS_USER)], GUEST_TIMEOUT)?.pop().unwrap_or(Value::Null);
        let status = ps_string(&result["status"]);
        let detail = detail_of(&result);
        match status.to_lowercase().as_str() {
            "present" => ctx.progress(&format!("{app} was already installed")),
            "installed" => ctx.progress(&format!("{app} installed")),
            "unsigned" => ctx.warning(&format!("{app} wasn't installed: the installer isn't signed by {} ({detail}).", ps_string(&entry["signer"]))),
            _ => ctx.warning(&format!("Installing {app} didn't go well ({detail}).")),
        }
        if status.eq_ignore_ascii_case("installed") || status.eq_ignore_ascii_case("present") {
            update_installed(root, name, std::slice::from_ref(id), &[], false)?;
        }
        out.push(json!({ "app": id, "name": entry["name"], "status": status }));
    }
    Ok(out)
}

fn uninstall_apps(root: &Path, name: &str, apps: &[String], ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    let catalog = catalog()?;
    let mut out = Vec::new();
    for id in apps {
        let entry = lookup(&catalog, id).ok_or_else(|| format!("The app '{id}' isn't in the catalog."))?;
        if !js::truthy(&entry["uninstall"]) {
            return Err(format!("The app '{id}' doesn't know how to uninstall itself."));
        }
        let app = ps_string(&entry["name"]);
        ctx.progress(&if js::truthy(&entry["uninstall"]["interactive"]) { format!("Finish uninstalling {app} in the VM's window") } else { format!("Uninstalling {app}") });
        let result = guest::run(name, APP_UNINSTALL, &[entry.clone(), json!(RUN_AS_USER)], GUEST_TIMEOUT)?.pop().unwrap_or(Value::Null);
        let status = ps_string(&result["status"]);
        let detail = detail_of(&result);
        match status.to_lowercase().as_str() {
            "absent" => ctx.progress(&format!("{app} wasn't installed")),
            "uninstalled" => ctx.progress(&format!("{app} uninstalled")),
            _ => ctx.warning(&format!("Couldn't uninstall {app} ({detail}).")),
        }
        if status.eq_ignore_ascii_case("uninstalled") || status.eq_ignore_ascii_case("absent") {
            update_installed(root, name, &[], std::slice::from_ref(id), false)?;
        }
        out.push(json!({ "app": id, "name": entry["name"], "status": status }));
    }
    Ok(out)
}

fn apps_arg(args: &Args) -> Result<Vec<String>, String> {
    let apps = strings(args.get("App"));
    if apps.is_empty() {
        return Err("Cannot bind argument to parameter 'App' because it is an empty array.".into());
    }
    Ok(apps)
}

fn whatif(args: &Args) -> bool {
    args.get("WhatIf").is_some_and(js::truthy)
}

pub fn installed_apps(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name"])?;
    let name = name_arg(args, "Name")?;
    let root = paths::default_root()?;
    let saved = load_state(&root, name)?;
    let catalog = catalog()?;
    let mut installed: Vec<String> = list_of(&saved["installedApps"]).iter().filter(|v| js::truthy(v)).map(ps_string).collect();
    if js::truthy(&saved["guest"]) && power_state(&load_vm(&root, name)?) == "Running" && agent_up(name) {
        if let Ok(found) = guest_installed(name, &catalog) {
            installed = found;
            let _ = update_installed(&root, name, &installed, &[], true);
        }
    }
    Ok(installed.iter().filter_map(|id| lookup(&catalog, id).map(|e| json!({ "id": id, "name": e["name"] }))).collect())
}

// A reinstall installs again only what its uninstall removed; an app whose uninstall failed is reported as it is.
fn reinstall_split(removed: Vec<Value>) -> (Vec<String>, Vec<Value>) {
    let gone = |r: &Value| ["uninstalled", "absent"].iter().any(|s| ps_string(&r["status"]).eq_ignore_ascii_case(s));
    let again = removed.iter().filter(|r| gone(r)).map(|r| ps_string(&r["app"])).collect();
    (again, removed.into_iter().filter(|r| !gone(r)).collect())
}

pub fn install_app(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "App", "Reinstall"])?;
    let name = name_arg(args, "Name")?;
    let mut apps = apps_arg(args)?;
    let root = paths::default_root()?;
    start_for_app(&root, name, ctx)?;
    let mut out = Vec::new();
    if args.get("Reinstall").is_some_and(js::truthy) {
        let (again, failed) = reinstall_split(uninstall_apps(&root, name, &apps, ctx)?);
        apps = again;
        out.extend(failed);
        if apps.is_empty() {
            return Ok(out);
        }
    }
    out.extend(install_apps(&root, name, &apps, ctx)?);
    Ok(out)
}

pub fn uninstall_app(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "App", "Confirm", "WhatIf"])?;
    let name = name_arg(args, "Name")?;
    let apps = apps_arg(args)?;
    if whatif(args) {
        return Ok(Vec::new());
    }
    let root = paths::default_root()?;
    start_for_app(&root, name, ctx)?;
    uninstall_apps(&root, name, &apps, ctx)
}

// The guest's GpuVM items (sys.kvp), as the module's Get-GuestKvpJson reads them: short JSON, or nothing.
fn kvp_json(name: &str, key: &str) -> Value {
    let Ok(reply) = broker::agent(name, "sys.kvp", json!({ "op": "get", "key": key }), 5) else { return Value::Null };
    let text = ps_string(&reply["value"]);
    if text.is_empty() || text.encode_utf16().count() > 2048 {
        return Value::Null;
    }
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

struct Prompt {
    id: i64,
    nonce: Option<String>,
}

fn prompt_state(root: &Path, name: &str) -> Result<Option<Prompt>, String> {
    if power_state(&load_vm(root, name)?) != "Running" {
        return Ok(None);
    }
    Ok(parse_prompt(&kvp_json(name, "GpuVMAdminPrompt")))
}

// What the guest published, kept only in shape: an open prompt with a positive id, and a 32-hex one-time code.
fn parse_prompt(field: &Value) -> Option<Prompt> {
    if !field.is_object() || field["open"] != json!(true) {
        return None;
    }
    let id = ps_string(&field["id"]).trim().parse::<i32>().ok().filter(|&i| i > 0)?;
    let nonce = field["nonce"].as_str().filter(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).map(str::to_string);
    Some(Prompt { id: id as i64, nonce })
}

fn send_prompt_answer(name: &str, answer: &str, id: i64, nonce: &str) -> Result<Option<String>, String> {
    let value = json!({ "id": id, "nonce": nonce, "answer": answer }).to_string();
    broker::agent(name, "sys.kvp", json!({ "op": "set", "key": "GpuVMAdminPromptAnswer", "value": value }), 10)?;
    // The machine answers once it has read the prompt, which can take a minute while the picture is being sent.
    let deadline = Instant::now() + Duration::from_secs(95);
    let mut result = None;
    while Instant::now() < deadline {
        let ack = kvp_json(name, "GpuVMAdminPromptAnswered");
        if let Some(o) = ack.as_object() {
            if o.contains_key("nonce") && o.contains_key("result") && ps_string(&ack["nonce"]) == nonce {
                result = Some(guest::text(&ack["result"], 120));
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = broker::agent(name, "sys.kvp", json!({ "op": "remove", "key": "GpuVMAdminPromptAnswer" }), 10);
    Ok(result)
}

pub fn resolve_admin_prompt(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Answer", "PromptId"])?;
    let name = name_arg(args, "Name")?;
    let answer = name_arg(args, "Answer")?;
    if !["Allow", "Deny"].iter().any(|a| a.eq_ignore_ascii_case(answer)) {
        return Err(format!("Cannot validate argument on parameter 'Answer'. The argument \"{answer}\" does not belong to the set \"Allow,Deny\" specified by the ValidateSet attribute. Supply an argument that is in the set and then try the command again."));
    }
    // [int] as PowerShell binds it: a list of one is its item, halves round to even, text is parsed.
    let raw = match args.get("PromptId") {
        Some(Value::Array(a)) if a.len() == 1 => a[0].clone(),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    let prompt_id = super::library::ps_int(&raw).map_err(|e| format!("Cannot process argument transformation on parameter 'PromptId'. {e}"))?;
    if prompt_id < 1 {
        return Err(format!("Cannot validate argument on parameter 'PromptId'. The {prompt_id} argument is less than the minimum allowed range of 1. Supply an argument that is greater than or equal to 1 and then try the command again."));
    }
    let reply = if answer.eq_ignore_ascii_case("Allow") { "yes" } else { "no" };
    let changed = || "The prompt changed or closed. Check the new one before answering.".to_string();
    let root = paths::default_root()?;
    let open = prompt_state(&root, name)?.filter(|p| p.id == prompt_id).ok_or_else(changed)?;
    let mut result = match &open.nonce {
        Some(nonce) => send_prompt_answer(name, reply, prompt_id, nonce)?.filter(|r| !r.is_empty()),
        None => None,
    };
    if result.is_none() {
        let saved = load_state(&root, name)?;
        if !js::truthy(&saved["guest"]) {
            return Err(format!("GpuVM doesn't have the Windows password for '{name}'."));
        }
        let out = guest::run(name, PROMPT_ANSWER, &[json!(reply), json!(prompt_id), json!(ADMIN_PROMPT_DIR)], GUEST_TIMEOUT)?;
        result = Some(guest::text(out.last().unwrap_or(&Value::Null), 120));
    }
    let result = result.unwrap_or_default();
    if result.eq_ignore_ascii_case("changed") {
        return Err(changed());
    }
    if !result.eq_ignore_ascii_case("done") {
        return Err(format!("Couldn't answer the prompt: {result}"));
    }
    Ok(vec![json!({ "name": name, "answer": answer })])
}

// ConvertFrom-SecureString without a key: the text's UTF-16 bytes under the user's DPAPI key, as hex.
#[cfg(test)]
fn protect(text: &str) -> Result<String, String> {
    crate::core::secure::protect(text)
}

pub fn set_guest_credential(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Credential"])?;
    let name = name_arg(args, "Name")?;
    // The bridge made a credential of {user, password} only; anything else made PowerShell ask for one, which no one
    // can answer here.
    let credential = match args.get("Credential") {
        None | Some(Value::Null) => return Err("Cannot bind argument to parameter 'Credential' because it is null.".into()),
        Some(Value::Object(c)) if c.contains_key("user") && c.contains_key("password") => c,
        Some(_) => return Err("Cannot process argument transformation on parameter 'Credential'. A credential with a user and a password is needed.".into()),
    };
    let (user, password) = (ps_string(&credential["user"]), ps_string(&credential["password"]));
    let (user, password) = (user.as_str(), password.as_str());
    let root = paths::default_root()?;
    super::guest_password::save(&root, name, user, password)?;
    Ok(vec![json!({ "name": name, "guestCredential": true })])
}

pub fn boot_time(name: &str) -> Result<String, String> {
    Ok(guest::text(guest::run(name, BOOT_TIME, &[], GUEST_TIMEOUT)?.first().unwrap_or(&Value::Null), 40))
}

fn agent_removal(name: &str) -> Result<Value, String> {
    Ok(guest::run(name, AGENT_REMOVAL, &[json!(AGENT_INSTALLER)], GUEST_TIMEOUT)?.pop().unwrap_or(Value::Null))
}

fn reboot_needed(r: &Value) -> bool {
    r.is_object() && js::truthy(&r["rebootNeeded"])
}

// After the restart the removal runs again to delete the user and its profile; false when that is left for later.
pub fn complete_agent_removal(root: &Path, name: &str, boot_before: &str, ctx: &mut Ctx) -> Result<bool, String> {
    if !boot_before.is_empty() {
        let deadline = Instant::now() + Duration::from_secs(600);
        while Instant::now() < deadline {
            if boot_time(name).is_ok_and(|now| !now.is_empty() && now != boot_before) {
                break;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        wait_ready(root, name, ctx, 1800, "Waiting for Windows")?;
    }
    let r = match agent_removal(name) {
        Ok(r) => r,
        Err(e) => {
            ctx.warning(&format!("Couldn't finish removing the agent inside '{name}': {e}"));
            return Ok(false);
        }
    };
    let signed_in = list_of(&r["notes"]).iter().any(|n| ps_string(n).to_lowercase().contains("signed in"));
    Ok(!(reboot_needed(&r) && signed_in))
}

fn uninstall_agent_in(root: &Path, name: &str, ctx: &mut Ctx) -> Result<Value, String> {
    let saved = load_state(root, name)?;
    let vm = load_vm(root, name)?;
    let mut pending = false;
    if power_state(&vm) == "Running" {
        if js::truthy(&saved["guest"]) {
            ctx.progress("Removing the agent from the machine");
            let removed = (|| -> Result<bool, String> {
                let boot = boot_time(name).unwrap_or_default();
                let r = agent_removal(name)?;
                if reboot_needed(&r) {
                    ctx.progress("Restarting Windows in the machine to finish");
                    let _ = guest::run(name, "Restart-Computer -Force", &[], GUEST_TIMEOUT);
                    return complete_agent_removal(root, name, &boot, ctx);
                }
                Ok(true)
            })();
            match removed {
                Ok(done) => pending = !done,
                Err(e) => {
                    ctx.warning(&format!("Couldn't remove the agent inside '{name}': {e}"));
                    pending = true;
                }
            }
        }
    } else {
        ctx.warning(&format!("'{name}' is off: the agent's user is removed the next time the machine is opened."));
        pending = true;
    }
    let mut saved = load_state(root, name)?;
    if let Some(o) = saved.as_object_mut() {
        o.shift_remove("agent");
        o.shift_remove("use");
        if pending {
            o.insert("agentRemovalPending".into(), json!(true));
        } else {
            o.shift_remove("agentRemovalPending");
        }
    }
    state::save(root, name, &saved)?;
    Ok(json!({ "name": name, "removalPending": pending }))
}

pub fn uninstall_agent(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name"])?;
    let name = name_arg(args, "Name")?;
    let root = paths::default_root()?;
    uninstall_agent_in(&root, name, ctx).map(|v| vec![v])
}

fn in_set(param: &str, value: &str, set: &[&str]) -> Result<(), String> {
    if set.iter().any(|s| s.eq_ignore_ascii_case(value)) {
        return Ok(());
    }
    Err(format!("Cannot validate argument on parameter '{param}'. The argument \"{value}\" does not belong to the set \"{}\" specified by the ValidateSet attribute. Supply an argument that is in the set and then try the command again.", set.join(",")))
}

pub fn set_use(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Use"])?;
    let name = name_arg(args, "Name")?;
    let usage = name_arg(args, "Use")?;
    in_set("Use", usage, &["agent", "none"])?;
    set_use_in(&paths::default_root()?, name, usage, ctx)
}

fn set_use_in(root: &Path, name: &str, usage: &str, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    let root = root.to_path_buf();
    let saved = load_state(&root, name)?;
    if usage.eq_ignore_ascii_case("none") {
        if js::truthy(&saved["agent"]) {
            uninstall_agent_in(&root, name, ctx)?;
        }
        let mut saved = load_state(&root, name)?;
        if let Some(o) = saved.as_object_mut() {
            o.shift_remove("use");
        }
        state::save(&root, name, &saved)?;
        return Ok(vec![json!({ "name": name, "use": "none" })]);
    }
    let mut saved = saved;
    saved["use"] = json!("agent");
    if saved["config"]["vm"]["network"]["isolation"] == json!(false) {
        saved["config"]["vm"]["network"]["isolation"] = json!(true);
    }
    let user = match &saved["agent"]["signInAs"] {
        v if js::truthy(v) => v.clone(),
        _ => json!("agent"),
    };
    state::save(&root, name, &saved)?;
    power::sync_isolation(&root, name, Some(&saved), ctx)?;
    if power_state(&load_vm(&root, name)?) == "Running" {
        let installed = super::agent_setup::install(&root, name, &ps_string(&user), ctx)?;
        return Ok(vec![json!({ "name": name, "use": "agent", "agent": installed })]);
    }
    let mut saved = load_state(&root, name)?;
    if !js::truthy(&saved["agent"]) {
        saved["agent"] = json!({});
    }
    saved["agent"]["pending"] = json!(true);
    saved["agent"]["signInAs"] = user;
    state::save(&root, name, &saved)?;
    ctx.warning(&format!("'{name}' is off: the agent is installed the next time this runs with the machine on."));
    Ok(vec![json!({ "name": name, "use": "agent", "pending": true })])
}

pub fn set_agent_user(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "User"])?;
    let name = name_arg(args, "Name")?;
    let user = name_arg(args, "User")?;
    in_set("User", user, &["agent", "own"])?;
    let root = paths::default_root()?;
    let mut saved = load_state(&root, name)?;
    if !js::truthy(&saved["agent"]) {
        return Err(format!("'{name}' doesn't have GpuVM's agent. Set its use to Agent first."));
    }
    if power_state(&load_vm(&root, name)?) == "Running" {
        let installed = super::agent_setup::install(&root, name, user, ctx)?;
        return Ok(vec![json!({ "name": name, "user": user, "restarted": installed["restarted"] })]);
    }
    saved["agent"]["signInAs"] = json!(user);
    saved["agent"]["pending"] = json!(true);
    state::save(&root, name, &saved)?;
    ctx.warning(&format!("'{name}' is off: the change is made the next time the agent is installed with the machine on."));
    Ok(vec![json!({ "name": name, "user": user, "pending": true })])
}

// A shared disk on a running machine: online with a drive letter (and Steam's library for games). The letter, or "".
pub fn init_shared_disk(vm: &str, disk: &str, purpose: &str, ctx: &mut Ctx) -> Result<String, String> {
    let label: String = disk.chars().take(32).collect();
    let r = guest::run(vm, SHARED_DISK_SETUP, &[json!(label), json!(purpose)], GUEST_TIMEOUT)?.pop().unwrap_or(Value::Null);
    let status = ps_string(&r["status"]);
    let mut letter = ps_string(&r["letter"]);
    if !(letter.len() == 1 && letter.as_bytes()[0].is_ascii_alphabetic()) {
        letter.clear();
    }
    if status.eq_ignore_ascii_case("ready") {
        ctx.progress(&format!("Disk '{disk}' at {letter}: inside the VM"));
    } else {
        ctx.warning(&format!("The VM doesn't show the disk '{disk}' yet."));
    }
    match ps_string(&r["steam"]).to_lowercase().as_str() {
        "registered" => ctx.progress(&format!("Steam library at {letter}:\\SteamLibrary")),
        "link" => ctx.warning(&format!("The disk '{disk}' has a link in SteamLibrary (left by another machine); it won't be added to Steam. Check it before using it.")),
        "running" => ctx.warning(&format!("Steam couldn't be closed in the VM (is a game open?): close it and connect the disk again to add {letter}:\\SteamLibrary to its libraries.")),
        _ => {}
    }
    Ok(letter)
}

// Windows in the machine takes the disk offline (flushed and closed); false while a program uses it.
pub fn close_shared_disk(vm: &str, disk: &str) -> Result<bool, String> {
    let label: String = disk.chars().take(32).collect();
    let out = guest::run(vm, SHARED_DISK_CLOSE, &[json!(label)], GUEST_TIMEOUT)?;
    Ok(match out.as_slice() {
        [] => false,
        [one] => js::truthy(one),
        _ => true,
    })
}

// Split-Path -Leaf of a full path.
fn leaf(path: &str) -> String {
    let last = path.trim_end_matches('\\').rsplit('\\').next().unwrap_or_default();
    if last.ends_with(':') { String::new() } else { last.to_string() }
}

fn plain_guest_path(p: &str) -> bool {
    let b = p.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return false;
    }
    !p.split('\\').skip(1).any(|part| part == "." || part == "..")
}

pub fn explorer_selection(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name"])?;
    let name = name_arg(args, "Name")?;
    let root = paths::default_root()?;
    let saved = load_state(&root, name)?;
    if !js::truthy(&saved["guest"]) {
        return Err(format!("Save the Windows password of '{name}' to send from it."));
    }
    if power_state(&load_vm(&root, name)?) != "Running" {
        return Err(format!("The VM '{name}' is off."));
    }
    let raw = guest::run(name, EXPLORER_SELECTION, &[json!(FOLDERS)], GUEST_TIMEOUT)?.pop().unwrap_or(Value::Null);
    match guest::text(&raw["state"], 200).to_lowercase().as_str() {
        "nosession" => return Err(format!("Nobody is signed in on the screen of '{name}'.")),
        "ok" => {}
        _ => return Err(format!("'{name}' didn't answer in time; try again.")),
    }
    let found: Vec<String> = list_of(&raw["paths"]).iter().take(1000).map(|p| guest::text(p, 1024)).filter(|p| plain_guest_path(p)).collect();
    let names: Vec<String> = found.iter().map(|p| leaf(p)).collect();
    Ok(vec![json!({ "name": name, "paths": found, "names": names })])
}

// Get-Clipboard -Raw: the text copied on this PC (this process runs in the person's session), or "" without text.
fn host_clipboard_text() -> String {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    // Another program may hold the clipboard for a moment.
    let mut opened = false;
    for _ in 0..10 {
        // SAFETY: opened for no window; closed below, once.
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            opened = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if !opened {
        return String::new();
    }
    let mut text = String::new();
    // SAFETY: the clipboard is open; what it answers stays the clipboard's.
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT) };
    // SAFETY: memory of the clipboard, which can't change while it is open; it answers null for a null.
    let p = unsafe { GlobalLock(handle) } as *const u16;
    if !p.is_null() {
        // SAFETY: the same memory; it says how many bytes it really has, whatever the program that copied it wrote.
        let units = unsafe { std::slice::from_raw_parts(p, GlobalSize(handle) / 2) };
        text = String::from_utf16_lossy(&units[..units.iter().position(|&u| u == 0).unwrap_or(units.len())]);
        // SAFETY: locked above, once, and `text` is a copy.
        unsafe { GlobalUnlock(handle) };
    }
    // SAFETY: opened above, by this thread.
    unsafe { CloseClipboard() };
    text
}

pub fn send_clipboard(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Text", "Image", "Files", "Folder"])?;
    let has = |k: &str| args.contains_key(k);
    let sets = ["Text", "Image", "Files"].iter().filter(|k| has(k)).count();
    if sets > 1 || (has("Folder") && (has("Text") || has("Image"))) {
        return Err("Parameter set cannot be resolved using the specified named parameters. One or more parameters issued cannot be used together or an insufficient number of parameters were provided.".into());
    }
    if has("Folder") && !has("Files") {
        return Err("Cannot bind argument to parameter 'Files' because it is null.".into());
    }
    let name = name_arg(args, "Name")?;
    let (kind, payload, characters) = if args.contains_key("Files") {
        let folder = args.get("Folder").map(ps_string).unwrap_or_else(|| "Received".into());
        if !super::send::folder_ok(&folder) {
            return Err(crate::worker::pattern_error("Folder", &folder, r#"^(?!\.{1,2}$)(?!.*[. ]$)[^\\/:*?"<>|\x00-\x1f]{1,60}$"#));
        }
        ("files", folder.into_bytes(), None)
    } else if !has("Image") {
        // Without -Text, the text copied on this PC.
        let text = match args.get("Text") {
            Some(t) => ps_string(t),
            None => host_clipboard_text(),
        };
        let length = text.encode_utf16().count();
        if length == 0 {
            return Err("There's no copied text on this PC.".into());
        }
        if length > 1 << 20 {
            return Err("The copied text is too long (more than a million characters).".into());
        }
        ("text", text.into_bytes(), Some(length))
    } else {
        let image = ps_string(&args["Image"]);
        if image.encode_utf16().count() > 40 << 20 {
            return Err("The copied image is too large (over 30 MB).".into());
        }
        let bytes = crate::wire::unbase64(&image).ok_or("The copied image isn't valid.")?;
        if !bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
            return Err("The copied image isn't valid.".into());
        }
        ("image", bytes, None)
    };
    let root = paths::default_root()?;
    let saved = load_state(&root, name)?;
    if !js::truthy(&saved["guest"]) {
        return Err("Save the VM's Windows password to paste into it.".into());
    }
    let m = load_vm(&root, name)?;
    if power_state(&m) != "Running" {
        return Err(format!("The VM '{name}' is off."));
    }
    let (mut received, mut received_in, mut sent_payload) = (Vec::new(), String::new(), crate::wire::base64(&payload));
    if kind == "files" {
        let folder = String::from_utf8_lossy(&payload).into_owned();
        let sent = super::send::send(name, &strings(args.get("Files")), None, &folder, &crate::wire::hex(&crate::wire::random::<16>()), ctx)?;
        received = list_of(&sent["items"]);
        received_in = ps_string(&sent["path"]);
        sent_payload = String::new();
    }
    let out = guest::run(name, CLIPBOARD, &[json!(kind), json!(sent_payload), json!(received_in), json!(received), json!(FOLDERS)], GUEST_TIMEOUT)?;
    // The answer passes through a folder the guest's user can write: only its shape is trusted.
    let answer = guest::text(out.first().unwrap_or(&Value::Null), 160);
    match answer.to_lowercase().as_str() {
        "ok" => ctx.progress("Ready in the VM: paste it with Ctrl+V"),
        "nosession" => return Err("No one is signed in on the VM's screen.".into()),
        a if a.starts_with("error:") => {
            crate::server::log(&format!("clipboard: VM {}: {answer}", m.log_id()));
            return Err("The VM couldn't put it on its clipboard; try again.".into());
        }
        _ => {
            crate::server::log(&format!("clipboard: VM {}: {answer}", m.log_id()));
            return Err("The VM didn't answer in time; try again.".into());
        }
    }
    let mut result = json!({ "name": name, "kind": kind });
    if let Some(n) = characters {
        result["characters"] = json!(n);
    }
    if kind == "files" {
        result["items"] = json!(received);
    }
    Ok(vec![result])
}

pub fn transfer_id_ok(id: &str) -> bool {
    (8..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b.to_ascii_lowercase()))
}

// A copy that is running stops when this file appears (Send-GpuVMFile checks it between pieces).
pub fn transfer_marker(id: &str) -> std::path::PathBuf {
    paths::data_root().join("transfers").join(format!("{id}.cancel"))
}

pub fn stop_transfer(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["TransferId"])?;
    let id = name_arg(args, "TransferId")?;
    if !transfer_id_ok(id) {
        return Err(crate::worker::pattern_error("TransferId", id, "^[a-f0-9]{8,32}$"));
    }
    let marker = transfer_marker(id);
    if let Some(dir) = marker.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&marker, "cancel\r\n").map_err(|e| format!("{}: {e}", marker.display()))?;
    Ok(vec![json!({ "transferId": id })])
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_a_prompt_with_or_without_a_code_and_ignores_what_is_out_of_shape() {
        use serde_json::json;
        let p = super::parse_prompt(&json!({ "open": true, "id": 42, "app": "cmd" })).unwrap();
        assert_eq!((p.id, p.nonce), (42, None));
        let p = super::parse_prompt(&json!({ "open": true, "id": 42, "nonce": "a".repeat(32), "reading": true })).unwrap();
        assert_eq!(p.nonce.unwrap(), "a".repeat(32));
        assert!(super::parse_prompt(&json!({ "open": true, "id": "x" })).is_none());
        assert!(super::parse_prompt(&json!({ "open": false, "id": 3 })).is_none());
        assert!(super::parse_prompt(&json!("text")).is_none());
        assert!(super::parse_prompt(&json!({ "open": true, "id": 7, "nonce": "NOT-HEX" })).unwrap().nonce.is_none());
    }

    #[test]
    fn guest_paths_are_plain_and_named_by_their_leaf() {
        assert!(super::plain_guest_path(r"C:\Users\me\a.txt") && super::plain_guest_path(r"d:\x"));
        assert!(!super::plain_guest_path(r"\\server\share") && !super::plain_guest_path(r"C:\a\..\b") && !super::plain_guest_path(r"C:\a\."));
        assert_eq!(super::leaf(r"C:\Users\me\a.txt"), "a.txt");
        assert_eq!(super::leaf(r"C:\"), "");
    }

    #[test]
    fn transfer_ids_match_the_module_pattern() {
        assert!(transfer_id_ok("abcdef12") && transfer_id_ok("ABCDEF12") && transfer_id_ok(&"a".repeat(32)));
        assert!(!transfer_id_ok("abc") && !transfer_id_ok("abcdefg1") && !transfer_id_ok(&"a".repeat(33)));
    }

    use super::*;

    #[test]
    fn string_lists_take_one_or_many() {
        assert_eq!(strings(Some(&json!("steam"))), ["steam"]);
        assert_eq!(strings(Some(&json!(["a", "b"]))), ["a", "b"]);
        assert!(strings(None).is_empty());
        assert_eq!(ps_string(&json!(true)), "True");
        assert_eq!(ps_string(&Value::Null), "");
    }

    #[test]
    fn catalog_ids_match_exactly_and_lists_ignore_case() {
        let c: Map<String, Value> = serde_json::from_value(json!({ "steam": { "name": "Steam" } })).unwrap();
        assert_eq!(lookup(&c, "steam").unwrap()["name"], "Steam");
        assert!(lookup(&c, "Steam").is_none());
        assert!(lookup(&c, "discord").is_none());
        assert!(has(&["Steam".to_string()], "steam"));
    }

    #[test]
    fn protects_text_the_way_convertfrom_securestring_does() {
        let hex = protect("pässword").unwrap();
        assert!(hex.starts_with("01000000d08c9ddf0115d1118c7a00c04fc297eb"), "{hex}");
        assert!(hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    }

    // A machine that is off (its system id has no compute system) with its state, in a folder of its own.
    fn off_machine(tag: &str, saved: Value) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("gpuvm-inside-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("m1");
        std::fs::create_dir_all(&dir).unwrap();
        let m = Machine { name: "m1".into(), dir, memory_mb: 4096, cpus: 2, mac: "00-15-5D-01-02-03".into(), gpu: None, services: Vec::new(), isolated: false,
            ip: None, endpoint: None, vm_id: None, system: Some(format!("gpuvm-m1-{:08x}", std::process::id())), disks: Vec::new(), repair_off: false };
        m.save().unwrap();
        state::save(&root, "m1", &saved).unwrap();
        root
    }

    fn quiet<T>(f: impl FnOnce(&mut Ctx) -> T) -> (T, String) {
        let id = json!(1);
        let mut out = Vec::new();
        let r = f(&mut Ctx::new(&id, &mut out));
        (r, String::from_utf8(out).unwrap())
    }

    #[test]
    fn apps_are_remembered_per_machine_and_the_list_keeps_changes() {
        let root = off_machine("apps", json!({ "name": "m1", "installedApps": ["steam", "", null] }));
        update_installed(&root, "m1", &["vlc".into(), "steam".into()], &[], false).unwrap();
        assert_eq!(load_state(&root, "m1").unwrap()["installedApps"], json!(["steam", "vlc"]));
        update_installed(&root, "m1", &[], &["STEAM".into()], false).unwrap();
        assert_eq!(load_state(&root, "m1").unwrap()["installedApps"], json!(["vlc"]));
        update_installed(&root, "m1", &["7zip".into(), "7zip".into()], &[], true).unwrap();
        assert_eq!(load_state(&root, "m1").unwrap()["installedApps"], json!(["7zip"]), "what the machine says replaces the list");
        assert!(update_installed(&root, "m2", &["vlc".into()], &[], false).is_err(), "another machine isn't touched");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_reinstall_never_installs_over_an_app_whose_uninstall_failed() {
        let removed = vec![
            json!({ "app": "steam", "status": "uninstalled" }),
            json!({ "app": "vlc", "status": "Absent" }),
            json!({ "app": "obs", "status": "failed" }),
        ];
        let (again, failed) = reinstall_split(removed);
        assert_eq!(again, vec!["steam", "vlc"]);
        assert_eq!(failed, vec![json!({ "app": "obs", "status": "failed" })]);
    }

    #[test]
    fn with_the_machine_off_the_agent_use_waits_for_the_next_start_and_isolates_it() {
        let root = off_machine("use", json!({ "name": "m1", "config": { "vm": { "network": { "isolation": false } } }, "agent": { "signInAs": "own" } }));
        let (r, events) = quiet(|ctx| set_use_in(&root, "m1", "agent", ctx));
        assert_eq!(r.unwrap(), vec![json!({ "name": "m1", "use": "agent", "pending": true })]);
        assert!(events.contains("is off: the agent is installed the next time"));
        let s = load_state(&root, "m1").unwrap();
        assert_eq!((s["use"].clone(), s["agent"].clone()), (json!("agent"), json!({ "signInAs": "own", "pending": true })));
        assert_eq!(s["config"]["vm"]["network"]["isolation"], json!(true));
        assert!(load_vm(&root, "m1").unwrap().isolated, "the machine's record follows");

        let (r, events) = quiet(|ctx| set_use_in(&root, "m1", "none", ctx));
        assert_eq!(r.unwrap(), vec![json!({ "name": "m1", "use": "none" })]);
        assert!(events.contains("removed the next time the machine is opened"));
        let s = load_state(&root, "m1").unwrap();
        assert!(s.get("use").is_none() && s.get("agent").is_none());
        assert_eq!(s["agentRemovalPending"], json!(true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_guest_scripts_are_embedded() {
        for s in [READY, RUN_AS_USER, APPS_INSTALLED, APP_INSTALL, APP_UNINSTALL, PROMPT_ANSWER] {
            assert!(s.contains("param(") || s.contains("$path"));
        }
    }
}

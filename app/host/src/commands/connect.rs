// Opening a machine in GpuVM's viewer (Connect-GpuVM): the driver brought up to date and the machine on, Windows signed
// in, the display, Sunshine and its capture, controller, audio and administrator prompts set up inside, the viewer
// paired with the machine's Sunshine, and the stream arguments handed back for the app to open the viewer itself.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::guestops::{self, AudioCheck};
use super::inside::{self, load_state, load_vm, ps_string};
use super::machines;
use super::power::{self, power_state};
use crate::core::sunshine::{self, Api};
use crate::core::{acl, broker, json as js, secure, state, sys, time};
use crate::hcs::{machine, net};
use crate::worker::{only, pattern_error, Args, Ctx};

fn now() -> String {
    time::local_iso(std::time::SystemTime::now())
}

// Get-SunshineCredential: GpuVM's account on the machine's Sunshine (its password kept with DPAPI).
pub fn sunshine_api(saved: &Value, address: &str) -> Result<Api, String> {
    let s = &saved["streaming"];
    let pin = s["certSha256"].as_str().filter(|p| p.len() == 64).map(str::to_string);
    Ok(Api::new(address, &ps_string(&s["user"]), secure::unprotect(s["password"].as_str().unwrap_or_default())?, pin))
}

// After the first contact with a machine's Sunshine, its certificate is the one every later request must meet.
pub fn keep_certificate(root: &Path, name: &str, api: &Api) -> Result<(), String> {
    let Some(seen) = api.seen.borrow().clone() else { return Ok(()) };
    if api.pin.as_deref() == Some(seen.as_str()) {
        return Ok(());
    }
    save_with(root, name, |s| s["streaming"]["certSha256"] = json!(seen)).map(|_| ())
}

fn forget_certificate(root: &Path, name: &str) -> Result<(), String> {
    save_with(root, name, |s| {
        if let Some(o) = s["streaming"].as_object_mut() {
            o.shift_remove("certSha256");
        }
    }).map(|_| ())
}

// Assert-GuestStillOn.
pub fn still_on(root: &Path, name: &str, allow_off: bool) -> Result<(), String> {
    let m = machine::load(root, name).map_err(|_| format!("The VM '{name}' no longer exists."))?;
    if !allow_off && power_state(&m) == "Off" {
        return Err(format!("The VM '{name}' is off. Open it from GpuVM to turn it on."));
    }
    Ok(())
}

// Wait-SunshineReady: Sunshine's API answers; with a machine, the wait ends when it is deleted or turned off.
pub fn wait_sunshine(api: &Api, timeout_sec: u64, message: &str, machine: Option<(&Path, &str)>, ctx: &mut Ctx) -> Result<(), String> {
    let started = Instant::now();
    let deadline = started + Duration::from_secs(timeout_sec);
    let mut announced = false;
    loop {
        match api.get("/api/clients/list") {
            Ok(_) => return Ok(()),
            Err(e) if sunshine::is_certificate_error(&e) => return Err(e),
            Err(e) => {
                if let Some((root, name)) = machine {
                    still_on(root, name, false)?;
                }
                if Instant::now() > deadline {
                    return Err(format!("Sunshine isn't answering at {}:{} after {} s. Check C:\\GpuVM\\setup.log inside the VM. Last error: {e}", api.address, sunshine::WEB_PORT, started.elapsed().as_secs()));
                }
                if !announced {
                    ctx.progress(message);
                    announced = true;
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        }
    }
}

// Sunshine coming back while a machine opens: the machine itself may restart meanwhile (a change applied with a
// restart, such as games mode), so the wait allows for Windows and Sunshine starting again, and ends when the machine
// is turned off or deleted.
const SUNSHINE_BACK_SEC: u64 = 300;

fn sunshine_back(api: &Api, message: &str, guest: Option<&str>, ctx: &mut Ctx) -> Result<(), String> {
    let root = guest.map(|_| crate::core::paths::default_root()).transpose()?;
    wait_sunshine(api, SUNSHINE_BACK_SEC, message, root.as_deref().zip(guest), ctx)
}

fn current_keys(current: &Value) -> Map<String, Value> {
    current.as_object().map(|o| o.iter().filter(|(k, _)| !["platform", "status", "version"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default()
}

// Update-SunshineConfig: /api/config replaces the whole file, so the current keys go back with the new ones.
fn config_body(current: &Value, settings: &[(&str, &str)]) -> Option<Map<String, Value>> {
    let changed = settings.iter().any(|(k, v)| current.get(*k).map(ps_string).as_deref() != Some(*v));
    if !changed {
        return None;
    }
    let mut body = current_keys(current);
    for (k, v) in settings {
        body.insert(k.to_string(), json!(v));
    }
    Some(body)
}

// The machine's setup pins Sunshine to the GPU it had then (adapter_name, and NVENC on NVIDIA). Without the GPU that
// adapter and encoder don't exist, so Sunshine encodes in software on whatever adapter it finds; with the GPU back,
// the setup's choice returns.
fn encoder_body(current: &Value, gpu: Option<&str>) -> Option<Map<String, Value>> {
    let software = current["encoder"].as_str() == Some("software");
    let mut body = current_keys(current);
    match gpu {
        None => {
            if software && !body.contains_key("adapter_name") {
                return None;
            }
            body.shift_remove("adapter_name");
            body.insert("encoder".into(), json!("software"));
        }
        Some(_) if !software => return None,
        Some(name) => {
            body.shift_remove("encoder");
            if !name.is_empty() {
                body.insert("adapter_name".into(), json!(name));
                if name.contains("NVIDIA") {
                    body.insert("encoder".into(), json!("nvenc"));
                }
            }
        }
    }
    Some(body)
}

fn set_encoder(api: &Api, gpu: Option<&str>, guest: Option<&str>, ctx: &mut Ctx) -> Result<(), String> {
    let current = api.get_json("/api/config")?;
    if let Some(body) = encoder_body(&current, gpu) {
        post_config(api, body, guest, ctx)?;
        ctx.progress(if gpu.is_some() { "Sunshine encodes on the GPU again" } else { "Sunshine encodes in software (the machine has no GPU)" });
    }
    Ok(())
}

pub fn update_config(api: &Api, settings: &[(&str, &str)], guest: Option<&str>, ctx: &mut Ctx) -> Result<bool, String> {
    let current = api.get_json("/api/config")?;
    let Some(body) = config_body(&current, settings) else { return Ok(false) };
    post_config(api, body, guest, ctx)
}

fn post_config(api: &Api, body: Map<String, Value>, guest: Option<&str>, ctx: &mut Ctx) -> Result<bool, String> {
    api.post("/api/config", &Value::Object(body))?;
    match guest {
        Some(name) => {
            guestops::capture_mode(name, true, ctx)?;
        }
        // Sunshine drops the connection when restarting; the error from that call is expected.
        None => {
            let _ = api.post("/api/restart", &json!({}));
        }
    }
    std::thread::sleep(Duration::from_secs(5));
    sunshine_back(api, "Sunshine is restarting with the new settings", guest, ctx)?;
    Ok(true)
}

// Set-SunshineVirtualDisplay: Sunshine pinned to the virtual display (EDID "MTT"), or it captures the Hyper-V one (black).
pub fn set_virtual_display(api: &Api, only_display: bool, guest: Option<&str>, ctx: &mut Ctx) -> Result<(), String> {
    set_virtual_display_on(api, only_display, guest, "", ctx)
}

fn virtual_screens(api: &Api) -> Result<Vec<Value>, String> {
    let log = api.get("/api/logs")?;
    let lines: Vec<&str> = log.split('\n').collect();
    Ok(sunshine::display_log(&lines).into_iter().filter(|d| d["edid"].is_object() && d["edid"]["manufacturer_id"].as_str() == Some("MTT")).collect())
}

// The virtual screen named `want` (\\.\DISPLAYn) when given, else Windows' main one, else the first.
fn pick_screen<'a>(list: &'a [Value], want: &str, not: &str) -> Option<&'a Value> {
    let name = |d: &Value| ps_string(&d["display_name"]);
    let rest: Vec<&Value> = list.iter().filter(|d| not.is_empty() || !name(d).eq_ignore_ascii_case(not)).collect();
    if !want.is_empty() {
        if let Some(d) = rest.iter().find(|d| name(d).eq_ignore_ascii_case(want)) {
            return Some(d);
        }
    }
    rest.iter().find(|d| d["info"]["primary"] == true).or_else(|| rest.first()).copied()
}

// Sunshine lists the displays as they were when it started: a screen laid out since then is missing until it restarts.
fn screens_seen(api: &Api, guest: Option<&str>, want: &[&str], count: usize, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    let list = virtual_screens(api)?;
    let named = |l: &[Value], w: &str| l.iter().any(|d| ps_string(&d["display_name"]).eq_ignore_ascii_case(w));
    let missing = list.len() < count || want.iter().any(|w| !w.is_empty() && !named(&list, w));
    let Some(name) = guest.filter(|_| missing) else { return Ok(list) };
    ctx.progress("Sunshine is restarting to see the machine's screens");
    guestops::capture_mode(name, true, ctx)?;
    std::thread::sleep(Duration::from_secs(5));
    sunshine_back(api, "Sunshine is restarting to see the machine's screens", guest, ctx)?;
    virtual_screens(api)
}

fn set_virtual_display_on(api: &Api, only_display: bool, guest: Option<&str>, want: &str, ctx: &mut Ctx) -> Result<(), String> {
    let list = screens_seen(api, guest, &[want], 1, ctx)?;
    let Some(vdd) = pick_screen(&list, want, "") else {
        ctx.warning("Sunshine doesn't see the virtual display; the picture may be black. Check C:\\GpuVM\\setup.log in the VM.");
        return Ok(());
    };
    let mode = if only_display { "disabled" } else { "ensure_only_display" };
    let device = ps_string(&vdd["device_id"]);
    // nvenc_twopass: no quarter-resolution first pass, ~1.1 ms less from capture to packet. Other encoders ignore it.
    let settings = [("output_name", device.as_str()), ("dd_configuration_option", mode), ("nvenc_twopass", "disabled")];
    if update_config(api, &settings, guest, ctx)? {
        ctx.progress(&format!("Sunshine will capture the virtual display ({})", ps_string(&vdd["display_name"])));
    }
    Ok(())
}

// The PC monitor chosen for the second screen, when it is connected and isn't the main screen's.
fn second_monitor(target: &Value, id: &str) -> Option<Value> {
    guestops::host_monitors().into_iter()
        .find(|m| m["id"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(id)) && m["id"] != target["id"])
}

// The second screen's Sunshine: the second virtual screen, 100 ports above the main one, no sound (the main one
// plays it), and the main one's GPU and encoder.
fn second_screen_settings(current: &Value, device: &str) -> Map<String, Value> {
    let mut m = Map::new();
    for key in ["adapter_name", "encoder", "nvenc_twopass"] {
        if let Some(v) = current.get(key).map(ps_string).filter(|v| !v.is_empty()) {
            m.insert(key.into(), json!(v));
        }
    }
    let port = crate::hcs::wfp::SECOND_SCREEN_PORT.to_string();
    for (k, v) in [
        ("port", port.as_str()),
        ("output_name", device),
        ("capture", "wgc"),
        ("dd_configuration_option", "disabled"),
        ("stream_audio", "disabled"),
        ("system_tray", "disabled"),
        ("origin_web_ui_allowed", "pc"),
        ("log_path", r"C:\Program Files\Sunshine\config\sunshine-2.log"),
    ] {
        m.insert(k.into(), json!(v));
    }
    m
}

fn set_second_screen(api: &Api, name: &str, on: bool, want: &str, main: &str, ctx: &mut Ctx) -> Result<(), String> {
    let settings = if on {
        let list = screens_seen(api, Some(name), &[main, want], 2, ctx)?;
        let main_name = pick_screen(&list, main, "").map(|d| ps_string(&d["display_name"])).unwrap_or_default();
        let Some(device) = pick_screen(&list, want, &main_name).map(|d| ps_string(&d["device_id"])) else {
            return Err("Sunshine doesn't see the second virtual screen".into());
        };
        Some(second_screen_settings(&api.get_json("/api/config")?, &device))
    } else {
        None
    };
    if guestops::second_sunshine(name, settings.as_ref())? {
        ctx.progress(if on { "Sunshine starts the second screen's stream" } else { "Sunshine stops the second screen's stream" });
        guestops::capture_mode(name, true, ctx)?;
        std::thread::sleep(Duration::from_secs(5));
        sunshine_back(api, "Sunshine is restarting with the second screen", Some(name), ctx)?;
    }
    Ok(())
}

// Set-SunshineAudioSink: Sunshine captures the sound from GpuVM's speaker in the machine.
fn set_audio_sink(name: &str, api: &Api, ctx: &mut Ctx) -> Result<(), String> {
    let sink = guestops::audio_sink(name)?;
    if sink.is_empty() {
        ctx.warning("The GpuVM Audio output wasn't found in the VM; the picture will have no sound.");
        return Ok(());
    }
    if update_config(api, &[("virtual_sink", sink.as_str())], Some(name), ctx)? {
        ctx.progress(&format!("Sunshine captures the audio from {sink}"));
    }
    Ok(())
}

pub fn client_paired(api: &Api, client: &str) -> Result<bool, String> {
    let clients = api.get_json("/api/clients/list")?;
    Ok(clients.to_string().contains(&json!(client).to_string()))
}

// The ids Sunshine gave the clients paired under this name (named_certs: [{ name, uuid }]). A list that can't be read
// is an error, never an empty one: what is unpaired and recorded is decided from it.
fn client_ids(api: &Api, client: &str) -> Result<Vec<String>, String> {
    let list = api.get_json("/api/clients/list").map_err(|e| format!("{e} (asking Sunshine for its paired clients)"))?;
    Ok(ids_named(&list, client))
}

fn ids_named(list: &Value, client: &str) -> Vec<String> {
    list["named_certs"].as_array().map(|a| a.iter()
        .filter(|c| c["name"].as_str() == Some(client))
        .filter_map(|c| c["uuid"].as_str().filter(|u| (1..=64).contains(&u.len()) && u.chars().all(|ch| ch.is_ascii_hexdigit() || ch == '-')).map(str::to_string))
        .collect()).unwrap_or_default()
}

// Whether Sunshine still holds this user's pairing: the client id GpuVM recorded for it, or (none recorded) a client
// under this PC's name. A machine that lies only makes the viewer pair again with a fresh identity.
fn still_paired(listed: &[String], recorded: Option<&str>) -> bool {
    match recorded {
        Some(id) => listed.iter().any(|l| l.eq_ignore_ascii_case(id)),
        None => !listed.is_empty(),
    }
}

// The one client a pairing added; none when Sunshine lists several new ones (another pairing at the same moment).
fn added_client(before: &[String], after: Vec<String>) -> Option<String> {
    let mut new = after.into_iter().filter(|id| !before.contains(id));
    match (new.next(), new.next()) {
        (Some(id), None) => Some(id),
        _ => None,
    }
}

// The viewer's pairing with a machine, per Windows user: { machine: <its createdAt>, hostId, identities: { <SID>: {
// key: <DPAPI cert and key>, client: <Sunshine's id for it> } } }. Bound to the machine it was made for: a copy made
// from a template carries its source's record, which doesn't count.
const PAIRING: &str = "viewerPairing";

fn machine_tag(saved: &Value) -> Value {
    match &saved["createdAt"] {
        Value::String(at) if !at.is_empty() => json!(at),
        _ => json!(format!("name:{}", ps_string(&saved["name"]))),
    }
}

fn pairing_of(saved: &Value) -> Option<&Value> {
    let p = &saved["streaming"][PAIRING];
    (p.is_object() && p["machine"] == machine_tag(saved)).then_some(p)
}

fn user_sid() -> Result<String, String> {
    crate::win::own_sid()
}

fn saved_identity(saved: &Value, sid: &str) -> Option<String> {
    pairing_of(saved)?["identities"][sid]["key"].as_str().map(str::to_string)
}

// What the viewer hands back after pairing: its new certificate and key, as PEM.
fn identity_shape(text: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(text).ok()?;
    let (cert, key) = (v["cert"].as_str()?, v["key"].as_str()?);
    let pem = |s: &str, kind: &str| s.len() < 16 * 1024 && s.trim_start().starts_with(&format!("-----BEGIN {kind}")) && s.is_ascii();
    (pem(cert, "CERTIFICATE-----") && (pem(key, "PRIVATE KEY-----") || pem(key, "RSA PRIVATE KEY-----"))).then(|| json!({ "cert": cert, "key": key }))
}

/// Get-GpuVMViewerIdentity: the machine's pairing identity for the viewer the app is about to start (the app hands it
/// over an inherited pipe; it never reaches a file the viewer or another Low process can read). Not open to agents.
pub fn viewer_identity(args: &Args, _ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name"])?;
    let name = args.get("Name").map(ps_string).filter(|n| !n.is_empty()).ok_or("Cannot process command because of one or more missing mandatory parameters: Name.")?;
    let root = crate::core::paths::default_root()?;
    let saved = load_state(&root, &name)?;
    let key = saved_identity(&saved, &user_sid()?).ok_or_else(|| format!("The viewer isn't paired with the VM '{name}'. Open it from GpuVM to pair it."))?;
    let identity = identity_shape(&secure::unprotect(&key).map_err(|_| format!("The viewer's pairing with the VM '{name}' can't be read. Pair it again."))?)
        .ok_or_else(|| format!("The viewer's pairing with the VM '{name}' can't be read. Pair it again."))?;
    Ok(vec![identity])
}

// A machine that answers with an id recorded for another machine is taken for that one by the viewer: refused.
fn host_id_owner(root: &Path, name: &str, host_id: &str) -> Option<String> {
    let entries = std::fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let other = entry.file_name().to_string_lossy().into_owned();
        if other.eq_ignore_ascii_case(name) || !state::path(root, &other).is_file() {
            continue;
        }
        let Ok(s) = load_state(root, &other) else { continue };
        if pairing_of(&s).and_then(|p| p["hostId"].as_str()).is_some_and(|id| id.eq_ignore_ascii_case(host_id)) {
            return Some(other);
        }
    }
    None
}

/// The machine's viewer sandbox: named from its compute system id, which stays when it is renamed.
pub fn sandbox_of(m: &machine::Machine) -> Result<String, String> {
    crate::lowbox::sandbox_name(&m.system_id()).ok_or_else(|| format!("The viewer's sandbox of the VM '{}' can't be named.", m.name))
}

/// Every machine's viewer sandbox (name, sandbox, the Sunshine id it is paired with), and whether that is every
/// machine there is: a locked machine (or one whose record can't be read) can't be named.
pub fn sandboxes(root: &Path) -> (Vec<(String, String, Option<String>)>, bool) {
    let machines = machine::list(root);
    let mut complete = machines::locked(root).is_empty();
    if let Ok(entries) = std::fs::read_dir(root) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if state::path(root, &name).is_file() && !machines.iter().any(|m| m.name.eq_ignore_ascii_case(&name)) {
                complete = false;
            }
        }
    }
    let list = machines.iter().filter_map(|m| {
        let sandbox = sandbox_of(m).ok()?;
        let host = load_state(root, &m.name).ok().and_then(|s| pairing_of(&s).and_then(|p| p["hostId"].as_str()).map(str::to_string));
        Some((m.name.clone(), sandbox, host))
    }).collect();
    (list, complete)
}

/// The SIDs of every machine's sandbox, when every machine could be named.
pub fn live_sandbox_sids(root: &Path) -> Option<Vec<String>> {
    let (list, complete) = sandboxes(root);
    complete.then(|| list.iter().filter_map(|(_, s, _)| crate::lowbox::package_sid(s).ok()).collect())
}

/// Lets the machine's viewer sandbox reach the machine at `address` (and nothing else), before its viewer starts.
pub fn ensure_viewer_net(root: &Path, name: &str, address: &str) -> Result<String, String> {
    let sandbox = sandbox_of(&load_vm(root, name)?)?;
    crate::hcs::viewer_net::ensure(&sandbox, address, live_sandbox_sids(root).as_deref())?;
    Ok(sandbox)
}

/// A deleted machine's sandbox loses its network filters (the app removes its profile and folder, in the person's profile).
pub fn forget_viewer_sandbox(m: &machine::Machine) {
    let Ok(sandbox) = sandbox_of(m) else { return };
    if let Err(e) = crate::hcs::viewer_net::forget(&sandbox) {
        crate::server::log(&format!("viewer: couldn't remove the network filters of the deleted machine {} ({e})", m.name));
    }
}

/// Get-GpuVMViewerSandbox: the viewer sandbox of the named machine, or of every machine (with `complete` false while a
/// machine can't be named), so the app can make them before pairing and remove those of deleted machines.
pub fn viewer_sandbox(args: &Args, _ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name"])?;
    let root = crate::core::paths::default_root()?;
    let entry = |(name, sandbox, host): (String, String, Option<String>)| json!({ "name": name, "sandbox": sandbox, "hostId": host });
    match args.get("Name").map(ps_string).filter(|n| !n.is_empty()) {
        Some(name) => {
            let m = load_vm(&root, &name)?;
            let host = load_state(&root, &name).ok().and_then(|s| pairing_of(&s).and_then(|p| p["hostId"].as_str()).map(str::to_string));
            Ok(vec![json!({ "sandboxes": [entry((m.name.clone(), sandbox_of(&m)?, host))], "complete": false })])
        }
        None => {
            let (list, complete) = sandboxes(&root);
            Ok(vec![json!({ "sandboxes": list.into_iter().map(entry).collect::<Vec<_>>(), "complete": complete })])
        }
    }
}

pub fn viewer_path() -> Option<PathBuf> {
    let p = crate::core::paths::repo_root().join("viewer").join("GpuVMViewer.exe");
    p.is_file().then_some(p)
}

pub fn client_name() -> String {
    format!("{} GpuVM", std::env::var("COMPUTERNAME").unwrap_or_default())
}

// Select-MoonlightPairingRequest: only this PC's request gets the PIN (another device could ask at the same time).
fn pairing_request<'a>(pending: &'a [Value], host_address: &str, client: &str) -> Result<Option<&'a Value>, String> {
    let matched: Vec<&Value> = pending
        .iter()
        .filter(|p| js::truthy(p))
        .filter(|p| {
            let address = p.get("address").map(ps_string).unwrap_or_default();
            if address.is_empty() {
                return p.get("name").is_some_and(|n| ps_string(n) == client);
            }
            let a = address.strip_prefix("::ffff:").unwrap_or(&address);
            let a = match a.rsplit_once(':') {
                Some((ip, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => ip,
                _ => a,
            };
            a.eq_ignore_ascii_case(host_address)
        })
        .collect();
    if matched.len() > 1 {
        return Err("There are several pairing requests from this PC; try again.".into());
    }
    Ok(matched.first().copied())
}

fn random_pin() -> String {
    let r = crate::wire::random::<4>();
    format!("{:04}", u32::from_le_bytes(r) % 10000)
}

// The viewer keeps its hosts by Sunshine's id; a host it holds a pinned certificate for is paired. The file is in a
// folder any process of the user can change: read from the profile folder down, never through a link.
fn viewer_paired(sandbox: &str, host_id: &str) -> bool {
    let (Some(data), Some(profile)) = (crate::lowbox::viewer_data(sandbox), profile_folder()) else { return false };
    let Some(relative) = relative_to(&profile, &data.join("GpuVM").join("Viewer.ini")) else { return false };
    let Ok(Some(text)) = crate::hcs::safe::read_file(&profile, &relative, 4 << 20) else { return false };
    ini_has_paired_host(&String::from_utf8_lossy(&text), host_id)
}

fn profile_folder() -> Option<PathBuf> {
    use windows_sys::Win32::UI::Shell::{FOLDERID_Profile, SHGetKnownFolderPath};
    let mut raw: *mut u16 = std::ptr::null_mut();
    // SAFETY: a known folder id; the returned string is freed with CoTaskMemFree.
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_Profile, 0, std::ptr::null_mut(), &mut raw) };
    let path = (hr == 0 && !raw.is_null()).then(|| {
        // SAFETY: a NUL-terminated string from the shell.
        let len = unsafe { (0..).take_while(|&i| *raw.add(i) != 0).count() };
        PathBuf::from(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(raw, len) }))
    });
    // SAFETY: allocated by SHGetKnownFolderPath (null is allowed).
    unsafe { windows_sys::Win32::System::Com::CoTaskMemFree(raw.cast()) };
    path
}

// `path` below `base` as plain folder names, compared without case; None when it isn't under it.
fn relative_to(base: &Path, path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let base: Vec<_> = base.components().collect();
    let path: Vec<_> = path.components().collect();
    let same = |a: &Component, b: &Component| a.as_os_str().to_string_lossy().eq_ignore_ascii_case(&b.as_os_str().to_string_lossy());
    if path.len() <= base.len() || !base.iter().zip(&path).all(|(a, b)| same(a, b)) {
        return None;
    }
    let rest = &path[base.len()..];
    rest.iter().all(|c| matches!(c, Component::Normal(_))).then(|| rest.iter().collect())
}

fn ini_has_paired_host(ini: &str, host_id: &str) -> bool {
    let mut in_hosts = false;
    let mut index_of_host = None;
    let mut pinned = std::collections::HashSet::new();
    for line in ini.lines() {
        if line.starts_with('[') {
            in_hosts = line == "[hosts]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| in_hosts) else { continue };
        let Some((index, field)) = key.split_once('\\') else { continue };
        match field {
            "uuid" if value.eq_ignore_ascii_case(host_id) => index_of_host = Some(index.to_string()),
            "srvcert" if value.len() > "@ByteArray()".len() => {
                pinned.insert(index.to_string());
            }
            _ => {}
        }
    }
    index_of_host.is_some_and(|i| pinned.contains(&i))
}

// The viewer pairs, in the machine's own sandbox, with an identity it makes for this machine alone and hands back
// through an inherited pipe; it keeps no copy. The identity comes back as JSON with its certificate and key.
#[allow(clippy::too_many_arguments)]
fn pair_once(root: &Path, name: &str, api: &Api, viewer: &Path, client: &str, host_address: &str, host_id: &str, ctx: &mut Ctx) -> Result<String, String> {
    let pin = random_pin();
    ctx.progress(&format!("Pairing with Sunshine at {}", api.address));
    let sandbox = ensure_viewer_net(root, name, &api.address)?;
    // The viewer's end is inheritable only while spawn_low starts it.
    let mut keys = crate::lowbox::ChildPipe::new(false)?;
    let args = ["pair".to_string(), api.address.clone(), "--pin".into(), pin.clone(), "--gpuvm-quiet".into(), "--gpuvm-host-id".into(), host_id.to_string(),
        "--gpuvm-identity-out".into(), keys.child_value()];
    let process = crate::lowbox::spawn_low(&sandbox, viewer, &args, &[], &[keys.child]);
    keys.close_child();
    let process = process?;
    let paired = (|| {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut submitted = false;
        while !submitted && Instant::now() < deadline && process.exit_code().is_none() {
            let pending = api.get_json("/api/pin").map_err(|e| format!("{e} (asking Sunshine for pairing requests)"))?;
            let list = match &pending["pairings"] {
                Value::Array(a) => a.clone(),
                Value::Null => Vec::new(),
                one => vec![one.clone()],
            };
            match pairing_request(&list, host_address, client)? {
                Some(request) => {
                    let sent = Instant::now();
                    let result = api.post("/api/pin", &json!({ "pairing_id": ps_string(&request["id"]), "pin": pin, "name": client }))
                        .map_err(|e| format!("{e} (giving Sunshine the PIN, after {:.1} s)", sent.elapsed().as_secs_f64()))?;
                    if result["status"] == json!(false) {
                        return Err("Sunshine rejected the pairing PIN.".to_string());
                    }
                    submitted = true;
                }
                None => std::thread::sleep(Duration::from_secs(1)),
            }
        }
        if !submitted {
            return Err("The viewer didn't ask to pair in time.".into());
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        let code = loop {
            if let Some(c) = process.exit_code() {
                break c;
            }
            if Instant::now() > deadline {
                return Err("The viewer didn't finish pairing.".into());
            }
            std::thread::sleep(Duration::from_secs(1));
        };
        if code != 0 {
            return Err(format!("The viewer ended pairing with code {}.", code as i32));
        }
        if !client_paired(api, client)? {
            return Err("Sunshine didn't record the viewer's pairing.".into());
        }
        let text = keys.read_written(&process, 64 * 1024).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        identity_shape(text.trim()).map(|v| v.to_string()).ok_or_else(|| "The viewer didn't hand back its pairing identity.".to_string())
    })();
    if paired.is_err() && process.exit_code().is_none() {
        process.kill();
    }
    paired
}

// The clients a pairing leaves for removal: this user's earlier one (or, without one, the identities earlier versions
// shared, never another user's), and those this PC's failed attempts left in Sunshine since the opening began to pair
// (it took their PIN, the attempt didn't finish). Only what Sunshine listed before the attempt that paired: never the
// new client, never one it already dropped. `before` (before this pairing), `since` (when the opening, or the one it
// started over from, began to pair) and `earlier` (before the attempt that paired) hold this PC's clients only.
fn stale_clients(before: &[String], since: &[String], earlier: &[String], recorded: Option<&str>, others: &[String], new_client: Option<&str>) -> Vec<String> {
    let mut stale: Vec<String> = match recorded {
        Some(mine) => vec![mine.to_string()],
        None => before.iter().filter(|id| !others.contains(id)).cloned().collect(),
    };
    stale.retain(|id| before.contains(id));
    stale.extend(earlier.iter().filter(|id| !since.contains(id) && !others.contains(id) && !stale.contains(id)).cloned().collect::<Vec<_>>());
    stale.retain(|id| earlier.contains(id) && Some(id.as_str()) != new_client);
    stale
}

// Register-MoonlightPairing: Sunshine refuses the PIN when the request it answers isn't this attempt's (one left
// pending a moment earlier), and on a machine's first open, or when the machine restarts meanwhile, it can drop the
// connection or stop answering while pairing: once it answers again, the pairing starts over, with a new viewer
// process and a new PIN.
#[allow(clippy::too_many_arguments)]
// The identity, and this PC's clients Sunshine listed before the attempt that paired.
pub fn pair(root: &Path, name: &str, api: &Api, viewer: &Path, client: &str, host_address: &str, host_id: &str, ctx: &mut Ctx) -> Result<(String, Vec<String>), String> {
    let mut earlier = Vec::new();
    let identity = pair_until(|ctx| {
        earlier = client_ids(api, client)?;
        pair_once(root, name, api, viewer, client, host_address, host_id, ctx)
    }, |ctx| wait_sunshine(api, SUNSHINE_BACK_SEC, "Waiting for Sunshine", Some((root, name)), ctx), ctx)?;
    Ok((identity, earlier))
}

fn pair_until(mut attempt: impl FnMut(&mut Ctx) -> Result<String, String>, mut answers_again: impl FnMut(&mut Ctx) -> Result<(), String>, ctx: &mut Ctx) -> Result<String, String> {
    let mut tries = 1;
    loop {
        match attempt(ctx) {
            Err(e) if tries < 3 && e.contains("rejected the pairing PIN") => {
                ctx.warning("Sunshine refused the pairing; trying once more.");
                std::thread::sleep(Duration::from_secs(2));
            }
            Err(e) if tries < 3 && sunshine::is_no_answer(&e) => {
                ctx.warning("Sunshine stopped answering while pairing; trying again once it answers.");
                std::thread::sleep(Duration::from_secs(2));
                answers_again(ctx)?;
            }
            other => return other,
        }
        tries += 1;
    }
}

// Test-GuestAddressInHostSubnet: only a host address of the host adapter's subnet is accepted (the guest reports it).
pub fn in_host_subnet(address: &str, host: &str, prefix: u8) -> bool {
    let (Ok(g), Ok(h)) = (address.parse::<Ipv4Addr>(), host.parse::<Ipv4Addr>()) else { return false };
    if !(1..=32).contains(&prefix) {
        return false;
    }
    let (g, h) = (u32::from(g) as u64, u32::from(h) as u64);
    if g == h {
        return false;
    }
    let host_bits = (1u64 << (32 - prefix)) - 1;
    if (g | host_bits) != (h | host_bits) {
        return false;
    }
    !(prefix <= 30 && ((g & host_bits) == 0 || (g & host_bits) == host_bits))
}

fn plain_ipv4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit()) && p.parse::<u32>().is_ok_and(|n| n <= 255))
}

pub struct Endpoint {
    pub address: String,
    pub host_address: String,
}

// The first address the machine reports on the host's network with it; an address elsewhere is refused. A machine on
// its own isolated network has the address its network port was given: only that one is taken.
fn choose_endpoint(name: &str, ipv4: Vec<String>, networks: &[(Ipv4Addr, u8)], assigned: Option<&str>) -> Result<Option<Endpoint>, String> {
    let reported: Vec<String> = ipv4.into_iter().filter(|ip| plain_ipv4(ip) && !ip.starts_with("169.254.")).collect();
    if let Some(fixed) = assigned {
        if !reported.iter().any(|ip| ip == fixed) {
            return Ok(None);
        }
        return Ok(networks.iter().find(|(host, prefix)| in_host_subnet(fixed, &host.to_string(), *prefix))
            .map(|(host, _)| Endpoint { address: fixed.to_string(), host_address: host.to_string() }));
    }
    for ip in &reported {
        for (host, prefix) in networks {
            if in_host_subnet(ip, &host.to_string(), *prefix) {
                return Ok(Some(Endpoint { address: ip.clone(), host_address: host.to_string() }));
            }
        }
    }
    if !reported.is_empty() {
        let subnets = networks.iter().map(|(h, p)| format!("{h}/{p}")).collect::<Vec<_>>().join(", ");
        return Err(format!("The VM '{name}' reports the IP {}, which isn't on the host's network with the VM ({subnets}). For safety it won't connect: check the VM's network adapter.", guestops_text(&reported.join(", "))));
    }
    Ok(None)
}

// Get-GpuVMEndpoint: the IP the machine reports, accepted only on the host's network with it.
pub fn endpoint(root: &Path, name: &str, timeout_sec: u64, ctx: &mut Ctx) -> Result<Endpoint, String> {
    let m = load_vm(root, name)?;
    let adapter = if m.isolated {
        let Some(a) = net::isolated_adapter(m.endpoint.as_deref()).or_else(|| net::slot_adapter(m.ip.as_deref())) else {
            return Err(format!("The VM '{name}' isn't on its isolated network now. Open it from GpuVM to turn it on."));
        };
        a
    } else {
        "vEthernet (GpuVM)".to_string()
    };
    let switch = adapter.strip_prefix("vEthernet (").and_then(|s| s.strip_suffix(')')).unwrap_or(&adapter).to_string();
    let networks: Vec<(Ipv4Addr, u8)> = net::adapter_networks(Some(&adapter)).into_iter().filter(|(ip, _)| ip.octets()[..2] != [169, 254]).collect();
    if networks.is_empty() {
        return Err(format!("The host has no IPv4 address on the switch '{switch}' of the VM '{name}'; the IP the VM reports can't be checked."));
    }
    let started = Instant::now();
    let deadline = started + Duration::from_secs(timeout_sec);
    let mut last_report: Option<Instant> = None;
    loop {
        let m = load_vm(root, name)?;
        let running = power_state(&m);
        let info = if running == "Off" { None } else { broker::agent(name, "sys.info", json!({}), 10).ok() };
        let assigned = if m.isolated { m.ip.clone() } else { None };
        if let Some(found) = choose_endpoint(name, info.as_ref().map(|i| inside::strings(i.get("ipv4"))).unwrap_or_default(), &networks, assigned.as_deref())? {
            return Ok(found);
        }
        match running {
            "Off" => return Err(format!("The VM '{name}' is off. Open it from GpuVM to turn it on.")),
            "Paused" => return Err(format!("The VM '{name}' is paused. Open it from GpuVM to turn it on.")),
            _ => {}
        }
        if last_report.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            let heartbeat = if info.is_some() || inside::agent_up(name) { " OK (GpuVM agent)" } else { " No contact" };
            ctx.progress(&format!("Waiting for Windows on '{name}' ({} min; state {running}, CPU 0 %, heartbeat{heartbeat}).", super::create::grouped(started.elapsed().as_secs_f64() / 60.0)));
            last_report = Some(Instant::now());
        }
        std::thread::sleep(Duration::from_secs(5));
        if Instant::now() >= deadline {
            return Err(format!("The VM '{name}' didn't get an IP address in {} min.", timeout_sec / 60));
        }
    }
}

fn guestops_text(s: &str) -> String {
    crate::core::guest::text(&json!(s), 100)
}

// Sunshine answers its id on the stream port a moment after its web API (and again after a restart).
fn machine_host_id(address: &str) -> Result<String, String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match sunshine::host_id(address) {
            Ok(id) => return Ok(id),
            Err(e) if Instant::now() > deadline => return Err(format!("Couldn't read the id of Sunshine at {address}: {e}")),
            Err(_) => std::thread::sleep(Duration::from_secs(1)),
        }
    }
}

// Get-MoonlightStreamArguments: what the viewer streams with. The app name is quoted, so it can't hold quotes.
pub fn stream_arguments(address: &str, host_id: &str, client: &Map<String, Value>) -> Result<Vec<String>, String> {
    let app = client.get("app").map(ps_string).unwrap_or_default();
    let app_ok = (1..=60).contains(&app.chars().count()) && app.chars().all(|c| c.is_alphanumeric() || c == '_' || " .-".contains(c));
    if !app_ok {
        return Err(format!("Invalid Moonlight app name: {app}"));
    }
    let mut a = vec!["stream".to_string(), address.to_string(), format!("\"{app}\"")];
    let get = |k: &str| client.get(k).cloned().unwrap_or(Value::Null);
    // Each value becomes the viewer's own argument: only the shapes it takes, so none can add another option.
    if js::truthy(&get("resolution")) {
        let res = ps_string(&get("resolution"));
        let valid = res.split_once('x').is_some_and(|(w, h)| [w, h].iter().all(|p| (3..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit())));
        if !valid {
            return Err(format!("Invalid resolution for the viewer: {res}"));
        }
        a.extend(["--resolution".into(), res]);
    }
    if !get("fps").is_null() {
        a.extend(["--fps".into(), guestops::stream_fps(int(&get("fps")), 0.0).to_string()]);
    }
    if js::truthy(&get("bitrateKbps")) {
        let bitrate = ps_string(&get("bitrateKbps"));
        if !bitrate.parse::<u32>().is_ok_and(|k| (500..=500_000).contains(&k)) || !bitrate.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("Invalid bitrate for the viewer: {bitrate}"));
        }
        a.extend(["--bitrate".into(), bitrate]);
    }
    let codec = ps_string(&get("codec"));
    if !codec.is_empty() && !codec.eq_ignore_ascii_case("auto") {
        let Some(known) = ["H.264", "HEVC", "AV1"].into_iter().find(|c| c.eq_ignore_ascii_case(&codec)) else {
            return Err(format!("Invalid codec for the viewer: {codec}"));
        };
        a.extend(["--video-codec".into(), known.to_string()]);
    }
    // Full colour (4:4:4): sharp coloured text and lines. The viewer falls back to 4:2:0 where the PC's GPU can't
    // decode it (lab 089).
    a.push("--yuv444".into());
    for (key, flag) in [("vsync", "vsync"), ("framePacing", "frame-pacing"), ("performanceOverlay", "performance-overlay")] {
        let v = get(key);
        if !v.is_null() {
            a.push(if js::truthy(&v) { format!("--{flag}") } else { format!("--no-{flag}") });
        }
    }
    let mouse = ps_string(&get("mouse"));
    if mouse.eq_ignore_ascii_case("capture") || mouse.eq_ignore_ascii_case("absolute") {
        a.push(if mouse.eq_ignore_ascii_case("absolute") { "--absolute-mouse".into() } else { "--no-absolute-mouse".into() });
    }
    let display = ps_string(&get("displayMode"));
    if ["fullscreen", "windowed", "borderless"].iter().any(|d| d.eq_ignore_ascii_case(&display)) {
        a.extend(["--display-mode".into(), display]);
    }
    let keys = if client.contains_key("captureSystemKeys") { ps_string(&get("captureSystemKeys")) } else { "fullscreen".into() };
    if ["never", "fullscreen", "always"].iter().any(|k| k.eq_ignore_ascii_case(&keys)) {
        a.extend(["--capture-system-keys".into(), keys]);
    }
    if !host_id.is_empty() {
        a.extend(["--gpuvm-host-id".into(), host_id.to_string()]);
    }
    Ok(a)
}

fn int(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_f64().map(|f| crate::core::round(f, 0) as i64)).or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(0)
}

fn range_error(param: &str, value: i64, min: i64, max: i64) -> String {
    if value < min {
        format!("Cannot validate argument on parameter '{param}'. The {value} argument is less than the minimum allowed range of {min}. Supply an argument that is greater than or equal to {min} and then try the command again.")
    } else {
        format!("Cannot validate argument on parameter '{param}'. The {value} argument is greater than the maximum allowed range of {max}. Supply an argument that is less than or equal to {max} and then try the command again.")
    }
}

fn save_with(root: &Path, name: &str, f: impl FnOnce(&mut Value)) -> Result<Value, String> {
    let mut saved = load_state(root, name)?;
    f(&mut saved);
    state::save(root, name, &saved)?;
    Ok(saved)
}

struct Request {
    name: String,
    resolution: Option<String>,
    fps: Option<i64>,
    bitrate: Option<i64>,
    codec: Option<String>,
    app: Option<String>,
    pair: bool,
    monitor: Option<String>,
    memory_gb: Option<i64>,
}

fn request(args: &Args) -> Result<Request, String> {
    only(args, &["Name", "Resolution", "Fps", "BitrateKbps", "Codec", "App", "Pair", "Monitor", "MemoryGB", "Viewer"])?;
    let name = match args.get("Name") {
        None | Some(Value::Null) => return Err("Cannot process command because of one or more missing mandatory parameters: Name.".into()),
        Some(v) => ps_string(v),
    };
    if name.is_empty() {
        return Err("Cannot bind argument to parameter 'Name' because it is an empty string.".into());
    }
    let text = |k: &str| args.get(k).map(ps_string).filter(|s| !s.is_empty());
    let resolution = text("Resolution");
    if let Some(r) = &resolution {
        let ok = r.split_once('x').is_some_and(|(w, h)| [w, h].iter().all(|p| (3..=5).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit())));
        if !ok {
            return Err(pattern_error("Resolution", r, r"^\d{3,5}x\d{3,5}$"));
        }
    }
    let number = |k: &str, min: i64, max: i64| -> Result<Option<i64>, String> {
        match args.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => {
                let n = int(v);
                if !(min..=max).contains(&n) {
                    return Err(range_error(k, n, min, max));
                }
                Ok(Some(n))
            }
        }
    };
    let fps = number("Fps", 10, 480)?;
    let bitrate = args.get("BitrateKbps").filter(|v| !v.is_null()).map(int);
    let codec = match text("Codec") {
        Some(c) => Some(["auto", "H.264", "HEVC", "AV1"].iter().find(|s| s.eq_ignore_ascii_case(&c)).map(|s| s.to_string()).ok_or_else(|| {
            format!("Cannot validate argument on parameter 'Codec'. The argument \"{c}\" does not belong to the set \"auto,H.264,HEVC,AV1\" specified by the ValidateSet attribute. Supply an argument that is in the set and then try the command again.")
        })?),
        None => None,
    };
    let app = text("App");
    if let Some(a) = &app {
        if !((1..=60).contains(&a.chars().count()) && a.chars().all(|c| c.is_alphanumeric() || c == '_' || " .-".contains(c))) {
            return Err(pattern_error("App", a, r"^[\w .-]{1,60}$"));
        }
    }
    let monitor = args.get("Monitor").map(ps_string);
    if let Some(m) = &monitor {
        let n = m.chars().count();
        if n > 300 {
            return Err(format!("Cannot validate argument on parameter 'Monitor'. The character length of the {n} argument is too long. Shorten the character length of the argument so it is fewer than or equal to \"300\" characters, and then try the command again."));
        }
    }
    let memory_gb = number("MemoryGB", 4, 256)?;
    Ok(Request { name, resolution, fps, bitrate, codec, app, pair: args.get("Pair").is_some_and(js::truthy), monitor: monitor.filter(|m| !m.is_empty()), memory_gb })
}

// The machine's run an opening prepares: when its compute system started (a turn off and on changes it), Windows'
// boot time (a restart inside Windows changes it too), and the address its Sunshine answered at. `pairing_from`, this
// PC's clients Sunshine listed when the opening began to pair, stays for the opening started over.
#[derive(Default)]
struct Run {
    system: String,
    boot: String,
    address: String,
    pairing_from: Option<Vec<String>>,
}

// When the machine's compute system started, as HCS reports it; empty when it isn't running or doesn't say.
fn system_start(root: &Path, name: &str) -> String {
    let Ok(m) = machine::load(root, name) else { return String::new() };
    machine::running(&m).and_then(|s| s.query(&json!({ "PropertyTypes": ["Statistics"] })).ok())
        .and_then(|v| v["Statistics"]["ContainerStartTime"].as_str().map(str::to_string)).unwrap_or_default()
}

#[derive(Debug, PartialEq)]
enum Meanwhile {
    Same,
    Restarted,
    Gone(String),
    Unanswered(u64),
}

// A machine that restarts while it opens (a change applied with a restart, such as games mode) fails whatever call was
// on its way: the opening starts over once on the new run (never turning the machine on: whatever restarted it does).
// A failure on the same run is returned as it is.
fn redo_after_restart<T>(mut open: impl FnMut(bool, &mut Ctx) -> Result<T, String>, mut meanwhile: impl FnMut(&mut Ctx) -> Meanwhile, ctx: &mut Ctx) -> Result<T, String> {
    let e = match open(false, ctx) {
        Err(e) => e,
        done => return done,
    };
    match meanwhile(ctx) {
        Meanwhile::Same => Err(e),
        Meanwhile::Gone(why) => Err(why),
        Meanwhile::Unanswered(secs) => Err(format!("{e} (GpuVM waited {secs} s for the machine to answer again)")),
        Meanwhile::Restarted => {
            ctx.progress("The machine restarted while it opened; opening it again");
            open(true, ctx)
        }
    }
}

// What a failed opening's machine looks like now: off or deleted, started again (Some(true)), still the same run
// (Some(false)) or not telling yet (None: Windows going down or coming up), and whether its Sunshine answers.
struct Look {
    gone: Option<String>,
    restarted: Option<bool>,
    answering: bool,
}

// `shutdown /s /t 2 /f` (the agent's sys.power, how a restart for games mode begins) starts within 2 s and closes
// programs without waiting; Windows then gives services 5 s to stop. A failure caused by that shows as Sunshine gone
// within 7 s: the same run is looked at once more after this long before the failure counts as its own.
const SETTLE: Duration = Duration::from_secs(10);

// Whether the machine started again since the run was prepared, from when its compute system started now and Windows'
// boot time now (None while it can't be read); None when neither tells yet.
fn run_changed(run: &Run, system: &str, boot: Option<&str>) -> Option<bool> {
    if !run.system.is_empty() && !system.is_empty() && system != run.system {
        return Some(true);
    }
    match boot {
        Some(b) if !run.boot.is_empty() => Some(b != run.boot),
        _ if run.boot.is_empty() && !run.system.is_empty() && system == run.system => Some(false),
        _ => None,
    }
}

// A restart that came and went during the waits of an opening fails none of its calls, but the launch it would give is
// for the run before: that run's viewer permit was taken back when it stopped and its Sunshine is gone.
fn launch_stale(run: &Run, system: &str, boot: Option<&str>) -> bool {
    (!run.system.is_empty() && system != run.system) || run_changed(run, system, boot) == Some(true)
}

fn judge(mut look: impl FnMut() -> Look, settle: Duration, tick: Duration, bound: Duration, ctx: &mut Ctx) -> Meanwhile {
    let started = Instant::now();
    let mut settled = false;
    let mut announced = false;
    loop {
        let now = look();
        if let Some(e) = now.gone {
            return Meanwhile::Gone(e);
        }
        match now.restarted {
            Some(true) => return Meanwhile::Restarted,
            Some(false) if now.answering && settled => return Meanwhile::Same,
            Some(false) if now.answering => {
                settled = true;
                std::thread::sleep(settle);
                continue;
            }
            _ => {}
        }
        if started.elapsed() > bound {
            return Meanwhile::Unanswered(started.elapsed().as_secs());
        }
        if !announced {
            ctx.progress("Waiting for the machine to answer again");
            announced = true;
        }
        std::thread::sleep(tick);
    }
}

// After a failed opening: the machine off or deleted, the run it prepared still on, or the machine started again.
// A machine going down is waited for until it is off or answers again.
fn meanwhile(root: &Path, name: &str, run: &Run, ctx: &mut Ctx) -> Meanwhile {
    if let Err(e) = still_on(root, name, false) {
        return Meanwhile::Gone(e);
    }
    if run.system.is_empty() && run.boot.is_empty() {
        return Meanwhile::Same;
    }
    let api = (!run.address.is_empty()).then(|| load_state(root, name).and_then(|s| sunshine_api(&s, &run.address)).ok()).flatten();
    let look = || {
        if let Err(e) = still_on(root, name, false) {
            return Look { gone: Some(e), restarted: None, answering: false };
        }
        let system = system_start(root, name);
        let answering = api.as_ref().is_none_or(|a| a.get("/api/clients/list").is_ok());
        let boot = if run.boot.is_empty() || !answering { None } else { inside::boot_time(name).ok().filter(|b| !b.is_empty()) };
        Look { gone: None, restarted: run_changed(run, &system, boot.as_deref()), answering }
    };
    judge(look, SETTLE, Duration::from_secs(3), Duration::from_secs(SUNSHINE_BACK_SEC), ctx)
}

pub fn connect(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    let r = request(args)?;
    let root = crate::core::paths::default_root()?;
    let run = std::cell::RefCell::new(Run::default());
    redo_after_restart(|again, ctx| open(&r, &root, again, &mut run.borrow_mut(), ctx), |ctx| meanwhile(&root, &r.name, &run.borrow(), ctx), ctx)
}

fn open(r: &Request, root: &Path, again: bool, run: &mut Run, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    *run = Run { pairing_from: run.pairing_from.take(), ..Run::default() };
    let name = r.name.as_str();
    let root = root.to_path_buf();
    let mut saved = load_state(&root, name)?;
    if !js::truthy(&saved["streaming"]) {
        return Err(format!("The VM '{name}' was created without streaming."));
    }
    let viewer = viewer_path().ok_or("GpuVM's viewer isn't installed. Install GpuVM again.")?;
    acl::init_root(&root)?;

    let vm = load_vm(&root, name)?;
    match power_state(&vm) {
        "Off" if again => return still_on(&root, name, false).map(|_| Vec::new()),
        "Off" => {
            // While the machine is off: a stale driver means a black screen or code 43.
            let host = crate::core::gpu_share::shared(&saved).then(|| sys::host_gpu(saved["config"]["gpu"]["match"].as_str().unwrap_or("NVIDIA"))).flatten();
            if host.is_some_and(|g| g.driver_version != ps_string(&saved["gpu"]["driverVersion"])) {
                ctx.progress("Updating the GPU driver");
                let mut a = Map::new();
                a.insert("Name".into(), json!(name));
                a.insert("Confirm".into(), json!(false));
                super::maintenance::sync_driver(&a, ctx)?;
                saved = load_state(&root, name)?;
            }
            if let Some(gb) = r.memory_gb {
                if saved["config"]["vm"]["memoryGB"].as_f64() != Some(gb as f64) {
                    ctx.progress(&format!("Memory: {gb} GB"));
                    let mut a = Map::new();
                    a.insert("Name".into(), json!(name));
                    a.insert("Override".into(), json!({ "vm": { "memoryGB": gb } }));
                    a.insert("Confirm".into(), json!(false));
                    super::settings::set(&a, ctx)?;
                    saved = load_state(&root, name)?;
                }
            }
            inside::start(&root, name, ctx)?;
        }
        state => {
            power::sync_isolation(&root, name, Some(&saved), ctx)?;
            if state == "Paused" {
                machine::pause(&vm, false)?;
            }
        }
    }

    let guest = js::truthy(&saved["guest"]);
    if guest {
        let boot_message = if js::truthy(&saved["updatesPending"]) { "Finishing updates" } else { "Waiting for Windows" };
        inside::wait_ready(&root, name, ctx, 1800, boot_message)?;
        // A copy of an agent template with its agent pending has no automatic sign-in until the agent is installed.
        let agent_pending = saved["use"].as_str() == Some("agent") && saved["agent"].is_object() && js::truthy(&saved["agent"]["pending"]);
        if !agent_pending {
            guestops::wait_sign_in(&root, name, ctx, 900)?;
        }
        // An imported disk is never mounted on this PC: its streaming identity is reset inside the machine.
        if js::truthy(&saved["pendingIdentityReset"]) {
            ctx.progress("Giving the machine its own streaming identity");
            let web = sunshine_api(&saved, "")?;
            guestops::reset_streaming_identity(name, &web.user, &web.password)?;
            save_with(&root, name, |s| {
                s["pendingIdentityReset"] = json!(false);
                if let Some(o) = s["streaming"].as_object_mut() {
                    o.shift_remove(PAIRING);
                }
            })?;
            forget_certificate(&root, name)?;
            ctx.progress("Restarting Windows to finish");
            // The next checks must see the restarted Windows, not the one still shutting down.
            power::restart_machine(&root, name, ctx)?;
            std::thread::sleep(Duration::from_secs(5));
            wait_agent(&root, name, 600)?;
            inside::wait_ready(&root, name, ctx, 1800, "Waiting for Windows")?;
            guestops::wait_sign_in(&root, name, ctx, 900)?;
        }
        if js::truthy(&saved["updatesPending"]) {
            save_with(&root, name, |s| s["updatesPending"] = json!(false))?;
        }
        super::guest_password::rotate_if_pending(&root, name, ctx);
        saved = load_state(&root, name)?;
        if js::truthy(&saved["agentRemovalPending"]) && inside::complete_agent_removal(&root, name, "", ctx)? {
            save_with(&root, name, |s| {
                if let Some(o) = s.as_object_mut() {
                    o.shift_remove("agentRemovalPending");
                }
            })?;
        }
        if saved["use"].as_str() == Some("agent") {
            if let Err(e) = guestops::enable_hyperv_video(name) {
                ctx.warning(&format!("Couldn't turn the machine's Hyper-V display on: {e}"));
            }
        }
        if super::agent_setup::update_if_stale(&root, name, ctx)? {
            inside::wait_ready(&root, name, ctx, 1800, "Waiting for Windows")?;
            guestops::wait_sign_in(&root, name, ctx, 900)?;
        }
        saved = load_state(&root, name)?;
    }

    let mut audio_check: Option<AudioCheck> = None;
    let mut audio_later = false;
    let mut boot = String::new();
    let mut prepared = Map::new();
    let mut client = Map::new();
    let mut target: Option<Value> = None;
    let mut second: Option<Value> = None;
    let mut address = String::new();
    let mut host_id = String::new();
    let streaming_cfg = saved["config"]["streaming"].clone();
    let audio = guestops::audio_wanted(&streaming_cfg);
    let worked = (|| -> Result<(), String> {
        boot = if guest { inside::boot_time(name).unwrap_or_default() } else { String::new() };
        run.boot = boot.clone();
        run.system = system_start(&root, name);
        let mut done = match &saved["guestPrepared"] {
            Value::Object(p) if !boot.is_empty() && ps_string(&p.get("boot").cloned().unwrap_or(Value::Null)) == boot => p.clone(),
            _ => Map::new(),
        };
        prepared.insert("boot".into(), json!(boot));
        if guest && done.is_empty() && audio {
            audio_check = Some(AudioCheck::start(name));
        }

        // Display first: a display change after Sunshine tested its encoders makes it test them all again (10-15 s of black).
        let mut over = Map::new();
        if let Some(v) = &r.resolution {
            over.insert("resolution".into(), json!(v));
        }
        if let Some(v) = r.fps {
            over.insert("fps".into(), json!(v));
        }
        if let Some(v) = r.bitrate.filter(|b| *b != 0) {
            over.insert("bitrateKbps".into(), json!(v));
        }
        if let Some(v) = &r.codec {
            over.insert("codec".into(), json!(v));
        }
        if let Some(v) = &r.app {
            over.insert("app".into(), json!(v));
        }
        client = js::merge(&streaming_cfg["client"], &Value::Object(over)).as_object().cloned().unwrap_or_default();
        let chosen = r.monitor.clone().unwrap_or_else(|| client.get("monitor").map(ps_string).unwrap_or_default());
        target = guestops::resolve_monitor(&chosen, ctx);
        if int(client.get("fps").unwrap_or(&Value::Null)) <= 0 {
            let hz = target.as_ref().and_then(|t| t["hz"].as_f64()).unwrap_or(0.0);
            client.insert("fps".into(), json!(guestops::stream_fps(0, hz)));
        }
        let fps = int(&client["fps"]);
        let resolution = client.get("resolution").map(ps_string).unwrap_or_default();
        let mut restart_sunshine = false;
        // Two screens: the second goes on the PC's other monitor, on its side, and both windows let the pointer cross.
        let wanted = client.get("secondMonitor").map(ps_string).filter(|m| !m.is_empty());
        let can_two = guest && js::truthy(&streaming_cfg["virtualDisplay"]) && saved["use"].as_str() != Some("agent");
        if let (Some(id), true) = (&wanted, can_two) {
            second = target.as_ref().and_then(|t| second_monitor(t, id));
            if second.is_none() {
                ctx.warning("The second screen's monitor isn't connected: opening with one screen");
            }
        }
        let side = second.as_ref().zip(target.as_ref()).map(|(o, t)| if o["x"].as_i64() < t["x"].as_i64() { "left" } else { "right" });
        // The second screen at its monitor's refresh rate: a 60 Hz monitor doesn't need the main one's 180 FPS.
        let second_hz = second.as_ref().map(|o| guestops::stream_fps(0, o["hz"].as_f64().unwrap_or(60.0)));
        let mut screen_names = (String::new(), String::new());
        if second.is_some() {
            client.insert("mouse".into(), json!("absolute"));
        }
        if can_two {
            let count: i64 = if side.is_some() { 2 } else { 1 };
            if done.get("screens").and_then(Value::as_i64) == Some(count) {
                prepared.insert("screens".into(), json!(count));
            } else {
                match guestops::screens(name, count as u8) {
                    Ok(changed) => {
                        if changed {
                            ctx.progress(if count == 2 { "The machine has two screens now" } else { "The machine has one screen again" });
                            restart_sunshine = true;
                            done.shift_remove("display");
                        }
                        prepared.insert("screens".into(), json!(count));
                    }
                    Err(e) => ctx.warning(&format!("Couldn't set the machine's screens: {e}")),
                }
            }
        }
        if guest {
            // The display is set in the user's session, so it has to be on the screen Sunshine captures first.
            match guestops::repair_console_session(name) {
                Ok(s) if s == "moved" => ctx.progress("Windows session moved back to the GPU's display"),
                Ok(_) => {}
                Err(e) => ctx.warning(&format!("Couldn't check the session inside the VM: {e}")),
            }
        }
        if guest && js::truthy(&streaming_cfg["virtualDisplay"]) {
            let mode = format!("{resolution}@{}", guestops::stream_fps(fps, 0.0));
            let laid = format!("{mode}{}", side.zip(second_hz).map(|(s, hz)| format!(" {s}@{hz}")).unwrap_or_default());
            if saved["use"].as_str() == Some("agent") {
                let told = guestops::agent_display_mode(&root, name, &mode).and_then(|changed| match (changed, guestops::parse_mode(&mode)) {
                    (true, Some((w, h, hz))) => guestops::vdd_preferred_mode(name, w, h, hz).map(|_| ()),
                    _ => Ok(()),
                });
                if let Err(e) = told {
                    ctx.warning(&format!("Couldn't tell the agent the viewer's display mode: {e}"));
                }
            }
            if done.get("display").map(ps_string).as_deref() == Some(laid.as_str()) {
                prepared.insert("display".into(), json!(laid));
                if let Some(names) = done.get("screenNames") {
                    screen_names = (ps_string(&names[0]), ps_string(&names[1]));
                    prepared.insert("screenNames".into(), names.clone());
                }
            } else {
                let mut laid_out = guestops::display_resolution(name, &resolution, fps, side.zip(second_hz), ctx);
                if laid_out.as_ref().is_ok_and(|r| !r.ok && r.error.contains("wasn't found")) {
                    match guestops::vdd_repair(name) {
                        Ok(state) if state == "repaired" => {
                            ctx.progress("The machine's virtual display was stopped by Windows and started again");
                            restart_sunshine = true;
                            laid_out = guestops::display_resolution(name, &resolution, fps, side.zip(second_hz), ctx);
                        }
                        Ok(state) if state == "ok" || state == "missing" => {}
                        Ok(state) => ctx.warning(&format!("The machine's virtual display doesn't start ({state}); turning the machine off and on again usually brings it back")),
                        Err(e) => ctx.warning(&format!("Couldn't check the machine's virtual display: {e}")),
                    }
                }
                match laid_out {
                    Ok(res) if res.ok => {
                        ctx.progress(&format!("The VM's display set to {}", res.applied));
                        prepared.insert("display".into(), json!(laid));
                        screen_names = (res.device.clone(), res.second.clone());
                        prepared.insert("screenNames".into(), json!([res.device, res.second]));
                        restart_sunshine |= res.changed;
                    }
                    Ok(res) => {
                        let detail = res.available.map(|a| format!(" Available: {a}")).unwrap_or_default();
                        ctx.warning(&format!("Couldn't set the VM's resolution: {}{detail}", res.error));
                    }
                    Err(e) => ctx.warning(&format!("Couldn't set the VM's resolution: {e}")),
                }
            }
        }
        if guest && !js::truthy(&saved["gamepad"]) {
            let installed = guestops::install_gamepad(name, ctx).and_then(|now| {
                if now {
                    restart_sunshine = true;
                }
                save_with(&root, name, |s| s["gamepad"] = json!("vigembus")).map(|_| ())
            });
            if let Err(e) = installed {
                ctx.warning(&format!("Couldn't set up controller support in the VM: {e}"));
            }
        }
        if guest {
            match guestops::sync_sunshine_fork(&root, name, ctx) {
                Ok("installed") => {
                    done.shift_remove("capture");
                }
                Ok(_) => {}
                Err(e) => ctx.warning(&format!("Couldn't install GpuVM's Sunshine in the VM: {e}")),
            }
            saved = load_state(&root, name)?;
        }
        if guest && done.get("capture").map(ps_string).as_deref() == Some("wgc") && !restart_sunshine {
            prepared.insert("capture".into(), json!("wgc"));
        } else if guest {
            if restart_sunshine {
                ctx.progress("Sunshine is restarting to pick up the changes");
            }
            match guestops::capture_mode(name, restart_sunshine, ctx) {
                Ok(_) => {
                    prepared.insert("capture".into(), json!("wgc"));
                }
                Err(e) => ctx.warning(&format!("Couldn't set Sunshine's capture: {e}")),
            }
        }
        if guest {
            if js::truthy(done.get("adminPrompt").unwrap_or(&Value::Null)) {
                prepared.insert("adminPrompt".into(), json!(true));
            } else {
                match guestops::install_admin_prompt(name) {
                    Ok(now) => {
                        if now {
                            ctx.progress("The VM's administrator prompts now show in GpuVM");
                        }
                        prepared.insert("adminPrompt".into(), json!(true));
                    }
                    Err(e) => ctx.warning(&format!("Couldn't set up the VM's administrator prompts: {e}")),
                }
            }
        }

        let disk_bytes = crate::hcs::disk::size_of(&vm.disk()).map(|(s, _)| s.to_string()).unwrap_or_default();
        if guest {
            guestops::pending_work(&root, name, &disk_bytes, ctx)?;
        }

        let ep = endpoint(&root, name, 1200, ctx)?;
        address = ep.address.clone();
        // The viewer this open starts (here to pair, or the app's stream) only reaches this machine.
        let sandbox = ensure_viewer_net(&root, name, &address)?;
        let mut api = sunshine_api(&saved, &address)?;
        // Pairing again is the person's way to accept a new certificate (streaming reinstalled in the machine).
        if r.pair {
            api.pin = None;
        }
        let waiting = if !guest { "Waiting for Sunshine (the first start installs Windows and streaming; it can take several minutes)" } else { "Waiting for Sunshine" };
        wait_sunshine(&api, 900, waiting, Some((&root, name)), ctx)?;
        keep_certificate(&root, name, &api)?;
        run.address = address.clone();
        api.pin = api.seen.borrow().clone().or(api.pin.take());
        let gpu_on = load_vm(&root, name)?.gpu.as_deref() != Some(crate::hcs::cli::NO_GPU) && crate::core::gpu_share::host_block().is_none();
        set_encoder(&api, gpu_on.then(|| saved["gpu"]["name"].as_str().unwrap_or_default()), guest.then_some(name), ctx)?;
        if js::truthy(&streaming_cfg["virtualDisplay"]) {
            let only = js::truthy(&streaming_cfg["disableHyperVVideo"]) || saved["use"].as_str() == Some("agent") || side.is_some();
            set_virtual_display_on(&api, only, guest.then_some(name), &screen_names.0, ctx)?;
        }
        if can_two {
            if let Err(e) = set_second_screen(&api, name, side.is_some(), &screen_names.1, &screen_names.0, ctx) {
                ctx.warning(&format!("Couldn't prepare the second screen: {e}"));
                second = None;
            }
        }

        host_id = machine_host_id(&address)?;
        if let Some(other) = host_id_owner(&root, name, &host_id) {
            return Err(format!("The VM '{name}' answers with the streaming id of the VM '{other}'. For safety it won't connect: reset streaming in it and pair again."));
        }
        let pairing = pairing_of(&saved).cloned();
        // The id GpuVM paired this machine under changes only when the person pairs again.
        let recorded = pairing.as_ref().and_then(|p| p["hostId"].as_str().map(str::to_string)).filter(|id| !id.is_empty());
        if recorded.as_ref().is_some_and(|id| !id.eq_ignore_ascii_case(&host_id)) && !r.pair {
            return Err(format!("The streaming id of the VM '{name}' changed since it was paired. If streaming was reinstalled in it, pair the viewer again."));
        }
        let client_name = client_name();
        let me = user_sid()?;
        // Decided from GpuVM's own record and the viewer's saved hosts; Sunshine losing the client (unpaired in its
        // page) also pairs again.
        let before = client_ids(&api, &client_name)?;
        let recorded_client = pairing.as_ref().and_then(|p| p["identities"][&me]["client"].as_str().map(str::to_string));
        let paired_now = r.pair || saved_identity(&saved, &me).is_none() || !viewer_paired(&sandbox, &host_id) || !still_paired(&before, recorded_client.as_deref());
        let mut identity = None;
        let mut old_clients = Vec::new();
        let mut new_client = None;
        if paired_now {
            let since = run.pairing_from.get_or_insert_with(|| before.clone()).clone();
            let (paired, earlier) = pair(&root, name, &api, &viewer, &client_name, &ep.host_address, &host_id, ctx)?;
            identity = Some(paired);
            match client_ids(&api, &client_name) {
                Ok(after) => new_client = added_client(&earlier, after),
                Err(e) => ctx.warning(&format!("Couldn't tell which of Sunshine's clients is the new pairing: {e}")),
            }
            // This user's earlier pairing goes; without one, the identities earlier versions shared (kept in plain
            // text) go too, but never another user's.
            let others: Vec<String> = pairing.as_ref().and_then(|p| p["identities"].as_object())
                .map(|m| m.iter().filter(|(sid, _)| **sid != me).filter_map(|(_, v)| v["client"].as_str().map(str::to_string)).collect()).unwrap_or_default();
            old_clients = stale_clients(&before, &since, &earlier, recorded_client.as_deref(), &others, new_client.as_deref());
        }
        let first_record = !js::truthy(&saved["streaming"]["pairedClient"]);
        if paired_now || first_record || saved["streaming"]["hostId"].as_str() != Some(host_id.as_str()) {
            let key = identity.as_deref().map(secure::protect).transpose()?;
            let created = machine_tag(&saved);
            save_with(&root, name, |s| {
                if paired_now || first_record {
                    s["streaming"]["pairedClient"] = json!(client_name);
                    s["streaming"]["pairedAt"] = json!(now());
                }
                s["streaming"]["hostId"] = json!(host_id);
                if let Some(key) = &key {
                    let mut p = pairing_of(s).cloned().filter(|p| p["hostId"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(&host_id)))
                        .unwrap_or_else(|| json!({ "identities": {} }));
                    p["machine"] = created.clone();
                    p["hostId"] = json!(host_id);
                    p["identities"][&me] = json!({ "key": key, "client": new_client });
                    s["streaming"][PAIRING] = p;
                }
            })?;
        }
        // The second screen's Sunshine reads the paired viewers when it starts.
        if paired_now && second.is_some() {
            guestops::capture_mode(name, true, ctx)?;
            std::thread::sleep(Duration::from_secs(5));
            wait_sunshine(&api, SUNSHINE_BACK_SEC, "Sunshine is restarting for the second screen", Some((&root, name)), ctx)?;
        }
        for id in old_clients {
            if let Err(e) = api.post("/api/clients/unpair", &json!({ "uuid": id })) {
                ctx.warning(&format!("Couldn't remove an earlier pairing of the viewer from Sunshine: {e}"));
            }
        }

        audio_later = audio_check.as_ref().is_some_and(|c| !c.wait(Duration::ZERO));
        if audio && !audio_later {
            if guest {
                let set = (|| -> Result<(), String> {
                    if let Some(c) = audio_check.take() {
                        c.wait(Duration::from_secs(60));
                    }
                    let installed = guestops::install_audio(name, ctx)?;
                    if installed {
                        wait_sunshine(&api, SUNSHINE_BACK_SEC, "Sunshine is restarting with the new audio", Some((&root, name)), ctx)?;
                    }
                    if streaming_cfg["audio"].as_str() != Some("usb") {
                        save_with(&root, name, |s| s["config"]["streaming"]["audio"] = json!("usb"))?;
                    }
                    if installed || !js::truthy(done.get("audioSink").unwrap_or(&Value::Null)) {
                        set_audio_sink(name, &api, ctx)?;
                    }
                    prepared.insert("audioSink".into(), json!(true));
                    Ok(())
                })();
                if let Err(e) = set {
                    ctx.warning(&format!("Couldn't set up the audio inside the VM: {e}"));
                }
            } else if let Ok(config) = api.get_json("/api/config") {
                if !config.get("virtual_sink").map(ps_string).unwrap_or_default().contains("GpuVM Audio") {
                    ctx.warning("The VM's audio isn't ready yet. Save the VM's Windows password so GpuVM can set it up.");
                }
            }
        }
        Ok(())
    })();
    worked?;

    let fps = guestops::stream_fps(int(&client["fps"]), 0.0);
    ctx.progress(&format!("Opening at {} and {fps} FPS", client.get("resolution").map(ps_string).unwrap_or_default()));
    save_with(&root, name, |s| {
        s["lastOpenedAt"] = json!(now());
        if !boot.is_empty() {
            s["guestPrepared"] = Value::Object(prepared.clone());
        }
    })?;
    if audio_later {
        ctx.warning("The VM's audio will be ready in a few seconds or the next time you open it.");
    }
    let system = system_start(&root, name);
    let boot_now = || if run.boot.is_empty() { None } else { inside::boot_time(name).ok().filter(|b| !b.is_empty()) };
    if launch_stale(run, &system, None) || launch_stale(run, &system, boot_now().as_deref()) {
        return Err("The machine restarted while it opened.".into());
    }
    ctx.progress("Connecting the picture");
    let mut launch = json!({ "arguments": stream_arguments(&address, &host_id, &client)?, "monitor": target });
    if let Some(other) = second {
        let mut both = launch["arguments"].as_array().cloned().unwrap_or_default();
        both.extend([json!("--gpuvm-screens"), json!("2")]);
        launch["arguments"] = Value::Array(both);
        let mut side_client = client.clone();
        side_client.insert("fps".into(), json!(guestops::stream_fps(0, other["hz"].as_f64().unwrap_or(60.0))));
        // Full screen over the desktop, like the main window: a monitor's exclusive mode may not match the stream.
        side_client.insert("displayMode".into(), json!("borderless"));
        let mut a = stream_arguments(&format!("{address}:{}", crate::hcs::wfp::SECOND_SCREEN_PORT), &host_id, &side_client)?;
        a.extend(["--gpuvm-screens".into(), "2".into(), "--gpuvm-second-screen".into()]);
        launch["second"] = json!({ "arguments": a, "monitor": other });
    }
    Ok(vec![json!({ "viewerLaunch": launch })])
}

// Restart-VM -Wait -For Heartbeat: the agent answers again.
fn wait_agent(root: &Path, name: &str, timeout_sec: u64) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(timeout_sec);
    while Instant::now() < deadline {
        if inside::agent_up(name) {
            return Ok(());
        }
        if power_state(&load_vm(root, name)?) == "Off" {
            return Err(format!("The machine '{name}' is off."));
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    Err(format!("GpuVM's agent on '{name}' didn't answer in {timeout_sec} s."))
}

#[cfg(test)]
#[path = "connect_tests.rs"]
mod waits;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_addresses_must_be_hosts_of_the_host_subnet() {
        assert!(in_host_subnet("172.20.0.5", "172.20.0.1", 24));
        assert!(!in_host_subnet("172.20.0.1", "172.20.0.1", 24));
        assert!(!in_host_subnet("172.20.1.5", "172.20.0.1", 24));
        assert!(!in_host_subnet("172.20.0.0", "172.20.0.1", 24));
        assert!(!in_host_subnet("172.20.0.255", "172.20.0.1", 24));
        assert!(in_host_subnet("10.0.0.1", "10.0.0.0", 31));
        assert!(!in_host_subnet("x", "172.20.0.1", 24));
        assert!(!in_host_subnet("256.1.1.1", "172.20.0.1", 24));
    }

    #[test]
    fn only_this_pcs_pairing_request_is_answered() {
        let pending = vec![json!({ "id": "1", "address": "::ffff:172.20.0.1:5000", "name": "x" }), json!({ "id": "2", "address": "172.20.0.9" })];
        assert_eq!(pairing_request(&pending, "172.20.0.1", "PC GpuVM").unwrap().unwrap()["id"], "1");
        let by_name = vec![json!({ "id": "3", "name": "PC GpuVM" })];
        assert_eq!(pairing_request(&by_name, "172.20.0.1", "PC GpuVM").unwrap().unwrap()["id"], "3");
        let twice = vec![json!({ "id": "1", "address": "172.20.0.1" }), json!({ "id": "2", "address": "172.20.0.1:1" })];
        assert!(pairing_request(&twice, "172.20.0.1", "PC GpuVM").is_err());
        assert!(pairing_request(&[], "172.20.0.1", "PC GpuVM").unwrap().is_none());
    }

    #[test]
    fn stream_arguments_follow_the_module() {
        let client = json!({ "app": "Desktop", "resolution": "1920x1080", "fps": 60, "bitrateKbps": 0, "codec": "auto", "vsync": false, "framePacing": false, "mouse": "capture", "displayMode": "fullscreen" });
        let a = stream_arguments("172.20.0.2", "AB-12", client.as_object().unwrap()).unwrap();
        assert_eq!(a, ["stream", "172.20.0.2", "\"Desktop\"", "--resolution", "1920x1080", "--fps", "60", "--yuv444", "--no-vsync", "--no-frame-pacing", "--no-absolute-mouse", "--display-mode", "fullscreen", "--capture-system-keys", "fullscreen", "--gpuvm-host-id", "AB-12"]);
        let b = json!({ "app": "Steam Big", "codec": "HEVC", "bitrateKbps": 40000, "vsync": true, "mouse": "absolute", "captureSystemKeys": "never" });
        let b = stream_arguments("ip", "", b.as_object().unwrap()).unwrap();
        assert_eq!(b, ["stream", "ip", "\"Steam Big\"", "--bitrate", "40000", "--video-codec", "HEVC", "--yuv444", "--vsync", "--absolute-mouse", "--capture-system-keys", "never"]);
        assert!(stream_arguments("ip", "", json!({ "app": "a\"b" }).as_object().unwrap()).unwrap_err().contains("Invalid Moonlight app name"));
    }

    #[test]
    fn the_viewer_is_paired_only_with_a_pinned_host_of_that_id() {
        let ini = "[General]\nuniqueid=1\n\n[hosts]\n1\\hostname=OLD\n1\\uuid=AAAA-1\n1\\localaddress=172.29.0.2\n1\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----\\nx\\n-----END CERTIFICATE-----\\n)\n2\\hostname=NEW\n2\\uuid=BBBB-2\n2\\localaddress=172.29.0.2\n2\\srvcert=@ByteArray()\nsize=2\n";
        assert!(ini_has_paired_host(ini, "aaaa-1"));
        assert!(!ini_has_paired_host(ini, "BBBB-2"));
        assert!(!ini_has_paired_host(ini, "CCCC-3"));
        assert!(!ini_has_paired_host("[other]\n1\\uuid=AAAA-1\n1\\srvcert=@ByteArray(x)\n", "AAAA-1"));
    }

    #[test]
    fn the_viewer_pairs_again_when_sunshine_no_longer_lists_its_client() {
        let list = json!({ "named_certs": [{ "name": "PC GpuVM", "uuid": "AB-1" }, { "name": "Other", "uuid": "CD-2" }, { "name": "PC GpuVM", "uuid": "bad uuid" }] });
        let listed = ids_named(&list, "PC GpuVM");
        assert_eq!(listed, ["AB-1"]);
        assert!(still_paired(&listed, Some("ab-1")));
        assert!(!still_paired(&listed, Some("EF-3")), "the recorded client was unpaired in Sunshine");
        assert!(still_paired(&listed, None));
        assert!(!still_paired(&[], None));
        assert!(ids_named(&json!({}), "PC GpuVM").is_empty());
    }

    #[test]
    fn only_a_single_new_client_is_taken_as_the_pairing() {
        let before = vec!["A".to_string()];
        assert_eq!(added_client(&before, vec!["A".into(), "B".into()]).as_deref(), Some("B"));
        assert_eq!(added_client(&before, vec!["A".into()]), None);
        assert_eq!(added_client(&before, vec!["A".into(), "B".into(), "C".into()]), None, "two new clients: neither is known to be this one");
    }

    #[test]
    fn the_viewer_settings_are_read_only_below_the_profile() {
        let profile = Path::new(r"C:\Users\someone");
        assert_eq!(relative_to(profile, Path::new(r"c:\users\SOMEONE\AppData\Local\x.ini")), Some(PathBuf::from(r"AppData\Local\x.ini")));
        assert_eq!(relative_to(profile, Path::new(r"C:\Users\other\AppData\x.ini")), None);
        assert_eq!(relative_to(profile, Path::new(r"C:\Users\someone\..\other\x.ini")), None);
        assert_eq!(relative_to(profile, profile), None);
    }

    #[test]
    fn a_pairing_counts_only_for_the_machine_it_was_made_for() {
        let record = json!({ "machine": "2026-11-01T10:00:00", "hostId": "AAAA-1", "identities": { "S-1-5-21-1": { "key": "00", "client": "c1" } } });
        let own = json!({ "name": "m1", "createdAt": "2026-11-01T10:00:00", "streaming": { "viewerPairing": record } });
        assert_eq!(saved_identity(&own, "S-1-5-21-1").as_deref(), Some("00"));
        assert!(saved_identity(&own, "S-1-5-21-2").is_none(), "another user's pairing isn't this user's");
        let copy = json!({ "name": "m2", "createdAt": "2026-11-20T09:00:00", "streaming": { "viewerPairing": record } });
        assert!(pairing_of(&copy).is_none(), "a copy carries its template's record, which doesn't count");
        let old = json!({ "name": "m3", "streaming": { "viewerPairing": { "machine": "name:m3", "hostId": "B" } } });
        assert!(pairing_of(&old).is_some());
    }

    #[test]
    fn only_a_pem_certificate_and_key_come_back_from_pairing() {
        let good = json!({ "cert": "-----BEGIN CERTIFICATE-----\nMII\n-----END CERTIFICATE-----\n", "key": "-----BEGIN PRIVATE KEY-----\nMII\n-----END PRIVATE KEY-----\n" }).to_string();
        assert!(identity_shape(&good).is_some());
        assert!(identity_shape(&json!({ "cert": "x", "key": "-----BEGIN PRIVATE KEY-----" }).to_string()).is_none());
        assert!(identity_shape(&json!({ "cert": "-----BEGIN CERTIFICATE-----", "key": "nope" }).to_string()).is_none());
        assert!(identity_shape("not json").is_none());
        let huge = json!({ "cert": format!("-----BEGIN CERTIFICATE-----{}", "A".repeat(20000)), "key": "-----BEGIN PRIVATE KEY-----" }).to_string();
        assert!(identity_shape(&huge).is_none());
    }

    // An -Override or a saved state can carry any text: none of it becomes another viewer option.
    #[test]
    fn stream_values_that_could_add_options_are_refused() {
        for (key, value) in [("resolution", json!("1920x1080 --gpuvm-embed 1")), ("resolution", json!("--fps")), ("bitrateKbps", json!("40000 --x")),
            ("bitrateKbps", json!(10)), ("bitrateKbps", json!("9999999")), ("codec", json!("HEVC --x")), ("codec", json!("--display-mode"))] {
            let mut client = json!({ "app": "Desktop" });
            client[key] = value.clone();
            assert!(stream_arguments("ip", "", client.as_object().unwrap()).unwrap_err().starts_with("Invalid"), "{key}: {value}");
        }
        let fine = stream_arguments("ip", "", json!({ "app": "Desktop", "codec": "av1", "bitrateKbps": "20000" }).as_object().unwrap()).unwrap();
        assert_eq!(&fine[3..7], ["--bitrate", "20000", "--video-codec", "AV1"]);
    }

    #[test]
    fn sunshine_encodes_in_software_without_the_gpu_and_returns_to_it_with_the_gpu() {
        let pinned = json!({ "platform": "windows", "sunshine_name": "vm", "adapter_name": "NVIDIA GeForce RTX 4060", "encoder": "nvenc" });
        let soft = encoder_body(&pinned, None).unwrap();
        assert_eq!(Value::Object(soft.clone()), json!({ "sunshine_name": "vm", "encoder": "software" }));
        assert!(encoder_body(&Value::Object(soft.clone()), None).is_none(), "already in software");
        assert!(encoder_body(&pinned, Some("NVIDIA GeForce RTX 4060")).is_none(), "a GPU machine's setup is left alone");
        assert_eq!(Value::Object(encoder_body(&Value::Object(soft), Some("NVIDIA GeForce RTX 4060")).unwrap()), json!({ "sunshine_name": "vm", "adapter_name": "NVIDIA GeForce RTX 4060", "encoder": "nvenc" }));
    }

    #[test]
    fn sunshine_config_is_sent_whole_only_when_a_value_changes() {
        let current =json!({ "platform": "windows", "status": true, "version": "x", "sunshine_name": "vm", "output_name": "{a}" });
        assert!(config_body(&current, &[("output_name", "{a}")]).is_none());
        let body = config_body(&current, &[("output_name", "{b}"), ("nvenc_twopass", "disabled")]).unwrap();
        assert_eq!(Value::Object(body), json!({ "sunshine_name": "vm", "output_name": "{b}", "nvenc_twopass": "disabled" }));
    }

    #[test]
    fn connect_checks_its_arguments_like_the_module() {
        let a = |v: Value| request(v.as_object().unwrap()).err().unwrap_or_default();
        assert!(a(json!({})).contains("missing mandatory parameters: Name"));
        assert!(a(json!({ "Name": "x", "Fps": 5 })).contains("less than the minimum allowed range of 10"));
        assert!(a(json!({ "Name": "x", "Resolution": "big" })).contains("does not match"));
        assert!(a(json!({ "Name": "x", "Codec": "vp9" })).contains("ValidateSet"));
        assert!(a(json!({ "Name": "x", "MemoryGB": 2 })).contains("'MemoryGB'"));
        assert_eq!(a(json!({ "Name": "x", "Other": 1 })), "Argument not allowed: Other");
        assert!(request(json!({ "Name": "x", "Viewer": true, "Pair": true, "Fps": 120 }).as_object().unwrap()).is_ok());
    }
}

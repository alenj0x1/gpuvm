// Making a running machine an agent machine (Install-GpuVMAgent): the agent's program, service and secret went into its
// disk before its first boot; here its installer runs in the machine through that agent, sets up the standard user
// `agent` with a new password and the automatic sign-in, winget is provisioned (packages signed by Microsoft, checked
// here and again inside), Sunshine gets the viewer's display mode, and the machine is power-cycled when asked.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::guestops::{self, file_hash, run};
use super::inside::{self, load_state, load_vm, name_arg, ps_string};
use super::power::{self, power_state};
use crate::core::{acl, download, guest, json as js, secure, state, time, trust, zip};
use crate::hcs::machine;
use crate::worker::{only, Args, Ctx};

const AGENT_INSTALL: &str = include_str!("../../../../guest/run/agent-install.ps1");
const AGENT_INSTALLER: &str = include_str!("../../../../guest/agent/install.ps1");
const WINGET: &str = include_str!("../../../../guest/run/winget.ps1");

const WINGET_COMPONENTS: [&str; 3] = ["winget", "winget-dependencies", "winget-license"];
const WINGET_POLICY_VERSION: u32 = 1;
// Policies drop the Microsoft Store source: its agreement prompt would leave a winget run waiting for an answer.
// Bump WINGET_POLICY_VERSION when this list changes, so templates and machines get it again.
const WINGET_POLICIES: [&str; 7] = [
    "EnableMicrosoftStoreSource",
    "EnableMSAppInstallerProtocol",
    "EnableHashOverride",
    "EnableLocalManifestFiles",
    "EnableLocalArchiveMalwareScanOverride",
    "EnableBypassCertificatePinningForMicrosoftStore",
    "EnableWindowsPackageManagerConfiguration",
];
const WINGET_STAMP_PATH: &str = r"C:\ProgramData\GpuVM\Agent\winget";

fn now() -> String {
    time::local_iso(std::time::SystemTime::now())
}

fn agent_root() -> std::path::PathBuf {
    crate::core::paths::program_data_gpuvm().join("agents")
}

struct Package {
    version: Option<String>,
    hash: String,
    files: Vec<std::path::PathBuf>,
}

// Get-AgentPackage.
fn package() -> Result<Package, String> {
    let (exe, version) = super::transfer::agent_package()?;
    let dist = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dist).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    files.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    let hash = file_hash(&exe)?;
    Ok(Package { version, hash, files })
}

// Get-WingetStampText: which winget packages and policies GpuVM installs.
pub fn winget_stamp_text(manifest: &Value) -> Option<String> {
    if WINGET_COMPONENTS.iter().any(|c| manifest.get(*c).is_none()) {
        return None;
    }
    let mut parts: Vec<String> = WINGET_COMPONENTS.iter().map(|c| format!("{c}={}", ps_string(&manifest[*c]["sha256"]))).collect();
    parts.push(format!("policy={WINGET_POLICY_VERSION}"));
    Some(parts.join(";"))
}

struct WingetFile {
    path: std::path::PathBuf,
    role: &'static str,
}

// Get-WingetPackage: App Installer, its license and its x64 dependencies, each signed by Microsoft.
fn winget_package(ctx: &mut Ctx) -> Result<(Vec<WingetFile>, String), String> {
    let manifest = download::manifest();
    let mut versions: Vec<String> = Vec::new();
    for c in WINGET_COMPONENTS {
        if manifest.get(c).is_none() {
            return Err(format!("This GpuVM's components don't list {c}."));
        }
        let v = ps_string(&manifest[c]["version"]);
        if !versions.contains(&v) {
            versions.push(v);
        }
    }
    if versions.len() != 1 {
        return Err(format!("winget's components come from different releases ({}); update them together.", versions.join(", ")));
    }
    let bundle = download::component("winget", &manifest, &mut |m| ctx.progress(m))?;
    let license = download::component("winget-license", &manifest, &mut |m| ctx.progress(m))?;
    let archive = download::component("winget-dependencies", &manifest, &mut |m| ctx.progress(m))?;
    if !trust::is_microsoft(&bundle) {
        return Err("App Installer's package doesn't carry Microsoft's signature; it isn't used.".into());
    }
    // Only the x64 packages, by plain names (the zip's hash is pinned, but an entry never picks its own path).
    let dir = archive.parent().map(|p| p.join("x64")).unwrap_or_default();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut deps = Vec::new();
    let mut zipped = std::fs::File::open(&archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    for entry in zip::entries(&mut zipped, 10_000)? {
        let Some(file) = entry.name.strip_prefix("x64/") else { continue };
        let plain = file.to_lowercase().ends_with(".appx") && file.len() > 5 && file.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.' || c == '-');
        if !plain {
            continue;
        }
        let path = dir.join(file);
        let mut out = std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        std::io::copy(&mut zip::open(&mut zipped, &entry)?, &mut out).map_err(|e| format!("{}: {e}", path.display()))?;
        deps.push(path);
    }
    if deps.is_empty() {
        return Err("App Installer's dependencies zip has no x64 packages.".into());
    }
    for p in &deps {
        if !trust::is_microsoft(p) {
            return Err(format!("{} doesn't carry Microsoft's signature; it isn't used.", p.file_name().unwrap_or_default().to_string_lossy()));
        }
    }
    let mut files = vec![WingetFile { path: bundle, role: "bundle" }, WingetFile { path: license, role: "license" }];
    files.extend(deps.into_iter().map(|path| WingetFile { path, role: "dependency" }));
    Ok((files, versions.remove(0)))
}

// Install-GuestWinget: 'current' when the machine already has this GpuVM's winget, 'installed' when it got it now.
fn install_winget(name: &str, ctx: &mut Ctx) -> Result<&'static str, String> {
    let want = winget_stamp_text(&download::manifest()).ok_or("This GpuVM's components don't list winget.")?;
    let have = ps_string(&guestops::last(&run(name, WINGET, &[json!("stamp"), json!(WINGET_STAMP_PATH)])?));
    if have == want {
        return Ok("current");
    }
    let (files, version) = winget_package(ctx)?;
    ctx.progress(&format!("Installing winget {version} in the machine"));
    let dir = ps_string(&guestops::last(&run(name, WINGET, &[json!("dir")])?));
    let installed = (|| {
        let mut list = Vec::new();
        for f in &files {
            let leaf = f.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            guest::send_file(name, &f.path, &format!(r"{dir}\{leaf}"))?;
            list.push(json!({ "name": leaf, "sha256": file_hash(&f.path)?, "role": f.role }));
        }
        let policies: Map<String, Value> = WINGET_POLICIES.iter().map(|p| (p.to_string(), json!(0))).collect();
        run(name, WINGET, &[json!("install"), json!(dir), json!(list), json!(want), Value::Object(policies), json!(WINGET_STAMP_PATH)])
    })();
    let _ = run(name, WINGET, &[json!("clean"), json!(dir)]);
    let out = installed?;
    ctx.progress(&format!("winget is provisioned (App Installer {})", ps_string(&guestops::last(&out))));
    Ok("installed")
}

// Get-GpuVMStreamMode: the viewer's display mode, "1920x1080@60".
pub fn stream_mode(saved: &Value, ctx: &mut Ctx) -> String {
    let client = &saved["config"]["streaming"]["client"];
    let chosen = client.get("monitor").map(ps_string).unwrap_or_default();
    let mut fps = client["fps"].as_i64().unwrap_or_else(|| client["fps"].as_f64().unwrap_or(0.0) as i64);
    if fps <= 0 {
        let hz = guestops::resolve_monitor(&chosen, ctx).and_then(|t| t["hz"].as_f64()).unwrap_or(0.0);
        fps = guestops::stream_fps(0, hz);
    }
    format!("{}@{}", ps_string(&client["resolution"]), guestops::stream_fps(fps, 0.0))
}

// What turning a machine off asks of it, apart so the waits can be tested without a machine.
trait Switch {
    fn state(&mut self) -> Result<&'static str, String>;
    // Asks Windows to shut down; Err when nobody took the request.
    fn ask_shutdown(&mut self) -> Result<(), String>;
    fn cut(&mut self) -> Result<(), String>;
}

struct LiveSwitch<'a> {
    root: &'a Path,
    name: &'a str,
}

impl Switch for LiveSwitch<'_> {
    fn state(&mut self) -> Result<&'static str, String> {
        load_vm(self.root, self.name).map(|m| power_state(&m))
    }
    fn ask_shutdown(&mut self) -> Result<(), String> {
        crate::core::broker::agent(self.name, "sys.power", json!({ "action": "shutdown" }), 15).map(|_| ())
    }
    fn cut(&mut self) -> Result<(), String> {
        machine::power_off(&mut load_vm(self.root, self.name)?)
    }
}

// Stop-GpuVMBounded: Windows asked to shut down, turned off when it doesn't in time. A request nobody took never cuts
// the power before the shutdown time is over.
fn stop_bounded(sw: &mut dyn Switch, name: &str, shutdown: Duration, off: Duration, tick: Duration, ctx: &mut Ctx) -> Result<(), String> {
    let wait_off = |sw: &mut dyn Switch, wait: Duration| {
        let deadline = Instant::now() + wait;
        while Instant::now() < deadline && sw.state().map(|s| s != "Off").unwrap_or(false) {
            std::thread::sleep(tick);
        }
        sw.state().map(|s| s == "Off").unwrap_or(true)
    };
    if sw.state()? == "Off" {
        return Ok(());
    }
    if !shutdown.is_zero() {
        if let Err(e) = sw.ask_shutdown() {
            crate::core::power::log(&format!("{name}'s agent didn't take the shutdown ({e})"));
        }
        if wait_off(sw, shutdown) {
            return Ok(());
        }
        ctx.warning(&format!("Windows in '{name}' didn't shut down in {} s; it is turned off.", shutdown.as_secs()));
        crate::core::power::log(&format!("{name} didn't shut down in {} s; turned off", shutdown.as_secs()));
    }
    sw.cut()?;
    if wait_off(sw, off) {
        return Ok(());
    }
    Err(format!("'{name}' couldn't be turned off (it is {}).", sw.state()?))
}

struct Waits {
    shutdown: Duration,
    off: Duration,
    tick: Duration,
}

const CYCLE_WAITS: Waits = Waits { shutdown: Duration::from_secs(90), off: Duration::from_secs(30), tick: Duration::from_secs(1) };

// Off, then on only once it is off.
fn off_then_on(sw: &mut dyn Switch, name: &str, w: &Waits, ctx: &mut Ctx, start: impl FnOnce(&mut Ctx) -> Result<(), String>) -> Result<(), String> {
    stop_bounded(sw, name, w.shutdown, w.off, w.tick, ctx)?;
    start(ctx)
}

// A disposable machine being power-cycled isn't deleted by the sweep for being off meanwhile (for 10 minutes at most).
pub(crate) fn hold_disposable(root: &Path, name: &str) -> Result<bool, String> {
    let mut s = state::load(root, name)?;
    if !s["disposable"].is_object() {
        return Ok(false);
    }
    s["disposable"]["cyclingUntil"] = json!(time::utc_iso(std::time::SystemTime::now() + Duration::from_secs(600)));
    state::save(root, name, &s)?;
    Ok(true)
}

pub(crate) fn release_disposable(root: &Path, name: &str) {
    if let Ok(mut s) = state::load(root, name) {
        if let Some(d) = s["disposable"].as_object_mut() {
            if d.shift_remove("cyclingUntil").is_some() {
                let _ = state::save(root, name, &s);
            }
        }
    }
}

// `work` with a disposable machine held when it turns the machine off and on again (`hold`).
pub(crate) fn holding<T>(root: &Path, name: &str, hold: bool, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let held = hold && hold_disposable(root, name)?;
    let done = work();
    if held {
        release_disposable(root, name);
    }
    done
}

// Restart-GpuVMCold: a power cycle, not a restart: some copies get no display path, a GPU partition state only a power
// cycle clears.
pub fn restart_cold(root: &Path, name: &str, ctx: &mut Ctx) -> Result<(), String> {
    let m = load_vm(root, name)?;
    let disposable = hold_disposable(root, name)?;
    ctx.progress("Turning the machine off and on again");
    let cycled = power::transition(&m, true, ctx, |ctx| {
        off_then_on(&mut LiveSwitch { root, name }, name, &CYCLE_WAITS, ctx, |ctx| {
            let s = state::load(root, name).ok();
            power::sync_isolation(root, name, s.as_ref(), ctx)?;
            power::start_machine(root, name, ctx)
        })
    });
    if disposable {
        release_disposable(root, name);
    }
    cycled
}

// Initialize-GuestStreamingForAgent: GpuVM's Sunshine with its capture, pinned to the agent's virtual display.
fn streaming_for_agent(root: &Path, name: &str, ctx: &mut Ctx) -> Result<(), String> {
    let saved = load_state(root, name)?;
    if !js::truthy(&saved["streaming"]) || !js::truthy(&saved["config"]["streaming"]["virtualDisplay"]) {
        return Ok(());
    }
    let helper = match guestops::install_sunshine_capture(root, name, ctx) {
        Ok(h) => h,
        Err(e) => {
            ctx.warning(&format!("Couldn't install GpuVM's Sunshine capture helper: {e}"));
            "failed"
        }
    };
    if js::truthy(&saved["streamingFromTemplate"]) && helper == "unchanged" {
        let changed = guestops::capture_mode(name, false, ctx)?;
        let mut s = load_state(root, name)?;
        if let Some(o) = s.as_object_mut() {
            o.shift_remove("streamingFromTemplate");
        }
        state::save(root, name, &s)?;
        if !changed {
            return Ok(());
        }
    }
    let address = super::connect::endpoint(root, name, 120, ctx)?.address;
    let mut api = super::connect::sunshine_api(&saved, &address)?;
    super::connect::wait_sunshine(&api, 180, "Waiting for Sunshine", None, ctx)?;
    super::connect::keep_certificate(root, name, &api)?;
    api.pin = api.seen.borrow().clone().or(api.pin.take());
    guestops::capture_mode(name, false, ctx)?;
    super::connect::wait_sunshine(&api, 120, "Sunshine is restarting with the new settings", None, ctx)?;
    super::connect::set_virtual_display(&api, true, Some(name), ctx)
}

fn user_arg(args: &Args) -> Result<String, String> {
    match args.get("User").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        None => Ok("agent".into()),
        Some(u) => ["agent", "own"].iter().find(|s| s.eq_ignore_ascii_case(u)).map(|s| s.to_string()).ok_or_else(|| {
            format!("Cannot validate argument on parameter 'User'. The argument \"{u}\" does not belong to the set \"agent,own\" specified by the ValidateSet attribute. Supply an argument that is in the set and then try the command again.")
        }),
    }
}

pub fn install_command(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "User"])?;
    let name = name_arg(args, "Name")?;
    let user = user_arg(args)?;
    let root = crate::core::paths::default_root()?;
    install(&root, name, &user, ctx).map(|v| vec![v])
}

/// Install-GpuVMAgent. Any failure stops it: it never reports success with a step left undone.
pub fn install(root: &Path, name: &str, user: &str, ctx: &mut Ctx) -> Result<Value, String> {
    let mut saved = load_state(root, name)?;
    let vm = load_vm(root, name)?;
    if power_state(&vm) != "Running" {
        return Err(format!("Start '{name}' first: the agent is installed into the running machine."));
    }
    if !js::truthy(&saved["guest"]) {
        return Err(format!("GpuVM doesn't know the account of '{name}'. Save it first (Set-GpuVMGuestCredential)."));
    }
    let package = package()?;
    let vm_id = vm.vm_id.clone().unwrap_or_else(|| "00000000-0000-0000-0000-000000000000".into()).to_lowercase();
    let folder = agent_root().join(&vm_id);
    acl::init_root(&agent_root())?;
    acl::init_root(&folder)?;
    let mut timing = Map::new();
    let watch = Instant::now();
    let ms = |w: &Instant| json!(w.elapsed().as_millis() as u64);

    // The first-time setup runs at the first sign-in of the machine's own account: switching to `agent` first would skip it.
    inside::wait_ready(root, name, ctx, 1800, "Waiting for Windows")?;
    // Without a viewer the console's only display is the Hyper-V one: it stays on for the agent.
    if let Err(e) = guestops::enable_hyperv_video(name) {
        ctx.warning(&format!("Couldn't turn the machine's Hyper-V display on: {e}"));
    }
    timing.insert("firstSetup".into(), ms(&watch));
    super::guest_password::rotate_if_pending(root, name, ctx);
    let sign_in_as = if user == "own" { "previous" } else { "agent" };
    timing.insert("session".into(), ms(&watch));
    let setup = guestops::last(&run(name, AGENT_INSTALL, &[json!("setup"), json!(package.hash)])?);
    let dir = ps_string(&setup["Dir"]);
    let same = setup["Same"] == json!(true);
    let output = (|| {
        if same {
            run(name, AGENT_INSTALL, &[json!("same"), setup["Installed"].clone(), json!(dir), json!(package.version.clone().unwrap_or_default())])?;
        } else {
            ctx.progress("Copying the agent into the machine");
            for f in &package.files {
                guest::send_file(name, f, &format!(r"{dir}\{}", f.file_name().unwrap_or_default().to_string_lossy()))?;
            }
        }
        timing.insert("copy".into(), ms(&watch));
        ctx.progress("Installing the agent and its user");
        // The agent's program, service and secret went into the disk before its first boot, and this runs through that
        // service: the installer leaves it running and only sets up the agent's user and sign-in.
        let out = run(name, AGENT_INSTALL, &[json!("install"), json!(AGENT_INSTALLER), json!(dir), json!(sign_in_as)])?;
        timing.insert("install".into(), ms(&watch));
        Ok::<Vec<Value>, String>(out)
    })();
    let _ = run(name, AGENT_INSTALL, &[json!("clean"), Value::Null, json!(dir)]);
    let output = output?;
    let winget = match install_winget(name, ctx) {
        Ok(w) => w,
        Err(e) => {
            ctx.warning(&format!("winget couldn't be installed in '{name}': {e}"));
            "failed"
        }
    };
    timing.insert("winget".into(), ms(&watch));
    let result = output.iter().rev().find(|o| o.is_object() && o.get("password").is_some()).cloned().unwrap_or(Value::Null);
    let password = ps_string(&result["password"]);
    if password.is_empty() {
        return Err("The agent's installer in the machine didn't return the agent user's password.".into());
    }
    let version = match ps_string(&result["version"]) {
        v if !v.is_empty() => json!(v),
        _ => json!(package.version),
    };
    saved = load_state(root, name)?;
    saved["agent"] = json!({ "user": "agent", "password": secure::protect(&password)?, "vmId": vm_id, "version": version, "signInAs": user, "installedAt": now() });
    saved["use"] = json!("agent");
    state::save(root, name, &saved)?;
    power::sync_isolation(root, name, Some(&saved), ctx)?;
    let mut streaming = "none";
    let mut streaming_error = Value::Null;
    if js::truthy(&saved["streaming"]) && js::truthy(&saved["config"]["streaming"]["virtualDisplay"]) {
        streaming = "failed";
        let set = (|| -> Result<(), String> {
            let mode = stream_mode(&saved, ctx);
            // Added before the power cycle, so the agent finds the exact mode at boot instead of the closest one.
            let hz = mode.rsplit('@').next().and_then(|h| h.parse::<i64>().ok()).unwrap_or(0);
            if (30..=240).contains(&hz) && ![30, 60, 90, 120, 144, 165, 244].contains(&hz) {
                guestops::add_refresh_rate(name, hz)?;
            }
            guestops::agent_display_mode(root, name, &mode)?;
            if let Some((w, h, hz)) = guestops::parse_mode(&mode) {
                guestops::vdd_preferred_mode(name, w, h, hz)?;
            }
            streaming_for_agent(root, name, ctx)
        })();
        match set {
            Ok(()) => streaming = "ready",
            Err(e) => {
                ctx.warning(&format!("Couldn't tell the agent the viewer's display mode: {e}"));
                streaming_error = json!(e);
            }
        }
    }
    let installed_at = saved["agent"]["installedAt"].clone();
    // Marked as this backend's, as register_installed does: the hourly sweep removes registrations it can't tell are.
    state::write(&folder.join("agent.json"), &json!({ "vmId": vm_id, "name": name, "folder": root.join(name), "backend": "hcs", "version": version, "installedAt": installed_at }))?;
    let restart = js::truthy(&result["rebootNeeded"]);
    if restart {
        // Off and on, not a restart: a restart keeps the GPU partition's state, which can leave the session without a display.
        restart_cold(root, name, ctx)?;
    }
    timing.insert("total".into(), ms(&watch));
    Ok(json!({
        "name": name, "vmId": vm_id, "version": version, "fastPath": js::truthy(&result["fastPath"]), "exeSent": !same,
        "restarted": restart, "streaming": streaming, "streamingError": streaming_error, "winget": winget, "ms": timing,
    }))
}

// Test-GpuVMAgentStale: an agent machine whose agent is pending, unknown or older than the one this GpuVM ships.
pub fn agent_stale(saved: &Value, bundled: Option<&str>) -> bool {
    if saved["use"].as_str() != Some("agent") {
        return false;
    }
    let agent = &saved["agent"];
    if !agent.is_object() {
        return true;
    }
    if js::truthy(&agent["pending"]) {
        return true;
    }
    let Some(bundled) = bundled.filter(|b| !b.is_empty()) else { return false };
    let have = ps_string(&agent["version"]);
    if have.is_empty() {
        return true;
    }
    match (version_of(&have), version_of(bundled)) {
        (Some(a), Some(b)) => a < b,
        _ => have != bundled,
    }
}

/// Whether an agent's version is older than the one this GpuVM ships (an unknown one counts as older).
pub fn older(have: &str, bundled: &str) -> bool {
    match (version_of(have), version_of(bundled)) {
        (Some(a), Some(b)) => a < b,
        _ => have != bundled,
    }
}

// [version] of the leading "1.2" to "1.2.3.4": missing parts are below 0, as .NET compares them.
fn version_of(v: &str) -> Option<Vec<i64>> {
    let mut parts = Vec::new();
    for p in v.split('.') {
        let digits: String = p.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            break;
        }
        parts.push(digits.parse().ok()?);
        if digits.len() != p.len() || parts.len() == 4 {
            break;
        }
    }
    if parts.len() < 2 {
        return None;
    }
    while parts.len() < 4 {
        parts.push(-1);
    }
    Some(parts)
}

// Update-GpuVMAgentIfStale: true when the agent was installed again and Windows restarted for it.
pub fn update_if_stale(root: &Path, name: &str, ctx: &mut Ctx) -> Result<bool, String> {
    let saved = load_state(root, name)?;
    if saved["use"].as_str() != Some("agent") {
        return Ok(false);
    }
    let Ok(package) = package() else { return Ok(false) };
    if !agent_stale(&saved, package.version.as_deref()) {
        return Ok(false);
    }
    let user = match &saved["agent"]["signInAs"] {
        v if saved["agent"].is_object() && js::truthy(v) => ps_string(v),
        _ => "agent".into(),
    };
    let before = inside::boot_time(name).unwrap_or_default();
    ctx.progress("Updating GpuVM's agent in the machine");
    let installed = match install(root, name, &user, ctx) {
        Ok(i) => i,
        Err(e) => {
            ctx.warning(&format!("GpuVM's agent couldn't be updated in '{name}': {e}"));
            return Ok(false);
        }
    };
    if !js::truthy(&installed["restarted"]) {
        return Ok(false);
    }
    // The install requests a restart and returns at once: wait until the old Windows is gone.
    let deadline = Instant::now() + Duration::from_secs(600);
    while Instant::now() < deadline {
        if inside::boot_time(name).is_ok_and(|now| !now.is_empty() && now != before) {
            break;
        }
        super::connect::still_on(root, name, false)?;
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_or_unknown_agent_is_updated() {
        assert!(older("0.5.1", "0.6.0"));
        assert!(older("", "0.6.0"));
        assert!(!older("0.6.0", "0.6.0"));
        assert!(!older("0.7.0", "0.6.0"));
        assert!(older("0.5.10", "0.6"));
    }

    #[test]
    fn agent_staleness_follows_the_module() {
        let m = |agent: Value| json!({ "use": "agent", "agent": agent });
        assert!(!agent_stale(&json!({ "use": null }), Some("1.0.0")));
        assert!(agent_stale(&json!({ "use": "agent" }), Some("1.0.0")));
        assert!(agent_stale(&m(json!({ "pending": true, "version": "9.9.9" })), Some("1.0.0")));
        assert!(!agent_stale(&m(json!({ "version": "1.0.0" })), None));
        assert!(agent_stale(&m(json!({ "version": "" })), Some("1.0.0")));
        assert!(agent_stale(&m(json!({ "version": "0.9.3" })), Some("0.10.0")));
        assert!(!agent_stale(&m(json!({ "version": "0.10.0" })), Some("0.10.0")));
        assert!(!agent_stale(&m(json!({ "version": "1.2.0" })), Some("1.1.9-beta")));
        assert!(agent_stale(&m(json!({ "version": "1.2" })), Some("1.2.0")));
        assert!(agent_stale(&m(json!({ "version": "dev" })), Some("1.0.0")));
        assert!(!agent_stale(&m(json!({ "version": "dev" })), Some("dev")));
    }

    #[derive(Default)]
    struct FakeSwitch {
        takes_shutdown: bool,
        off_after_polls: usize,
        cut_works: bool,
        polls: usize,
        asked: bool,
        off: bool,
        log: Vec<&'static str>,
    }

    impl Switch for FakeSwitch {
        fn state(&mut self) -> Result<&'static str, String> {
            self.polls += 1;
            if self.asked && self.takes_shutdown && self.polls >= self.off_after_polls {
                self.off = true;
            }
            Ok(if self.off { "Off" } else { "Running" })
        }
        fn ask_shutdown(&mut self) -> Result<(), String> {
            self.log.push("asked");
            self.asked = true;
            if self.takes_shutdown { Ok(()) } else { Err("still starting".into()) }
        }
        fn cut(&mut self) -> Result<(), String> {
            self.log.push("cut");
            self.off |= self.cut_works;
            Ok(())
        }
    }

    const QUICK: Waits = Waits { shutdown: Duration::from_millis(150), off: Duration::from_millis(50), tick: Duration::from_millis(5) };

    fn cycle(sw: &mut FakeSwitch) -> (Result<(), String>, bool, String) {
        let id = json!(1);
        let mut out = Vec::new();
        let mut started = false;
        let r = off_then_on(sw, "m1", &QUICK, &mut Ctx::new(&id, &mut out), |_| {
            started = true;
            Ok(())
        });
        (r, started, String::from_utf8(out).unwrap())
    }

    #[test]
    fn a_cold_restart_shuts_windows_down_waits_until_off_then_starts() {
        let mut sw = FakeSwitch { takes_shutdown: true, off_after_polls: 4, ..Default::default() };
        let (r, started, events) = cycle(&mut sw);
        assert!(r.is_ok() && started);
        assert_eq!(sw.log, vec!["asked"], "no power cut when Windows shuts down in time");
        assert!(events.is_empty());
    }

    #[test]
    fn a_cold_restart_turns_it_off_when_windows_doesnt_shut_down_in_time() {
        let mut sw = FakeSwitch { takes_shutdown: true, off_after_polls: usize::MAX, cut_works: true, ..Default::default() };
        let (r, started, events) = cycle(&mut sw);
        assert!(r.is_ok() && started);
        assert_eq!(sw.log, vec!["asked", "cut"]);
        assert!(events.contains("didn't shut down in"), "{events}");
    }

    #[test]
    fn a_shutdown_nobody_took_cuts_power_only_when_its_time_is_over() {
        let mut sw = FakeSwitch { takes_shutdown: false, cut_works: true, ..Default::default() };
        let t = Instant::now();
        let (r, started, _) = cycle(&mut sw);
        assert!(r.is_ok() && started);
        assert!(t.elapsed() >= QUICK.shutdown, "the plug isn't pulled at once");
        assert_eq!(sw.log, vec!["asked", "cut"]);
    }

    #[test]
    fn a_machine_that_cant_be_turned_off_is_never_started() {
        let mut sw = FakeSwitch { takes_shutdown: false, cut_works: false, ..Default::default() };
        let (r, started, _) = cycle(&mut sw);
        assert!(r.unwrap_err().contains("couldn't be turned off (it is Running)"));
        assert!(!started);
        let mut off = FakeSwitch { off: true, ..Default::default() };
        let (r, started, _) = cycle(&mut off);
        assert!(r.is_ok() && started && off.log.is_empty(), "a machine already off is only started");
    }

    #[test]
    fn the_sweep_leaves_a_disposable_machine_alone_while_it_is_power_cycled() {
        let root = std::env::temp_dir().join(format!("gpuvm-cycle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let used = json!({ "disposable": { "createdAt": "2026-11-01T10:00:00Z", "startedAt": "2026-11-01T10:01:00Z" } });
        state::save(&root, "d1", &used).unwrap();
        state::save(&root, "keep", &json!({ "name": "keep" })).unwrap();
        assert!(super::super::machines::disposable_done(&used, "Off"));
        assert!(hold_disposable(&root, "d1").unwrap());
        assert!(!hold_disposable(&root, "keep").unwrap());
        let held = state::load(&root, "d1").unwrap();
        assert!(!super::super::machines::disposable_done(&held, "Off"), "off during the cycle, it isn't swept");
        release_disposable(&root, "d1");
        let after = state::load(&root, "d1").unwrap();
        assert!(after["disposable"].get("cyclingUntil").is_none());
        assert!(super::super::machines::disposable_done(&after, "Off"));
        assert!(state::load(&root, "keep").unwrap().get("disposable").is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_agent_is_never_installed_into_a_machine_that_is_off() {
        let root = std::env::temp_dir().join(format!("gpuvm-install-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("m1");
        std::fs::create_dir_all(&dir).unwrap();
        let m = machine::Machine { name: "m1".into(), dir, memory_mb: 4096, cpus: 2, mac: "00-15-5D-01-02-03".into(), gpu: None, services: Vec::new(), isolated: true,
            ip: None, endpoint: None, vm_id: None, system: Some(format!("gpuvm-m1-{:08x}", std::process::id())), disks: Vec::new(), repair_off: false };
        m.save().unwrap();
        state::save(&root, "m1", &json!({ "name": "m1", "guest": { "user": "gpuvm" } })).unwrap();
        let id = json!(1);
        let mut out = Vec::new();
        let e = install(&root, "m1", "agent", &mut Ctx::new(&id, &mut out)).unwrap_err();
        assert!(e.contains("Start 'm1' first"), "{e}");
        assert!(state::load(&root, "m1").unwrap().get("agent").is_none(), "nothing recorded");
        assert!(install(&root, "m2", "agent", &mut Ctx::new(&id, &mut out)).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_stream_mode_is_the_viewer_resolution_at_its_rate() {
        let id = json!(1);
        let mut out = Vec::new();
        let mut ctx = Ctx::new(&id, &mut out);
        let saved = |fps: Value| json!({ "config": { "streaming": { "client": { "resolution": "2560x1440", "fps": fps } } } });
        assert_eq!(stream_mode(&saved(json!(144)), &mut ctx), "2560x1440@144");
        assert_eq!(stream_mode(&saved(json!(120.0)), &mut ctx), "2560x1440@120");
        let mode = stream_mode(&saved(json!(0)), &mut ctx);
        let hz: i64 = mode.strip_prefix("2560x1440@").unwrap().parse().unwrap();
        assert!((30..=240).contains(&hz), "the monitor's rate, within what the agent takes: {mode}");
    }

    #[test]
    fn the_winget_stamp_names_each_package_and_the_policies() {
        let manifest = json!({ "winget": { "sha256": "a" }, "winget-dependencies": { "sha256": "b" }, "winget-license": { "sha256": "c" } });
        assert_eq!(winget_stamp_text(&manifest).unwrap(), "winget=a;winget-dependencies=b;winget-license=c;policy=1");
        assert!(winget_stamp_text(&json!({ "winget": {} })).is_none());
    }
}

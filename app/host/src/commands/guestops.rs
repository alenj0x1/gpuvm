// What GpuVM sets up inside a running machine when it is opened or gets its agent: the display, Sunshine and its
// capture helper, controller support, audio, administrator prompts and pending work. Each guest step is a Windows
// PowerShell script (guest\run\*.ps1) run as SYSTEM through the machine's agent.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::inside::{self, ps_string};
use crate::core::{download, guest, json as js, paths, state, zip::Sha256};
use crate::worker::Ctx;

pub const GUEST_TIMEOUT: u64 = 585;

const SIGN_IN: &str = include_str!("../../../../guest/run/sign-in.ps1");
const CONSOLE_SESSION: &str = include_str!("../../../../guest/run/console-session.ps1");
const DISPLAY_RESOLUTION: &str = include_str!("../../../../guest/run/display-resolution.ps1");
const SET_RESOLUTION: &str = include_str!("../../../../guest/set-resolution.ps1");
const REFRESH_RATE: &str = include_str!("../../../../guest/run/refresh-rate.ps1");
const SCREENS: &str = include_str!("../../../../guest/run/screens.ps1");
const VDD_REPAIR: &str = include_str!("../../../../guest/run/vdd-repair.ps1");
const SECOND_SUNSHINE: &str = include_str!("../../../../guest/run/second-sunshine.ps1");
const VDD_MODE: &str = include_str!("../../../../guest/run/vdd-mode.ps1");
const AGENT_DISPLAY_MODE: &str = include_str!("../../../../guest/run/agent-display-mode.ps1");
const HYPERV_VIDEO: &str = include_str!("../../../../guest/run/hyperv-video.ps1");
const CAPTURE: &str = include_str!("../../../../guest/run/capture.ps1");
const CAPTURE_MODE: &str = include_str!("../../../../guest/capture-mode.ps1");
const ADMIN_PROMPT_INSTALL: &str = include_str!("../../../../guest/run/admin-prompt-install.ps1");
const ADMIN_PROMPT: &[u8] = include_bytes!("../../../../guest/admin-prompt.ps1");
const SUNSHINE_FORK: &str = include_str!("../../../../guest/run/sunshine-fork.ps1");
const GAMEPAD: &str = include_str!("../../../../guest/run/gamepad.ps1");
const AUDIO: &str = include_str!("../../../../guest/run/audio.ps1");
const STREAMING: &str = include_str!("../../../../guest/streaming.ps1");
const ADMIN_FOLDER: &str = include_str!("../../../../guest/run/admin-folder.ps1");
pub const FOLDERS: &str = include_str!("../../../../guest/run/folders.ps1");
const PENDING: &str = include_str!("../../../../guest/run/pending.ps1");
const IDENTITY_RESET: &str = include_str!("../../../../guest/run/identity-reset.ps1");

const ADMIN_PROMPT_DIR: &str = r"C:\Program Files\GpuVM\AdminPrompt";
const SUNSHINE_DIR: &str = r"C:\Program Files\Sunshine";

pub fn run(name: &str, script: &str, args: &[Value]) -> Result<Vec<Value>, String> {
    guest::run(name, script, args, GUEST_TIMEOUT)
}

// @($x)[-1] and @($x)[0] of what the guest returned.
pub fn last(out: &[Value]) -> Value {
    out.last().cloned().unwrap_or(Value::Null)
}

pub fn first(out: &[Value]) -> Value {
    out.first().cloned().unwrap_or(Value::Null)
}

pub fn sha256_upper(bytes: &[u8]) -> String {
    let mut s = Sha256::new();
    s.update(bytes);
    s.hex().to_uppercase()
}

pub fn file_hash(path: &Path) -> Result<String, String> {
    download::file_sha256(path).map(|h| h.to_uppercase()).ok_or_else(|| format!("{} can't be read.", path.display()))
}

fn announce(ctx: &mut Ctx, last: &mut Option<String>, message: &str) {
    if last.as_deref() != Some(message) {
        ctx.progress(message);
        *last = Some(message.to_string());
    }
}

// Wait-GuestSignIn: someone signed in with a desktop; a Windows that restarts meanwhile is waited for again.
pub fn wait_sign_in(root: &Path, name: &str, ctx: &mut Ctx, timeout_sec: u64) -> Result<bool, String> {
    let status = || match run(name, SIGN_IN, &[]) {
        Ok(out) => ps_string(&last(&out)),
        Err(_) => "restarting".to_string(),
    };
    let restarted = |ctx: &mut Ctx, left: u64| inside::wait_ready(root, name, ctx, left, "Windows is restarting");
    sign_in_loop(ctx, Duration::from_secs(timeout_sec), Duration::from_secs(2), status, restarted)
}

// The sign-in wait apart from the machine: `status` is the guest's answer, `restarted` waits for Windows again.
fn sign_in_loop(ctx: &mut Ctx, timeout: Duration, tick: Duration, mut status: impl FnMut() -> String, mut restarted: impl FnMut(&mut Ctx, u64) -> Result<(), String>) -> Result<bool, String> {
    let deadline = Instant::now() + timeout;
    let mut announced: Option<String> = None;
    while Instant::now() < deadline {
        let status = status();
        if status == "ready" {
            return Ok(true);
        }
        let message = match status.as_str() {
            "updating" => "Finishing updates",
            "restarting" => "Windows is restarting",
            _ => "Signing in to Windows",
        };
        announce(ctx, &mut announced, message);
        if status == "restarting" {
            std::thread::sleep(tick + tick / 2);
            let left = deadline.saturating_duration_since(Instant::now()).as_secs().max(30);
            restarted(ctx, left)?;
            announced = None;
            continue;
        }
        std::thread::sleep(tick);
    }
    ctx.warning("Windows didn't sign in on the VM in time; the display and sound might not be ready.");
    Ok(false)
}

pub fn repair_console_session(name: &str) -> Result<String, String> {
    Ok(guest::text(&first(&run(name, CONSOLE_SESSION, &[])?), 20))
}

// Resolve-GpuVMStreamFps: the chosen FPS, or the monitor's refresh rate (30 to 240; 60 below 30).
pub fn stream_fps(fps: i64, hz: f64) -> i64 {
    if fps > 0 {
        return fps;
    }
    let hz = if hz > 0.0 { crate::core::round(hz, 0) } else { crate::core::round(primary_refresh(), 0) };
    if hz < 30.0 {
        return 60;
    }
    hz.min(240.0) as i64
}

fn primary_refresh() -> f64 {
    let all = crate::core::sys::monitors();
    all.iter().find(|m| m.x == 0 && m.y == 0).or(all.first()).map(|m| m.hz).unwrap_or(0.0)
}

// Get-HostMonitor and Resolve-HostMonitor: the chosen monitor by id, else the main one.
pub fn host_monitors() -> Vec<Value> {
    crate::core::sys::monitors()
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            json!({
                "id": m.id,
                "name": if m.name.is_empty() { format!("Monitor {}", i + 1) } else { m.name },
                "primary": m.x == 0 && m.y == 0,
                "x": m.x, "y": m.y, "width": m.width, "height": m.height,
                "hz": crate::core::round(m.hz, 0) as i64,
            })
        })
        .collect()
}

pub fn resolve_monitor(monitor: &str, ctx: &mut Ctx) -> Option<Value> {
    let all = host_monitors();
    if all.is_empty() {
        return None;
    }
    if !monitor.is_empty() && !monitor.eq_ignore_ascii_case("primary") {
        if let Some(m) = all.iter().find(|m| m["id"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(monitor))) {
            return Some(m.clone());
        }
        ctx.progress("The chosen monitor isn't connected: opening on the main one");
    }
    all.iter().find(|m| m["primary"] == json!(true)).cloned().or_else(|| all.first().cloned())
}

pub struct Resolution {
    pub ok: bool,
    pub applied: String,
    pub error: String,
    pub changed: bool,
    pub available: Option<String>,
    // The virtual screens as Windows names them (\\.\DISPLAYn): the main one, and the second one when there are two.
    pub device: String,
    pub second: String,
}

fn range_error(param: &str, value: i64, min: i64, max: i64) -> String {
    if value < min {
        format!("Cannot validate argument on parameter '{param}'. The {value} argument is less than the minimum allowed range of {min}. Supply an argument that is greater than or equal to {min} and then try the command again.")
    } else {
        format!("Cannot validate argument on parameter '{param}'. The {value} argument is greater than the maximum allowed range of {max}. Supply an argument that is less than or equal to {max} and then try the command again.")
    }
}

// Add-GuestRefreshRate.
pub fn add_refresh_rate(name: &str, hz: i64) -> Result<bool, String> {
    if !(30..=240).contains(&hz) {
        return Err(range_error("Hz", hz, 30, 240));
    }
    Ok(last(&run(name, REFRESH_RATE, &[json!(hz)])?) == json!(true))
}

// Set-GuestVddPreferredMode.
pub fn vdd_preferred_mode(name: &str, w: i64, h: i64, hz: i64) -> Result<bool, String> {
    for (p, v, min, max) in [("Width", w, 640, 7680), ("Height", h, 480, 4320), ("Hz", hz, 24, 500)] {
        if !(min..=max).contains(&v) {
            return Err(range_error(p, v, min, max));
        }
    }
    Ok(last(&run(name, VDD_MODE, &[json!(w), json!(h), json!(hz)])?) == json!(true))
}

// The virtual display driver's screen count (1 or 2); true when it changed and the driver restarted.
pub fn screens(name: &str, count: u8) -> Result<bool, String> {
    if !(1..=2).contains(&count) {
        return Err(format!("A machine has 1 or 2 screens, not {count}."));
    }
    Ok(last(&run(name, SCREENS, &[json!(count)])?) == json!(true))
}

// The virtual display driver started again when Windows stopped it (code 43): "ok", "repaired", or the problem left.
pub fn vdd_repair(name: &str) -> Result<String, String> {
    Ok(guest::text(&last(&run(name, VDD_REPAIR, &[])?), 60))
}

// The second screen's Sunshine settings (config\sunshine-2.conf), or none to stop it; true when they changed.
pub fn second_sunshine(name: &str, settings: Option<&Map<String, Value>>) -> Result<bool, String> {
    let arg = settings.map(|m| Value::Object(m.clone())).unwrap_or(Value::Null);
    Ok(ps_string(&last(&run(name, SECOND_SUNSHINE, &[arg])?)) == "changed")
}

// Set-GuestDisplayResolution: the answer rebuilt from short checked strings (it comes from the guest). With a side,
// the second virtual screen goes beside the first one.
pub fn display_resolution(name: &str, resolution: &str, fps: i64, second: Option<(&str, i64)>, ctx: &mut Ctx) -> Result<Resolution, String> {
    let (second, second_hz) = second.unwrap_or(("", 0));
    if !["", "left", "right"].contains(&second) {
        return Err(format!("Invalid side for the second screen: {second}"));
    }
    let mut parts = resolution.split('x').map(|p| p.trim().parse::<i64>().unwrap_or(0));
    let (width, height) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let fps = stream_fps(fps, 0.0);
    if ![30, 60, 90, 120, 144, 165, 244].contains(&fps) {
        match add_refresh_rate(name, fps) {
            Ok(true) => ctx.progress(&format!("The VM's display at {fps} Hz, like your monitor")),
            Ok(false) => {}
            Err(e) => ctx.warning(&format!("Couldn't add {fps} Hz to the VM's display: {e}")),
        }
    }
    let raw = first(&run(name, DISPLAY_RESOLUTION, &[json!(SET_RESOLUTION), json!(width), json!(height), json!(fps), json!(FOLDERS), json!(second), json!(second_hz.clamp(0, 500))])?);
    let field = |k: &str| raw.get(k).cloned().unwrap_or(Value::Null);
    let changed = field("changed");
    Ok(Resolution {
        ok: field("ok") == json!(true),
        applied: guest::text(&field("applied"), 40),
        error: guest::text(&field("error"), 200),
        changed: !changed.is_boolean() || changed == json!(true),
        available: raw.get("available").map(|a| guest::text(a, 400)),
        device: guest::text(&field("device"), 40),
        second: guest::text(&field("second"), 40),
    })
}

// Sync-GuestAgentDisplayMode: the agent's own limits are 1280-7680 x 720-4320, 24-500 Hz.
pub fn agent_display_mode(root: &Path, name: &str, mode: &str) -> Result<bool, String> {
    let Some((w, h, hz)) = parse_mode(mode) else { return Ok(false) };
    let (ws, hs, hzs) = mode_text(mode);
    if ws.len() != 4 || !(3..=4).contains(&hs.len()) || !(2..=3).contains(&hzs.len()) || !(1280..=7680).contains(&w) || !(720..=4320).contains(&h) || !(24..=500).contains(&hz) {
        return Ok(false);
    }
    let saved = inside::load_state(root, name)?;
    if ps_string(&saved["agentDisplayMode"]) == mode {
        return Ok(false);
    }
    run(name, AGENT_DISPLAY_MODE, &[json!(mode)])?;
    let mut saved = inside::load_state(root, name)?;
    saved["agentDisplayMode"] = json!(mode);
    state::save(root, name, &saved)?;
    Ok(true)
}

fn mode_text(mode: &str) -> (&str, &str, &str) {
    let (size, hz) = mode.split_once('@').unwrap_or((mode, ""));
    let (w, h) = size.split_once('x').unwrap_or((size, ""));
    (w, h, hz)
}

/// "1920x1080@60" as numbers.
pub fn parse_mode(mode: &str) -> Option<(i64, i64, i64)> {
    let (w, h, hz) = mode_text(mode);
    let num = |s: &str| (!s.is_empty() && s.chars().all(|c| c.is_ascii_digit())).then(|| s.parse::<i64>().ok()).flatten();
    Some((num(w)?, num(h)?, num(hz)?))
}

pub fn enable_hyperv_video(name: &str) -> Result<String, String> {
    Ok(ps_string(&last(&run(name, HYPERV_VIDEO, &[])?)))
}

// Set-GuestCaptureMode: Sunshine as a service with GpuVM's capture helper; true when it restarted for it.
pub fn capture_mode(name: &str, restart: bool, ctx: &mut Ctx) -> Result<bool, String> {
    let mut answer = ps_string(&last(&run(name, CAPTURE, &[json!(CAPTURE_MODE), json!(restart)])?));
    if let Some(rest) = answer.strip_prefix("nofork-") {
        ctx.warning("GpuVM's Sunshine capture helper isn't in this machine: the picture can stay black until GpuVM installs it again.");
        answer = rest.to_string();
    }
    match answer.to_lowercase().as_str() {
        "changed" => {
            if !restart {
                ctx.progress("Sunshine is restarting with its capture helper");
            }
            Ok(true)
        }
        "unchanged" => Ok(false),
        _ => Err("Sunshine isn't installed in the VM.".into()),
    }
}

// Install-GuestAdminPrompt: true when it was installed now.
pub fn install_admin_prompt(name: &str) -> Result<bool, String> {
    let code = String::from_utf8_lossy(ADMIN_PROMPT).into_owned();
    let out = run(name, ADMIN_PROMPT_INSTALL, &[json!(code), json!(sha256_upper(ADMIN_PROMPT)), json!(ADMIN_PROMPT_DIR)])?;
    Ok(guest::text(&last(&out), 200) == "installed")
}

pub struct ForkFile {
    pub key: &'static str,
    pub path: PathBuf,
    pub hash: String,
}

// Get-SunshineForkFiles: GpuVM's Sunshine and its capture helper, from this build.
pub fn fork_files() -> Result<Vec<ForkFile>, String> {
    let bundle = paths::repo_root().join("sunshine");
    let mut out = Vec::new();
    for key in ["sunshine.exe", r"tools\sunshine_wgc_capture.exe"] {
        let path = bundle.join(key);
        if !path.is_file() {
            return Err(format!("This GpuVM build is missing its Sunshine ({}). A developer's copy publishes it with gpuvm-sunshine\\gpuvm\\publish.ps1.", path.display()));
        }
        let hash = file_hash(&path)?;
        out.push(ForkFile { key, path, hash });
    }
    Ok(out)
}

pub fn fork_stamp() -> Result<String, String> {
    let mut parts: Vec<String> = fork_files()?.iter().map(|f| format!("{}={}", f.key, f.hash)).collect();
    parts.push("setup=2".into());
    Ok(parts.join(";"))
}

// Install-GuestSunshineCapture: the fork's files that differ go in with Sunshine stopped; its config is closed to users.
pub fn install_sunshine_capture(root: &Path, name: &str, ctx: &mut Ctx) -> Result<&'static str, String> {
    let files = fork_files()?;
    let mut hashes = Map::new();
    for f in &files {
        hashes.insert(f.key.into(), json!(f.hash));
    }
    let differ: Vec<String> = run(name, SUNSHINE_FORK, &[json!("differ"), Value::Object(hashes.clone())])?.iter().map(ps_string).collect();
    let mut result = "unchanged";
    let installed = (|| -> Result<(), String> {
        if !differ.is_empty() {
            ctx.progress("Installing GpuVM's Sunshine in the machine");
            let manifest = download::manifest();
            let pinned = ps_string(&manifest["sunshine"]["version"]).trim_start_matches('v').to_string();
            run(name, SUNSHINE_FORK, &[json!("prepare"), Value::Null, json!(pinned), hashes["sunshine.exe"].clone()])?;
            for key in &differ {
                let Some(f) = files.iter().find(|f| f.key.eq_ignore_ascii_case(key)) else { continue };
                guest::send_file(name, &f.path, &format!(r"{SUNSHINE_DIR}\{}", f.key))?;
            }
            result = "installed";
        }
        run(name, SUNSHINE_FORK, &[json!("lock")])?;
        Ok(())
    })();
    let _ = run(name, SUNSHINE_FORK, &[json!("start")]);
    installed?;
    let mut saved = inside::load_state(root, name)?;
    saved["sunshineFork"] = json!(fork_stamp()?);
    state::save(root, name, &saved)?;
    Ok(result)
}

// Sync-GuestSunshineFork: 'current' when the machine already has this build's fork.
pub fn sync_sunshine_fork(root: &Path, name: &str, ctx: &mut Ctx) -> Result<&'static str, String> {
    let saved = inside::load_state(root, name)?;
    if ps_string(&saved["sunshineFork"]) == fork_stamp()? {
        return Ok("current");
    }
    install_sunshine_capture(root, name, ctx)
}

// New-GuestAdminFolder and Remove-GuestAdminFolder.
pub fn admin_folder(name: &str, prefix: &str, subfolders: &[&str]) -> Result<String, String> {
    let dir = guest::text(&last(&run(name, ADMIN_FOLDER, &[json!(FOLDERS), json!(prefix), json!(subfolders)])?), 260);
    if !admin_folder_ok(&dir) {
        return Err("The machine didn't create a folder for the installer.".into());
    }
    Ok(dir)
}

// The guest's answer: a full path on a drive, nothing a command line could misread.
fn admin_folder_ok(dir: &str) -> bool {
    dir.len() > 3
        && dir.as_bytes()[0].is_ascii_alphabetic()
        && dir.get(1..3) == Some(":\\")
        && dir.get(3..).is_some_and(|rest| !rest.contains(['"', '*', '?', '<', '>', '|']))
}

pub fn remove_admin_folder(name: &str, dir: &str) {
    let _ = run(name, ADMIN_FOLDER, &[json!(FOLDERS), Value::Null, Value::Null, json!(dir)]);
}

fn leaf(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

// Install-GuestGamepad: true when ViGEmBus was installed now.
pub fn install_gamepad(name: &str, ctx: &mut Ctx) -> Result<bool, String> {
    if last(&run(name, GAMEPAD, &[])?) == json!(true) {
        return Ok(false);
    }
    ctx.progress("Installing controller support in the VM");
    let manifest = download::manifest();
    let installer = download::component("vigembus", &manifest, &mut |m| ctx.progress(m))?;
    let hash = manifest["vigembus"]["sha256"].clone();
    let dir = admin_folder(name, "GpuVM-gamepad", &[])?;
    let answer = (|| {
        guest::send_file(name, &installer, &format!(r"{dir}\{}", leaf(&installer)))?;
        run(name, GAMEPAD, &[json!(format!(r"{dir}\{}", leaf(&installer))), hash])
    })();
    remove_admin_folder(name, &dir);
    let answer = guest::text(&last(&answer?), 200);
    if answer != "ok" {
        return Err(format!("Controller support isn't ready: {}", answer.strip_prefix("error: ").unwrap_or(&answer)));
    }
    Ok(true)
}

fn audio_server() -> PathBuf {
    paths::repo_root().join("guest").join("audio").join("UsbAudioServer.cs")
}

// Repair-GpuVMAudio in the machine: 'ok', 'install' or an error.
pub fn audio_repair(name: &str) -> Result<String, String> {
    let hash = file_hash(&audio_server())?;
    Ok(guest::text(&last(&run(name, AUDIO, &[json!("repair"), json!(STREAMING), json!(hash)])?), 200))
}

// Install-GuestAudio: true when the audio was installed now.
pub fn install_audio(name: &str, ctx: &mut Ctx) -> Result<bool, String> {
    let server = audio_server();
    let hash = file_hash(&server)?;
    let mut answer = audio_repair(name)?;
    let installed = answer == "install";
    if installed {
        ctx.progress("Installing the VM's audio");
        let installer = download::component("usbip", &download::manifest(), &mut |m| ctx.progress(m))?;
        // Installed and compiled as administrator from an admin-only folder, not C:\GpuVM, where a guest user could swap them.
        let dir = admin_folder(name, "GpuVM-audio", &["audio", "streaming"])?;
        let done = (|| {
            guest::send_file(name, &installer, &format!(r"{dir}\streaming\{}", leaf(&installer)))?;
            guest::send_file(name, &server, &format!(r"{dir}\audio\UsbAudioServer.cs"))?;
            run(name, AUDIO, &[json!("install"), json!(STREAMING), json!(hash), json!(dir)])
        })();
        remove_admin_folder(name, &dir);
        answer = guest::text(&last(&done?), 200);
    }
    if answer != "ok" {
        return Err(format!("The VM's audio isn't ready: {}", answer.strip_prefix("error: ").unwrap_or(&answer)));
    }
    Ok(installed)
}

pub fn audio_sink(name: &str) -> Result<String, String> {
    Ok(guest::text(&first(&run(name, AUDIO, &[json!("sink")])?), 128))
}

/// Start-GuestAudioCheck: the audio's repair started in the background, on its own connection to the service.
pub struct AudioCheck(std::sync::mpsc::Receiver<()>);

impl AudioCheck {
    pub fn start(name: &str) -> AudioCheck {
        let (tx, rx) = std::sync::mpsc::channel();
        let name = name.to_string();
        std::thread::spawn(move || {
            let _ = audio_repair(&name);
            let _ = tx.send(());
        });
        AudioCheck(rx)
    }

    /// Waits for it at most this long; true when it finished.
    pub fn wait(&self, timeout: Duration) -> bool {
        !matches!(self.0.recv_timeout(timeout), Err(std::sync::mpsc::RecvTimeoutError::Timeout))
    }
}

pub fn audio_wanted(streaming: &Value) -> bool {
    streaming["audio"].as_str().is_some_and(|a| a.eq_ignore_ascii_case("usb") || a.eq_ignore_ascii_case("vbcable"))
}

// Reset-GuestStreamingIdentity.
pub fn reset_streaming_identity(name: &str, user: &str, password: &str) -> Result<(), String> {
    let result = run(name, IDENTITY_RESET, &[json!(user), json!(password)])?;
    let text = result.iter().map(ps_string).collect::<Vec<_>>().join(" ");
    if text != "ok" {
        return Err(format!("Couldn't give the machine its own streaming identity ({text})."));
    }
    Ok(())
}

// Invoke-GuestPendingWork: C:\GpuVM restricted, C: grown to its disk, the new name, shared disks and pending apps.
pub fn pending_work(root: &Path, name: &str, disk_bytes: &str, ctx: &mut Ctx) -> Result<(), String> {
    let locked = inside::load_state(root, name).map(|s| js::truthy(&s["guestRootLocked"])).unwrap_or(false);
    if !locked {
        let done = run(name, PENDING, &[json!("protect"), json!(FOLDERS)]).and_then(|_| {
            let mut s = inside::load_state(root, name)?;
            s["guestRootLocked"] = json!(true);
            state::save(root, name, &s)
        });
        if let Err(e) = done {
            ctx.warning(&format!("Couldn't restrict C:\\GpuVM in the VM: {e}"));
        }
    }
    let mut saved = inside::load_state(root, name)?;
    let expanded = saved.get("diskExpandedBytes").map(ps_string);
    if disk_bytes.is_empty() || expanded.as_deref() != Some(disk_bytes) {
        let grown = run(name, PENDING, &[json!("expand")]).and_then(|out| {
            let gb = out.iter().map(|v| v.as_f64().unwrap_or(0.0)).next_back().unwrap_or(0.0) as i64;
            if gb > 0 {
                ctx.progress(&format!("The VM's C: drive enlarged to {gb} GB"));
            }
            if !disk_bytes.is_empty() {
                saved = inside::load_state(root, name)?;
                saved["diskExpandedBytes"] = json!(disk_bytes);
                state::save(root, name, &saved)?;
            }
            Ok(())
        });
        if let Err(e) = grown {
            ctx.warning(&format!("Couldn't enlarge the VM's C: drive: {e}"));
        }
    }
    if js::truthy(&saved["pendingRename"]) {
        let renamed = run(name, PENDING, &[json!("rename"), json!(super::create::computer_name(name))]).and_then(|_| {
            saved["pendingRename"] = json!(false);
            state::save(root, name, &saved)
        });
        if let Err(e) = renamed {
            ctx.warning(&format!("Couldn't change the VM's computer name: {e}"));
        }
    }
    let disks = super::machines::shared_disks(&Map::new(), ctx).unwrap_or_default();
    for disk in disks.iter().filter(|d| d["vm"].as_str().is_some_and(|v| v.eq_ignore_ascii_case(name))) {
        let disk_name = ps_string(&disk["name"]);
        let purpose = disk["purpose"].as_str().unwrap_or("general");
        if let Err(e) = inside::init_shared_disk(name, &disk_name, purpose, ctx) {
            ctx.warning(&format!("Couldn't prepare the disk '{disk_name}' in the VM: {e}"));
        }
    }
    let known = inside::catalog_ids();
    let pending: Vec<String> = match &saved["pendingApps"] {
        Value::Array(a) => a.iter().filter(|v| js::truthy(v)).map(ps_string).collect(),
        Value::Null => Vec::new(),
        one => vec![ps_string(one)],
    };
    let pending: Vec<String> = pending.into_iter().filter(|p| known.iter().any(|k| k.eq_ignore_ascii_case(p))).collect();
    if pending.is_empty() {
        return Ok(());
    }
    let installed = inside::install_apps(root, name, &pending, ctx).and_then(|results| {
        let mut s = inside::load_state(root, name)?;
        let left: Vec<Value> = results.iter().filter(|r| !["installed", "present"].iter().any(|ok| ps_string(&r["status"]).eq_ignore_ascii_case(ok))).map(|r| r["app"].clone()).collect();
        s["pendingApps"] = json!(left);
        state::save(root, name, &s)
    });
    if let Err(e) = installed {
        ctx.warning(&format!("Couldn't install the apps: {e}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_fps_follows_the_module() {
        assert_eq!(stream_fps(90, 0.0), 90);
        assert_eq!(stream_fps(0, 143.9), 144);
        assert_eq!(stream_fps(0, 300.0), 240);
        assert_eq!(stream_fps(0, 24.0), 60);
        assert_eq!(stream_fps(0, 59.5), 60);
        assert_eq!(stream_fps(0, 60.5), 60);
    }

    #[test]
    fn display_modes_parse_strictly() {
        assert_eq!(parse_mode("1920x1080@60"), Some((1920, 1080, 60)));
        assert_eq!(parse_mode("1920x1080"), None);
        assert_eq!(parse_mode("x1080@60"), None);
        assert_eq!(parse_mode("1920x1080@6a"), None);
    }

    fn sign_in(answers: &[&'static str], timeout: Duration) -> (Result<bool, String>, Vec<String>, usize) {
        let id = json!(1);
        let mut out = Vec::new();
        let mut left = answers.iter();
        let mut restarts = 0;
        let r = sign_in_loop(&mut Ctx::new(&id, &mut out), timeout, Duration::from_millis(2), || left.next().copied().unwrap_or("signing-in").to_string(), |_, _| {
            restarts += 1;
            Ok(())
        });
        let events = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["message"].as_str().unwrap_or_default().to_string()).collect();
        (r, events, restarts)
    }

    #[test]
    fn the_sign_in_wait_says_what_windows_does_and_waits_through_a_restart() {
        let (r, events, restarts) = sign_in(&["updating", "updating", "restarting", "signing-in", "ready"], Duration::from_secs(30));
        assert_eq!(r, Ok(true));
        assert_eq!(restarts, 1);
        assert_eq!(events, vec!["Finishing updates", "Windows is restarting", "Signing in to Windows"], "each said once");
    }

    #[test]
    fn the_sign_in_wait_gives_up_with_a_warning_instead_of_hanging() {
        let t = Instant::now();
        let (r, events, _) = sign_in(&[], Duration::from_millis(100));
        assert_eq!(r, Ok(false));
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(events.last().unwrap().contains("didn't sign in on the VM in time"));
    }

    #[test]
    fn a_guest_folder_answer_with_any_text_is_checked_without_panicking() {
        assert!(admin_folder_ok(r"C:\ProgramData\GpuVM\x1"));
        for bad in ["", "C:\\", "C:/x/y", r#"C:\a"b"#, "Cé\\carpeta", "é:\\x", "ñññ", r"\\srv\share\x"] {
            assert!(!admin_folder_ok(bad), "{bad}");
        }
        assert!(admin_folder_ok(r"D:\Instalación\é"));
    }

    #[test]
    fn guest_scripts_are_embedded_whole() {
        for s in [SIGN_IN, CONSOLE_SESSION, DISPLAY_RESOLUTION, REFRESH_RATE, VDD_MODE, SCREENS, VDD_REPAIR, SECOND_SUNSHINE, AGENT_DISPLAY_MODE, HYPERV_VIDEO, CAPTURE, ADMIN_PROMPT_INSTALL, SUNSHINE_FORK, GAMEPAD, AUDIO, ADMIN_FOLDER, PENDING, IDENTITY_RESET] {
            assert!(s.starts_with('#') && s.len() > 100, "{}", &s[..40.min(s.len())]);
        }
        assert!(SET_RESOLUTION.contains("param(") && CAPTURE_MODE.contains("param([switch]$Restart)"));
        assert!(STREAMING.contains("function Repair-GpuVMAudio") && STREAMING.contains("function Install-GpuVMAudio"));
        assert_eq!(sha256_upper(b"abc"), "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD");
    }
}

// This PC: whether it can run machines (Test-GpuVMHost), turning on Virtual Machine Platform and the restart that
// finishes it.

use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};

use super::transfer::gpu_choice;
use crate::core::{download, gb, json as js, paths, profile, round, sys};
use crate::hcs::ops;
use crate::worker::{only, Args, Ctx};

fn check(name: &str, status: &str, detail: &str) -> Value {
    json!({ "Name": name, "Status": status, "Detail": detail })
}

fn registry_text(key: &str, value: &str) -> String {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let mut buf = vec![0u16; 256];
    let mut size = (buf.len() * 2) as u32;
    let k = crate::win::wide(key);
    let v = crate::win::wide(value);
    let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) };
    if rc != 0 {
        return String::new();
    }
    let n = (size as usize / 2).saturating_sub(1);
    String::from_utf16_lossy(&buf[..n])
}

// Win32_OperatingSystem's Caption and BuildNumber. The registry still says "Windows 10" on Windows 11.
fn windows() -> (String, String) {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build = registry_text(KEY, "CurrentBuildNumber");
    let mut product = registry_text(KEY, "ProductName");
    if build.parse::<u32>().is_ok_and(|b| b >= 22000) {
        product = product.replacen("Windows 10", "Windows 11", 1);
    }
    (format!("Microsoft {product}"), build)
}

fn is_admin() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

// Get-StreamingComponentNames.
fn component_names(s: &Value) -> Vec<&'static str> {
    let mut names = Vec::new();
    let is = |k: &str, v: &str| s[k].as_str().is_some_and(|x| x.eq_ignore_ascii_case(v));
    if is("provider", "sunshine") {
        names.push("sunshine");
    }
    if js::truthy(&s["virtualDisplay"]) {
        names.push("vdd");
    }
    if is("audio", "usb") || is("audio", "vbcable") {
        names.push("usbip");
    }
    if js::truthy(&s["virtualDisplay"]) {
        names.push("nefcon");
    }
    names
}

fn text(v: &Value) -> String {
    super::inside::ps_string(v)
}

// Get-HcsChecks.
fn hcs_checks(config: &Value, out: &mut Vec<Value>) {
    if sys::virtual_machine_platform() == "Disabled" {
        out.push(check("Virtual Machine Platform", "Fail", "Windows' \"Virtual Machine Platform\" is off: GpuVM can turn it on (needs a restart)."));
        return;
    }
    out.push(check("Virtual Machine Platform", "Ok", "On"));
    if !sys::service_exists("vmcompute") {
        out.push(check("Host Compute Service", "Fail", "The Host Compute Service (vmcompute) is missing; restart after turning on Virtual Machine Platform."));
        return;
    }
    let gpus = ops::partitionable_gpus();
    let want = gpu_choice(config);
    let vendor = match want {
        "nvidia" => Some("VEN_10DE"),
        "intel" => Some("VEN_8086"),
        "amd" => Some("VEN_1002"),
        _ => None,
    };
    if gpus.is_empty() {
        out.push(check("GPU", "Warn", "No GPU this PC can share was found; machines run without one."));
    } else if vendor.is_some_and(|v| !gpus.iter().any(|g| g.to_uppercase().contains(v))) {
        out.push(check("GPU", "Warn", &format!("No shareable {want} GPU; Windows picks one.")));
    } else {
        out.push(check("GPU", "Ok", &format!("{} GPU(s) can be shared", gpus.len())));
    }
}

pub fn checks(profile_name: &str, over: Option<&Value>) -> Vec<Value> {
    let mut out = Vec::new();
    let (caption, build) = windows();
    out.push(check("Windows", "Ok", &format!("{caption} (build {build}); machines run with the Host Compute Service")));
    let admin = is_admin();
    out.push(check("Administrator", if admin { "Ok" } else { "Warn" }, if admin { "" } else { "Creating and changing VMs needs administrator rights." }));
    let virt = super::hostcheck::virtualization();
    out.push(check("Virtualization", if virt { "Ok" } else { "Fail" }, if virt { "Hypervisor on or VT-x enabled" } else { "Start Intel VT-x / AMD-V in the BIOS." }));
    let memory = sys::memory();
    let host_gb = gb(memory.total);
    let logical = sys::logical_processors();
    let label = format!("Profile {profile_name}");
    let config = match profile::resolve(profile_name, over) {
        Ok(c) => c,
        Err(e) => {
            out.push(check(&label, "Fail", &e));
            return out;
        }
    };
    let vm = &config["vm"];
    let problems = profile::problems(&config, logical, host_gb);
    if problems.is_empty() {
        out.push(check(&label, "Ok", &format!("{}/{logical} threads, {}/{} GB, {} disk of {} GB", text(&vm["cpu"]["count"]), text(&vm["memoryGB"]), round(host_gb, 0), text(&vm["disk"]["type"]), text(&vm["disk"]["sizeGB"]))));
    } else {
        out.push(check(&label, "Fail", &problems.join(" ")));
    }
    let free = round(gb(memory.free), 1);
    let need = vm["memoryGB"].as_f64().unwrap_or(0.0);
    let enough = free >= need + 0.5;
    let mut detail = format!("{free} GB free now; the VM needs a fixed {} GB to turn on", text(&vm["memoryGB"]));
    if !enough {
        detail.push_str(". Close programs or use -Override @{vm=@{memoryGB=6}}");
    }
    out.push(check("Free memory", if enough { "Ok" } else { "Warn" }, &detail));
    let matching = text(&config["gpu"]["match"]);
    match sys::host_gpu(&matching) {
        Some(g) => out.push(check("GPU", "Ok", &format!("{}, driver {}", g.name, g.driver_version))),
        None => out.push(check("GPU", "Fail", &format!("There's no GPU matching '{matching}'."))),
    }
    let root = text(&vm["root"]);
    let letter: String = root.chars().take(1).collect();
    if !letter.is_empty() && Path::new(&format!("{letter}:\\")).is_dir() {
        let free = round(gb(sys::drive_free(Path::new(&format!("{letter}:\\")))), 0);
        let disk = &vm["disk"];
        let need = if text(&disk["type"]).eq_ignore_ascii_case("Fixed") { disk["sizeGB"].as_f64().unwrap_or(0.0) + 10.0 } else { 40.0 };
        let drive: String = root.chars().take(2).collect();
        out.push(check("Space", if free >= need { "Ok" } else { "Fail" }, &format!("{free} GB free on {drive}; about {need} GB are needed")));
    } else {
        out.push(check("Space", "Fail", &format!("The drive for {root} doesn't exist")));
    }
    let streaming = &config["streaming"];
    if js::truthy(streaming) && !text(&streaming["provider"]).eq_ignore_ascii_case("none") {
        let viewer = paths::repo_root().join("viewer").join("GpuVMViewer.exe");
        if viewer.is_file() {
            out.push(check("Viewer", "Ok", &viewer.to_string_lossy()));
        } else {
            out.push(check("Viewer", "Warn", "GpuVM's viewer is missing; it's needed to see the VM. Install GpuVM again."));
        }
        let manifest = download::manifest();
        let parts: Vec<String> = component_names(streaming).iter().map(|n| format!("{n} {}", text(&manifest[*n]["version"]))).collect();
        out.push(check("Streaming", "Ok", &format!("{} (downloaded and verified when the VM is created)", parts.join(", "))));
    }
    hcs_checks(&config, &mut out);
    out
}

pub fn test(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Profile", "Override"])?;
    let name = args.get("Profile").map(text).unwrap_or_else(|| "balanced".into());
    let over = match args.get("Override") {
        None | Some(Value::Null) => None,
        Some(o @ Value::Object(_)) => Some(o),
        Some(other) => return Err(format!("Cannot process argument transformation on parameter 'Override'. Cannot convert the \"{}\" value of type \"{}\" to type \"System.Collections.Hashtable\".", text(other), if other.is_string() { "System.String" } else { "System.Int64" })),
    };
    Ok(checks(&name, over))
}

fn system32(exe: &str) -> std::path::PathBuf {
    Path::new(&std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join("System32").join(exe)
}

fn run_dism() -> Result<i32, String> {
    let status = Command::new(system32("dism.exe"))
        .args(["/online", "/enable-feature", "/featurename:VirtualMachinePlatform", "/all", "/norestart", "/quiet"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    Ok(status.code().unwrap_or(-1))
}

// The answer to DISM's exit code: 0 is on now, 3010 is on after a restart, whatever Windows' language.
fn enabled(code: i32, hcs_present: bool) -> Result<Vec<Value>, String> {
    match code {
        0 => Ok(vec![json!({ "enabled": true, "restartNeeded": !hcs_present })]),
        3010 => Ok(vec![json!({ "enabled": true, "restartNeeded": true })]),
        _ => Err(format!("Windows couldn't turn on Virtual Machine Platform (DISM error {code}).")),
    }
}

fn whatif(args: &Args) -> bool {
    args.get("WhatIf").is_some_and(js::truthy)
}

pub fn enable_platform(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Confirm", "WhatIf"])?;
    if whatif(args) {
        return Ok(Vec::new());
    }
    enabled(run_dism()?, sys::service_exists("vmcompute"))
}

// Get-GpuVMPlatform's restartPending.
fn restart_pending() -> bool {
    sys::virtual_machine_platform() == "Enabled" && !sys::service_exists("vmcompute")
}

fn run_shutdown() -> Result<i32, String> {
    use std::process::Stdio;
    // The worker's stdin and stdout are the service's request and event pipes: a child never inherits them.
    let status = Command::new(system32("shutdown.exe")).args(["/r", "/t", "5"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map_err(|e| e.to_string())?;
    Ok(status.code().unwrap_or(-1))
}

// Restart-GpuVMHost, with the check and the restart passed in so tests never restart the PC.
fn restart_with(args: &Args, pending: impl Fn() -> bool, restart: impl Fn() -> Result<i32, String>) -> Result<Vec<Value>, String> {
    only(args, &["Confirm", "WhatIf"])?;
    if !pending() {
        return Err("Nothing GpuVM needs is waiting for a restart.".into());
    }
    if whatif(args) {
        return Ok(Vec::new());
    }
    match restart()? {
        0 => Ok(vec![json!({ "restarting": true })]),
        code => Err(format!("Windows didn't start the restart (error {code}).")),
    }
}

pub fn restart(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    restart_with(args, restart_pending, run_shutdown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn args(v: Value) -> Args {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn dism_codes_become_answers() {
        assert_eq!(enabled(0, true).unwrap(), vec![json!({ "enabled": true, "restartNeeded": false })]);
        assert_eq!(enabled(0, false).unwrap(), vec![json!({ "enabled": true, "restartNeeded": true })]);
        assert_eq!(enabled(3010, true).unwrap(), vec![json!({ "enabled": true, "restartNeeded": true })]);
        assert_eq!(enabled(87, true).unwrap_err(), "Windows couldn't turn on Virtual Machine Platform (DISM error 87).");
    }

    #[test]
    fn the_restart_happens_only_while_one_is_pending() {
        let calls = Cell::new(0);
        let fake = || {
            calls.set(calls.get() + 1);
            Ok(0)
        };
        assert_eq!(restart_with(&args(json!({ "Confirm": false })), || false, fake).unwrap_err(), "Nothing GpuVM needs is waiting for a restart.");
        assert_eq!(calls.get(), 0);
        assert_eq!(restart_with(&args(json!({ "WhatIf": true })), || true, fake).unwrap(), Vec::<Value>::new());
        assert_eq!(calls.get(), 0);
        assert_eq!(restart_with(&args(json!({ "Confirm": false })), || true, fake).unwrap(), vec![json!({ "restarting": true })]);
        assert_eq!(calls.get(), 1);
        assert_eq!(restart_with(&args(json!({})), || true, || Ok(1190)).unwrap_err(), "Windows didn't start the restart (error 1190).");
        assert_eq!(restart_with(&args(json!({ "Force": true })), || true, fake).unwrap_err(), "Argument not allowed: Force");
    }

    #[test]
    fn components_follow_the_streaming_settings() {
        assert_eq!(component_names(&json!({ "provider": "Sunshine", "virtualDisplay": true, "audio": "usb" })), ["sunshine", "vdd", "usbip", "nefcon"]);
        assert_eq!(component_names(&json!({ "provider": "none", "audio": "none" })), Vec::<&str>::new());
    }

    #[test]
    fn a_missing_profile_ends_the_checks() {
        let out = checks("t55c-no-such-profile", None);
        assert_eq!(out.last().unwrap()["Status"], "Fail");
        assert_eq!(out.iter().map(|c| c["Name"].as_str().unwrap()).collect::<Vec<_>>(), ["Windows", "Administrator", "Virtualization", "Profile t55c-no-such-profile"]);
    }
}

#[cfg(test)]
mod components {
    use super::*;

    #[test]
    fn a_machine_gets_only_the_components_its_streaming_needs() {
        let p = crate::core::profile::resolve("balanced", None).unwrap();
        assert_eq!(component_names(&p["streaming"]), ["sunshine", "vdd", "usbip", "nefcon"]);
        let s = serde_json::json!({ "provider": "sunshine", "virtualDisplay": false, "audio": "usb" });
        assert_eq!(component_names(&s), ["sunshine", "usbip"]);
        let s = serde_json::json!({ "provider": "sunshine", "virtualDisplay": true, "audio": "none" });
        assert_eq!(component_names(&s), ["sunshine", "vdd", "nefcon"]);
    }
}

// Machines GpuVM made with Hyper-V before 1.2, moved to GpuVM's own engine: the same disk, restore points, settings
// and saved password. Hyper-V is read and its definition removed through its WMI provider, with Windows' own
// PowerShell (only here: nothing else in GpuVM uses Hyper-V).

use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

use super::inside::ps_string;
use super::machines::plain_dir;
use super::transfer::{install_agent, machine_from_disk, now};
use crate::core::{broker, json as js, paths, state};
use crate::hcs::machine;
use crate::worker::{only, Args, Ctx};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const LEGACY_MACHINE: &str = r#"$vm = try {
    @(Get-CimInstance -Namespace 'root\virtualization\v2' -ClassName Msvm_ComputerSystem -Filter "Caption='Virtual Machine'" -ErrorAction Stop |
        Where-Object ElementName -eq '@NAME@')[0]
}
catch { $null }
if (-not $vm) { 'null'; return }
$state = switch ([int]$vm.EnabledState) { 3 { 'Off' } 2 { 'Running' } 32768 { 'Paused' } 32769 { 'Saved' } default { 'Changing' } }
$disks = try {
    $settings = Get-CimAssociatedInstance -InputObject $vm -ResultClassName Msvm_VirtualSystemSettingData -ErrorAction Stop |
        Where-Object VirtualSystemType -eq 'Microsoft:Hyper-V:System:Realized' | Select-Object -First 1
    @(Get-CimAssociatedInstance -InputObject $settings -ResultClassName Msvm_StorageAllocationSettingData -ErrorAction Stop | Where-Object ResourceType -eq 31).Count
}
catch { 0 }
ConvertTo-Json -Compress -InputObject ([ordered]@{ id = ([string]$vm.Name).ToLowerInvariant(); state = $state; disks = $disks })
"#;

const REMOVE_LEGACY: &str = r#"$ErrorActionPreference = 'Stop'
try {
    $vm = Get-CimInstance -Namespace 'root\virtualization\v2' -ClassName Msvm_ComputerSystem -Filter "Name='@ID@'"
    if (-not $vm) { 'ok'; return }
    if ([int]$vm.EnabledState -ne 3) { throw 'it is not off' }
    $service = Get-CimInstance -Namespace 'root\virtualization\v2' -ClassName Msvm_VirtualSystemManagementService
    $r = Invoke-CimMethod -InputObject $service -MethodName DestroySystem -Arguments @{ AffectedSystem = $vm }
    if ($r.ReturnValue -eq 4096) {
        $deadline = (Get-Date).AddSeconds(60)
        do {
            Start-Sleep -Milliseconds 250
            $job = Get-CimInstance -InputObject $r.Job
        } while ($job.JobState -lt 7 -and (Get-Date) -lt $deadline)
        if ($job.JobState -ne 7) { throw "Hyper-V couldn't remove it: $($job.ErrorDescription)" }
    }
    elseif ($r.ReturnValue -ne 0) { throw "Hyper-V couldn't remove it (code $($r.ReturnValue))" }
    'ok'
}
catch { "error:$($_.Exception.Message)" }
"#;

// Only Windows' own: modules autoload from here alone, never from the user's Documents or a path they set.
fn powershell_environment() -> Result<Vec<(String, String)>, String> {
    let (windows, system) = (paths::windows_dir().display().to_string(), paths::system32().display().to_string());
    let temp = paths::private_temp()?.display().to_string();
    Ok(vec![
        ("SystemRoot".into(), windows.clone()),
        ("windir".into(), windows.clone()),
        ("SystemDrive".into(), windows.chars().take(2).collect()),
        ("ComSpec".into(), format!(r"{system}\cmd.exe")),
        ("PATH".into(), format!(r"{system};{system}\Wbem;{system}\WindowsPowerShell\v1.0")),
        ("PATHEXT".into(), ".COM;.EXE;.BAT;.CMD".into()),
        ("PSModulePath".into(), format!(r"{system}\WindowsPowerShell\v1.0\Modules")),
        ("TEMP".into(), temp.clone()),
        ("TMP".into(), temp),
    ])
}

// Windows PowerShell (part of Windows) runs a fixed script; its last line is the answer.
pub(crate) fn windows_powershell(script: &str) -> Result<String, String> {
    let exe = paths::system32().join(r"WindowsPowerShell\v1.0\powershell.exe");
    let env = powershell_environment()?;
    let modules = &env.iter().find(|(k, _)| k == "PSModulePath").map(|(_, v)| v.clone()).unwrap_or_default();
    let script = format!("$env:PSModulePath = '{modules}'\n{script}");
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    use std::os::windows::process::CommandExt;
    let out = Command::new(exe)
        .env_clear()
        .envs(env)
        .current_dir(paths::system32())
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &crate::wire::base64(&utf16)])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Windows PowerShell didn't start: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or_default().to_string())
}

struct Legacy {
    id: String,
    state: String,
    disks: i64,
}

// Get-HyperVLegacyMachine: no answer means Hyper-V isn't there, is off, or doesn't have it.
fn legacy_machine(name: &str) -> Option<Legacy> {
    let line = windows_powershell(&LEGACY_MACHINE.replace("@NAME@", name)).ok()?;
    let v: Value = serde_json::from_str(&line).ok()?;
    let id = ps_string(&v["id"]);
    (id.len() == 36).then(|| Legacy { id, state: ps_string(&v["state"]), disks: v["disks"].as_i64().unwrap_or(0) })
}

fn remove_legacy(id: &str) -> Result<(), String> {
    if id.len() != 36 || !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err(format!("{id} isn't a Hyper-V machine id."));
    }
    let answer = windows_powershell(&REMOVE_LEGACY.replace("@ID@", &id.to_uppercase()))?;
    match answer.strip_prefix("error:") {
        Some(e) => Err(e.to_string()),
        None if answer == "ok" => Ok(()),
        None => Err("Hyper-V didn't answer.".into()),
    }
}

type Register<'a> = dyn FnMut(&Path, &str, &Value, &mut Ctx) -> Result<Value, String> + 'a;

// GpuVM's machine around the disk, and its agent; the record goes again when the agent can't be installed.
fn register(root: &Path, name: &str, config: &Value, ctx: &mut Ctx) -> Result<Value, String> {
    machine_from_disk(root, name, config, machine::DiskSource::InPlace, true)?;
    install_agent(root, name, ctx).inspect_err(|_| {
        let _ = std::fs::remove_file(root.join(name).join("hcs-machine.json"));
    })
}

fn move_one(root: &Path, dir: &Path, name: &str, saved: Value, notes: &mut Vec<String>, dry: bool, ctx: &mut Ctx) -> Result<bool, String> {
    move_one_with(root, dir, name, saved, notes, dry, ctx, &mut register)
}

#[allow(clippy::too_many_arguments)]
fn move_one_with(root: &Path, dir: &Path, name: &str, mut saved: Value, notes: &mut Vec<String>, dry: bool, ctx: &mut Ctx, register: &mut Register) -> Result<bool, String> {
    let hv = legacy_machine(name);
    if let Some(h) = hv.as_ref().filter(|h| h.state != "Off") {
        return Err(format!("it is {} in Hyper-V; shut it down there and open GpuVM again", h.state.to_lowercase()));
    }
    let vhd = paths::full(&ps_string(&saved["vhdPath"]));
    if !vhd.to_lowercase().starts_with(&format!(r"{}\", dir.display()).to_lowercase()) {
        return Err(format!("its disk ({vhd}) isn't in its folder"));
    }
    if !Path::new(&vhd).exists() {
        return Err(format!("its disk ({vhd}) is missing"));
    }
    if dry {
        return Ok(false);
    }
    ctx.progress(&format!("Moving '{name}' from Hyper-V to GpuVM's engine"));
    let target = dir.join("disk.vhdx");
    let moved_disk = !vhd.eq_ignore_ascii_case(&target.to_string_lossy());
    if moved_disk {
        if target.exists() {
            return Err(format!("{} is in the way", target.display()));
        }
        std::fs::rename(&vhd, &target).map_err(|e| e.to_string())?;
    }
    let agent = match register(root, name, &saved["config"], ctx) {
        Ok(a) => a,
        Err(e) => {
            if moved_disk {
                let _ = std::fs::rename(&target, &vhd);
            }
            return Err(e);
        }
    };
    let old_id = match &hv {
        Some(h) => Some(h.id.clone()),
        None => Some(ps_string(&saved["agentChannel"]["vmId"])).filter(|s| !s.is_empty()),
    };
    saved["statePath"] = json!(dir.join("gpuvm.json"));
    saved["backend"] = json!("hcs");
    saved["vmDir"] = json!(dir);
    saved["vhdPath"] = json!(target);
    saved["agentChannel"] = agent.clone();
    saved["movedFromHyperV"] = json!(now());
    state::write(&dir.join("gpuvm.json"), &saved)?;
    if let Some(old) = old_id.filter(|o| !o.eq_ignore_ascii_case(&ps_string(&agent["vmId"]))) {
        broker::call("Remove-GpuVMAgentRegistration", json!({ "VmId": old }))?;
    }
    if let Some(h) = hv {
        if h.disks > 1 {
            notes.push("its shared disks were disconnected; connect them again from GpuVM".into());
        }
        if let Err(e) = remove_legacy(&h.id) {
            notes.push(format!("Hyper-V still lists it ({e}); delete it in Hyper-V Manager, its disk stays with GpuVM"));
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    // A CimCmdlets module the user could plant in a folder of their PSModulePath: Windows PowerShell started as before
    // (inheriting the environment) loads it as administrator; started by GpuVM it never does.
    #[test]
    fn windows_powershell_loads_modules_only_from_windows() {
        let dir = std::env::temp_dir().join(format!("gpuvm-psmodules-{}", std::process::id()));
        let module = dir.join("CimCmdlets");
        std::fs::create_dir_all(&module).unwrap();
        let marker = dir.join("planted-ran.txt");
        std::fs::write(module.join("CimCmdlets.psm1"), format!("Set-Content -LiteralPath '{}' -Value ran\nfunction Get-CimInstance {{ 'planted' }}\n", marker.display())).unwrap();
        std::env::set_var("PSModulePath", &dir);
        let probe = "Get-CimInstance -ClassName Win32_OperatingSystem | Out-Null; (Get-Module CimCmdlets).ModuleBase";
        let utf16: Vec<u8> = probe.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let before = Command::new(paths::system32().join(r"WindowsPowerShell\v1.0\powershell.exe"))
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &crate::wire::base64(&utf16)]).output().unwrap();
        assert!(marker.exists(), "the inherited path loads the planted module: {}", String::from_utf8_lossy(&before.stdout));
        std::fs::remove_file(&marker).unwrap();
        let base = windows_powershell(probe).unwrap();
        assert!(!marker.exists());
        assert!(base.to_lowercase().starts_with(&paths::system32().display().to_string().to_lowercase()), "{base}");
        let seen = windows_powershell("\"$env:PSModulePath|$env:USERPROFILE|$HOME\"").unwrap();
        assert_eq!(seen, format!(r"{}\WindowsPowerShell\v1.0\Modules||", paths::system32().display()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Moving machines made with Hyper-V: what is refused before anything moves.
    #[test]
    fn a_disk_outside_the_folder_or_missing_is_refused_before_anything_moves() {
        let temp = std::env::temp_dir().join(format!("gpuvm-hyperv-{}", std::process::id()));
        std::fs::create_dir_all(temp.join(r"t55c-old1\Virtual Hard Disks")).unwrap();
        // Folders as Get-ChildItem gives them: long names, never 8.3.
        let root = std::path::PathBuf::from(paths::full(&temp.to_string_lossy()));
        let dir = root.join("t55c-old1");
        let mut ctx_out = Vec::new();
        let id = json!(1);
        let mut ctx = Ctx::new(&id, &mut ctx_out);
        let mut notes = Vec::new();
        let outside = json!({ "backend": "hyperv-gpup", "vhdPath": r"D:\elsewhere\old1.vhdx" });
        assert!(move_one(&root, &dir, "t55c-old1", outside, &mut notes, false, &mut ctx).unwrap_err().contains("isn't in its folder"));
        let inside_path = dir.join(r"Virtual Hard Disks\old1.vhdx");
        let missing = json!({ "backend": "hyperv-gpup", "vhdPath": inside_path });
        assert!(move_one(&root, &dir, "t55c-old1", missing.clone(), &mut notes, false, &mut ctx).unwrap_err().ends_with("is missing"));
        std::fs::write(&inside_path, "disk").unwrap();
        assert!(!move_one(&root, &dir, "t55c-old1", missing, &mut notes, true, &mut ctx).unwrap());
        assert!(inside_path.exists() && !dir.join("disk.vhdx").exists());

        // The agent can't be installed: the disk goes back to where Hyper-V had it and the state stays as it was.
        let before = json!({ "backend": "hyperv-gpup", "vhdPath": inside_path, "config": { "vm": {} } });
        std::fs::write(dir.join("gpuvm.json"), before.to_string()).unwrap();
        let mut tried = 0;
        let mut failing = |_: &Path, n: &str, _: &Value, _: &mut Ctx| -> Result<Value, String> {
            tried += 1;
            assert!(dir.join("disk.vhdx").exists(), "registered around disk.vhdx");
            Err(format!("{n}'s agent didn't install"))
        };
        let e = move_one_with(&root, &dir, "t55c-old1", before.clone(), &mut notes, false, &mut ctx, &mut failing).unwrap_err();
        assert!(e.contains("didn't install") && tried == 1);
        assert!(inside_path.exists() && !dir.join("disk.vhdx").exists(), "the disk is back");
        assert_eq!(std::fs::read_to_string(dir.join("gpuvm.json")).unwrap(), before.to_string());
        let _ = std::fs::remove_dir_all(&root);
    }
}

pub fn move_machines(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Confirm", "WhatIf"])?;
    let dry = args.get("WhatIf").is_some_and(js::truthy);
    let root = paths::default_root()?;
    let wanted = args.get("Name").map(ps_string).filter(|n| !n.is_empty());
    let Ok(entries) = std::fs::read_dir(&root) else { return Ok(Vec::new()) };
    let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    dirs.sort_by_key(|d| d.file_name().map(|n| n.to_string_lossy().to_uppercase()));
    let mut out = Vec::new();
    for dir in dirs {
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !paths::valid_name(&name) || wanted.as_deref().is_some_and(|w| !w.eq_ignore_ascii_case(&name)) || !plain_dir(&dir) {
            continue;
        }
        if dir.join("hcs-machine.json").exists() || !dir.join("gpuvm.json").exists() {
            continue;
        }
        let Ok(saved) = js::read(&dir.join("gpuvm.json")) else { continue };
        if !ps_string(&saved["backend"]).eq_ignore_ascii_case("hyperv-gpup") {
            continue;
        }
        let mut notes = Vec::new();
        let (moved, reason) = match move_one(&root, &dir, &name, saved, &mut notes, dry, ctx) {
            Ok(false) => continue,
            Ok(true) => (true, Value::Null),
            Err(e) => (false, json!(e)),
        };
        out.push(json!({ "name": name, "moved": moved, "reason": reason, "notes": notes }));
    }
    Ok(out)
}

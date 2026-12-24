//! Games mode inside the machine: what the host chose (games.json, written by the host in the agent's protected
//! folder) is applied again at every start, so a power plan change, an update or a new driver doesn't undo it.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

pub const FILE: &str = r"C:\ProgramData\GpuVM\Agent\games.json";

/// powercfg's processor subgroup and its "disable idle states" setting (IDLEDISABLE).
const SUB_PROCESSOR: &str = "54533251-82be-4824-96c1-47b60b740d00";
const IDLE_DISABLE: &str = "5d76a2ca-e8c0-402f-a133-2158492d58ad";

/// Where NGX (DLSS) looks for its core when NVIDIA's installer didn't run: the machine's copy of the host driver.
const NGX_KEY: &str = r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore";
const NGX_KEY_PATH: &str = r"SOFTWARE\NVIDIA Corporation\Global\NGXCore";
const HOST_STORE: &str = r"System32\HostDriverStore\FileRepository";
/// The outbound rule that keeps NVIDIA's updater (nvngx_update.exe) from downloading into the machine.
const UPDATES_RULE: &str = "GpuVM-NVIDIA-updates";

#[derive(Debug, Default, PartialEq)]
pub struct Choices {
    pub cpu_awake: Option<bool>,
    pub dlss: bool,
    pub block_updates: bool,
}

/// The choices in games.json; an option not named is left as Windows has it (processors) or off (the rest).
pub fn choices(text: &str) -> Option<Choices> {
    let v = serde_json::from_str::<Value>(text).ok()?;
    if !v.is_object() {
        return None;
    }
    Some(Choices {
        cpu_awake: v["cpuAwake"].as_bool(),
        dlss: v["dlss"].as_bool() == Some(true),
        block_updates: v["nvidiaUpdates"].as_bool() == Some(false),
    })
}

/// powercfg's arguments that keep the processors awake (or let them sleep) in the active plan, on mains and battery.
pub fn awake_args(awake: bool) -> Vec<Vec<String>> {
    let v = if awake { "1" } else { "0" };
    let mut out: Vec<Vec<String>> = ["/setacvalueindex", "/setdcvalueindex"]
        .iter()
        .map(|f| [f, "SCHEME_CURRENT", SUB_PROCESSOR, IDLE_DISABLE, v].iter().map(|s| s.to_string()).collect())
        .collect();
    out.push(vec!["/setactive".into(), "SCHEME_CURRENT".into()]);
    out
}

/// netsh's arguments that put the updater's rule in place for `updater` (after the old one goes), or only remove it.
pub fn updates_args(updater: Option<&Path>) -> Vec<Vec<String>> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut out = vec![s(&["advfirewall", "firewall", "delete", "rule", &format!("name={UPDATES_RULE}")])];
    if let Some(p) = updater {
        out.push(s(&[
            "advfirewall", "firewall", "add", "rule", &format!("name={UPDATES_RULE}"), "dir=out", "action=block",
            &format!("program={}", p.display()), "enable=yes",
        ]));
    }
    out
}

fn windows() -> PathBuf {
    std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

/// The folder of the machine's copy of the NVIDIA driver that holds NGX's core (_nvngx.dll).
fn ngx_folder() -> Option<PathBuf> {
    let store = windows().join(HOST_STORE);
    let mut found: Vec<PathBuf> = std::fs::read_dir(store).ok()?.flatten().map(|e| e.path()).filter(|p| p.join("_nvngx.dll").is_file()).collect();
    found.sort();
    found.into_iter().next()
}

fn run(program: &str, args: &[String], quiet_failure: bool) {
    let mut command = Command::new(windows().join("System32").join(program));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000);
    match crate::win::start(&mut command).and_then(|mut c| c.wait()) {
        Ok(s) if s.success() || quiet_failure => {}
        Ok(s) => crate::logf!("games: {program} {} exited {:?}", args.join(" "), s.code()),
        Err(e) => crate::logf!("games: {program} {}: {e}", args.join(" ")),
    }
}

/// NGX's core path set to the driver copy (DLSS on), or GpuVM's value taken away (off); another one is left alone.
fn set_ngx(folder: Option<&Path>) {
    let now = crate::util::reg_hklm(NGX_KEY_PATH, "FullPath");
    let ours = now.as_deref().is_some_and(|p| p.to_ascii_lowercase().contains(r"\hostdriverstore\"));
    match folder {
        Some(f) if now.as_deref() != Some(&*f.to_string_lossy()) => {
            let args: Vec<String> = ["add", NGX_KEY, "/v", "FullPath", "/t", "REG_SZ", "/d", &f.to_string_lossy(), "/f"].iter().map(|s| s.to_string()).collect();
            run("reg.exe", &args, false);
        }
        None if ours => {
            let args: Vec<String> = ["delete", NGX_KEY, "/v", "FullPath", "/f"].iter().map(|s| s.to_string()).collect();
            run("reg.exe", &args, false);
        }
        _ => {}
    }
}

pub fn apply() {
    // Only from the folder that passed the ACL check, never through a link planted in it.
    if crate::secret::check_acl(crate::secret::DIR).is_err() {
        return;
    }
    let path = Path::new(FILE);
    let link = std::fs::symlink_metadata(path).map(|m| {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    });
    if !matches!(link, Ok(false)) {
        return;
    }
    let Some(c) = std::fs::read_to_string(path).ok().as_deref().and_then(choices) else { return };
    if let Some(awake) = c.cpu_awake {
        for args in awake_args(awake) {
            run("powercfg.exe", &args, false);
        }
    }
    let ngx = ngx_folder();
    set_ngx(if c.dlss { ngx.as_deref() } else { None });
    let updater = ngx.map(|f| f.join("nvngx_update.exe")).filter(|u| c.block_updates && u.is_file());
    for (i, args) in updates_args(updater.as_deref()).iter().enumerate() {
        // Deleting a rule that isn't there fails: that is the usual case.
        run("netsh.exe", args, i == 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choices_are_read_only_when_named() {
        assert_eq!(choices(r#"{"cpuAwake":true}"#), Some(Choices { cpu_awake: Some(true), ..Default::default() }));
        assert_eq!(choices(r#"{"cpuAwake":false,"dlss":true,"nvidiaUpdates":false}"#), Some(Choices { cpu_awake: Some(false), dlss: true, block_updates: true }));
        assert_eq!(choices(r#"{"nvidiaUpdates":true}"#), Some(Choices::default()));
        assert_eq!(choices("{}"), Some(Choices::default()));
        assert_eq!(choices("not json"), None);
        assert_eq!(choices("[]"), None);
    }

    #[test]
    fn awake_sets_both_power_sources_then_the_plan() {
        let a = awake_args(true);
        assert_eq!(a.len(), 3);
        assert_eq!(a[0], ["/setacvalueindex", "SCHEME_CURRENT", SUB_PROCESSOR, IDLE_DISABLE, "1"]);
        assert_eq!(a[1][0], "/setdcvalueindex");
        assert_eq!(awake_args(false)[0][4], "0");
        assert_eq!(a[2], ["/setactive", "SCHEME_CURRENT"]);
    }

    #[test]
    fn the_updater_rule_is_replaced_or_only_removed() {
        assert_eq!(updates_args(None), [["advfirewall", "firewall", "delete", "rule", "name=GpuVM-NVIDIA-updates"]]);
        let u = updates_args(Some(Path::new(r"C:\Windows\System32\HostDriverStore\FileRepository\nv\nvngx_update.exe")));
        assert_eq!(u.len(), 2);
        assert!(u[1].contains(&"dir=out".to_string()) && u[1].contains(&"action=block".to_string()));
        assert_eq!(u[1][7], r"program=C:\Windows\System32\HostDriverStore\FileRepository\nv\nvngx_update.exe");
    }
}

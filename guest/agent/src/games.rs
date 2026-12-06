//! Games mode inside the machine: what the host chose (games.json, written by the host in the agent's protected
//! folder) is applied again at every start, so a power plan change or an update doesn't undo it.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

pub const FILE: &str = r"C:\ProgramData\GpuVM\Agent\games.json";

/// powercfg's processor subgroup and its "disable idle states" setting (IDLEDISABLE).
const SUB_PROCESSOR: &str = "54533251-82be-4824-96c1-47b60b740d00";
const IDLE_DISABLE: &str = "5d76a2ca-e8c0-402f-a133-2158492d58ad";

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

fn powercfg() -> PathBuf {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join("powercfg.exe")
}

/// The choice in games.json, when the file is there, comes from the protected folder and names it.
pub fn cpu_awake(text: &str) -> Option<bool> {
    serde_json::from_str::<Value>(text).ok()?["cpuAwake"].as_bool()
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
    let Some(awake) = std::fs::read_to_string(path).ok().as_deref().and_then(cpu_awake) else { return };
    for args in awake_args(awake) {
        let done = Command::new(powercfg())
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .status();
        match done {
            Ok(s) if s.success() => {}
            Ok(s) => crate::logf!("games: powercfg {} exited {:?}", args.join(" "), s.code()),
            Err(e) => crate::logf!("games: powercfg {}: {e}", args.join(" ")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_is_read_only_when_named() {
        assert_eq!(cpu_awake(r#"{"cpuAwake":true}"#), Some(true));
        assert_eq!(cpu_awake(r#"{"cpuAwake":false}"#), Some(false));
        assert_eq!(cpu_awake("{}"), None);
        assert_eq!(cpu_awake("not json"), None);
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
}

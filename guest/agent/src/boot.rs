//! Keeps Windows' automatic repair off in this machine's own boot configuration. After two power-offs soon after boot
//! the boot manager starts Windows RE, which waits at a screen a GpuVM machine doesn't show. The host sets this once
//! when it installs the agent; the agent sets it again at every start, so an update that turns it back on is undone
//! before the next power-off, without the host ever mounting the disk.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// bcdedit's settings, on the entry Windows boots by default.
pub const SETTINGS: [[&str; 2]; 2] = [["recoveryenabled", "No"], ["bootstatuspolicy", "IgnoreAllFailures"]];

fn bcdedit() -> PathBuf {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join("bcdedit.exe")
}

pub fn keep_repair_off() {
    for [name, value] in SETTINGS {
        let mut command = Command::new(bcdedit());
        command
            .args(["/set", "{default}", name, value])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000);
        match crate::win::start(&mut command).and_then(|mut c| c.wait()) {
            Ok(s) if s.success() => {}
            Ok(s) => crate::logf!("boot: bcdedit {name} {value} exited {:?}", s.code()),
            Err(e) => crate::logf!("boot: bcdedit {name} {value}: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_what_the_host_sets_offline() {
        assert_eq!(SETTINGS, [["recoveryenabled", "No"], ["bootstatuspolicy", "IgnoreAllFailures"]]);
        assert!(bcdedit().ends_with(r"System32\bcdedit.exe"));
    }
}

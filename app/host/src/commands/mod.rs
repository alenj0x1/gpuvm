// Module commands ported to Rust, by their exact cmdlet name. A command not listed here still runs in bridge.ps1.

mod info;

use crate::worker::Native;

const COMMANDS: &[(&str, Native)] = &[
    ("Get-GpuVMApp", info::apps),
    ("Get-GpuVMCleanup", info::cleanup),
    ("Get-GpuVMIsoList", info::isos),
    ("Get-GpuVMMonitor", info::monitors),
    ("Get-GpuVMPlatform", info::platform),
    ("Get-GpuVMProfile", info::profiles),
];

pub fn find(cmd: &str) -> Option<Native> {
    COMMANDS.iter().find(|(name, _)| *name == cmd).map(|(_, f)| *f)
}

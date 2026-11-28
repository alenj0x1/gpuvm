// Module commands ported to Rust, by their exact cmdlet name. A command not listed here still runs in bridge.ps1.

mod info;
mod lifecycle;
mod machines;
mod power;
mod templates;

use crate::worker::Native;

const COMMANDS: &[(&str, Native)] = &[
    ("Get-GpuVM", lifecycle::list),
    ("Get-GpuVMAdminPrompt", machines::admin_prompts),
    ("Get-GpuVMApp", info::apps),
    ("Get-GpuVMCleanup", info::cleanup),
    ("Get-GpuVMDisk", machines::disks),
    ("Get-GpuVMHome", machines::home),
    ("Get-GpuVMHostInfo", machines::host_info),
    ("Get-GpuVMIsoList", info::isos),
    ("Get-GpuVMMonitor", info::monitors),
    ("Get-GpuVMOverview", machines::overview),
    ("Get-GpuVMPlatform", info::platform),
    ("Get-GpuVMProfile", info::profiles),
    ("Get-GpuVMSharedDisk", machines::shared_disks),
    ("Get-GpuVMTemplate", templates::list),
    ("Invoke-GpuVMPower", power::invoke),
    ("Move-GpuVMHyperVMachine", machines::move_hyperv),
    ("Remove-GpuVM", lifecycle::remove),
    ("Remove-GpuVMDisposable", lifecycle::remove_disposables),
    ("Rename-GpuVM", lifecycle::rename),
];

pub fn find(cmd: &str) -> Option<Native> {
    COMMANDS.iter().find(|(name, _)| *name == cmd).map(|(_, f)| *f)
}

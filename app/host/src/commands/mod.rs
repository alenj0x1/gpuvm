// The commands the worker runs, by their exact name. Anything else is refused.

mod agent_setup;
mod connect;
pub(crate) mod create;
mod driver;
pub(crate) mod guest_password;
mod guestops;
mod hostcheck;
mod host;
mod housekeeping;
pub(crate) mod hyperv;
mod info;
mod inside;
mod library;
mod lifecycle;
mod machines;
mod maintenance;
mod points;
mod send;
mod power;
mod settings;
mod shared;
mod streaming;
mod template_make;
mod templates;
mod transfer;

use crate::worker::Native;

const COMMANDS: &[(&str, Native)] = &[
    ("Add-GpuVMIso", library::add_iso),
    ("Connect-GpuVM", connect::connect),
    ("Connect-GpuVMSharedDisk", shared::connect),
    ("Disconnect-GpuVMSharedDisk", shared::disconnect),
    ("Enable-GpuVMPlatform", host::enable_platform),
    ("Export-GpuVM", transfer::export),
    ("Get-GpuVM", lifecycle::list),
    ("Get-GpuVMAdminPrompt", machines::admin_prompts),
    ("Get-GpuVMApp", info::apps),
    ("Get-GpuVMBase", housekeeping::bases),
    ("Get-GpuVMCleanup", info::cleanup),
    ("Get-GpuVMDisk", machines::disks),
    ("Get-GpuVMExplorerSelection", inside::explorer_selection),
    ("Get-GpuVMGuestPassword", guest_password::get),
    ("Get-GpuVMHome", machines::home),
    ("Get-GpuVMHostInfo", machines::host_info),
    ("Get-GpuVMImportInfo", transfer::import_info),
    ("Get-GpuVMInstalledApp", inside::installed_apps),
    ("Get-GpuVMIsoList", info::isos),
    ("Get-GpuVMMonitor", info::monitors),
    ("Get-GpuVMOverview", machines::overview),
    ("Get-GpuVMPlatform", info::platform),
    ("Get-GpuVMProfile", info::profiles),
    ("Get-GpuVMRestorePoint", points::view),
    ("Get-GpuVMSharedDisk", machines::shared_disks),
    ("Get-GpuVMTemplate", templates::list),
    ("Get-GpuVMViewerIdentity", connect::viewer_identity),
    ("Get-GpuVMViewerSandbox", connect::viewer_sandbox),
    ("Import-GpuVM", transfer::import),
    ("Import-GpuVMSharedDisk", shared::import),
    ("Install-GpuVMAgent", agent_setup::install_command),
    ("Install-GpuVMApp", inside::install_app),
    ("Invoke-GpuVMPower", power::invoke),
    ("Move-GpuVMHyperVMachine", hyperv::move_machines),
    ("New-GpuVM", create::create),
    ("New-GpuVMRestorePoint", points::create),
    ("New-GpuVMSharedDisk", shared::create),
    ("New-GpuVMTemplate", template_make::create),
    ("Remove-GpuVM", lifecycle::remove),
    ("Remove-GpuVMBase", housekeeping::remove_base),
    ("Remove-GpuVMDisk", housekeeping::remove_disk),
    ("Remove-GpuVMDisposable", lifecycle::remove_disposables),
    ("Remove-GpuVMIso", library::remove_iso),
    ("Remove-GpuVMProfile", library::remove_profile),
    ("Remove-GpuVMRestorePoint", points::remove),
    ("Remove-GpuVMSharedDisk", shared::remove),
    ("Remove-GpuVMTemplate", housekeeping::remove_template),
    ("Rename-GpuVM", lifecycle::rename),
    ("Repair-GpuVMState", maintenance::repair),
    ("Reset-GpuVMGuestPassword", guest_password::reset),
    ("Resolve-GpuVMAdminPrompt", inside::resolve_admin_prompt),
    ("Restart-GpuVMHost", host::restart),
    ("Restore-GpuVM", maintenance::restore),
    ("Restore-GpuVMRestorePoint", points::restore),
    ("Save-GpuVMProfile", library::save_profile),
    ("Send-GpuVMClipboard", inside::send_clipboard),
    ("Send-GpuVMFile", send::send_file),
    ("Set-GpuVM", settings::set),
    ("Set-GpuVMAgentUser", inside::set_agent_user),
    ("Set-GpuVMCleanup", maintenance::set_cleanup),
    ("Set-GpuVMDisposable", housekeeping::keep_disposable),
    ("Set-GpuVMGames", settings::set_games),
    ("Set-GpuVMGpu", settings::set_gpu),
    ("Set-GpuVMGuestCredential", inside::set_guest_credential),
    ("Set-GpuVMNetworkIsolation", housekeeping::network_isolation),
    ("Set-GpuVMStreamingClient", streaming::set_client),
    ("Set-GpuVMUse", inside::set_use),
    ("Stop-GpuVMAll", housekeeping::stop_all),
    ("Stop-GpuVMTransfer", inside::stop_transfer),
    ("Sync-GpuVMDriver", maintenance::sync_driver),
    ("Test-GpuVMHost", host::test),
    ("Uninstall-GpuVMAgent", inside::uninstall_agent),
    ("Uninstall-GpuVMApp", inside::uninstall_app),
    ("Update-GpuVMSettings", settings::update),
    ("Update-GpuVMTemplate", template_make::update),
];

// The display repair the service runs on its own: a power cycle of the machine, outside any request.
#[cfg_attr(test, allow(dead_code))]
pub fn restart_cold(name: &str) -> Result<(), String> {
    let root = crate::core::paths::default_root()?;
    let id = serde_json::Value::Null;
    let mut sink = std::io::sink();
    agent_setup::restart_cold(&root, name, &mut crate::worker::Ctx::new(&id, &mut sink))
}

pub fn find(cmd: &str) -> Option<Native> {
    COMMANDS.iter().find(|(name, _)| *name == cmd).map(|(_, f)| *f)
}

#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    COMMANDS.iter().map(|(name, _)| *name)
}

/// What Get-GpuVM lists for the locked machines under `root`.
#[cfg(test)]
pub fn locked_listing(root: &std::path::Path) -> Vec<serde_json::Value> {
    machines::locked(root).into_iter().map(lifecycle::locked_info).collect()
}

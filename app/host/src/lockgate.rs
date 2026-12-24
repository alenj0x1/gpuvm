//! The service's check before any command reaches a machine: a locked machine (or one whose vault is being created,
//! opened, closed or is damaged) is refused with the code `locked`, whoever asks. The table says which arguments of
//! each command name a machine; a command missing from it touches no machine.

use std::path::Path;

use serde_json::{json, Value};

use crate::core::vault::outside;

/// Commands and the arguments that name an existing machine they act on.
const MACHINE_ARGS: &[(&str, &[&str])] = &[
    ("Connect-GpuVM", &["Name"]),
    ("Connect-GpuVMSharedDisk", &["VMName"]),
    ("Export-GpuVM", &["Name"]),
    ("Get-GpuVMExplorerSelection", &["Name"]),
    ("Get-GpuVMGuestPassword", &["Name"]),
    ("Get-GpuVMInstalledApp", &["Name"]),
    ("Get-GpuVMRestorePoint", &["Name"]),
    ("Get-GpuVMViewerIdentity", &["Name"]),
    ("Get-GpuVMViewerSandbox", &["Name"]),
    ("Install-GpuVMAgent", &["Name"]),
    ("Install-GpuVMApp", &["Name"]),
    ("Invoke-GpuVMPower", &["Name"]),
    ("New-GpuVMRestorePoint", &["Name"]),
    ("New-GpuVMTemplate", &["VMName"]),
    ("Remove-GpuVMDisk", &["Name"]),
    ("Remove-GpuVMDisposable", &["Name"]),
    ("Remove-GpuVMRestorePoint", &["Name"]),
    ("Repair-GpuVMState", &["Name"]),
    ("Reset-GpuVMGuestPassword", &["Name"]),
    ("Resolve-GpuVMAdminPrompt", &["Name"]),
    ("Restore-GpuVM", &["Name"]),
    ("Restore-GpuVMRestorePoint", &["Name"]),
    ("Send-GpuVMClipboard", &["Name"]),
    ("Send-GpuVMFile", &["Name", "FromVM"]),
    ("Set-GpuVM", &["Name"]),
    ("Set-GpuVMAgentUser", &["Name"]),
    ("Set-GpuVMCleanup", &["Name"]),
    ("Set-GpuVMDisposable", &["Name"]),
    ("Set-GpuVMGames", &["Name"]),
    ("Set-GpuVMGpu", &["Name"]),
    ("Set-GpuVMGuestCredential", &["Name"]),
    ("Set-GpuVMNetworkIsolation", &["Name"]),
    ("Set-GpuVMStreamingClient", &["Name"]),
    ("Set-GpuVMUse", &["Name"]),
    ("Sync-GpuVMDriver", &["Name"]),
    ("Uninstall-GpuVMAgent", &["Name"]),
    ("Uninstall-GpuVMApp", &["Name"]),
    ("Update-GpuVMSettings", &["Name"]),
    // The agent broker's commands that reach a machine.
    ("Invoke-GpuVMAgent", &["Name"]),
    ("Lock-GpuVMAgent", &["Name"]),
    ("Request-GpuVMHuman", &["Name"]),
    ("Suspend-GpuVMAgent", &["Name"]),
    ("Resume-GpuVMAgent", &["Name"]),
    ("New-GpuVMAgentRequest", &["Name"]),
    ("New-GpuVMAgentOffer", &["Name"]),
];

/// Commands that give a machine a name: never one a vault still carries.
const NEW_NAME_ARGS: &[(&str, &str)] = &[("New-GpuVM", "Name"), ("Import-GpuVM", "Name"), ("Rename-GpuVM", "NewName"), ("Move-GpuVMHyperVMachine", "Name")];

/// Commands that delete something a locked machine may be built on (its template layer, a base) or uses (a shared disk).
const SHARED_DISK_ARGS: &[(&str, &str)] = &[("Remove-GpuVMSharedDisk", "Name"), ("Disconnect-GpuVMSharedDisk", "Name")];
const PARENT_REMOVALS: &[&str] = &["Remove-GpuVMTemplate", "Remove-GpuVMBase"];

/// Commands that turn a machine on: refused while the free space of the drive is being wiped (it fills the disk).
const POWER_ON: &[&str] = &["Connect-GpuVM", "New-GpuVM", "Import-GpuVM", "Install-GpuVMApp", "Restore-GpuVM"];

#[derive(Debug, PartialEq)]
pub enum Gate {
    Pass,
    /// Remove-GpuVM of a machine with a lock, with its disk: the service closes and deletes the vault itself (the worker
    /// can't read it, and deleting only the open folder would leave the vault behind).
    DeleteLocked(String),
}

#[derive(Debug, PartialEq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

fn refuse(code: &'static str, message: String) -> Result<Gate, Refusal> {
    Err(Refusal { code, message })
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// The machines a command acts on, by its arguments.
pub fn machines(cmd: &str, args: &Value) -> Vec<String> {
    let mut out: Vec<String> = MACHINE_ARGS.iter().filter(|(c, _)| *c == cmd).flat_map(|(_, keys)| keys.iter()).filter_map(|k| text(args, k)).map(str::to_string).collect();
    if matches!(cmd, "Remove-GpuVM" | "Rename-GpuVM") {
        out.extend(text(args, "Name").map(str::to_string));
    }
    out
}

/// The name a command gives a machine, when it makes or renames one.
pub fn new_name(cmd: &str, args: &Value) -> Option<String> {
    NEW_NAME_ARGS.iter().filter(|(c, _)| *c == cmd).find_map(|(_, k)| text(args, k)).map(str::to_string)
}

/// Whether a command names a machine or something a locked machine may stand on: what the gate has to look at.
fn touches_machines(cmd: &str, args: &Value) -> bool {
    !machines(cmd, args).is_empty() || NEW_NAME_ARGS.iter().any(|(c, _)| *c == cmd) || SHARED_DISK_ARGS.iter().any(|(c, _)| *c == cmd)
        || PARENT_REMOVALS.contains(&cmd) || POWER_ON.contains(&cmd) || cmd == "Unlock-GpuVM"
}

pub fn check(cmd: &str, args: &Value) -> Result<Gate, Refusal> {
    match crate::core::paths::default_root() {
        Ok(root) => check_in(&root, cmd, args, crate::lock::wiping()),
        Err(_) => unknown_root(cmd, args),
    }
}

// Without GpuVM's root the gate can't tell a locked machine: whatever touches one is refused.
fn unknown_root(cmd: &str, args: &Value) -> Result<Gate, Refusal> {
    if touches_machines(cmd, args) {
        refuse("failed", "GpuVM couldn't read where its machines are, so it can't check their locks.".into())
    } else {
        Ok(Gate::Pass)
    }
}

pub fn check_in(root: &Path, cmd: &str, args: &Value, wiping: bool) -> Result<Gate, Refusal> {
    // A name the commands themselves would refuse could still reach a folder by Windows' path rules ("safe." is "safe").
    if let Some(bad) = machines(cmd, args).into_iter().find(|n| !crate::core::paths::valid_name(n)) {
        return refuse("bad_request", format!("'{bad}' isn't a valid machine name."));
    }
    if wiping && (POWER_ON.contains(&cmd) || (cmd == "Invoke-GpuVMPower" && matches!(text(args, "Action"), Some("Start" | "Restart"))) || (cmd == "Unlock-GpuVM" && args["Start"] == json!(true))) {
        return refuse("wiping", "The free space of the machines' drive is being wiped: wait for it to finish (or stop it) before turning a machine on.".into());
    }
    if cmd == "Remove-GpuVM" {
        if let Some(name) = text(args, "Name").filter(|n| outside::has_vault(root, n)) {
            if args["DeleteDisk"] != json!(true) {
                return refuse(outside::LOCKED, if outside::is_locked(root, name) {
                    format!("'{name}' is locked: it can only be deleted together with its disk (everything in it is lost for good), or unlocked first.")
                } else {
                    format!("'{name}' has a lock: it can only be deleted together with its disk, or after taking the lock off.")
                });
            }
            return Ok(Gate::DeleteLocked(name.to_string()));
        }
    }
    if cmd == "Rename-GpuVM" {
        if let Some(name) = text(args, "Name").filter(|n| outside::has_vault(root, n)) {
            return refuse(outside::LOCKED, format!("'{name}' has a lock: take the lock off to rename it."));
        }
    }
    for name in machines(cmd, args) {
        if outside::is_locked(root, &name) {
            return refuse(outside::LOCKED, outside::locked_message(&name));
        }
    }
    for (_, key) in NEW_NAME_ARGS.iter().filter(|(c, _)| *c == cmd) {
        if let Some(name) = text(args, key).filter(|n| outside::has_vault(root, n)) {
            return refuse("name_taken", format!("'{name}' is the name of a machine with a lock; choose another name."));
        }
    }
    for (_, key) in SHARED_DISK_ARGS.iter().filter(|(c, _)| *c == cmd) {
        if let Some(disk) = text(args, key) {
            if let Some(holder) = outside::holders_of_shared_disk(root, disk).first() {
                return refuse(outside::LOCKED, format!("The shared disk '{disk}' is attached to '{holder}', which is locked: unlock it first."));
            }
        }
    }
    if PARENT_REMOVALS.contains(&cmd) {
        if let Some(name) = outside::names(root).into_iter().find(|n| outside::is_locked(root, n)) {
            return refuse(outside::LOCKED, format!("'{name}' is locked and may be built on it: unlock the locked machines first."));
        }
    }
    Ok(Gate::Pass)
}

/// A locked machine agents don't use is, to an agent, no machine at all: the same answer as for a name that doesn't exist.
/// Only an agent machine is reported to agents as locked (its meta says so, as the listing shows it).
pub fn hidden_from_agents(root: &Path, name: &str) -> bool {
    outside::is_locked(root, name) && !outside::read_meta(root, name).agent
}

pub fn no_agent_machine(name: &str) -> Refusal {
    Refusal { code: crate::fault::NO_MACHINE, message: format!("No agent machine called '{name}'.") }
}

/// The refusal an agent gets: a locked refusal about a machine hidden from agents reads as an unknown machine.
pub fn for_agent(root: &Path, cmd: &str, args: &Value, r: Refusal) -> Refusal {
    if r.code != outside::LOCKED {
        return r;
    }
    match machines(cmd, args).into_iter().find(|n| hidden_from_agents(root, n)) {
        Some(name) => no_agent_machine(&name),
        None => r,
    }
}

pub fn check_for_agent(cmd: &str, args: &Value) -> Result<Gate, Refusal> {
    let root = crate::core::paths::default_root();
    check(cmd, args).map_err(|r| match &root {
        Ok(root) => for_agent(root, cmd, args, r),
        Err(_) => r,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::vault::outside::tests::{lock_files, scratch};

    fn run(root: &Path, cmd: &str, args: Value) -> Result<Gate, Refusal> {
        check_in(root, cmd, &args, false)
    }

    #[test]
    fn every_command_on_a_locked_machine_is_refused_with_the_locked_code() {
        let root = scratch("gate");
        lock_files(&root, "safe");
        std::fs::create_dir_all(root.join("open")).unwrap();
        for (cmd, keys) in MACHINE_ARGS {
            for key in *keys {
                let r = run(&root, cmd, json!({ *key: "safe" })).unwrap_err();
                assert_eq!(r.code, "locked", "{cmd} {key}");
                assert!(r.message.contains("'safe' is locked"), "{cmd}: {}", r.message);
                assert_eq!(run(&root, cmd, json!({ *key: "open" })), Ok(Gate::Pass), "{cmd} on a plain machine");
            }
        }
        assert_eq!(run(&root, "Invoke-GpuVMPower", json!({ "Name": "SAFE", "Action": "Start" })).unwrap_err().code, "locked", "any case");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn names_windows_would_bend_are_refused() {
        let root = scratch("bent");
        lock_files(&root, "safe");
        for bad in ["safe.", "safe ", r"..\safe", "safe:stream", "sa/fe"] {
            assert_eq!(run(&root, "Connect-GpuVM", json!({ "Name": bad })).unwrap_err().code, "bad_request", "{bad}");
        }
        assert_eq!(run(&root, "Connect-GpuVM", json!({ "Name": "\u{17F}afe" })).unwrap_err().code, "locked");
        assert_eq!(run(&root, "Connect-GpuVM", json!({ "Name": "café" })), Ok(Gate::Pass));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn without_the_root_whatever_touches_a_machine_is_refused() {
        assert!(unknown_root("Connect-GpuVM", &json!({ "Name": "a" })).is_err());
        assert!(unknown_root("New-GpuVM", &json!({ "Name": "a" })).is_err());
        assert!(unknown_root("Remove-GpuVMTemplate", &json!({ "Name": "t" })).is_err());
        assert!(unknown_root("Unlock-GpuVM", &json!({ "Name": "a" })).is_err());
        assert_eq!(unknown_root("Get-GpuVMHostInfo", &json!({})), Ok(Gate::Pass));
        assert_eq!(unknown_root("Get-GpuVM", &json!({})), Ok(Gate::Pass));
    }

    #[test]
    fn agents_see_a_person_s_locked_machine_as_no_machine_at_all() {
        let root = scratch("hidden");
        lock_files(&root, "mine");
        lock_files(&root, "theirs");
        outside::write_meta(&root, &outside::Meta { name: "theirs".into(), agent: true, ..Default::default() }).unwrap();
        assert!(hidden_from_agents(&root, "mine") && !hidden_from_agents(&root, "theirs") && !hidden_from_agents(&root, "absent"));
        for (cmd, keys) in MACHINE_ARGS {
            for key in *keys {
                let args = json!({ *key: "mine" });
                let r = for_agent(&root, cmd, &args, run(&root, cmd, args.clone()).unwrap_err());
                assert_eq!(r, no_agent_machine("mine"), "{cmd} {key}");
                let args = json!({ *key: "theirs" });
                assert_eq!(for_agent(&root, cmd, &args, run(&root, cmd, args.clone()).unwrap_err()).code, "locked", "{cmd} on an agent machine");
            }
        }
        let wiping = || Refusal { code: "wiping", message: "x".into() };
        assert_eq!(for_agent(&root, "Connect-GpuVM", &json!({ "Name": "mine" }), wiping()), wiping());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_locked_machine_is_deleted_only_with_its_disk_and_never_renamed() {
        let root = scratch("delete");
        lock_files(&root, "safe");
        assert_eq!(run(&root, "Remove-GpuVM", json!({ "Name": "safe" })).unwrap_err().code, "locked");
        assert_eq!(run(&root, "Remove-GpuVM", json!({ "Name": "safe", "DeleteDisk": false })).unwrap_err().code, "locked");
        assert_eq!(run(&root, "Remove-GpuVM", json!({ "Name": "safe", "DeleteDisk": true })), Ok(Gate::DeleteLocked("safe".into())));
        assert_eq!(run(&root, "Remove-GpuVM", json!({ "Name": "other", "DeleteDisk": true })), Ok(Gate::Pass));
        assert!(run(&root, "Rename-GpuVM", json!({ "Name": "safe", "NewName": "x" })).unwrap_err().message.contains("take the lock off"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_vault_s_name_is_never_given_to_another_machine() {
        let root = scratch("names");
        lock_files(&root, "safe");
        for (cmd, key) in NEW_NAME_ARGS {
            let mut args = json!({ *key: "Safe" });
            if *cmd == "Rename-GpuVM" {
                args["Name"] = json!("plain");
            }
            assert_eq!(run(&root, cmd, args).unwrap_err().code, "name_taken", "{cmd}");
            assert_eq!(run(&root, cmd, json!({ *key: "fresh" })), Ok(Gate::Pass), "{cmd}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn what_a_locked_machine_stands_on_stays() {
        let root = scratch("parents");
        assert_eq!(run(&root, "Remove-GpuVMTemplate", json!({ "Name": "t" })), Ok(Gate::Pass));
        lock_files(&root, "safe");
        outside::write_meta(&root, &outside::Meta { name: "safe".into(), shared_disks: vec!["data".into()], ..Default::default() }).unwrap();
        for cmd in PARENT_REMOVALS {
            assert_eq!(run(&root, cmd, json!({ "Name": "t", "Key": "k" })).unwrap_err().code, "locked", "{cmd}");
        }
        for (cmd, key) in SHARED_DISK_ARGS {
            assert_eq!(run(&root, cmd, json!({ *key: "data" })).unwrap_err().code, "locked", "{cmd}");
            assert_eq!(run(&root, cmd, json!({ *key: "other" })), Ok(Gate::Pass), "{cmd}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn listings_and_commands_without_a_machine_pass() {
        let root = scratch("pass");
        lock_files(&root, "safe");
        for cmd in ["Get-GpuVM", "Get-GpuVMOverview", "Get-GpuVMHome", "Get-GpuVMAgent", "Get-GpuVMDisk", "Stop-GpuVMAll", "Get-GpuVMTemplate"] {
            assert_eq!(run(&root, cmd, json!({ "Name": "safe" })), Ok(Gate::Pass), "{cmd}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_turns_on_while_the_free_space_is_wiped() {
        let root = scratch("wipe");
        let wiping = |cmd: &str, args: Value| check_in(&root, cmd, &args, true);
        assert_eq!(wiping("Invoke-GpuVMPower", json!({ "Name": "a", "Action": "Start" })).unwrap_err().code, "wiping");
        assert_eq!(wiping("Connect-GpuVM", json!({ "Name": "a" })).unwrap_err().code, "wiping");
        assert_eq!(wiping("Unlock-GpuVM", json!({ "Name": "a", "Start": true })).unwrap_err().code, "wiping");
        assert_eq!(wiping("Invoke-GpuVMPower", json!({ "Name": "a", "Action": "Shutdown" })), Ok(Gate::Pass));
        assert_eq!(wiping("Unlock-GpuVM", json!({ "Name": "a" })), Ok(Gate::Pass));
        let _ = std::fs::remove_dir_all(&root);
    }

    // A new command has to be placed: in the tables above, or here when no argument of it names a machine.
    const NO_MACHINE: &[&str] = &["Add-GpuVMIso", "Enable-GpuVMPlatform", "Get-GpuVM", "Get-GpuVMAdminPrompt", "Get-GpuVMApp", "Get-GpuVMBase",
        "Get-GpuVMCleanup", "Get-GpuVMDisk", "Get-GpuVMHome", "Get-GpuVMHostInfo", "Get-GpuVMImportInfo", "Get-GpuVMIsoList", "Get-GpuVMMonitor",
        "Get-GpuVMOverview", "Get-GpuVMPlatform", "Get-GpuVMProfile", "Get-GpuVMSharedDisk", "Get-GpuVMTemplate", "Import-GpuVMSharedDisk",
        "New-GpuVMSharedDisk", "Remove-GpuVMIso", "Remove-GpuVMProfile", "Restart-GpuVMHost", "Save-GpuVMProfile", "Stop-GpuVMAll",
        "Stop-GpuVMTransfer", "Test-GpuVMHost", "Update-GpuVMTemplate", "Remove-GpuVM", "Rename-GpuVM"];

    #[test]
    fn every_worker_command_is_placed() {
        for cmd in crate::commands::names() {
            let placed = MACHINE_ARGS.iter().any(|(c, _)| *c == cmd) || NEW_NAME_ARGS.iter().any(|(c, _)| *c == cmd)
                || SHARED_DISK_ARGS.iter().any(|(c, _)| *c == cmd) || PARENT_REMOVALS.contains(&cmd) || NO_MACHINE.contains(&cmd);
            assert!(placed, "{cmd} isn't placed in the lock's gate");
        }
    }

    #[test]
    fn every_command_named_in_the_table_exists() {
        for (cmd, _) in MACHINE_ARGS {
            assert!(crate::commands::find(cmd).is_some() || crate::agent::is_command(cmd), "{cmd}");
        }
        for (cmd, _) in NEW_NAME_ARGS.iter().chain(SHARED_DISK_ARGS) {
            assert!(crate::commands::find(cmd).is_some(), "{cmd}");
        }
        for cmd in PARENT_REMOVALS.iter().chain(POWER_ON) {
            assert!(crate::commands::find(cmd).is_some(), "{cmd}");
        }
    }
}

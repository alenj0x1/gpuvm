// Whether a machine shares this PC's GPU (GPU-PV). A machine with it talks to the host's graphics kernel and driver,
// so it is a per-machine choice, and none gets it unless Windows here is known to have the fix for the escape through
// it (CVE-2026-50382).

use serde_json::Value;

/// The first revision with the July 2026 fix per build, from Microsoft's update guide (KB5099539, KB5101650,
/// KB5101649, KB5099538, KB5099540, KB5099536). Windows Server has its own revisions on a shared build number.
const FIXED_CLIENT: &[(u32, u32)] = &[(17763, 9020), (19044, 7548), (19045, 7548), (26100, 8875), (26200, 8875), (28000, 2525)];
const FIXED_SERVER: &[(u32, u32)] = &[(17763, 9020), (20348, 5386), (26100, 33158)];

/// This Windows as the check reads it: build, update revision and whether it is Windows Server.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Build {
    pub number: u32,
    pub revision: Option<u32>,
    pub server: bool,
}

/// A machine's setting; machines from before it existed keep the GPU.
pub fn shared(saved: &Value) -> bool {
    saved["gpuShared"].as_bool().unwrap_or(true)
}

/// A new machine gets the GPU only when it is a person's own: disposable machines and machines for agents don't.
pub fn default_for(disposable: bool, for_agents: bool) -> bool {
    !(disposable || for_agents)
}

/// Why this Windows can't give a machine the GPU: a build without the fix, or one whose fix GpuVM doesn't know.
pub fn missing_fix(build: Option<Build>) -> Option<String> {
    check(build).map(|(_, why)| why)
}

/// The block's kind for the app: "outdated" (an update fixes it) or "unknown" (GpuVM can't confirm the fix).
pub fn block_kind(build: Option<Build>) -> Option<&'static str> {
    check(build).map(|(kind, _)| kind)
}

fn check(build: Option<Build>) -> Option<(&'static str, String)> {
    let Some(b) = build else {
        return Some(("unknown", "GpuVM couldn't read this PC's Windows version, so it can't confirm the July 2026 security update that closes a way out of a machine through the shared GPU (CVE-2026-50382). No machine gets the GPU.".into()));
    };
    let table = if b.server { FIXED_SERVER } else { FIXED_CLIENT };
    // A build newer than every listed one came out after the fix, and cumulative updates carry it.
    if table.iter().all(|(n, _)| b.number > *n) {
        return None;
    }
    let Some((_, fixed)) = table.iter().find(|(n, _)| *n == b.number) else {
        return Some(("unknown", format!("GpuVM doesn't know which update of Windows build {} closes a way out of a machine through the shared GPU (CVE-2026-50382), so no machine gets the GPU. Use a supported Windows 10 or 11 version, up to date.", b.number)));
    };
    let revision = b.revision.unwrap_or(0);
    (revision < *fixed).then(|| ("outdated", format!(
        "Windows on this PC ({}.{revision}) lacks the July 2026 security update that closes a way out of a machine through the shared GPU (CVE-2026-50382). Update Windows to {}.{fixed} or later to give a machine the GPU.", b.number, b.number)))
}

pub fn host_block() -> Option<String> {
    missing_fix(crate::core::sys::windows_build())
}

pub fn host_block_kind() -> Option<&'static str> {
    block_kind(crate::core::sys::windows_build())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn client(number: u32, revision: Option<u32>) -> Option<Build> {
        Some(Build { number, revision, server: false })
    }

    #[test]
    fn a_machine_without_the_setting_keeps_the_gpu() {
        assert!(shared(&json!({})));
        assert!(shared(&json!({ "gpuShared": true })));
        assert!(!shared(&json!({ "gpuShared": false })));
    }

    #[test]
    fn only_a_persons_regular_machine_starts_with_the_gpu() {
        assert!(default_for(false, false));
        assert!(!default_for(true, false));
        assert!(!default_for(false, true));
        assert!(!default_for(true, true));
    }

    #[test]
    fn every_supported_build_needs_its_july_2026_update() {
        for (number, fixed) in [(19045, 7548), (19044, 7548), (17763, 9020), (26100, 8875), (26200, 8875), (28000, 2525)] {
            assert!(missing_fix(client(number, Some(fixed - 1))).is_some_and(|r| r.contains("CVE-2026-50382") && r.contains(&format!("{number}.{fixed}"))), "{number}");
            assert!(missing_fix(client(number, None)).is_some(), "{number} without a revision");
            assert!(missing_fix(client(number, Some(fixed))).is_none(), "{number}");
        }
        assert!(missing_fix(client(19045, Some(7846))).is_none());
    }

    #[test]
    fn windows_server_uses_its_own_revisions() {
        let server = |number, revision| Some(Build { number, revision: Some(revision), server: true });
        assert!(missing_fix(server(26100, 8875)).is_some(), "the client's revision isn't the server's fix");
        assert!(missing_fix(server(26100, 33158)).is_none());
        assert!(missing_fix(server(20348, 5385)).is_some());
        assert!(missing_fix(server(20348, 5386)).is_none());
        assert!(missing_fix(server(19045, 9999)).is_some(), "no server on that build");
    }

    #[test]
    fn unknown_or_unreadable_builds_are_refused() {
        for number in [22621, 22631, 22000, 19041, 27000] {
            assert!(missing_fix(client(number, Some(99999))).is_some_and(|r| r.contains(&number.to_string())), "{number}");
        }
        assert!(missing_fix(None).is_some());
        assert_eq!(block_kind(None), Some("unknown"));
        assert_eq!(block_kind(client(22631, Some(1))), Some("unknown"));
        assert_eq!(block_kind(client(19045, Some(1))), Some("outdated"));
        assert_eq!(block_kind(client(19045, Some(7548))), None);
    }

    #[test]
    fn builds_newer_than_every_listed_one_carry_the_fix() {
        assert!(missing_fix(client(29000, Some(1))).is_none(), "a future client build");
        assert!(missing_fix(client(29000, None)).is_none(), "its revision doesn't matter");
        assert!(missing_fix(client(22631, Some(99999))).is_some(), "older and unlisted stays refused");
        let server = |number| Some(Build { number, revision: Some(1), server: true });
        assert!(missing_fix(server(26101)).is_none(), "a server build above the server list");
        assert!(missing_fix(server(28000)).is_none(), "client's newest build, above the server list");
        assert!(missing_fix(server(26000)).is_some(), "a server build below the newest, unlisted");
        assert!(missing_fix(Some(Build { number: 26100, revision: Some(9000), server: true })).is_some(), "a server checks against the server list");
    }

    #[test]
    fn this_pcs_windows_version_is_readable() {
        assert!(crate::core::sys::windows_build().is_some());
    }
}

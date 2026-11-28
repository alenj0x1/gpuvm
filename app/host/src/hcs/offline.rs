//! Changes to a stopped machine's Windows registry, made on its hive files in this process (hive.rs): the guest's
//! hive is never loaded into the host's registry. Files are read and written by handle, never through a link.

use std::path::{Path, PathBuf};

use super::hive::{Data, Hive};

/// Hives larger than this aren't a SYSTEM hive GpuVM expects.
const HIVE_LIMIT: u64 = 512 << 20;

/// The service-failure policy the agent's installer sets with `sc failure`: restart after 2 s, 2 s, then 10 s,
/// counters reset after a day (the registry form of SERVICE_FAILURE_ACTIONS).
pub fn failure_actions() -> Vec<u8> {
    let mut v = Vec::new();
    for x in [86_400u32, 0, 0, 3, 0x14] {
        v.extend_from_slice(&x.to_le_bytes());
    }
    for (kind, delay) in [(1u32, 2000u32), (1, 2000), (1, 10_000)] {
        v.extend_from_slice(&kind.to_le_bytes());
        v.extend_from_slice(&delay.to_le_bytes());
    }
    v
}

fn with_ext(path: &Path, ext: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(ext);
    PathBuf::from(s)
}

/// Registers an automatic LocalSystem service in the SYSTEM hive at `hive` (relative to the machine's Windows
/// volume `volume`), in the control set Windows boots with.
pub fn add_service(volume: &Path, hive: &Path, name: &str, display: &str, image_path: &str) -> Result<(), String> {
    let primary = super::safe::read_file(volume, hive, HIVE_LIMIT)?.ok_or("the machine has no SYSTEM hive")?;
    let logs = [
        super::safe::read_file(volume, &with_ext(hive, ".LOG1"), HIVE_LIMIT)?,
        super::safe::read_file(volume, &with_ext(hive, ".LOG2"), HIVE_LIMIT)?,
    ];
    let mut h = Hive::open(primary, &logs).map_err(|e| format!("the machine's SYSTEM hive: {e}"))?;
    let current = h.dword("Select", "Current")?.ok_or("the SYSTEM hive has no Select\\Current")?;
    if current == 0 || current > 999 {
        return Err(format!("unexpected control set {current}"));
    }
    let actions = failure_actions();
    h.set_key(&format!(r"ControlSet{current:03}\Services"), name, &[
        ("Type", Data::Dword(0x10)),
        ("Start", Data::Dword(2)),
        ("ErrorControl", Data::Dword(1)),
        ("ImagePath", Data::ExpandString(image_path)),
        ("ObjectName", Data::String("LocalSystem")),
        ("DisplayName", Data::String(display)),
        ("FailureActions", Data::Binary(&actions)),
    ])?;
    super::safe::replace_file(volume, hive, &h.into_bytes())?;
    // The logs are part of the hive now: left there, Windows could replay them over it at the next boot.
    for ext in [".LOG1", ".LOG2"] {
        super::safe::delete_file(volume, &with_ext(hive, ext))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_actions_layout() {
        let v = failure_actions();
        assert_eq!(v.len(), 20 + 3 * 8);
        assert_eq!(u32::from_le_bytes(v[0..4].try_into().unwrap()), 86_400);
        assert_eq!(u32::from_le_bytes(v[12..16].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(v[24..28].try_into().unwrap()), 2000);
    }

    #[test]
    fn log_names_follow_the_hive() {
        assert_eq!(with_ext(Path::new(r"Windows\System32\config\SYSTEM"), ".LOG1"), PathBuf::from(r"Windows\System32\config\SYSTEM.LOG1"));
    }
}

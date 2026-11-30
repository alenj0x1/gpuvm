//! What a machine with a lock keeps outside its vault, and the quick checks the rest of GpuVM makes before touching a
//! machine (no BitLocker query: only files and the folder's mount point).
//!
//! Next to the vault, `<root>\.vaults\<name>.meta.json` holds the name, the icon the app chose, whether agents use the
//! machine (so they can be told it is locked) and the shared disks it has attached (they stay outside the vault, and
//! deleting one would break the machine). Nothing else of a locked machine is readable.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::image;

pub const LOCKED: &str = "locked";
const MAX_META: u64 = 16 * 1024;
const MAX_ICON: usize = 64;

pub fn dir(root: &Path) -> PathBuf {
    root.join(".vaults")
}

fn file(root: &Path, name: &str, ext: &str) -> PathBuf {
    dir(root).join(format!("{name}.{ext}"))
}

fn valid(name: &str) -> bool {
    crate::hcs::machine::valid_name(name).is_ok()
}

/// The vault's image file, `<root>\.vaults\<name>.vhdx`.
pub fn vault_file(root: &Path, name: &str) -> PathBuf {
    file(root, name, "vhdx")
}

/// The machine has a vault (its header or its file), whatever state it is in.
pub fn has_vault(root: &Path, name: &str) -> bool {
    valid(name) && (file(root, name, "json").exists() || file(root, name, "vhdx").exists())
}

/// The vault is open: its volume is mounted on the machine's folder and present on this PC now.
pub fn is_open(root: &Path, name: &str) -> bool {
    valid(name) && image::mounted_volume(&root.join(name)).is_some_and(|v| image::volume_exists(&v))
}

/// Locked, being locked or unlocked, or damaged: anything but open. Commands refuse such a machine. A name no vault
/// can carry (letters beyond ASCII) counts as a locked machine's when any case mapping makes it that machine's name.
pub fn is_locked(root: &Path, name: &str) -> bool {
    if valid(name) {
        return has_vault(root, name) && !is_open(root, name);
    }
    names(root).iter().any(|n| same_under_case(n, name) && has_vault(root, n) && !is_open(root, n))
}

fn same_under_case(a: &str, b: &str) -> bool {
    a.to_uppercase() == b.to_uppercase() || a.to_lowercase() == b.to_lowercase()
}

pub fn locked_message(name: &str) -> String {
    format!("'{name}' is locked: unlock it in GpuVM first.")
}

/// Every machine with a vault, by the name its header or vault file carries, sorted as listings show them.
pub fn names(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir(root)) else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for e in entries.flatten() {
        let file_name = e.file_name().to_string_lossy().into_owned();
        let Some((stem, ext)) = file_name.rsplit_once('.') else { continue };
        if !(ext.eq_ignore_ascii_case("json") || ext.eq_ignore_ascii_case("vhdx")) || stem.contains('.') || !valid(stem) {
            continue;
        }
        if !out.iter().any(|n| n.eq_ignore_ascii_case(stem)) {
            out.push(stem.to_string());
        }
    }
    out.sort_by_key(|n| n.to_uppercase());
    out
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Meta {
    pub name: String,
    pub icon: Option<String>,
    pub agent: bool,
    pub shared_disks: Vec<String>,
}

impl Meta {
    pub fn to_json(&self) -> Value {
        json!({ "name": self.name, "icon": self.icon, "agent": self.agent, "sharedDisks": self.shared_disks })
    }

    pub fn from_json(name: &str, v: &Value) -> Meta {
        let icon = v["icon"].as_str().map(clean_icon).filter(|i| !i.is_empty());
        let shared_disks = v["sharedDisks"].as_array().map(|a| a.iter().filter_map(Value::as_str).filter(|d| crate::core::paths::valid_name(d)).take(64).map(str::to_string).collect()).unwrap_or_default();
        Meta { name: name.to_string(), icon, agent: v["agent"] == json!(true), shared_disks }
    }
}

/// An icon is whatever short text the app uses to draw it (a pattern variant): letters, digits, `-`, `_`, `#`, `.`.
pub fn clean_icon(text: &str) -> String {
    text.chars().filter(|c| c.is_ascii_alphanumeric() || "-_#.".contains(*c)).take(MAX_ICON).collect()
}

pub fn read_meta(root: &Path, name: &str) -> Meta {
    let path = file(root, name, "meta.json");
    let text = std::fs::metadata(&path).ok().filter(|m| m.len() <= MAX_META).and_then(|_| std::fs::read_to_string(&path).ok());
    match text.and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok()) {
        Some(v) => Meta::from_json(name, &v),
        None => Meta { name: name.to_string(), ..Default::default() },
    }
}

pub fn write_meta(root: &Path, meta: &Meta) -> Result<(), String> {
    if !valid(&meta.name) {
        return Err(format!("invalid machine name: {:?}", meta.name));
    }
    let d = dir(root);
    if !d.exists() {
        std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        if !cfg!(test) {
            crate::core::acl::protect_shared(&d)?;
        }
    }
    crate::core::state::write(&file(root, &meta.name, "meta.json"), &meta.to_json())
}

pub fn remove_meta(root: &Path, name: &str) {
    if valid(name) {
        let _ = std::fs::remove_file(file(root, name, "meta.json"));
    }
}

/// The locked machines that have this shared disk attached.
pub fn holders_of_shared_disk(root: &Path, disk: &str) -> Vec<String> {
    names(root).into_iter().filter(|n| is_locked(root, n) && read_meta(root, n).shared_disks.iter().any(|d| d.eq_ignore_ascii_case(disk))).collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn scratch(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("gpuvm-outside-{tag}-{}", crate::win::random_hex()));
        std::fs::create_dir_all(dir(&root)).unwrap();
        root
    }

    /// A machine whose vault is locked, as the files leave it: a header, an empty folder, no mount point.
    pub fn lock_files(root: &Path, name: &str) {
        std::fs::write(file(root, name, "json"), b"{}").unwrap();
        std::fs::create_dir_all(root.join(name)).unwrap();
    }

    #[test]
    fn a_header_and_a_folder_without_its_volume_read_as_locked() {
        let root = scratch("state");
        assert!(!has_vault(&root, "m1") && !is_locked(&root, "m1"));
        lock_files(&root, "m1");
        assert!(has_vault(&root, "m1") && is_locked(&root, "m1") && !is_open(&root, "m1"));
        assert!(is_locked(&root, "M1"), "names match in any case, as Windows' folders do");
        let other = scratch("case");
        lock_files(&other, "safe");
        assert!(is_locked(&other, "\u{17F}afe"), "a long s upper-cases to S");
        assert!(!is_locked(&other, "café"), "another machine's name");
        let _ = std::fs::remove_dir_all(&other);
        std::fs::write(file(&root, "m2", "vhdx"), b"").unwrap();
        assert!(is_locked(&root, "m2"), "a vault without its header is damaged, and refused like a locked one");
        assert!(!has_vault(&root, "..") && !has_vault(&root, ".vaults"));
        std::fs::write(file(&root, "m1", "meta.json"), b"{}").unwrap();
        std::fs::write(file(&root, "m1", "json.next"), b"{}").unwrap();
        std::fs::write(file(&root, "m1", "json.tmp"), b"{}").unwrap();
        std::fs::create_dir(file(&root, "m1", "mount")).unwrap();
        assert_eq!(names(&root), vec!["m1".to_string(), "m2".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_metadata_keeps_only_name_icon_use_and_shared_disks() {
        let root = scratch("meta");
        assert_eq!(read_meta(&root, "m1"), Meta { name: "m1".into(), ..Default::default() });
        let meta = Meta { name: "m1".into(), icon: Some("variant-3".into()), agent: true, shared_disks: vec!["data".into()] };
        write_meta(&root, &meta).unwrap();
        assert_eq!(read_meta(&root, "m1"), meta);
        let text = std::fs::read_to_string(file(&root, "m1", "meta.json")).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v.as_object().unwrap().keys().cloned().collect::<Vec<_>>(), ["name", "icon", "agent", "sharedDisks"]);
        std::fs::write(file(&root, "m1", "meta.json"), r#"{"icon":"<img src=x>","sharedDisks":["ok","..\\x"],"agent":"yes","extra":1}"#).unwrap();
        let m = read_meta(&root, "m1");
        assert_eq!((m.icon.as_deref(), m.shared_disks, m.agent), (Some("imgsrcx"), vec!["ok".to_string()], false));
        lock_files(&root, "m1");
        write_meta(&root, &Meta { name: "m1".into(), shared_disks: vec!["Data".into()], ..Default::default() }).unwrap();
        assert_eq!(holders_of_shared_disk(&root, "data"), vec!["m1".to_string()]);
        assert!(holders_of_shared_disk(&root, "other").is_empty());
        remove_meta(&root, "m1");
        assert!(!file(&root, "m1", "meta.json").exists());
        assert!(write_meta(&root, &Meta { name: "..".into(), ..Default::default() }).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}

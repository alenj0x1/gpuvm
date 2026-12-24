// The saved templates, and whether each one still carries the agent and Sunshine this GpuVM ships.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde_json::{json, Map, Value};

use super::machines;
use crate::core::{gb, json as js, paths, round, time};
use crate::hcs::{disk, machine};
use crate::worker::{only, Args, Ctx};

pub(super) const WINGET_KEY: &str = r"ProgramData\GpuVM\Agent\winget";
const WINGET_COMPONENTS: &[&str] = &["winget", "winget-dependencies", "winget-license"];
const WINGET_POLICY_VERSION: u32 = 1;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

static HASHES: Mutex<Vec<(PathBuf, u64, Option<SystemTime>, String)>> = Mutex::new(Vec::new());

// A file's SHA-256 as Get-FileHash writes it, kept until the file changes.
pub(super) fn file_hash(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let (len, modified) = (meta.len(), meta.modified().ok());
    let mut cache = HASHES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, _, h)) = cache.iter().find(|(p, l, m, _)| p == path && *l == len && *m == modified) {
        return Some(h.clone());
    }
    let h = hash_reader(std::fs::File::open(path).ok()?)?;
    cache.retain(|(p, _, _, _)| p != path);
    cache.push((path.to_path_buf(), len, modified, h.clone()));
    Some(h)
}

/// The SHA-256 of everything `r` gives, read in pieces (a guest's file can be any size), as Get-FileHash writes it.
pub(super) fn hash_reader(mut r: impl std::io::Read) -> Option<String> {
    let mut sha = crate::core::zip::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = r.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
    }
    Some(sha.hex().to_ascii_uppercase())
}

fn component_manifest() -> Value {
    crate::core::download::manifest()
}

fn winget_stamp() -> Option<String> {
    let manifest = component_manifest();
    if WINGET_COMPONENTS.iter().any(|c| manifest.get(*c).is_none()) {
        return None;
    }
    let mut parts: Vec<String> = WINGET_COMPONENTS
        .iter()
        .map(|c| {
            let sha = match &manifest[*c]["sha256"] {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            format!("{c}={sha}")
        })
        .collect();
    parts.push(format!("policy={WINGET_POLICY_VERSION}"));
    Some(hex(&crate::wire::sha256(parts.join(";").as_bytes())))
}

// What this GpuVM puts in a template, by the file's place in the guest's Windows.
pub(super) fn bundled_stamp() -> Map<String, Value> {
    let repo = paths::repo_root();
    let mut stamp = Map::new();
    let agent_dir = repo.join("guest").join("agent");
    let agent = if agent_dir.join("install.ps1").exists() { file_hash(&agent_dir.join("dist").join("gpuvm-agent.exe")) } else { None };
    if let Some(h) = &agent {
        stamp.insert(r"Program Files\GpuVM Agent\gpuvm-agent.exe".into(), json!(h));
    }
    for key in ["sunshine.exe", r"tools\sunshine_wgc_capture.exe"] {
        match file_hash(&repo.join("sunshine").join(key)) {
            Some(h) => stamp.insert(format!(r"Program Files\Sunshine\{key}"), json!(h)),
            None => break,
        };
    }
    if agent.is_some() {
        if let Some(w) = winget_stamp() {
            stamp.insert(WINGET_KEY.into(), json!(w));
        }
    }
    stamp
}

pub(super) fn stale(template: &Value, bundled: &Map<String, Value>) -> bool {
    let agent = template["use"].as_str() == Some("agent");
    let streams = template["streaming"].is_object() && template["streaming"]["provider"].as_str() == Some("sunshine");
    let keys: Vec<&String> = bundled
        .keys()
        .filter(|k| (agent && (k.ends_with(r"\gpuvm-agent.exe") || k.as_str() == WINGET_KEY)) || (streams && k.starts_with(r"Program Files\Sunshine\")))
        .collect();
    if keys.is_empty() {
        return false;
    }
    let Some(have) = template["components"].as_object() else { return true };
    let text = |v: Option<&Value>| match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    };
    if keys.iter().any(|k| !text(have.get(*k)).eq_ignore_ascii_case(&text(bundled.get(*k)))) {
        return true;
    }
    keys.iter().any(|k| k.starts_with(r"Program Files\Sunshine\")) && !js::truthy(&template["gamepad"])
}

pub fn updating(dir: &Path) -> bool {
    let Ok(marker) = js::read(&dir.join("updating.json")) else { return false };
    let Some(started) = marker["startedAt"].as_str().and_then(time::utc_ticks) else { return false };
    if time::now_ticks() - started > 60 * time::MINUTE {
        return false;
    }
    marker["pid"].as_u64().is_some_and(|pid| crate::core::procs::alive(pid as u32))
}

// The temporary copies template updates are using right now: GpuVM's own, not machines of the person's.
pub fn update_copies(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root.join(".templates")) else { return Vec::new() };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|d| updating(d))
        .filter_map(|d| js::read(&d.join("updating.json")).ok()?["copy"].as_str().map(str::to_string))
        .collect()
}

fn valid_layer(name: &str) -> bool {
    if name.len() > 85 || name.contains("..") {
        return false;
    }
    let Some(body) = name.len().checked_sub(5).and_then(|end| name.get(..end).filter(|_| name[end..].eq_ignore_ascii_case(".vhdx"))) else { return false };
    (1..=80).contains(&body.chars().count()) && body.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.' || c == '-')
}

pub struct Template {
    pub name: String,
    pub dir: PathBuf,
    pub meta: Value,
    pub layers: Vec<PathBuf>,
}

pub fn read(root: &Path, name: &str) -> Result<Template, String> {
    let dir = root.join(".templates").join(name);
    let meta_path = dir.join("template.json");
    if !meta_path.exists() {
        return Err(format!("The template '{name}' doesn't exist."));
    }
    let meta = js::read(&meta_path)?;
    let names: Vec<String> = match meta["layers"].as_array().filter(|a| !a.is_empty()) {
        Some(a) => a.iter().map(|l| match l { Value::String(s) => s.clone(), other => other.to_string() }).collect(),
        None => vec![format!("{name}.vhdx")],
    };
    if let Some(bad) = names.iter().find(|l| !valid_layer(l)) {
        return Err(format!("The template '{name}' names a disk GpuVM doesn't use ({bad})."));
    }
    let layers: Vec<PathBuf> = names.iter().map(|l| dir.join(l)).collect();
    if let Some(missing) = layers.iter().find(|p| !p.exists()) {
        return Err(format!("The template '{name}' is missing its disk ({}).", missing.file_name().unwrap_or_default().to_string_lossy()));
    }
    Ok(Template { name: name.to_string(), dir, meta, layers })
}

/// The machines whose disk sits on one of these layers, with the old Hyper-V folders' disks too: for whoever is about to
/// delete them. An error when none was found but a machine couldn't be read, since it may be on them.
pub fn children_of(root: &Path, layers: &[PathBuf]) -> Result<Vec<String>, String> {
    match children(root, layers, &machines::vms(root)) {
        (users, Some((owner, why))) if users.is_empty() => {
            Err(format!("Nothing was deleted: the disk of '{owner}' couldn't be read, and it may be built on this template ({why})."))
        }
        (users, _) => Ok(users),
    }
}

// The machines on these layers, and the first one whose disks couldn't be followed, with the reason.
fn children(root: &Path, layers: &[PathBuf], vms: &[machines::Vm]) -> (Vec<String>, Option<(String, String)>) {
    let mut unread: Option<(String, String)> = None;
    let wanted: Vec<String> = layers.iter().map(|p| p.to_string_lossy().to_lowercase()).collect();
    let mut disks: Vec<(PathBuf, String)> = vms.iter().flat_map(|v| v.disk_paths().into_iter().map(|d| (d, v.m.name.clone()))).collect();
    if let Ok(entries) = std::fs::read_dir(root) {
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_uppercase()));
        for dir in dirs {
            let owner = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if owner.starts_with('.') {
                continue;
            }
            // A machine whose record can't be read isn't among `vms`.
            if dir.join("hcs-machine.json").exists() {
                if let Err(e) = machine::load(root, &owner) {
                    unread.get_or_insert((owner.clone(), e));
                }
            }
            let Ok(files) = std::fs::read_dir(dir.join("Virtual Hard Disks")) else { continue };
            for f in files.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vhdx"))) {
                if !disks.iter().any(|(p, _)| p.to_string_lossy().eq_ignore_ascii_case(&f.to_string_lossy())) {
                    disks.push((f, owner.clone()));
                }
            }
        }
    }
    let mut users: Vec<String> = Vec::new();
    for (path, owner) in disks {
        let mut current = path;
        for _ in 0..16 {
            let parent = match disk::parent_of(&current) {
                Ok(Some(parent)) => parent,
                Ok(None) => break,
                // A disk that is gone is on nothing.
                Err(e) => {
                    if !matches!(current.try_exists(), Ok(false)) {
                        unread.get_or_insert((owner, e));
                    }
                    break;
                }
            };
            if wanted.contains(&parent.to_string_lossy().to_lowercase()) {
                if !users.contains(&owner) {
                    users.push(owner.clone());
                }
                break;
            }
            current = parent;
        }
    }
    (users, unread)
}

pub fn list(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &[])?;
    let root = paths::default_root()?;
    let Ok(entries) = std::fs::read_dir(root.join(".templates")) else { return Ok(Vec::new()) };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| paths::valid_name(n))
        .collect();
    names.sort_by_key(|n| n.to_uppercase());
    let vms = machines::vms(&root);
    let bundled = bundled_stamp();
    let mut out = Vec::new();
    for name in names {
        let Ok(t) = read(&root, &name) else { continue };
        let guest = &t.meta["config"]["guest"];
        let file_bytes: u64 = t.layers.iter().map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)).sum();
        out.push(json!({
            "name": t.name,
            "fromVM": t.meta["fromVM"],
            "createdAt": t.meta["createdAt"],
            "edition": t.meta["edition"],
            "sizeGB": t.meta["sizeGB"],
            "fileGB": round(gb(file_bytes), 1),
            "cleanup": if js::truthy(&guest["cleanup"]) { guest["cleanup"].clone() } else { json!("none") },
            "usedBy": children(&root, &t.layers, &vms).0,
            "layers": t.layers.len(),
            "updatedAt": t.meta["updatedAt"],
            "stale": stale(&t.meta, &bundled),
            "updating": updating(&t.dir),
            "use": t.meta["use"],
        }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_names_are_checked() {
        assert!(valid_layer("agent-tpl.vhdx"));
        assert!(valid_layer("agent-tpl.3.vhdx"));
        assert!(!valid_layer("..\\x.vhdx"));
        assert!(!valid_layer("a..b.vhdx"));
        assert!(!valid_layer("x.vhd"));
        assert!(valid_layer("plantilla-ñ.VHDX"));
        for odd in ["é", "aé", "xxxé", "añoé", "ññññññ", ".vhdx", ""] {
            assert!(!valid_layer(odd), "{odd}");
        }
    }

    #[test]
    fn a_template_without_layers_is_its_one_disk_and_copies_sit_on_the_last_layer() {
        let root = std::env::temp_dir().join(format!("gpuvm-layers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join(".templates").join("tpl");
        std::fs::create_dir_all(&dir).unwrap();
        let meta = |v: Value| std::fs::write(dir.join("template.json"), v.to_string()).unwrap();
        std::fs::write(dir.join("tpl.vhdx"), b"x").unwrap();
        meta(json!({ "fromVM": "a" }));
        assert_eq!(read(&root, "tpl").unwrap().layers, vec![dir.join("tpl.vhdx")]);
        std::fs::write(dir.join("tpl.1.vhdx"), b"x").unwrap();
        meta(json!({ "layers": ["tpl.vhdx", "tpl.1.vhdx"] }));
        assert_eq!(read(&root, "tpl").unwrap().layers.last(), Some(&dir.join("tpl.1.vhdx")));
        meta(json!({ "layers": ["tpl.vhdx", r"..\other\x.vhdx"] }));
        assert!(read(&root, "tpl").err().unwrap().contains("names a disk GpuVM doesn't use"));
        meta(json!({ "layers": ["tpl.vhdx", "tpl.2.vhdx"] }));
        assert!(read(&root, "tpl").err().unwrap().contains("missing its disk (tpl.2.vhdx)"));
        assert!(read(&root, "none").err().unwrap().contains("doesn't exist"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_the_copy_of_an_update_in_progress_is_its_own() {
        let root = std::env::temp_dir().join(format!("gpuvm-update-copies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mark = |t: &str, pid: u32, copy: &str| {
            let dir = root.join(".templates").join(t);
            std::fs::create_dir_all(&dir).unwrap();
            let at = time::utc_iso(std::time::SystemTime::now());
            std::fs::write(dir.join("updating.json"), json!({ "pid": pid, "startedAt": at, "copy": copy }).to_string()).unwrap();
        };
        mark("live", std::process::id(), "live-update");
        mark("dead", u32::MAX - 1, "dead-update");
        std::fs::create_dir_all(root.join(".templates").join("idle")).unwrap();
        assert_eq!(update_copies(&root), vec!["live-update".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_template_is_stale_when_its_agent_differs() {
        let mut bundled = Map::new();
        bundled.insert(r"Program Files\GpuVM Agent\gpuvm-agent.exe".into(), json!("AA"));
        bundled.insert(r"Program Files\Sunshine\sunshine.exe".into(), json!("BB"));
        let agent = json!({ "use": "agent", "components": { r"Program Files\GpuVM Agent\gpuvm-agent.exe": "aa" } });
        assert!(!stale(&agent, &bundled));
        let old = json!({ "use": "agent", "components": { r"Program Files\GpuVM Agent\gpuvm-agent.exe": "CC" } });
        assert!(stale(&old, &bundled));
        let streams = json!({ "streaming": { "provider": "sunshine" }, "components": { r"Program Files\Sunshine\sunshine.exe": "BB" } });
        assert!(stale(&streams, &bundled));
        assert!(!stale(&json!({ "streaming": { "provider": "sunshine" }, "gamepad": true, "components": { r"Program Files\Sunshine\sunshine.exe": "BB" } }), &bundled));
        assert!(!stale(&json!({}), &bundled));
    }
}

#[cfg(test)]
mod marker {
    use super::*;

    #[test]
    fn an_update_counts_only_while_its_process_lives_and_for_an_hour() {
        let dir = std::env::temp_dir().join(format!("gpuvm-updating-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!updating(&dir));
        let mark = |at: std::time::SystemTime| {
            let text = json!({ "pid": std::process::id(), "startedAt": time::utc_iso(at) }).to_string();
            std::fs::write(dir.join("updating.json"), text).unwrap();
        };
        mark(std::time::SystemTime::now());
        assert!(updating(&dir));
        mark(std::time::SystemTime::now() - std::time::Duration::from_secs(7200));
        assert!(!updating(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

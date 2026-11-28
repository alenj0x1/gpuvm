// Read-only commands that don't touch machines: the platform, monitors, the app catalog, cleanup levels, profiles
// and the ISO list.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::core::{self, json as js, paths, profile, sys, time};
use crate::worker::{only, Args, Ctx};

// One of the user's own folders (Downloads, Desktop), wherever they moved it.
fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
    let mut raw = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) };
    let out = (hr == 0 && !raw.is_null()).then(|| {
        let len = (0..).take_while(|&i| unsafe { *raw.add(i) } != 0).count();
        PathBuf::from(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(raw, len) }))
    });
    unsafe { CoTaskMemFree(raw.cast()) };
    out
}

pub fn platform(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &[])?;
    let vmp = sys::virtual_machine_platform();
    let hcs = sys::service_exists("vmcompute");
    let ready = hcs && vmp != "Disabled";
    Ok(vec![json!({
        "backend": "hcs",
        "platform": vmp,
        "ready": ready,
        "restartPending": !ready && vmp == "Enabled" && !hcs,
        "canEnable": !ready && vmp == "Disabled",
    })])
}

pub fn monitors(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &[])?;
    Ok(sys::monitors()
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            json!({
                "id": m.id,
                "name": if m.name.is_empty() { format!("Monitor {}", i + 1) } else { m.name },
                "primary": m.x == 0 && m.y == 0,
                "x": m.x, "y": m.y, "width": m.width, "height": m.height,
                "hz": core::round(m.hz, 0) as i64,
            })
        })
        .collect())
}

pub fn apps(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &[])?;
    let catalog = js::read(&paths::repo_root().join("apps").join("catalog.json"))?;
    let categories = &catalog["categories"];
    let Some(apps) = catalog["apps"].as_object() else { return Ok(Vec::new()) };
    Ok(apps
        .iter()
        .map(|(id, a)| {
            let category = &a["category"];
            json!({
                "id": id, "name": a["name"], "signer": a["signer"],
                "category": category, "categoryName": category.as_str().map(|c| categories[c].clone()).unwrap_or(Value::Null),
                "interactiveUninstall": js::truthy(&a["uninstall"]) && js::truthy(&a["uninstall"]["interactive"]),
            })
        })
        .collect())
}

// PowerShell's single-quoted text: '' stands for one quote.
fn quoted(s: &str) -> Option<String> {
    let s = s.trim();
    let inner = s.strip_prefix('\'')?.strip_suffix('\'')?;
    Some(inner.replace("''", "'"))
}

// The levels, their names and what each item does, read from guest/cleanup.ps1, which the guest runs as it is.
pub fn cleanup_levels(text: &str) -> Vec<Value> {
    let mut levels: Vec<String> = Vec::new();
    let mut names: Map<String, Value> = Map::new();
    let mut items: Vec<(String, String, String)> = Vec::new();
    let mut current: Option<(String, Option<String>, Option<String>)> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("$GpuVMCleanupLevels = @(") {
            levels = rest.trim_end_matches(')').split(',').filter_map(quoted).collect();
        } else if let Some(rest) = t.strip_prefix("$GpuVMCleanupLevelNames = @{") {
            for pair in rest.trim_end_matches('}').split(';') {
                if let Some((k, v)) = pair.split_once('=') {
                    if let Some(v) = quoted(v) {
                        names.insert(k.trim().to_string(), json!(v));
                    }
                }
            }
        } else if line.starts_with("    '") && t.ends_with("@{") {
            if let Some((n, Some(l), Some(d))) = current.take() {
                items.push((n, l, d));
            }
            let name = t.split('\'').nth(1).unwrap_or_default().to_string();
            current = Some((name, None, None));
        } else if let Some((_, level, desc)) = current.as_mut() {
            if let Some(v) = t.strip_prefix("Level").and_then(|r| r.trim_start().strip_prefix('=')) {
                *level = quoted(v);
            } else if let Some(v) = t.strip_prefix("Description").and_then(|r| r.trim_start().strip_prefix('=')) {
                *desc = quoted(v);
            }
        }
    }
    if let Some((n, Some(l), Some(d))) = current {
        items.push((n, l, d));
    }
    levels
        .iter()
        .map(|level| {
            json!({
                "id": level,
                "name": names.get(level).cloned().unwrap_or(Value::Null),
                "items": items.iter().filter(|(_, l, _)| l == level).map(|(n, _, d)| json!({ "id": n, "description": d })).collect::<Vec<_>>(),
            })
        })
        .collect()
}

pub fn cleanup(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &[])?;
    let path = paths::repo_root().join("guest").join("cleanup.ps1");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(cleanup_levels(text.trim_start_matches('\u{feff}')))
}

pub fn profiles(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Override"])?;
    match args.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()) {
        Some(name) => Ok(vec![profile::resolve(name, args.get("Override").filter(|o| o.is_object()))?]),
        None => Ok(profile::list()),
    }
}

fn iso_file(path: &Path) -> Option<(f64, String)> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let modified = meta.modified().map(time::local_iso).unwrap_or_default();
    Some((core::round(core::gb(meta.len()), 1), modified))
}

pub fn isos(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &[])?;
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let library = paths::data_root().join("isos.json");
    let remembered = if library.exists() { js::read(&library)?["isos"].as_array().cloned().unwrap_or_default() } else { Vec::new() };
    for entry in remembered.iter().filter(|e| js::truthy(e)) {
        let path = entry["path"].as_str().unwrap_or_default();
        seen.insert(path.to_lowercase());
        let file = iso_file(Path::new(path));
        out.push(json!({
            "path": path,
            "name": Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            "sizeGB": file.as_ref().map(|f| f.0).unwrap_or(0.0),
            "modified": file.as_ref().map(|f| f.1.clone()).unwrap_or_default(),
            "remembered": true,
            "missing": file.is_none(),
            "lastUsed": entry["lastUsed"],
            "usedBy": entry["usedBy"].as_array().cloned().unwrap_or_default(),
        }));
    }
    use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Downloads};
    for dir in [known_folder(&FOLDERID_Downloads), known_folder(&FOLDERID_Desktop)].into_iter().flatten() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("iso")) && p.is_file())
            .collect();
        found.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_uppercase()));
        for p in found {
            let full = p.to_string_lossy().into_owned();
            if !seen.insert(full.to_lowercase()) {
                continue;
            }
            let (size, modified) = iso_file(&p).unwrap_or((0.0, String::new()));
            out.push(json!({
                "path": full,
                "name": p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                "sizeGB": size, "modified": modified,
                "remembered": false, "missing": false, "lastUsed": null, "usedBy": [],
            }));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_cleanup_levels_from_the_guest_script() {
        let text = "$GpuVMCleanupLevels = @('none', 'privacy')\n$GpuVMCleanupLevelNames = @{ none = 'Normal'; privacy = 'Privacy' }\n\
            $GpuVMCleanup = [ordered]@{\n    'ads'   = @{\n        Level       = 'privacy'\n        Description = 'No ''ads''.'\n        Registry = @()\n    }\n\
            \x20   'tips' = @{\n        Level = 'privacy'\n        Description = 'No tips.'\n    }\n}\n";
        let levels = cleanup_levels(text);
        assert_eq!(levels, vec![
            json!({ "id": "none", "name": "Normal", "items": [] }),
            json!({ "id": "privacy", "name": "Privacy", "items": [{ "id": "ads", "description": "No 'ads'." }, { "id": "tips", "description": "No tips." }] }),
        ]);
    }

    #[test]
    fn the_real_cleanup_script_has_items_in_every_level_but_none() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../guest/cleanup.ps1")).unwrap();
        let levels = cleanup_levels(text.trim_start_matches('\u{feff}'));
        assert_eq!(levels.len(), 4);
        assert!(levels[1..].iter().all(|l| !l["items"].as_array().unwrap().is_empty()));
    }
}

#[cfg(test)]
mod catalogs {
    use crate::core::{json as js, paths};

    #[test]
    fn every_catalog_app_can_be_installed_checked_and_removed() {
        let catalog = js::read(&paths::repo_root().join("apps").join("catalog.json")).unwrap();
        let apps = catalog["apps"].as_object().unwrap();
        assert!(apps.len() > 5);
        for (id, app) in apps {
            assert!(app["url"].as_str().is_some_and(|u| u.starts_with("https://")), "{id}: url");
            let sha = app["sha256"].as_str().is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(sha || app["signer"].as_str().is_some_and(|s| !s.is_empty()), "{id}: signer or sha256");
            assert!(app["category"].as_str().is_some_and(|s| !s.is_empty()), "{id}: category");
            assert!(!app["installed"].is_null(), "{id}: installed");
            assert!(app["uninstall"]["match"].as_str().is_some_and(|s| !s.is_empty()), "{id}: uninstall.match");
            assert!(app["uninstall"]["interactive"] == true || !app["uninstall"]["args"].is_null(), "{id}: uninstall args");
        }
    }

    #[test]
    fn cleanup_never_touches_what_keeps_windows_safe() {
        let script = std::fs::read_to_string(paths::repo_root().join("guest").join("cleanup.ps1")).unwrap();
        let code: Vec<String> = script.lines().map(|l| l.split('#').next().unwrap_or("").to_lowercase()).collect();
        let words = ["defender", "windefend", "wuauserv", "windowsupdate", "usosvc", "smartscreen", "enablelua", "mpssvc", "firewall",
            "sechealth", "windowsstore", "desktopappinstaller", "gamingapp", "xbox"];
        for (i, line) in code.iter().enumerate() {
            assert!(!words.iter().any(|w| line.contains(w)), "line {}: {line}", i + 1);
        }
        assert!(code.len() > 50);
    }

    #[test]
    fn every_component_is_pinned_to_one_release() {
        let m = crate::core::download::manifest();
        let map = m.as_object().unwrap();
        for key in ["sunshine", "vdd", "nefcon", "usbip", "winget"] {
            assert!(map.contains_key(key), "{key}");
        }
        let mut winget = Vec::new();
        for (key, c) in map {
            if !c.is_object() || c["url"].is_null() {
                continue;
            }
            assert!(c["sha256"].as_str().is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())), "{key}: sha256");
            let url = c["url"].as_str().unwrap();
            assert!(url.starts_with("https://github.com/") && url.contains("/releases/download/"), "{key}: {url}");
            if key.starts_with("winget") {
                assert!(url.starts_with("https://github.com/microsoft/winget-cli/"), "{key}: {url}");
                winget.push(url.split("/releases/download/").nth(1).unwrap().split('/').next().unwrap().to_string());
            }
        }
        winget.dedup();
        assert_eq!(winget.len(), 1, "{winget:?}");
    }
}

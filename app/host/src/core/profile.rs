use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::{json as js, paths};

// A profile is named, never given as a path: only the built-in folder and the protected user folder are read.
fn find(name: &str, dir: &Path) -> PathBuf {
    let built_in = dir.join(format!("{name}.json"));
    if built_in.exists() || dir != paths::profile_dir() {
        return built_in;
    }
    paths::user_profile_dir().join(format!("{name}.json"))
}

fn chain(name: &str, dir: &Path, seen: &mut Vec<String>) -> Result<Value, String> {
    if !paths::valid_name(name) {
        return Err(format!("'{name}' isn't a profile name (letters, digits, - and _)."));
    }
    let path = find(name, dir);
    if !path.exists() {
        return Err(format!("The profile '{name}' doesn't exist ({}).", path.display()));
    }
    let key = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if seen.contains(&key) {
        let mut cycle = seen.clone();
        cycle.reverse();
        return Err(format!("Profiles inherit from each other in a circle: {} → {key}", cycle.join(" → ")));
    }
    seen.insert(0, key);
    let data = js::read(&path)?;
    match data["extends"].as_str().filter(|s| !s.is_empty()) {
        Some(parent) => Ok(js::merge(&chain(parent, dir, seen)?, &data)),
        None => Ok(data),
    }
}

pub fn backend_name(requested: &str) -> String {
    if requested.is_empty() || requested == "auto" || requested == "hyperv-gpup" { "hcs".into() } else { requested.into() }
}

pub fn resolve(name: &str, over: Option<&Value>) -> Result<Value, String> {
    resolve_in(name, over, &paths::profile_dir())
}

// What an -Override may change: never where machines live (only base.json says that) nor the ISO, which is a path
// the service checks as the user only when it comes as -IsoPath.
pub fn clean_override(over: &Value) -> Value {
    let mut o = over.clone();
    if let Some(map) = o.as_object_mut() {
        map.shift_remove("iso");
        if let Some(vm) = map.get_mut("vm").and_then(Value::as_object_mut) {
            vm.shift_remove("root");
        }
    }
    o
}

pub fn resolve_in(name: &str, over: Option<&Value>, dir: &Path) -> Result<Value, String> {
    let mut seen = Vec::new();
    let mut resolved = chain(name, dir, &mut seen)?;
    if let Some(o) = over {
        resolved = js::merge(&resolved, &clean_override(o));
    }
    let backend = backend_name(resolved["backend"].as_str().unwrap_or(""));
    let map = resolved.as_object_mut().ok_or("A profile must be a JSON object.")?;
    map.shift_remove("extends");
    map.insert("name".into(), json!(name));
    map.insert("chain".into(), json!(seen));
    map.insert("backend".into(), json!(backend));
    Ok(resolved)
}

fn pick(v: &Value, default: Value) -> Value {
    if js::truthy(v) { v.clone() } else { default }
}

fn flag(v: &Value, default: bool) -> Value {
    if v.is_null() { json!(default) } else { json!(js::truthy(v)) }
}

// The values the app shows and edits for a profile.
pub fn settings(config: &Value) -> Value {
    let client = &config["streaming"]["client"];
    let has_client = client.is_object();
    let guest = &config["guest"];
    json!({
        "cpu": config["vm"]["cpu"]["count"],
        "memoryGB": config["vm"]["memoryGB"],
        "diskGB": config["vm"]["disk"]["sizeGB"],
        "diskType": config["vm"]["disk"]["type"],
        "iso": config.get("iso").cloned().unwrap_or(Value::Null),
        "apps": guest.get("apps").and_then(Value::as_array).cloned().unwrap_or_default(),
        "cleanup": pick(&guest["cleanup"], json!("none")),
        "resolution": if has_client { client["resolution"].clone() } else { Value::Null },
        "fps": if has_client { client["fps"].clone() } else { Value::Null },
        "displayMode": pick(&client["displayMode"], json!("fullscreen")),
        "vsync": flag(&client["vsync"], true),
        "framePacing": flag(&client["framePacing"], false),
        "mouse": pick(&client["mouse"], json!("capture")),
    })
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn one_of(v: &Value, allowed: &[&str]) -> bool {
    let t = text(v);
    allowed.iter().any(|a| a.eq_ignore_ascii_case(&t))
}

/// The most threads a machine gets on a host with `host` logical processors: one stays for the host, yet never fewer
/// than the two Windows 11 needs when the host has them. The UI's sliders use the same rule.
pub fn max_cpus(host: u32) -> u32 {
    host.saturating_sub(1).max(host.min(2)).max(1)
}

// What is wrong with a resolved profile, as the module words it (empty when it can be used).
pub fn problems(config: &Value, host_threads: u32, host_memory_gb: f64) -> Vec<String> {
    let mut out = Vec::new();
    let vm = &config["vm"];
    if !js::truthy(&config["backend"]) {
        out.push("\"backend\" is missing.".to_string());
    }
    if !js::truthy(vm) {
        out.push("The \"vm\" section is missing.".to_string());
        return out;
    }
    let cpu = num(&vm["cpu"]["count"]);
    if cpu.is_none_or(|c| c < 2.0) {
        out.push("vm.cpu.count must be at least 2 (Windows 11 requires it).".into());
    }
    if host_threads > 0 && cpu.is_some_and(|c| c > max_cpus(host_threads) as f64) {
        out.push(format!("vm.cpu.count ({}) must be at most {} on this PC (it has {host_threads} threads; one stays for the host).", text(&vm["cpu"]["count"]), max_cpus(host_threads)));
    }
    let mem = num(&vm["memoryGB"]);
    if mem.is_none_or(|m| m < 4.0) {
        out.push("vm.memoryGB must be at least 4 (Windows 11 requires it).".into());
    }
    if host_memory_gb > 0.0 && mem.is_some_and(|m| m > host_memory_gb - 4.0) {
        out.push(format!("vm.memoryGB ({}) leaves less than 4 GB to the host (it has {} GB).", text(&vm["memoryGB"]), super::round(host_memory_gb, 1)));
    }
    if !one_of(&vm["disk"]["type"], &["Dynamic", "Fixed", "Differencing"]) {
        out.push("vm.disk.type must be \"Dynamic\" or \"Fixed\".".into());
    }
    if num(&vm["disk"]["sizeGB"]).is_none_or(|s| s < 64.0) {
        out.push("vm.disk.sizeGB must be at least 64.".into());
    }
    let streaming = &config["streaming"];
    if js::truthy(streaming) {
        if !one_of(&streaming["provider"], &["sunshine", "none"]) {
            out.push("streaming.provider must be \"sunshine\" or \"none\".".into());
        }
        if js::truthy(&streaming["audio"]) && !one_of(&streaming["audio"], &["usb", "vbcable", "none"]) {
            out.push("streaming.audio must be \"usb\" or \"none\".".into());
        }
        let client = &streaming["client"];
        if js::truthy(client) {
            let res = text(&client["resolution"]);
            let valid_res = res.split_once(['x', 'X']).is_some_and(|(w, h)| [w, h].iter().all(|p| (3..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit())));
            if js::truthy(&client["resolution"]) && !valid_res {
                out.push("streaming.client.resolution must look like 1920x1080.".into());
            }
            if js::truthy(&client["fps"]) && num(&client["fps"]).is_none_or(|f| !(10.0..=480.0).contains(&f)) {
                out.push("streaming.client.fps goes from 10 to 480.".into());
            }
            if js::truthy(&client["codec"]) && !one_of(&client["codec"], &["auto", "H.264", "HEVC", "AV1"]) {
                out.push("streaming.client.codec must be auto, H.264, HEVC or AV1.".into());
            }
            if js::truthy(&client["displayMode"]) && !one_of(&client["displayMode"], &["fullscreen", "windowed", "borderless"]) {
                out.push("streaming.client.displayMode must be fullscreen, windowed or borderless.".into());
            }
        }
        if js::truthy(&streaming["disableHyperVVideo"]) && !js::truthy(&streaming["virtualDisplay"]) {
            out.push("streaming.disableHyperVVideo needs virtualDisplay; without a virtual display the VM would have no screen.".into());
        }
    }
    let guest = &config["guest"];
    if let Some(apps) = guest.get("apps").filter(|a| js::truthy(a)) {
        let catalog = js::read(&paths::repo_root().join("apps").join("catalog.json")).map(|c| c["apps"].clone()).unwrap_or(Value::Null);
        let list: Vec<Value> = match apps { Value::Array(a) => a.clone(), other => vec![other.clone()] };
        for app in list {
            let id = text(&app);
            if !catalog.as_object().is_some_and(|c| c.keys().any(|k| k.eq_ignore_ascii_case(&id))) {
                out.push(format!("guest.apps: the app '{id}' isn't in the catalog."));
            }
        }
    }
    if guest.get("cleanup").is_some() && !one_of(&guest["cleanup"], &["none", "privacy", "apps", "minimal"]) {
        out.push("guest.cleanup must be none, privacy, apps or minimal.".into());
    }
    if js::truthy(&config["iso"]) && !text(&config["iso"]).to_lowercase().ends_with(".iso") {
        out.push("iso must be the path to an .iso file.".into());
    }
    out
}

fn json_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json"))).collect())
        .unwrap_or_default();
    files.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_uppercase()));
    files
}

// The built-in profiles, then the user's, with their main values.
pub fn list() -> Vec<Value> {
    let mut out = Vec::new();
    for (dir, built_in) in [(paths::profile_dir(), true), (paths::user_profile_dir(), false)] {
        for path in json_files(&dir) {
            let Ok(data) = js::read(&path) else { continue };
            let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let settings = resolve(&name, None).map(|c| settings(&c)).unwrap_or(Value::Null);
            let mut item = Map::new();
            item.insert("Name".into(), json!(name));
            item.insert("Extends".into(), data["extends"].clone());
            item.insert("Description".into(), data["description"].clone());
            item.insert("BuiltIn".into(), json!(built_in));
            item.insert("Settings".into(), settings);
            out.push(Value::Object(item));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(files: &[(&str, &str)]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gpuvm-profiles-{}-{}", std::process::id(), files.len()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (n, t) in files {
            std::fs::write(d.join(format!("{n}.json")), t).unwrap();
        }
        d
    }

    #[test]
    fn resolves_inheritance_and_override() {
        let d = dir(&[
            ("base", r#"{"backend":"hyperv-gpup","vm":{"cpu":{"count":6},"memoryGB":8},"guest":{"apps":["a"]}}"#),
            ("fast", r#"{"extends":"base","vm":{"memoryGB":16}}"#),
        ]);
        let r = resolve_in("fast", Some(&json!({ "vm": { "cpu": { "count": 4 } } })), &d).unwrap();
        assert_eq!(r["vm"], json!({ "cpu": { "count": 4 }, "memoryGB": 16 }));
        assert_eq!(r["backend"], "hcs");
        assert_eq!(r["chain"], json!(["base", "fast"]));
        assert_eq!(r["name"], "fast");
        assert!(r.get("extends").is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_circle_is_refused() {
        let d = dir(&[("a", r#"{"extends":"b"}"#), ("b", r#"{"extends":"c"}"#), ("c", r#"{"extends":"a"}"#)]);
        let e = resolve_in("a", None, &d).unwrap_err();
        assert_eq!(e, "Profiles inherit from each other in a circle: a → b → c → a");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_profile_is_a_name_never_a_path() {
        let d = dir(&[("base", r#"{"vm":{}}"#), ("child", r#"{"extends":"..\\..\\outside"}"#), ("x1", "{}"), ("x2", "{}")]);
        let outside = d.join("outside.json");
        std::fs::write(&outside, r#"{"vm":{"root":"C:\\Windows"}}"#).unwrap();
        for bad in [outside.to_string_lossy().into_owned(), r"..\outside".into(), "base/../outside".into(), "".into()] {
            assert!(resolve_in(&bad, None, &d).unwrap_err().contains("isn't a profile name"), "{bad}");
        }
        assert!(resolve_in("child", None, &d).unwrap_err().contains("isn't a profile name"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_override_never_moves_machines_or_names_an_iso() {
        let d = dir(&[("base", r#"{"vm":{"root":"C:\\GpuVM","memoryGB":8},"iso":""}"#)]);
        let over = json!({ "vm": { "root": r"C:\Windows\System32", "memoryGB": 6 }, "iso": r"\\server\share\x.iso" });
        let r = resolve_in("base", Some(&over), &d).unwrap();
        assert_eq!(r["vm"]["root"], json!(r"C:\GpuVM"));
        assert_eq!(r["vm"]["memoryGB"], json!(6));
        assert_eq!(r["iso"], json!(""));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn settings_fill_the_defaults() {
        let s = settings(&json!({ "vm": { "cpu": { "count": 6 }, "memoryGB": 8, "disk": { "sizeGB": 128, "type": "Dynamic" } }, "guest": {},
            "streaming": { "client": { "resolution": "1920x1080", "fps": 0, "vsync": false } } }));
        assert_eq!(s, json!({ "cpu": 6, "memoryGB": 8, "diskGB": 128, "diskType": "Dynamic", "iso": null, "apps": [], "cleanup": "none",
            "resolution": "1920x1080", "fps": 0, "displayMode": "fullscreen", "vsync": false, "framePacing": false, "mouse": "capture" }));
    }
}

#[cfg(test)]
mod shipped {
    use super::*;

    #[test]
    fn max_performance_inherits_from_balanced_and_base() {
        let p = resolve("max-performance", None).unwrap();
        assert_eq!(p["chain"], json!(["base", "balanced", "max-performance"]));
        assert_eq!(p["vm"]["cpu"]["count"], json!(8));
        assert_eq!(p["vm"]["network"]["isolation"], json!(true));
        assert_eq!(p["backend"], json!("hcs"));
        let opts = p["guest"]["optimizations"].as_array().unwrap();
        assert!(opts.contains(&json!("power-plan-ultimate")) && !opts.contains(&json!("power-plan-high")));
    }

    #[test]
    fn every_shipped_profile_is_valid_and_uses_optimizations_the_guest_has() {
        let guest = std::fs::read_to_string(paths::repo_root().join("guest").join("optimizations.ps1")).unwrap();
        let mut count = 0;
        for file in json_files(&paths::profile_dir()) {
            let name = file.file_stem().unwrap().to_string_lossy().to_string();
            let p = resolve(&name, None).unwrap();
            if name != "base" {
                assert!(problems(&p, 64, 256.0).is_empty(), "{name}: {:?}", problems(&p, 64, 256.0));
            }
            for opt in p["guest"]["optimizations"].as_array().cloned().unwrap_or_default() {
                assert!(guest.contains(&format!("'{}'", opt.as_str().unwrap())), "{name}: {opt}");
            }
            count += 1;
        }
        assert!(count >= 3);
    }

    #[test]
    fn out_of_range_and_unsafe_values_are_named() {
        let p = resolve("balanced", Some(&json!({ "vm": { "cpu": { "count": 64 }, "memoryGB": 2 } }))).unwrap();
        assert_eq!(problems(&p, 12, 16.0).len(), 2);
        let p = resolve("balanced", Some(&json!({ "streaming": { "audio": "steam" } }))).unwrap();
        assert!(problems(&p, 64, 256.0).iter().any(|x| x.contains("streaming.audio")));
        let p = resolve("balanced", Some(&json!({ "streaming": { "audio": "vbcable" } }))).unwrap();
        assert!(problems(&p, 64, 256.0).is_empty());
        let p = resolve("balanced", Some(&json!({ "streaming": { "virtualDisplay": false, "disableHyperVVideo": true } }))).unwrap();
        assert!(problems(&p, 64, 256.0).iter().any(|x| x.contains("disableHyperVVideo")));
    }
}

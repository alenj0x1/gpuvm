use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::{json as js, paths};

fn find(name: &str, dir: &Path) -> PathBuf {
    let file = Path::new(name);
    if file.is_file() {
        return file.to_path_buf();
    }
    let built_in = dir.join(format!("{name}.json"));
    if built_in.exists() || dir != paths::profile_dir() {
        return built_in;
    }
    paths::user_profile_dir().join(format!("{name}.json"))
}

fn chain(name: &str, dir: &Path, seen: &mut Vec<String>) -> Result<Value, String> {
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

pub fn resolve_in(name: &str, over: Option<&Value>, dir: &Path) -> Result<Value, String> {
    let mut seen = Vec::new();
    let mut resolved = chain(name, dir, &mut seen)?;
    if let Some(o) = over {
        resolved = js::merge(&resolved, o);
    }
    let backend = backend_name(resolved["backend"].as_str().unwrap_or(""));
    let map = resolved.as_object_mut().ok_or("A profile must be a JSON object.")?;
    map.shift_remove("extends");
    let file = Path::new(name);
    let shown = if file.is_file() { file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() } else { name.to_string() };
    map.insert("name".into(), json!(shown));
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
    fn settings_fill_the_defaults() {
        let s = settings(&json!({ "vm": { "cpu": { "count": 6 }, "memoryGB": 8, "disk": { "sizeGB": 128, "type": "Dynamic" } }, "guest": {},
            "streaming": { "client": { "resolution": "1920x1080", "fps": 0, "vsync": false } } }));
        assert_eq!(s, json!({ "cpu": 6, "memoryGB": 8, "diskGB": 128, "diskType": "Dynamic", "iso": null, "apps": [], "cleanup": "none",
            "resolution": "1920x1080", "fps": 0, "displayMode": "fullscreen", "vsync": false, "framePacing": false, "mouse": "capture" }));
    }
}

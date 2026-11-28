// The library the creation wizard offers: remembered ISOs (isos.json) and the user's own profiles (user-profiles\).
// The service has already checked, as the person, that a path they give is a plain local file they can read.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::inside::ps_string;
use crate::core::{gb, json as js, paths, profile, state, sys, time};
use crate::worker::{only, pattern_error, Args, Ctx};

const NAME_PATTERN: &str = "^[\\w-]{1,40}$";

// A mandatory [string] parameter as PowerShell binds it from JSON.
pub fn string_param(args: &Args, key: &str) -> Result<String, String> {
    match args.get(key) {
        Some(Value::Array(_)) => Err(format!("Cannot process argument transformation on parameter '{key}'. Cannot convert value to type System.String.")),
        Some(Value::Object(_)) => Ok("System.Collections.Hashtable".into()),
        Some(v) => Some(ps_string(v)).filter(|s| !s.is_empty()).ok_or_else(|| empty(key)),
        None => Err(empty(key)),
    }
}

fn empty(key: &str) -> String {
    format!("Cannot bind argument to parameter '{key}' because it is an empty string.")
}

fn named(args: &Args, key: &str, mandatory: bool) -> Result<Option<String>, String> {
    let value = match args.get(key) {
        None if !mandatory => return Ok(None),
        _ if mandatory => string_param(args, key)?,
        Some(Value::Array(_)) => return Err(format!("Cannot process argument transformation on parameter '{key}'. Cannot convert value to type System.String.")),
        Some(v) => ps_string(v),
        None => unreachable!(),
    };
    if !paths::valid_name(&value) {
        return Err(pattern_error(key, &value, NAME_PATTERN));
    }
    Ok(Some(value))
}

// PowerShell's [int] of a JSON value: halves round to even, text is parsed, and out of range or not a number fails.
pub fn ps_int(v: &Value) -> Result<i64, String> {
    let shown = ps_string(v);
    let bad_format = || format!("Cannot convert value \"{shown}\" to type \"System.Int32\". Error: \"The input string '{shown}' was not in a correct format.\"");
    let x = match v {
        Value::Null => return Ok(0),
        Value::Bool(b) => return Ok(*b as i64),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) if s.trim().is_empty() => return Ok(0),
        Value::String(s) => s.trim().parse::<f64>().map_err(|_| bad_format())?,
        _ => return Err(format!("Cannot convert the \"{shown}\" value of type \"{}\" to type \"System.Int32\".", if v.is_array() { "System.Object[]" } else { "System.Collections.Hashtable" })),
    };
    let r = x.round_ties_even();
    if !(i32::MIN as f64..=i32::MAX as f64).contains(&r) {
        return Err(format!("Cannot convert value \"{shown}\" to type \"System.Int32\". Error: \"Value was either too large or too small for an Int32.\""));
    }
    Ok(r as i64)
}

fn library_file() -> PathBuf {
    paths::data_root().join("isos.json")
}

fn read_library(file: &Path) -> Result<Vec<Value>, String> {
    if !file.exists() {
        return Ok(Vec::new());
    }
    Ok(match js::read(file)?["isos"].clone() {
        Value::Array(a) => a.into_iter().filter(js::truthy).collect(),
        Value::Null => Vec::new(),
        one => vec![one].into_iter().filter(js::truthy).collect(),
    })
}

fn save_library(file: &Path, entries: Vec<Value>) -> Result<(), String> {
    state::write(file, &json!({ "isos": entries }))
}

fn same_path(entry: &Value, full: &str) -> bool {
    ps_string(&entry["path"]).eq_ignore_ascii_case(full)
}

pub fn add_iso(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Path"])?;
    add_iso_to(&library_file(), &string_param(args, "Path")?)?;
    Ok(Vec::new())
}

fn add_iso_to(file: &Path, path: &str) -> Result<(), String> {
    let is_iso = Path::new(&path).extension().is_some_and(|x| x.eq_ignore_ascii_case("iso"));
    if !is_iso || !Path::new(&path).is_file() {
        return Err(format!("The image {path} wasn't found."));
    }
    let full = paths::full(path);
    let mut entries = read_library(file)?;
    let entry = match entries.iter().position(|e| same_path(e, &full)) {
        Some(i) => entries.remove(i),
        None => json!({ "path": full, "addedAt": time::local_iso(std::time::SystemTime::now()), "lastUsed": null, "usedBy": [] }),
    };
    entries.insert(0, entry);
    save_library(file, entries)
}

pub fn remove_iso(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Path"])?;
    remove_iso_from(&library_file(), &string_param(args, "Path")?)?;
    Ok(Vec::new())
}

fn remove_iso_from(file: &Path, path: &str) -> Result<(), String> {
    let full = paths::full(path);
    let kept = read_library(file)?.into_iter().filter(|e| !same_path(e, &full)).collect();
    save_library(file, kept)
}

// User profiles in `dir` that extend `parent`, by file name as Get-ChildItem lists them.
fn children(dir: &Path, parent: &str) -> Vec<String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json"))).collect())
        .unwrap_or_default();
    files.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_uppercase()));
    files
        .iter()
        .filter(|p| js::read(p).is_ok_and(|d| ps_string(&d["extends"]).eq_ignore_ascii_case(parent)))
        .map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())
        .collect()
}

// What Save-GpuVMProfile keeps of the app's settings, in the shape of a profile file.
pub fn profile_data(extends: &str, description: &str, s: &Map<String, Value>) -> Result<Value, String> {
    let has = |k: &str| s.contains_key(k);
    let get = |k: &str| s.get(k).unwrap_or(&Value::Null);
    let mut vm = Map::new();
    if has("cpu") {
        vm.insert("cpu".into(), json!({ "count": ps_int(get("cpu"))? }));
    }
    if has("memoryGB") {
        vm.insert("memoryGB".into(), json!(ps_int(get("memoryGB"))?));
    }
    let mut disk = Map::new();
    if has("diskGB") {
        disk.insert("sizeGB".into(), json!(ps_int(get("diskGB"))?));
    }
    if has("diskType") {
        disk.insert("type".into(), json!(ps_string(get("diskType"))));
    }
    if !disk.is_empty() {
        vm.insert("disk".into(), Value::Object(disk));
    }
    let mut client = Map::new();
    if js::truthy(get("resolution")) {
        client.insert("resolution".into(), json!(ps_string(get("resolution"))));
    }
    if !get("fps").is_null() {
        client.insert("fps".into(), json!(ps_int(get("fps"))?));
    }
    if js::truthy(get("displayMode")) {
        client.insert("displayMode".into(), json!(ps_string(get("displayMode"))));
    }
    for key in ["vsync", "framePacing"] {
        if !get(key).is_null() {
            client.insert(key.into(), json!(js::truthy(get(key))));
        }
    }
    let mouse = ps_string(get("mouse"));
    if ["capture", "absolute"].iter().any(|m| m.eq_ignore_ascii_case(&mouse)) && !get("mouse").is_array() {
        client.insert("mouse".into(), json!(mouse));
    }
    let mut data = Map::new();
    data.insert("extends".into(), json!(extends));
    data.insert("description".into(), json!(description));
    if !vm.is_empty() {
        data.insert("vm".into(), Value::Object(vm));
    }
    if !client.is_empty() {
        data.insert("streaming".into(), json!({ "client": client }));
    }
    let mut guest = Map::new();
    if has("apps") {
        let apps: Vec<Value> = match get("apps") {
            Value::Array(a) => a.clone(),
            Value::Null => Vec::new(),
            one => vec![one.clone()],
        };
        guest.insert("apps".into(), json!(apps.iter().filter(|a| js::truthy(a)).map(ps_string).collect::<Vec<_>>()));
    }
    if js::truthy(get("cleanup")) {
        guest.insert("cleanup".into(), json!(ps_string(get("cleanup"))));
    }
    if !guest.is_empty() {
        data.insert("guest".into(), Value::Object(guest));
    }
    if js::truthy(get("iso")) {
        data.insert("iso".into(), json!(paths::full(&ps_string(get("iso")))));
    }
    Ok(Value::Object(data))
}

fn settings_arg(args: &Args) -> Result<&Map<String, Value>, String> {
    match args.get("Settings") {
        Some(Value::Object(m)) => Ok(m),
        None | Some(Value::Null) => Err("Cannot bind argument to parameter 'Settings' because it is null.".into()),
        Some(v) => {
            // A list of one is unrolled to its item first.
            let v = match v {
                Value::Array(a) if a.len() == 1 => &a[0],
                other => other,
            };
            if let Value::Object(m) = v {
                return Ok(m);
            }
            let (shown, kind) = match v {
                Value::String(s) => (s.clone(), "System.String"),
                Value::Bool(b) => (if *b { "True".into() } else { "False".into() }, "System.Boolean"),
                Value::Number(n) if n.is_f64() => (ps_string(v), "System.Double"),
                Value::Number(_) => (ps_string(v), "System.Int64"),
                _ => ("System.Object[]".into(), "System.Object[]"),
            };
            Err(format!("Cannot process argument transformation on parameter 'Settings'. Cannot convert the \"{shown}\" value of type \"{kind}\" to type \"System.Collections.Hashtable\"."))
        }
    }
}

pub fn save_profile(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Description", "Extends", "Settings", "Previous"])?;
    let name = named(args, "Name", true)?.unwrap_or_default();
    let extends = named(args, "Extends", false)?.unwrap_or_else(|| "max-performance".into());
    let previous = named(args, "Previous", false)?;
    let settings = settings_arg(args)?;
    let description = args.get("Description").map(ps_string).unwrap_or_default();
    if paths::profile_dir().join(format!("{name}.json")).exists() {
        return Err(format!("'{name}' is a built-in profile; use another name."));
    }
    if extends.eq_ignore_ascii_case(&name) {
        return Err("A profile can't extend itself.".into());
    }
    if description.encode_utf16().count() > 200 {
        return Err("The description is too long.".into());
    }
    save_profile_in(&paths::user_profile_dir(), &name, &extends, &description, previous.as_deref(), settings)?;
    Ok(profile::list().into_iter().filter(|p| ps_string(&p["Name"]).eq_ignore_ascii_case(&name)).collect())
}

fn save_profile_in(dir: &Path, name: &str, extends: &str, description: &str, previous: Option<&str>, settings: &Map<String, Value>) -> Result<(), String> {
    let data = profile_data(extends, description, settings)?;
    let config = js::merge(&profile::resolve(extends, None)?, &data);
    let problems = profile::problems(&config, sys::logical_processors(), gb(sys::memory().total));
    if !problems.is_empty() {
        return Err(problems.join(" "));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("{name}.json"));
    let renamed = previous.filter(|p| !p.eq_ignore_ascii_case(name));
    if let Some(old) = renamed {
        if path.exists() {
            return Err(format!("There's already a profile called '{name}'."));
        }
        let users = children(dir, old);
        if !users.is_empty() {
            return Err(format!("It can't be renamed: other profiles use it ({}).", users.join(", ")));
        }
    }
    // The new file is written first, so a failed write never loses the profile.
    state::write(&path, &data)?;
    if let Some(old) = renamed {
        let _ = std::fs::remove_file(dir.join(format!("{old}.json")));
    }
    Ok(())
}

pub fn remove_profile(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name"])?;
    let name = named(args, "Name", true)?.unwrap_or_default();
    remove_profile_in(&paths::user_profile_dir(), &name)?;
    Ok(Vec::new())
}

fn remove_profile_in(dir: &Path, name: &str) -> Result<(), String> {
    let path = dir.join(format!("{name}.json"));
    if !path.exists() {
        return Err(format!("The profile '{name}' doesn't exist (built-in ones can't be deleted)."));
    }
    let users = children(dir, name);
    if !users.is_empty() {
        return Err(format!("Other profiles use it: {}.", users.join(", ")));
    }
    std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ints_convert_as_powershell_does() {
        assert_eq!(ps_int(&json!(8)).unwrap(), 8);
        assert_eq!(ps_int(&json!(8.5)).unwrap(), 8);
        assert_eq!(ps_int(&json!(9.5)).unwrap(), 10);
        assert_eq!(ps_int(&json!(" 12 ")).unwrap(), 12);
        assert_eq!(ps_int(&json!(true)).unwrap(), 1);
        assert_eq!(ps_int(&Value::Null).unwrap(), 0);
        assert_eq!(ps_int(&json!("x")).unwrap_err(), "Cannot convert value \"x\" to type \"System.Int32\". Error: \"The input string 'x' was not in a correct format.\"");
        assert!(ps_int(&json!(3e10)).unwrap_err().contains("too large or too small"));
    }

    // Save-GpuVMProfile in Profiles.Tests.ps1: what the app's form becomes in the file.
    #[test]
    fn settings_become_a_profile_file() {
        let s = json!({ "cpu": 6, "memoryGB": "8", "diskGB": 128, "diskType": "Dynamic", "resolution": "2560x1440", "fps": 120,
            "displayMode": "windowed", "vsync": false, "framePacing": 1, "mouse": "absolute", "apps": ["steam", "", "vlc"], "cleanup": "privacy" });
        let d = profile_data("balanced", "Juegos", s.as_object().unwrap()).unwrap();
        assert_eq!(d, json!({ "extends": "balanced", "description": "Juegos",
            "vm": { "cpu": { "count": 6 }, "memoryGB": 8, "disk": { "sizeGB": 128, "type": "Dynamic" } },
            "streaming": { "client": { "resolution": "2560x1440", "fps": 120, "displayMode": "windowed", "vsync": false, "framePacing": true, "mouse": "absolute" } },
            "guest": { "apps": ["steam", "vlc"], "cleanup": "privacy" } }));
        let keys: Vec<_> = d.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["extends", "description", "vm", "streaming", "guest"]);
        let bare = profile_data("max-performance", "", json!({ "fps": null, "mouse": "other", "apps": "steam" }).as_object().unwrap()).unwrap();
        assert_eq!(bare, json!({ "extends": "max-performance", "description": "", "guest": { "apps": ["steam"] } }));
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gpuvm-library-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        PathBuf::from(paths::full(&d.to_string_lossy()))
    }

    // User profiles, ISO library and apps (GpuVM.Tests.ps1).
    #[test]
    fn user_profiles_are_saved_renamed_and_deleted() {
        let dir = scratch("profiles");
        let s = json!({ "cpu": 6, "memoryGB": 6, "diskGB": 250, "apps": ["steam"], "displayMode": "windowed" });
        save_profile_in(&dir, "juegos", "max-performance", "", None, s.as_object().unwrap()).unwrap();
        let saved = js::read(&dir.join("juegos.json")).unwrap();
        assert_eq!(saved["vm"]["disk"]["sizeGB"], 250);
        assert_eq!(saved["guest"]["apps"], json!(["steam"]));
        let bad = |s: Value| save_profile_in(&dir, "x", "balanced", "", None, s.as_object().unwrap()).unwrap_err();
        assert_eq!(bad(json!({ "apps": ["nope"] })), "guest.apps: the app 'nope' isn't in the catalog.");
        assert!(bad(json!({ "memoryGB": 2 })).starts_with("vm.memoryGB must be at least 4"));
        std::fs::write(dir.join("hijo.json"), r#"{"extends":"juegos"}"#).unwrap();
        assert_eq!(save_profile_in(&dir, "juegos-2", "balanced", "", Some("juegos"), &Map::new()).unwrap_err(), "It can't be renamed: other profiles use it (hijo).");
        assert_eq!(remove_profile_in(&dir, "juegos").unwrap_err(), "Other profiles use it: hijo.");
        std::fs::remove_file(dir.join("hijo.json")).unwrap();
        save_profile_in(&dir, "juegos-2", "balanced", "", Some("juegos"), json!({ "cpu": 6 }).as_object().unwrap()).unwrap();
        assert!(!dir.join("juegos.json").exists() && dir.join("juegos-2.json").exists());
        assert_eq!(save_profile_in(&dir, "juegos-2", "balanced", "", Some("otro"), &Map::new()).unwrap_err(), "There's already a profile called 'juegos-2'.");
        remove_profile_in(&dir, "juegos-2").unwrap();
        assert_eq!(remove_profile_in(&dir, "balanced").unwrap_err(), "The profile 'balanced' doesn't exist (built-in ones can't be deleted).");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn isos_are_remembered_first_and_forgotten_without_deleting_the_file() {
        let dir = scratch("isos");
        let file = dir.join("isos.json");
        let (a, b) = (dir.join("Win10.iso"), dir.join("Win11.ISO"));
        std::fs::write(&a, "x").unwrap();
        std::fs::write(&b, "y").unwrap();
        assert_eq!(add_iso_to(&file, &dir.join("nope.iso").to_string_lossy()).unwrap_err(), format!("The image {} wasn't found.", dir.join("nope.iso").display()));
        add_iso_to(&file, &a.to_string_lossy()).unwrap();
        add_iso_to(&file, &b.to_string_lossy()).unwrap();
        add_iso_to(&file, &a.to_string_lossy().to_uppercase()).unwrap();
        let list = read_library(&file).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["path"], json!(a.to_string_lossy()));
        assert_eq!(list[0].as_object().unwrap().keys().collect::<Vec<_>>(), ["path", "addedAt", "lastUsed", "usedBy"]);
        remove_iso_from(&file, &a.to_string_lossy()).unwrap();
        assert_eq!(read_library(&file).unwrap().len(), 1);
        assert!(a.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_follow_the_pattern() {
        let args: Args = json!({ "Name": "bad name" }).as_object().unwrap().clone();
        assert_eq!(named(&args, "Name", true).unwrap_err(), pattern_error("Name", "bad name", NAME_PATTERN));
        let none: Args = Map::new();
        assert_eq!(named(&none, "Extends", false).unwrap(), None);
        assert_eq!(string_param(&none, "Path").unwrap_err(), "Cannot bind argument to parameter 'Path' because it is an empty string.");
        let list: Args = json!({ "Path": ["a"] }).as_object().unwrap().clone();
        assert!(string_param(&list, "Path").unwrap_err().contains("Cannot convert value to type System.String"));
    }
}

// The values the viewer opens a machine with (resolution, FPS, V-Sync, mouse, monitor...), changed without turning it
// off. Getting the machine ready and pairing the viewer is Connect-GpuVM (connect.rs).

use serde_json::{json, Value};

use crate::core::{paths, state};
use crate::hcs::machine;
use crate::worker::{only, pattern_error, Args, Ctx};

fn set_error(param: &str, value: &str, set: &str) -> String {
    format!("Cannot validate argument on parameter '{param}'. The argument \"{value}\" does not belong to the set \"{set}\" specified by the ValidateSet attribute. Supply an argument that is in the set and then try the command again.")
}

fn range_error(param: &str, value: i64, min: i64, max: i64) -> String {
    if value < min {
        format!("Cannot validate argument on parameter '{param}'. The {value} argument is less than the minimum allowed range of {min}. Supply an argument that is greater than or equal to {min} and then try the command again.")
    } else {
        format!("Cannot validate argument on parameter '{param}'. The {value} argument is greater than the maximum allowed range of {max}. Supply an argument that is less than or equal to {max} and then try the command again.")
    }
}

fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64)).or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn pick(args: &Args, key: &str, set: &[&str]) -> Result<Option<String>, String> {
    match args.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(v) if set.iter().any(|s| s.eq_ignore_ascii_case(v)) => Ok(Some(v.to_string())),
        Some(v) => Err(set_error(key, v, &set.join(","))),
    }
}

fn resolution_ok(r: &str) -> bool {
    let Some((w, h)) = r.split_once('x') else { return false };
    [w, h].iter().all(|p| (3..=5).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit()))
}

pub fn set_client(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "Resolution", "Fps", "BitrateKbps", "Codec", "DisplayMode", "VSync", "FramePacing", "Mouse", "Monitor", "SecondMonitor"])?;
    let name = args.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or("Cannot bind argument to parameter 'Name' because it is an empty string.")?;
    let resolution = args.get("Resolution").and_then(Value::as_str).filter(|s| !s.is_empty());
    if let Some(r) = resolution {
        if !resolution_ok(r) {
            return Err(pattern_error("Resolution", r, r"^\d{3,5}x\d{3,5}$"));
        }
    }
    let fps = match args.get("Fps") {
        None => None,
        Some(v) => {
            let f = int(v).unwrap_or(0);
            if !(f == 0 || (10..=480).contains(&f)) {
                return Err(format!("Cannot validate argument on parameter 'Fps'. The \" $_ -eq 0 -or ($_ -ge 10 -and $_ -le 480) \" validation script for the argument with value \"{f}\" did not return a result of True. Determine why the validation script failed, and then try the command again."));
            }
            Some(f)
        }
    };
    let bitrate = args.get("BitrateKbps").and_then(int).unwrap_or(-1);
    if args.contains_key("BitrateKbps") && !(0..=500000).contains(&bitrate) {
        return Err(range_error("BitrateKbps", bitrate, 0, 500000));
    }
    let codec = pick(args, "Codec", &["auto", "H.264", "HEVC", "AV1"])?;
    let display = pick(args, "DisplayMode", &["fullscreen", "windowed", "borderless"])?;
    let mouse = pick(args, "Mouse", &["capture", "absolute"])?;
    // The PC monitor of the machine's second screen, or "none" for one screen.
    let second = args.get("SecondMonitor").and_then(Value::as_str);
    if let Some(m) = second {
        if m.is_empty() || m.chars().count() > 300 {
            return Err("Cannot validate argument on parameter 'SecondMonitor'. Give a monitor's id or none.".into());
        }
    }
    let monitor = args.get("Monitor").and_then(Value::as_str);
    if let Some(m) = monitor {
        let n = m.chars().count();
        if n == 0 || n > 300 {
            return Err(if n == 0 {
                "Cannot validate argument on parameter 'Monitor'. The character length (0) of the argument is too short. Specify an argument with a length that is greater than or equal to \"1\", and then try the command again.".to_string()
            } else {
                format!("Cannot validate argument on parameter 'Monitor'. The character length of the {n} argument is too long. Shorten the character length of the argument so it is fewer than or equal to \"300\" characters, and then try the command again.")
            });
        }
    }
    let root = paths::default_root()?;
    machine::load(&root, name).map_err(|_| format!("GpuVM was unable to find a virtual machine with name \"{name}\"."))?;
    let mut saved = state::load(&root, name)?;
    if !crate::core::json::truthy(&saved["config"]["streaming"]) {
        return Err(format!("The VM '{name}' doesn't have streaming."));
    }
    let client = saved["config"]["streaming"]["client"].as_object_mut().ok_or("Cannot index into a null array.")?;
    if let Some(r) = resolution {
        client.insert("resolution".into(), json!(r));
    }
    if let Some(f) = fps {
        client.insert("fps".into(), json!(f));
    }
    if bitrate >= 0 {
        client.insert("bitrateKbps".into(), json!(bitrate));
    }
    if let Some(c) = codec {
        client.insert("codec".into(), json!(c));
    }
    if let Some(d) = display {
        client.insert("displayMode".into(), json!(d));
    }
    for (arg, key) in [("VSync", "vsync"), ("FramePacing", "framePacing")] {
        if let Some(b) = args.get(arg).and_then(Value::as_bool) {
            client.insert(key.into(), json!(b));
        }
    }
    if let Some(m) = mouse {
        client.insert("mouse".into(), json!(m));
    }
    match second {
        Some(m) if m.eq_ignore_ascii_case("none") => {
            client.shift_remove("secondMonitor");
        }
        Some(m) => {
            client.insert("secondMonitor".into(), json!(m));
        }
        None => {}
    }
    match monitor {
        Some(m) if m.eq_ignore_ascii_case("default") => {
            client.shift_remove("monitor");
        }
        Some(m) => {
            client.insert("monitor".into(), json!(m));
        }
        None => {}
    }
    // The viewer only paces frames with V-Sync on.
    if client.get("vsync") == Some(&json!(false)) {
        client.insert("framePacing".into(), json!(false));
    }
    let out = Value::Object(client.clone());
    state::save(&root, name, &saved)?;
    Ok(vec![out])
}

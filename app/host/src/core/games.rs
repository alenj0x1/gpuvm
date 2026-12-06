// A machine's games mode: what GpuVM changes in its Windows so games run faster with this PC's GPU. Kept in the
// machine's file as `games` (what its disk has), so restore points, templates and their copies carry it with the disk.

use serde_json::{json, Map, Value};

/// The options, each with what it is when games mode is turned on and the option isn't named.
pub const OPTIONS: &[(&str, bool)] = &[("directGpu", true), ("cpuAwake", true), ("dlss", true), ("nvidiaUpdates", true), ("openGl", true)];

/// Where the agent in the machine reads the choices it applies at every start (its protected folder).
pub const GUEST_FILE: &str = r"ProgramData\GpuVM\Agent\games.json";
pub const GUEST_PATH: &str = r"C:\ProgramData\GpuVM\Agent\games.json";

/// The agent in the machine, which applies games mode now with `games`, as it does at every start.
pub const AGENT_EXE: &str = r"C:\Program Files\GpuVM Agent\gpuvm-agent.exe";

/// The machine's games mode as saved: `on` and every option, defaults filled in.
pub fn of(saved: &Value) -> Value {
    let g = &saved["games"];
    let mut out = Map::new();
    out.insert("on".into(), json!(g["on"].as_bool().unwrap_or(false)));
    for (name, default) in OPTIONS {
        out.insert((*name).into(), json!(g[*name].as_bool().unwrap_or(*default)));
    }
    Value::Object(out)
}

/// `current` with the changes in `asked` (only known names, only true/false).
pub fn changed(current: &Value, asked: &Value) -> Result<Value, String> {
    let asked = asked.as_object().ok_or("Cannot bind argument to parameter 'Games' because it isn't an object.")?;
    let mut out = current.clone();
    for (k, v) in asked {
        if k != "on" && !OPTIONS.iter().any(|(n, _)| n == k) {
            return Err(format!("'{k}' isn't an option of games mode."));
        }
        let b = v.as_bool().ok_or_else(|| format!("'{k}' is on (true) or off (false)."))?;
        out[k.as_str()] = json!(b);
    }
    Ok(out)
}

/// Whether Windows in the machine pairs its virtual GPU with a display adapter: yes unless games mode presents on the
/// GPU directly.
pub fn paired(games: &Value) -> bool {
    !(games["on"].as_bool() == Some(true) && games["directGpu"].as_bool() == Some(true))
}

fn on_with(games: &Value, option: &str) -> bool {
    games["on"].as_bool() == Some(true) && games[option].as_bool() == Some(true)
}

/// Whether GpuVM's nvapi proxy is in the machine's Windows, which DLSS needs there.
pub fn dlss(games: &Value) -> bool {
    on_with(games, "dlss")
}

/// Whether GpuVM's OpenGL/Vulkan bridge is in the machine's driver copy, which OpenGL and Vulkan need to reach the GPU.
pub fn gl_bridge(games: &Value) -> bool {
    on_with(games, "openGl")
}

/// Whether a change from `before` to `after` is made on the machine's disk, with it off.
pub fn on_disk(before: &Value, after: &Value) -> bool {
    paired(before) != paired(after) || dlss(before) != dlss(after) || gl_bridge(before) != gl_bridge(after)
}

/// What the agent in the machine applies: everything off, as Windows has it, unless games mode is on. NVIDIA's
/// updater only runs where NGX finds its core, so it is only ever kept out with DLSS on.
pub fn guest_file(games: &Value) -> Vec<u8> {
    let updates = !dlss(games) || games["nvidiaUpdates"].as_bool() != Some(false);
    serde_json::to_vec(&json!({ "cpuAwake": on_with(games, "cpuAwake"), "dlss": dlss(games), "nvidiaUpdates": updates })).unwrap_or_default()
}

/// GpuVM's files a machine's Windows has for its games mode: the nvapi proxy (DLSS) and the OpenGL/Vulkan bridge
/// (64 and 32 bits), each only when its option is on.
#[derive(Default)]
pub struct Files {
    pub nvapi: Option<Vec<u8>>,
    pub gl: Option<[Vec<u8>; 2]>,
}

impl Files {
    /// The ones `games` needs, as this GpuVM ships them (guest\nvapi\dist and guest\glbridge\dist).
    pub fn of(games: &Value) -> Result<Files, String> {
        let guest = crate::core::paths::repo_root().join("guest");
        let read = |path: std::path::PathBuf| std::fs::read(&path).map_err(|e| format!("A file games mode needs isn't in this GpuVM build ({}: {e}).", path.display()));
        let nvapi = if dlss(games) { Some(read(guest.join("nvapi").join("dist").join("nvapi64.dll"))?) } else { None };
        let gl = if gl_bridge(games) {
            let dist = guest.join("glbridge").join("dist");
            Some([read(dist.join("nvoglv64.dll"))?, read(dist.join("nvoglv32.dll"))?])
        } else {
            None
        };
        Ok(Files { nvapi, gl })
    }

    pub fn any(&self) -> bool {
        self.nvapi.is_some() || self.gl.is_some()
    }

    pub fn gl(&self) -> Option<[&[u8]; 2]> {
        self.gl.as_ref().map(|[a, b]| [a.as_slice(), b.as_slice()])
    }

    /// What the machine's file records of them (`gamesFiles`), to know when this GpuVM ships others.
    pub fn hash(&self) -> String {
        let mut all = Vec::new();
        for part in [self.nvapi.as_deref(), self.gl.as_ref().map(|g| g[0].as_slice()), self.gl.as_ref().map(|g| g[1].as_slice())] {
            all.extend_from_slice(&crate::wire::sha256(part.unwrap_or_default()));
        }
        crate::wire::sha256(&all).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The machine's file after these went in.
    pub fn record(&self, saved: &mut Value) {
        if self.any() {
            saved["gamesFiles"] = json!(self.hash());
        } else if let Some(o) = saved.as_object_mut() {
            o.remove("gamesFiles");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_from_before_games_mode_has_it_off_and_paired() {
        let g = of(&json!({}));
        assert_eq!(g, json!({ "on": false, "directGpu": true, "cpuAwake": true, "dlss": true, "nvidiaUpdates": true, "openGl": true }));
        let file: Value = serde_json::from_slice(&guest_file(&g)).unwrap();
        assert_eq!(file, json!({ "cpuAwake": false, "dlss": false, "nvidiaUpdates": true }), "off is Windows as it is");
        assert!(paired(&g) && !dlss(&g) && !gl_bridge(&g));
    }

    #[test]
    fn turning_it_on_takes_the_defaults_and_an_option_can_be_left_out() {
        let on = changed(&of(&json!({})), &json!({ "on": true })).unwrap();
        assert!(!paired(&on));
        let file: Value = serde_json::from_slice(&guest_file(&on)).unwrap();
        assert_eq!(file, json!({ "cpuAwake": true, "dlss": true, "nvidiaUpdates": true }));
        assert!(on_disk(&of(&json!({})), &on));
        assert!(gl_bridge(&on));
        assert!(on_disk(&on, &changed(&on, &json!({ "openGl": false })).unwrap()));
        let shared = changed(&on, &json!({ "directGpu": false })).unwrap();
        assert!(paired(&shared));
        assert_eq!(shared["on"], json!(true));
    }

    #[test]
    fn nvidia_updates_are_only_kept_out_with_dlss_and_change_nothing_on_disk() {
        let on = changed(&of(&json!({})), &json!({ "on": true })).unwrap();
        let blocked = changed(&on, &json!({ "nvidiaUpdates": false })).unwrap();
        assert!(!on_disk(&on, &blocked));
        let file: Value = serde_json::from_slice(&guest_file(&blocked)).unwrap();
        assert_eq!(file["nvidiaUpdates"], json!(false));
        let no_dlss = changed(&blocked, &json!({ "dlss": false })).unwrap();
        assert!(on_disk(&blocked, &no_dlss));
        let file: Value = serde_json::from_slice(&guest_file(&no_dlss)).unwrap();
        assert_eq!(file["nvidiaUpdates"], json!(true));
    }

    #[test]
    fn unknown_options_and_non_booleans_are_refused() {
        let g = of(&json!({}));
        assert!(changed(&g, &json!({ "turbo": true })).unwrap_err().contains("turbo"));
        assert!(changed(&g, &json!({ "on": "yes" })).is_err());
        assert!(changed(&g, &json!(["on"])).is_err());
    }
}

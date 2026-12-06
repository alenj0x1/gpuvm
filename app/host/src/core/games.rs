// A machine's games mode: what GpuVM changes in its Windows so games run faster with this PC's GPU. Kept in the
// machine's file as `games` (what its disk has), so restore points, templates and their copies carry it with the disk.

use serde_json::{json, Map, Value};

/// The options, each with what it is when games mode is turned on and the option isn't named.
pub const OPTIONS: &[(&str, bool)] = &[("directGpu", true)];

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_from_before_games_mode_has_it_off_and_paired() {
        let g = of(&json!({}));
        assert_eq!(g, json!({ "on": false, "directGpu": true }));
        assert!(paired(&g));
    }

    #[test]
    fn turning_it_on_takes_the_defaults_and_an_option_can_be_left_out() {
        let on = changed(&of(&json!({})), &json!({ "on": true })).unwrap();
        assert!(!paired(&on));
        let shared = changed(&on, &json!({ "directGpu": false })).unwrap();
        assert!(paired(&shared));
        assert_eq!(shared["on"], json!(true));
    }

    #[test]
    fn unknown_options_and_non_booleans_are_refused() {
        let g = of(&json!({}));
        assert!(changed(&g, &json!({ "turbo": true })).unwrap_err().contains("turbo"));
        assert!(changed(&g, &json!({ "on": "yes" })).is_err());
        assert!(changed(&g, &json!(["on"])).is_err());
    }
}

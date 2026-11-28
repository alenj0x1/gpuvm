use std::path::Path;

use serde_json::Value;

pub fn read(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("{}: {e}", path.display()))
}

// Objects are deep-merged; anything else, lists included, is replaced.
pub fn merge(base: &Value, over: &Value) -> Value {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            let mut result = b.clone();
            for (k, v) in o {
                let merged = match result.get(k) {
                    Some(old) if old.is_object() && v.is_object() => merge(old, v),
                    _ => v.clone(),
                };
                result.insert(k.clone(), merged);
            }
            Value::Object(result)
        }
        _ => over.clone(),
    }
}

// A key that is missing, null, false, 0 or "" reads as absent, as PowerShell's `if ($x['k'])` does.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(_) => true,
    }
}

pub fn or_null(v: &Value) -> Value {
    if truthy(v) { v.clone() } else { Value::Null }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merge_keeps_order_and_replaces_lists() {
        let base = json!({ "vm": { "cpu": { "count": 6 }, "memoryGB": 8 }, "apps": ["a", "b"], "x": 1 });
        let over = json!({ "vm": { "memoryGB": 12, "new": true }, "apps": ["c"] });
        let m = merge(&base, &over);
        assert_eq!(m, json!({ "vm": { "cpu": { "count": 6 }, "memoryGB": 12, "new": true }, "apps": ["c"], "x": 1 }));
        assert_eq!(m.as_object().unwrap().keys().collect::<Vec<_>>(), ["vm", "apps", "x"]);
    }

    #[test]
    fn reads_files_with_a_byte_order_mark() {
        let dir = std::env::temp_dir().join(format!("gpuvm-json-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.json");
        std::fs::write(&f, "\u{feff}{\"a\":1}").unwrap();
        assert_eq!(read(&f).unwrap(), json!({ "a": 1 }));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

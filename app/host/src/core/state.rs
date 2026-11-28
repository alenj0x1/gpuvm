// A machine's GpuVM state file (<root>\<name>\gpuvm.json): read, and written whole without a reader ever seeing half.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;
use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, ReplaceFileW, MOVEFILE_REPLACE_EXISTING};

use super::json;
use crate::win::wide_path;

pub fn path(root: &Path, name: &str) -> PathBuf {
    root.join(name).join("gpuvm.json")
}

pub fn load(root: &Path, name: &str) -> Result<Value, String> {
    let p = path(root, name);
    if !p.exists() {
        return Err(format!("The VM '{name}' wasn't created with GpuVM (gpuvm.json wasn't found)."));
    }
    json::read(&p)
}

// Written next to it and swapped in; replacing keeps the file's own permissions.
pub fn write(path: &Path, data: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension(format!("json.{:x}{:x}.tmp", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
    // Line breaks as ConvertTo-Json writes them on Windows (inside strings they are escaped, so only layout changes).
    let text = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?.replace('\n', "\r\n") + "\r\n";
    let result = (|| {
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(text.as_bytes()).and_then(|_| f.sync_all()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        drop(f);
        let ok = unsafe {
            if path.exists() {
                ReplaceFileW(wide_path(path).as_ptr(), wide_path(&tmp).as_ptr(), std::ptr::null(), 0, std::ptr::null(), std::ptr::null())
            } else {
                MoveFileExW(wide_path(&tmp).as_ptr(), wide_path(path).as_ptr(), MOVEFILE_REPLACE_EXISTING)
            }
        };
        if ok == 0 {
            return Err(format!("{}: {}", path.display(), std::io::Error::last_os_error()));
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

pub fn save(root: &Path, name: &str, state: &Value) -> Result<(), String> {
    write(&path(root, name), state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn writes_and_replaces_a_state_file() {
        let dir = std::env::temp_dir().join(format!("gpuvm-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save(&dir, "vm", &json!({ "name": "vm", "a": 1 })).unwrap();
        save(&dir, "vm", &json!({ "name": "vm", "a": 2 })).unwrap();
        assert_eq!(load(&dir, "vm").unwrap()["a"], 2);
        assert_eq!(std::fs::read_dir(dir.join("vm")).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

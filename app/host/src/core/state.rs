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
        // A reader that doesn't share deletion (an antivirus scan of the file just written) holds the old file for a
        // moment: access denied, sharing violation or "unable to remove the file to be replaced", with both files
        // left as they were.
        let mut tries = 0;
        loop {
            let ok = unsafe {
                if path.exists() {
                    ReplaceFileW(wide_path(path).as_ptr(), wide_path(&tmp).as_ptr(), std::ptr::null(), 0, std::ptr::null(), std::ptr::null())
                } else {
                    MoveFileExW(wide_path(&tmp).as_ptr(), wide_path(path).as_ptr(), MOVEFILE_REPLACE_EXISTING)
                }
            };
            if ok != 0 {
                return Ok(());
            }
            let e = std::io::Error::last_os_error();
            tries += 1;
            if tries >= 20 || !matches!(e.raw_os_error(), Some(5 | 32 | 1175)) {
                return Err(format!("{}: {e}", path.display()));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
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

    #[test]
    fn a_reader_holding_the_file_for_a_moment_doesnt_fail_the_write() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("gpuvm-state-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save(&dir, "vm", &json!({ "name": "vm", "a": 1 })).unwrap();
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(path(&dir, "vm")).unwrap();
        let reader = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(held);
        });
        save(&dir, "vm", &json!({ "name": "vm", "a": 2 })).unwrap();
        reader.join().unwrap();
        assert_eq!(load(&dir, "vm").unwrap()["a"], 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

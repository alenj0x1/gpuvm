// A machine's GpuVM state file (<root>\<name>\gpuvm.json): read, and written whole without a reader ever seeing half.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_UNABLE_TO_MOVE_REPLACEMENT, ERROR_UNABLE_TO_MOVE_REPLACEMENT_2, ERROR_UNABLE_TO_REMOVE_REPLACED};
use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, ReplaceFileW, MOVEFILE_REPLACE_EXISTING};

use super::json;
use crate::win::{code_of, wide_path};

pub fn path(root: &Path, name: &str) -> PathBuf {
    root.join(name).join("gpuvm.json")
}

pub fn load(root: &Path, name: &str) -> Result<Value, String> {
    let p = path(root, name);
    if !p.exists() {
        return Err(crate::fault::unmanaged(name));
    }
    json::read(&p)
}

// Whether a swap that failed can work a moment later. A reader that doesn't share deletion (an antivirus scan of the file
// just written) holds the old file: both files are left as they were. The two that can't move the replacement can leave
// nothing at the path: the next try puts the new file there.
fn worth_another_try(code: u32) -> bool {
    matches!(code, ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_UNABLE_TO_REMOVE_REPLACED | ERROR_UNABLE_TO_MOVE_REPLACEMENT | ERROR_UNABLE_TO_MOVE_REPLACEMENT_2)
}

// Written next to it and swapped in; replacing keeps the file's own permissions.
pub fn write(path: &Path, data: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension(format!("json.{:x}{:x}.tmp", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
    // Line breaks as ConvertTo-Json writes them on Windows (inside strings they are escaped, so only layout changes).
    let text = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?.replace('\n', "\r\n") + "\r\n";
    let replaces = path.exists();
    let result = (|| {
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(text.as_bytes()).and_then(|_| f.sync_all()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        drop(f);
        let mut tries = 0;
        loop {
            let ok = if path.exists() {
                // SAFETY: two NUL-terminated paths, no backup and nothing in the reserved places.
                unsafe { ReplaceFileW(wide_path(path).as_ptr(), wide_path(&tmp).as_ptr(), std::ptr::null(), 0, std::ptr::null(), std::ptr::null()) }
            } else {
                // SAFETY: two NUL-terminated paths.
                unsafe { MoveFileExW(wide_path(&tmp).as_ptr(), wide_path(path).as_ptr(), MOVEFILE_REPLACE_EXISTING) }
            };
            if ok != 0 {
                return Ok(());
            }
            let e = std::io::Error::last_os_error();
            tries += 1;
            if tries >= 20 || !worth_another_try(code_of(&e)) {
                return Err(format!("{}: {e}", path.display()));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    })();
    // When the old file is gone and the new one couldn't take its place, the new one is the only copy left.
    if result.is_ok() || !replaces || path.exists() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

// Keeping a disposable machine is one way: a copy read before the person kept it (a job that read the state, worked in
// the machine and saves it now) doesn't make it disposable again.
pub fn save(root: &Path, name: &str, state: &Value) -> Result<(), String> {
    let p = path(root, name);
    let _lock = Lock::take(&p)?;
    if state["disposable"].is_object() {
        if let Ok(now) = json::read(&p) {
            if now.get("keptAt").is_some() && now.get("disposable").is_none() {
                let mut kept = state.clone();
                if let Some(o) = kept.as_object_mut() {
                    o.shift_remove("disposable");
                    o.insert("keptAt".into(), now["keptAt"].clone());
                }
                return write(&p, &kept);
            }
        }
    }
    write(&p, state)
}

// Reads, changes and saves the state with no other save in between; `change` answers whether to save.
pub fn update(root: &Path, name: &str, change: impl FnOnce(&mut Value) -> Result<bool, String>) -> Result<Value, String> {
    let p = path(root, name);
    let _lock = Lock::take(&p)?;
    let mut state = load(root, name)?;
    if change(&mut state)? {
        write(&p, &state)?;
    }
    Ok(state)
}

// gpuvm.json.lock, open by one saver at a time across GpuVM's processes, and gone once closed.
struct Lock(#[allow(dead_code)] std::fs::File);

fn open_alone(file: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    std::fs::OpenOptions::new().write(true).create(true).truncate(false).access_mode(GENERIC_WRITE | DELETE).share_mode(0).custom_flags(FILE_FLAG_DELETE_ON_CLOSE).open(file)
}

/// Held while a machine with this name is being made, until its state is saved. Windows lets go of it when the process
/// ends, however it ends: a file a power cut left behind holds nothing.
pub struct Creation(#[allow(dead_code)] std::fs::File);

impl Creation {
    fn file(root: &Path, name: &str) -> PathBuf {
        root.join(format!(".creating-{name}.lock"))
    }

    pub fn begin(root: &Path, name: &str) -> Result<Creation, String> {
        let file = Creation::file(root, name);
        match open_alone(&file) {
            Ok(f) => Ok(Creation(f)),
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) => Err(format!("The machine '{name}' is still being created.")),
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }
}

impl Lock {
    fn take(state: &Path) -> Result<Lock, String> {
        if let Some(dir) = state.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let file = state.with_extension("json.lock");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            match open_alone(&file) {
                Ok(f) => return Ok(Lock(f)),
                Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) && std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(e) => return Err(format!("{}: {e}", file.display())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn one_creation_holds_a_name_and_a_file_left_behind_holds_nothing() {
        let dir = std::env::temp_dir().join(format!("gpuvm-creating-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(Creation::file(&dir, "vm"), b"").unwrap();
        let first = Creation::begin(&dir, "vm").unwrap();
        assert_eq!(Creation::begin(&dir, "VM").err().unwrap(), "The machine 'VM' is still being created.");
        assert!(Creation::begin(&dir, "other").is_ok());
        drop(first);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        assert!(Creation::begin(&dir, "vm").is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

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
    fn a_swap_that_can_leave_nothing_at_the_path_is_tried_again() {
        assert!([5, 32, 1175, 1176, 1177].into_iter().all(worth_another_try));
        assert!(![2, 87, 112].into_iter().any(worth_another_try));
    }

    #[test]
    fn a_copy_read_before_the_machine_was_kept_doesnt_make_it_disposable_again() {
        let dir = std::env::temp_dir().join(format!("gpuvm-state-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save(&dir, "vm", &json!({ "name": "vm", "disposable": { "createdAt": "x" } })).unwrap();
        let mut stale = load(&dir, "vm").unwrap();
        update(&dir, "vm", |s| {
            let o = s.as_object_mut().unwrap();
            o.shift_remove("disposable");
            o.insert("keptAt".into(), json!("now"));
            Ok(true)
        })
        .unwrap();
        stale["pendingRename"] = json!(false);
        save(&dir, "vm", &stale).unwrap();
        let after = load(&dir, "vm").unwrap();
        assert!(after.get("disposable").is_none() && after["keptAt"] == "now" && after["pendingRename"] == false, "{after}");
        save(&dir, "new", &json!({ "name": "new", "disposable": { "createdAt": "x" } })).unwrap();
        assert!(load(&dir, "new").unwrap()["disposable"].is_object(), "a machine never kept stays disposable");
        assert_eq!(std::fs::read_dir(dir.join("vm")).unwrap().count(), 1, "no lock file is left");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn updates_from_several_threads_dont_lose_each_other() {
        let dir = std::env::temp_dir().join(format!("gpuvm-state-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save(&dir, "vm", &json!({ "name": "vm", "n": 0 })).unwrap();
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    for _ in 0..25 {
                        update(&dir, "vm", |s| {
                            s["n"] = json!(s["n"].as_u64().unwrap() + 1);
                            Ok(true)
                        })
                        .unwrap();
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!(load(&dir, "vm").unwrap()["n"], 100);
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

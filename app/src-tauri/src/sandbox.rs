// Each machine's viewer sandbox, from the app's side. The service names a machine's sandbox (from the machine's id,
// which survives renames); the app makes its profile before the machine opens (the service pairs in it), carries the
// machine's saved host over from the sandbox all viewers shared before, and removes the sandboxes of machines that no
// longer exist. Creating and removing profiles happens here because the elevated service never touches the user's
// profile folder.

use crate::fault::Fault;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SWEEP_EVERY: Duration = Duration::from_secs(10 * 60);
const RETRY_EVERY: Duration = Duration::from_secs(3);
const ANSWERS_WITHIN: Duration = Duration::from_secs(30);
const NOT_RUNNING: &str = "The GpuVM service isn't running.";
const MAX_INI: u64 = 4 << 20;

struct Entry {
    name: String,
    sandbox: String,
    host_id: Option<String>,
}

// Machine name -> sandbox, kept on disk too: a machine that is locked can't be named by the service, and what its
// viewer left behind is still found.
static KNOWN: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

fn known_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("GpuVM").join("viewer-sandboxes.json"))
}

fn parse_known(text: &str) -> HashMap<String, String> {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text) else { return HashMap::new() };
    map.into_iter().filter_map(|(k, v)| v.as_str().filter(|s| crate::lowbox::is_sandbox(s)).map(|s| (k.to_lowercase(), s.to_string()))).collect()
}

fn with_known<R>(f: impl FnOnce(&mut HashMap<String, String>) -> R) -> R {
    let mut guard = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(|| known_path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse_known(&t)).unwrap_or_default());
    f(map)
}

fn save_known(map: &HashMap<String, String>) {
    let Some(path) = known_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_string(map).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

fn remember(vm: &str, sandbox: &str) {
    with_known(|m| {
        if m.insert(vm.to_lowercase(), sandbox.to_string()).as_deref() != Some(sandbox) {
            save_known(m);
        }
    });
}

/// The sandbox of a machine this app has asked about, in this run or an earlier one.
pub fn known(vm: &str) -> Option<String> {
    with_known(|m| m.get(&vm.to_lowercase()).cloned())
}

/// The viewer folder of a machine whose viewer is open or whose sandbox is known.
pub fn data_of(vm: &str) -> Option<PathBuf> {
    crate::lowbox::viewer_data(&crate::viewer::sandbox_of(vm).or_else(|| known(vm))?)
}

fn entries(data: &Value) -> (Vec<Entry>, bool) {
    let first = if data.is_array() { &data[0] } else { data };
    let list = first["sandboxes"].as_array().map(|a| a.iter().filter_map(|e| {
        let sandbox = e["sandbox"].as_str().filter(|s| crate::lowbox::is_sandbox(s))?;
        Some(Entry { name: e["name"].as_str()?.to_string(), sandbox: sandbox.to_string(), host_id: e["hostId"].as_str().map(str::to_string) })
    }).collect()).unwrap_or_default();
    (list, first["complete"] == true)
}

fn ask(name: Option<&str>) -> Result<(Vec<Entry>, bool), Fault> {
    let mut conn = crate::backend::connect_existing().ok_or(NOT_RUNNING)?;
    let args = name.map(|n| json!({ "Name": n })).unwrap_or_else(|| json!({}));
    let result = conn.call(&json!({ "id": "viewer-sandbox", "cmd": "Get-GpuVMViewerSandbox", "args": args }), |_| {})?;
    if result["ok"] != true {
        return Err(Fault::of(&result, "The viewer's sandbox couldn't be found."));
    }
    Ok(entries(&result["data"]))
}

/// The machine's sandbox, made if it doesn't exist yet. Called before the machine opens: the service pairs the viewer
/// in it.
pub fn sandbox_for(vm: &str) -> Result<String, Fault> {
    let (list, _) = ask(Some(vm))?;
    let entry = list.into_iter().find(|e| e.name.eq_ignore_ascii_case(vm)).ok_or("The viewer's sandbox couldn't be found.")?;
    ready(&entry)?;
    Ok(entry.sandbox)
}

fn ready(entry: &Entry) -> Result<(), String> {
    if crate::lowbox::prepare(&entry.sandbox)? {
        if let Some(id) = &entry.host_id {
            carry_host(&entry.sandbox, id);
        }
    }
    remember(&entry.name, &entry.sandbox);
    Ok(())
}

/// The viewer's saved hosts with only the host whose id is `host_id` (renumbered as the first), every other section
/// as it was. None when that host isn't there.
fn one_host(ini: &str, host_id: &str) -> Option<String> {
    let mut index = None;
    let mut section = "";
    for line in ini.lines() {
        if line.starts_with('[') {
            section = line.trim();
            continue;
        }
        if section != "[hosts]" {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            if let Some((i, "uuid")) = key.split_once('\\') {
                if value.trim().eq_ignore_ascii_case(host_id) && i.bytes().all(|b| b.is_ascii_digit()) {
                    index = Some(i.to_string());
                }
            }
        }
    }
    let index = index?;
    let prefix = format!("{index}\\");
    let mut out = String::new();
    section = "";
    for line in ini.lines() {
        if line.starts_with('[') {
            section = line.trim();
            out.push_str(line);
            out.push('\n');
            if section == "[hosts]" {
                out.push_str("size=1\n");
            }
            continue;
        }
        if section != "[hosts]" {
            out.push_str(line);
            out.push('\n');
        } else if let Some(rest) = line.strip_prefix(&prefix) {
            out.push_str("1\\");
            out.push_str(rest);
            out.push('\n');
        }
    }
    Some(out)
}

// The machine's own host (its address, id and pinned certificate) from the shared sandbox's saved hosts, so it opens
// without pairing again; none of the other machines' hosts. Only into a sandbox made a moment ago, which no viewer has
// run in yet. Best effort: without it the machine pairs again when it opens.
fn carry_host(sandbox: &str, host_id: &str) {
    let Some(old) = crate::lowbox::legacy_viewer_data().map(|d| d.join("GpuVM").join("Viewer.ini")) else { return };
    let Ok(meta) = std::fs::symlink_metadata(&old) else { return };
    if !meta.is_file() || meta.len() > MAX_INI {
        return;
    }
    let Some(text) = std::fs::read(&old).ok().map(|b| String::from_utf8_lossy(&b).into_owned()) else { return };
    let Some(ini) = one_host(&text, host_id) else { return };
    let Some(data) = crate::lowbox::viewer_data(sandbox) else { return };
    if let Err(e) = write_new(&data, &ini) {
        eprintln!("viewer sandbox: couldn't carry the machine's saved host over ({e})");
    }
}

fn write_new(data: &Path, ini: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::windows::io::AsRawHandle;
    // Folders made here, never ones found: a link put in their place would show up as an error.
    std::fs::create_dir(data)?;
    let dir = data.join("GpuVM");
    std::fs::create_dir(&dir)?;
    let path = dir.join("Viewer.ini");
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
    let mut buf = vec![0u16; 1024];
    // SAFETY: valid handle and buffer of the given length.
    let n = unsafe { windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW(file.as_raw_handle() as _, buf.as_mut_ptr(), buf.len() as u32, 0) } as usize;
    let real = String::from_utf16_lossy(&buf[..n.min(buf.len())]).to_lowercase();
    if n == 0 || n >= buf.len() || real != format!("\\\\?\\{}", path.to_string_lossy()).to_lowercase() {
        drop(file);
        return Err(std::io::Error::other("the folder moved"));
    }
    file.write_all(ini.as_bytes())?;
    file.flush()
}

static SWEEPING: Mutex<()> = Mutex::new(());

/// Every machine's sandbox made, the shared one of earlier versions removed (its saved hosts carried over first), and
/// the sandboxes of machines that no longer exist removed. Machines that are locked can't be named: while any is,
/// no sandbox is removed for being unknown.
pub fn sweep() {
    if let Err(e) = try_sweep() {
        eprintln!("viewer sandbox: {e}");
    }
}

fn try_sweep() -> Result<(), String> {
    let _one = SWEEPING.lock().unwrap_or_else(|e| e.into_inner());
    let (list, complete) = ask(None).map_err(|e| e.message)?;
    for entry in &list {
        if let Err(e) = ready(entry) {
            eprintln!("viewer sandbox: {}: {e}", entry.name);
        }
    }
    // Its captures go to GpuVM's Pictures and Videos folders first; while any can't be moved, it stays.
    if let Some(legacy) = crate::lowbox::legacy_viewer_data().filter(|_| crate::viewer::viewer_list().is_empty()) {
        if !crate::capture::recover_legacy(&legacy) {
            eprintln!("viewer sandbox: a capture in the shared folder couldn't be moved; the folder stays for now");
        } else if let Err(e) = crate::lowbox::remove_legacy_sandbox() {
            eprintln!("viewer sandbox: the shared one: {e}");
        }
    }
    if !complete {
        return Ok(());
    }
    with_known(|m| {
        let before = m.len();
        m.retain(|name, _| list.iter().any(|e| e.name.eq_ignore_ascii_case(name)));
        if m.len() != before {
            save_known(m);
        }
    });
    let open: Vec<String> = crate::viewer::open_sandboxes();
    for sandbox in crate::lowbox::sandboxes_on_pc() {
        let used = list.iter().any(|e| e.sandbox.eq_ignore_ascii_case(&sandbox)) || open.iter().any(|s| s.eq_ignore_ascii_case(&sandbox));
        if !used {
            if let Err(e) = crate::lowbox::delete_sandbox(&sandbox) {
                eprintln!("viewer sandbox: {e}");
            }
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Unanswered {
    Wait,
    Say,
}

// The app opens before its service answers (always on the first start after an install), and the person may keep it
// stopped: only one that runs and still doesn't answer is an error.
fn unanswered(state: &str, waited: Duration) -> Unanswered {
    if state == "running" && waited >= ANSWERS_WITHIN { Unanswered::Say } else { Unanswered::Wait }
}

/// A sweep as soon as the service answers and every few minutes after (machines deleted by the service, such as
/// disposable ones, included).
pub fn start() {
    std::thread::spawn(|| {
        let mut running_since = None;
        loop {
            let pause = match try_sweep() {
                Err(e) if e == NOT_RUNNING => {
                    let state = crate::service::status().state;
                    let since = if state == "running" { *running_since.get_or_insert_with(Instant::now) } else { running_since = None; Instant::now() };
                    match unanswered(state, since.elapsed()) {
                        Unanswered::Wait => RETRY_EVERY,
                        Unanswered::Say => {
                            eprintln!("viewer sandbox: {e}");
                            running_since = None;
                            SWEEP_EVERY
                        }
                    }
                }
                done => {
                    if let Err(e) = done {
                        eprintln!("viewer sandbox: {e}");
                    }
                    running_since = None;
                    SWEEP_EVERY
                }
            };
            std::thread::sleep(pause);
        }
    });
}

/// A sweep soon, after a command that may have deleted a machine.
pub fn sweep_soon(cmd: &str) {
    if cmd.starts_with("Remove-GpuVM") || cmd == "Lock-GpuVM" || cmd == "Unlock-GpuVM" {
        std::thread::spawn(sweep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = "[General]\nuniqueid=0123\n\n[hosts]\n1\\hostname=A\n1\\uuid=AAAA-1\n1\\srvcert=@ByteArray(a)\nsize=2\n2\\hostname=B\n2\\uuid=BBBB-2\n2\\srvcert=@ByteArray(b)\n2\\apps\\1\\name=Desktop\n2\\apps\\size=1\n1\\customname=false\n\n[gcmapping]\nsize=0\n";

    #[test]
    fn only_the_machines_own_host_is_carried_over() {
        let out = one_host(INI, "bbbb-2").unwrap();
        assert!(out.contains("[General]\nuniqueid=0123\n") && out.contains("[gcmapping]\nsize=0\n"));
        assert!(out.contains("[hosts]\nsize=1\n"));
        for line in ["1\\hostname=B", "1\\uuid=BBBB-2", "1\\srvcert=@ByteArray(b)", "1\\apps\\1\\name=Desktop", "1\\apps\\size=1"] {
            assert!(out.lines().any(|l| l == line), "{line}\n{out}");
        }
        assert!(!out.contains("AAAA-1") && !out.contains("hostname=A") && !out.contains("ByteArray(a)") && !out.contains("customname"), "{out}");
        assert_eq!(out.matches("size=").count(), 3, "{out}");
        assert!(one_host(INI, "CCCC-3").is_none());
        assert!(one_host("[General]\nuuid=BBBB-2\n", "BBBB-2").is_none(), "only a host's id counts");
    }

    #[test]
    fn a_service_still_starting_with_the_app_is_waited_for_without_a_line() {
        let after = |secs| Duration::from_secs(secs);
        assert_eq!(unanswered("stopped", after(0)), Unanswered::Wait, "the first start after an install");
        assert_eq!(unanswered("starting", after(20)), Unanswered::Wait);
        assert_eq!(unanswered("running", after(1)), Unanswered::Wait, "its pipe opens a moment after it says it runs");
        assert_eq!(unanswered("stopped", after(3600)), Unanswered::Wait, "stopped by the person: a state, not an error");
        assert_eq!(unanswered("running", ANSWERS_WITHIN), Unanswered::Say, "up and still not answering");
    }

    #[test]
    fn the_saved_sandboxes_are_checked() {
        let m = parse_known(r#"{"M1":"GpuVM.Viewer.0123456789abcdef0123456789abcdef","m2":"C:\\elsewhere","m3":5}"#);
        assert_eq!(m.len(), 1);
        assert_eq!(m.get("m1").map(String::as_str), Some("GpuVM.Viewer.0123456789abcdef0123456789abcdef"));
        assert!(parse_known("not json").is_empty());
    }

    #[test]
    fn the_services_answer_is_checked() {
        let data = json!([{ "sandboxes": [
            { "name": "m1", "sandbox": "GpuVM.Viewer.0123456789abcdef0123456789abcdef", "hostId": "X" },
            { "name": "m2", "sandbox": "C:\\elsewhere" },
            { "name": "m3", "sandbox": "GpuVM.Viewer" },
        ], "complete": true }]);
        let (list, complete) = entries(&data);
        assert!(complete);
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].name.as_str(), list[0].host_id.as_deref()), ("m1", Some("X")));
        assert!(!entries(&json!([{ "sandboxes": [] }])).1, "unknown counts as incomplete");
    }
}

//! Machine-level methods the host's GpuVM service uses to look after a machine without PowerShell Direct, KVP or
//! the Hyper-V heartbeat (machines run by HCS have none of them). They run in the agent service itself, as SYSTEM.
//! Only the authenticated host connection reaches them, and the host only lets its own administrative side call them.

use std::io::Read;
use std::net::Ipv4Addr;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

pub const METHODS: &[&str] = &["sys.info", "sys.exec", "sys.read", "sys.write", "sys.power", "sys.net", "sys.kvp", "sys.password"];
const MAX_FILE: usize = 16 << 20;
const OUTPUT_CAP: usize = 1 << 20;
const OUTPUT_TAIL: usize = 256 << 10;

pub type Reply = Result<(Value, Option<Vec<u8>>), (String, String)>;

fn bad(msg: impl Into<String>) -> (String, String) {
    ("bad_request".into(), msg.into())
}

fn failed(msg: impl Into<String>) -> (String, String) {
    ("failed".into(), msg.into())
}

pub fn deadline(method: &str, params: &Value) -> Duration {
    match method {
        "sys.exec" => Duration::from_millis(params["timeoutMs"].as_u64().unwrap_or(60_000).clamp(100, 600_000) + 10_000),
        _ => Duration::from_secs(60),
    }
}

/// A path the host names must be absolute and plain (no `..`, no device or stream names).
pub fn checked_path(p: &str) -> Result<PathBuf, (String, String)> {
    let path = PathBuf::from(p);
    let mut comps = path.components();
    let prefix_ok = matches!(comps.next(), Some(Component::Prefix(pre)) if matches!(pre.kind(), std::path::Prefix::Disk(_)));
    if !prefix_ok || !matches!(comps.next(), Some(Component::RootDir)) {
        return Err(bad(format!("not an absolute local path: {p}")));
    }
    if comps.clone().any(|c| !matches!(c, Component::Normal(_))) || comps.any(|c| c.as_os_str().to_string_lossy().contains(':')) {
        return Err(bad(format!("not a plain path: {p}")));
    }
    Ok(path)
}

pub fn handle(method: &str, params: &Value, blob: Option<Vec<u8>>) -> Reply {
    match method {
        "sys.info" => Ok((info(), None)),
        "sys.exec" => exec(params),
        "sys.read" => {
            // Whole files up to 16 MiB, or a piece of a bigger one with "offset" (and "length", at most 16 MiB).
            use std::io::{Seek, SeekFrom};
            let path = checked_path(params["path"].as_str().ok_or_else(|| bad("path is required"))?)?;
            let mut f = crate::plainfile::open(&path).map_err(|e| failed(format!("{}: {e}", path.display())))?;
            let size = f.metadata().map_err(|e| failed(format!("{}: {e}", path.display())))?.len();
            let offset = params["offset"].as_u64();
            let length = match offset {
                None if size as usize > MAX_FILE => return Err(bad(format!("{} is over 16 MiB; read it in pieces with offset", path.display()))),
                None => size,
                Some(o) => params["length"].as_u64().unwrap_or(MAX_FILE as u64).min(MAX_FILE as u64).min(size.saturating_sub(o)),
            };
            f.seek(SeekFrom::Start(offset.unwrap_or(0))).map_err(|e| failed(format!("{}: {e}", path.display())))?;
            let mut bytes = Vec::with_capacity(length as usize);
            f.take(length).read_to_end(&mut bytes).map_err(|e| failed(format!("{}: {e}", path.display())))?;
            Ok((json!({ "bytes": bytes.len(), "size": size }), Some(bytes)))
        }
        "sys.write" => {
            // A whole file, or with "offset" a piece of one written in order (offset 0 starts it anew).
            use std::io::{Seek, SeekFrom, Write};
            let path = checked_path(params["path"].as_str().ok_or_else(|| bad("path is required"))?)?;
            let bytes = blob.ok_or_else(|| bad("the file comes as the request's blob"))?;
            let offset = params["offset"].as_u64().unwrap_or(0);
            crate::plainfile::create(&path, offset == 0)
                .and_then(|mut f| f.seek(SeekFrom::Start(offset)).and_then(|_| f.write_all(&bytes)))
                .map_err(|e| failed(format!("{}: {e}", path.display())))?;
            Ok((json!({ "bytes": bytes.len() }), None))
        }
        "sys.power" => {
            let flag = match params["action"].as_str() {
                Some("shutdown") => "/s",
                Some("restart") => "/r",
                _ => return Err(bad("action is shutdown or restart")),
            };
            // A couple of seconds so the reply reaches the host before the connection goes down.
            crate::win::start(Command::new(system32("shutdown.exe")).args([flag, "/t", "2", "/f"]).stdout(Stdio::null()).stderr(Stdio::null()))
                .map_err(|e| failed(format!("shutdown: {e}")))?;
            Ok((json!({ "action": params["action"] }), None))
        }
        "sys.net" => crate::net::configure(params).map(|v| (v, None)).map_err(failed),
        "sys.kvp" => kvp(params),
        "sys.password" => crate::password::change(params),
        _ => Err(bad("unknown method")),
    }
}

/// Hyper-V's data exchange without Hyper-V: the guest's items (HKLM\...\Virtual Machine\Guest, where guest programs
/// publish) are read, and the host's items (HKLM\...\Virtual Machine\External, writable only by SYSTEM and
/// administrators) are written, as the KVP service does on Hyper-V machines.
const KVP_GUEST: &str = r"SOFTWARE\Microsoft\Virtual Machine\Guest";
const KVP_HOST: &str = r"SOFTWARE\Microsoft\Virtual Machine\External";
const KVP_MAX: usize = 2048;

fn kvp(params: &Value) -> Reply {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::*;
    let key = params["key"].as_str().filter(|k| !k.is_empty() && k.len() <= 64 && k.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)))
        .ok_or_else(|| bad("key is 1-64 letters, digits, dot, dash or underscore"))?;
    match params["op"].as_str() {
        Some("get") => {
            let value = crate::util::reg_read(KVP_GUEST, key, RRF_RT_REG_SZ, KVP_MAX + 1).map(|(_, text)| crate::util::wstr(&text));
            Ok((json!({ "value": value }), None))
        }
        Some("set") => {
            let value = params["value"].as_str().filter(|v| v.len() <= KVP_MAX).ok_or_else(|| bad("value is text of at most 2048 characters"))?;
            let (sub, name, data) = (crate::util::wide(KVP_HOST), crate::util::wide(key), crate::util::wide(value));
            // SAFETY: NUL-terminated names, and the text with its size in bytes, its NUL included.
            let r = unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, PCWSTR(sub.as_ptr()), PCWSTR(name.as_ptr()), REG_SZ.0, Some(data.as_ptr().cast()), (data.len() * 2) as u32) };
            r.ok().map_err(|e| failed(format!("set {key}: {e}")))?;
            Ok((json!({ "set": key }), None))
        }
        Some("remove") => {
            let _ = crate::util::reg_delete(KVP_HOST, key);
            Ok((json!({ "removed": key }), None))
        }
        _ => Err(bad("op is get, set or remove")),
    }
}

fn system32(exe: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join(exe)
}

/// A child's output, at most OUTPUT_CAP bytes of it: the start and, past the cap, the last OUTPUT_TAIL bytes, where a
/// script puts its answer.
#[derive(Default)]
struct Capped {
    head: Vec<u8>,
    tail: Vec<u8>,
    dropped: bool,
}

impl Capped {
    fn push(&mut self, bytes: &[u8]) {
        let take = bytes.len().min(OUTPUT_CAP - OUTPUT_TAIL - self.head.len());
        self.head.extend_from_slice(&bytes[..take]);
        self.tail.extend_from_slice(&bytes[take..]);
        if self.tail.len() > 2 * OUTPUT_TAIL {
            self.keep_tail();
        }
    }

    fn keep_tail(&mut self) {
        if self.tail.len() > OUTPUT_TAIL {
            self.tail.drain(..self.tail.len() - OUTPUT_TAIL);
            self.dropped = true;
        }
    }

    fn take(&mut self) -> Vec<u8> {
        self.keep_tail();
        let mut all = std::mem::take(&mut self.head);
        if self.dropped {
            all.extend_from_slice(b"\n[...]\n");
        }
        all.append(&mut self.tail);
        all
    }
}

/// A child's output read as it comes (a full pipe would block it), by a thread that ends when nobody can write any more.
struct Output {
    kept: Arc<Mutex<Capped>>,
    reader: JoinHandle<()>,
}

impl Output {
    fn of(pipe: Option<impl Read + Send + 'static>) -> Output {
        let kept = Arc::new(Mutex::new(Capped::default()));
        let into = kept.clone();
        let reader = std::thread::spawn(move || {
            let Some(mut pipe) = pipe else { return };
            let mut buf = vec![0u8; 64 << 10];
            while let Ok(n @ 1..) = pipe.read(&mut buf) {
                into.lock().unwrap().push(&buf[..n]);
            }
        });
        Output { kept, reader }
    }

    /// All of it, or what came until `deadline`: a program the child left running can hold the pipe open for ever.
    fn until(self, deadline: Instant) -> String {
        while !self.reader.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        String::from_utf8_lossy(&self.kept.lock().unwrap().take()).into_owned()
    }
}

fn exec(params: &Value) -> Reply {
    let file = params["file"].as_str().ok_or_else(|| bad("file is required"))?;
    let file = if Path::new(file).is_absolute() { checked_path(file)? } else { system32(file) };
    let args: Vec<String> = match &params["args"] {
        Value::Null => Vec::new(),
        Value::Array(a) => a.iter().map(|x| x.as_str().map(String::from).ok_or_else(|| bad("args must be strings"))).collect::<Result<_, _>>()?,
        _ => return Err(bad("args must be a list")),
    };
    let timeout = Duration::from_millis(params["timeoutMs"].as_u64().unwrap_or(60_000).clamp(100, 600_000));
    let mut cmd = Command::new(&file);
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(cwd) = params["cwd"].as_str() {
        cmd.current_dir(checked_path(cwd)?);
    }
    let start = Instant::now();
    let mut tree = crate::win::start_tree(&mut cmd).map_err(|e| failed(format!("{}: {e}", file.display())))?;
    let (out, err) = (Output::of(tree.child.stdout.take()), Output::of(tree.child.stderr.take()));
    let status = loop {
        if let Some(s) = tree.child.try_wait().map_err(|e| failed(e.to_string()))? {
            break Some(s);
        }
        if start.elapsed() >= timeout {
            tree.end();
            let _ = tree.child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let ms = start.elapsed().as_millis() as u64;
    // What it left running gets the rest of the time to print, and always a moment for what is already in the pipes.
    let deadline = (start + timeout).max(Instant::now() + Duration::from_secs(1));
    Ok((json!({
        "exitCode": status.and_then(|s| s.code()),
        "timedOut": status.is_none(),
        "ms": ms,
        "stdout": out.until(deadline),
        "stderr": err.until(deadline),
    }), None))
}

fn ipv4() -> Vec<String> {
    use windows::Win32::NetworkManagement::IpHelper::*;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
    let mut out = Vec::new();
    let mut size = 16 * 1024u32;
    for _ in 0..3 {
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let first: *mut IP_ADAPTER_ADDRESSES_LH = buf.as_mut_ptr().cast();
        // SAFETY: the buffer holds at least `size` bytes, aligned for the structures Windows writes in it.
        let code = unsafe { GetAdaptersAddresses(AF_INET.0 as u32, GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER, None, Some(first), &mut size) };
        if code == 111 {
            continue;
        }
        if code != 0 {
            return out;
        }
        // SAFETY: a successful call leaves a list in the buffer (its first item at the start, and the rest, their
        // addresses and names reached by pointers into it that are null at the end), alive while `buf` is.
        let mut adapter = unsafe { first.as_ref() };
        while let Some(a) = adapter {
            // SAFETY: the same list; the name is NUL-terminated.
            let (next, name, mut address) = unsafe { (a.Next.as_ref(), crate::win::text_of(a.FriendlyName), a.FirstUnicastAddress.as_ref()) };
            adapter = next;
            // The relay's adapter (net.rs) only exists inside the guest: the host can't reach its address.
            if name.is_some_and(|n| n == crate::net::TUN_NAME) {
                continue;
            }
            while let Some(u) = address {
                // SAFETY: the same list; asked for AF_INET only, every address in it is a SOCKADDR_IN.
                let (next, sa) = unsafe { (u.Next.as_ref(), u.Address.lpSockaddr.cast::<SOCKADDR_IN>().as_ref()) };
                address = next;
                if let Some(sa) = sa.filter(|sa| sa.sin_family == AF_INET) {
                    // SAFETY: every member of the union is the same four bytes.
                    let ip = Ipv4Addr::from(u32::from_be(unsafe { sa.sin_addr.S_un.S_addr }));
                    if !ip.is_loopback() && !ip.is_link_local() {
                        out.push(ip.to_string());
                    }
                }
            }
        }
        return out;
    }
    out
}

/// The user signed in on a session (None when nobody is).
fn session_user(session: u32) -> Option<String> {
    use windows::Win32::System::RemoteDesktop::WTSUserName;
    let (name, _) = crate::win::session_information(session, WTSUserName)?;
    // SAFETY: WTSUserName answers a NUL-terminated text, alive while `name` is.
    unsafe { crate::win::text_of(windows::core::PWSTR(name.as_ptr().cast_mut().cast())) }.filter(|n| !n.is_empty())
}

fn info() -> Value {
    json!({
        "version": crate::util::VERSION,
        "uptimeSec": crate::win::uptime_ms() / 1000,
        "session": crate::session::active_session(),
        "user": crate::session::active_session().and_then(session_user),
        "ipv4": ipv4(),
        "setupDone": Path::new(r"C:\GpuVM\setup.done.json").is_file(),
        "setupDoneJson": std::fs::read_to_string(r"C:\GpuVM\setup.done.json").ok().and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_must_be_absolute_and_plain() {
        assert!(checked_path(r"C:\GpuVM\setup.ps1").is_ok());
        for bad in [r"setup.ps1", r"\GpuVM\x", r"C:GpuVM\x", r"C:\GpuVM\..\Windows\x", r"\\server\share\x", r"\\?\C:\x", r"C:\x.txt:ads", r"\\.\pipe\x"] {
            assert!(checked_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn exec_runs_and_captures_output() {
        let (r, _) = handle("sys.exec", &json!({ "file": "cmd.exe", "args": ["/c", "echo", "hello"] }), None).unwrap();
        assert_eq!(r["exitCode"], json!(0));
        assert!(r["stdout"].as_str().unwrap().contains("hello"));
        let (r, _) = handle("sys.exec", &json!({ "file": "cmd.exe", "args": ["/c", "ping", "-n", "5", "127.0.0.1"], "timeoutMs": 300 }), None).unwrap();
        assert_eq!(r["timedOut"], json!(true));
        assert!(handle("sys.exec", &json!({ "file": "cmd.exe", "args": [1] }), None).is_err());
    }

    #[test]
    fn a_timeout_ends_what_the_program_started_too() {
        // the child writes the file after the timeout, if it is still there to do it
        let late = std::env::temp_dir().join(format!("gpuvm-sys-late-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&late);
        let inner = format!("ping -n 3 127.0.0.1 >nul & echo late> {}", late.display());
        let (r, _) = handle("sys.exec", &json!({ "file": "cmd.exe", "args": ["/c", "cmd.exe", "/c", inner], "timeoutMs": 500 }), None).unwrap();
        assert_eq!(r["timedOut"], json!(true));
        std::thread::sleep(Duration::from_secs(4));
        assert!(!late.exists(), "what it started went on after the timeout");
    }

    #[test]
    fn what_a_program_leaves_running_does_not_hold_the_answer() {
        let t0 = Instant::now();
        let ping = ["/c", "start", "/b", "ping", "-n", "9", "127.0.0.1"];
        let (r, _) = handle("sys.exec", &json!({ "file": "cmd.exe", "args": ping, "timeoutMs": 1500 }), None).unwrap();
        assert_eq!((r["timedOut"].clone(), r["exitCode"].clone()), (json!(false), json!(0)));
        assert!(r["stdout"].as_str().unwrap().contains("127.0.0.1"), "what it printed until then comes back");
        assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
    }

    fn capped(bytes: &[u8]) -> Vec<u8> {
        let mut c = Capped::default();
        bytes.chunks(64 << 10).for_each(|b| c.push(b));
        c.take()
    }

    #[test]
    fn long_output_keeps_its_start_and_its_end() {
        assert_eq!(capped(&b"short"[..]), b"short");
        let exact = vec![b'a'; OUTPUT_CAP];
        assert_eq!(capped(&exact[..]), exact);
        let mut long = vec![b'h'; OUTPUT_CAP - OUTPUT_TAIL];
        long.extend(std::iter::repeat_n(b'm', 3 << 20));
        long.extend(std::iter::repeat_n(b't', OUTPUT_TAIL - 6));
        long.extend_from_slice(b"\n@@end");
        let kept = capped(&long[..]);
        assert_eq!(kept.len(), OUTPUT_CAP + 7);
        assert!(kept.starts_with(&vec![b'h'; OUTPUT_CAP - OUTPUT_TAIL]) && kept.ends_with(b"\n@@end") && !kept.contains(&b'm'));
    }

    #[test]
    fn a_child_that_prints_more_than_the_cap_finishes_and_its_last_line_comes_back() {
        let script = "[Console]::Out.Write('x' * 3MB); [Console]::Out.Write(\"`n@@end\")";
        let (r, _) = handle("sys.exec", &json!({ "file": r"WindowsPowerShell\v1.0\powershell.exe", "args": ["-NoProfile", "-Command", script], "timeoutMs": 60_000 }), None).unwrap();
        assert_eq!((r["timedOut"].clone(), r["exitCode"].clone()), (json!(false), json!(0)));
        assert!(r["stdout"].as_str().unwrap().ends_with("\n@@end"));
    }

    #[test]
    fn pieces_write_and_read_back() {
        let p = std::env::temp_dir().join(format!("gpuvm-sys-pieces-{}.bin", std::process::id()));
        let p = p.to_string_lossy().to_string();
        handle("sys.write", &json!({ "path": p, "offset": 0 }), Some(b"abc".to_vec())).unwrap();
        handle("sys.write", &json!({ "path": p, "offset": 3 }), Some(b"def".to_vec())).unwrap();
        let (v, b) = handle("sys.read", &json!({ "path": p, "offset": 2, "length": 3 }), None).unwrap();
        assert_eq!((b.unwrap(), v["size"].as_u64()), (b"cde".to_vec(), Some(6)));
        handle("sys.write", &json!({ "path": p, "offset": 0 }), Some(b"x".to_vec())).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"x".to_vec(), "offset 0 starts the file anew");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn write_then_read_round_trips() {
        let dir = std::env::temp_dir().join(format!("gpuvm-sys-{}", std::process::id()));
        let p = dir.join(r"a\b.bin");
        let p = p.to_string_lossy().into_owned();
        handle("sys.write", &json!({ "path": p }), Some(b"abc".to_vec())).unwrap();
        let (_, blob) = handle("sys.read", &json!({ "path": p }), None).unwrap();
        assert_eq!(blob.unwrap(), b"abc");
        assert!(handle("sys.write", &json!({ "path": p }), None).is_err(), "no blob");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn info_reports_the_basics() {
        let r = info();
        assert!(r["uptimeSec"].as_u64().is_some());
        assert!(r["ipv4"].is_array());
    }
}

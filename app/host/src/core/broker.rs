// The service's agent broker, through its administrative pipe: machine agents (sys.*) answer only there.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::sync::Mutex;

use serde_json::{json, Value};

static PIPE: Mutex<Option<BufReader<File>>> = Mutex::new(None);

fn connect() -> Result<BufReader<File>, String> {
    for _ in 0..30 {
        if let Ok(f) = OpenOptions::new().read(true).write(true).open(crate::agent_pipe::PIPE) {
            return Ok(BufReader::new(f));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err("The GpuVM service isn't running (or this PowerShell isn't elevated): start GpuVM and try again.".into())
}

pub fn call(cmd: &str, args: Value) -> Result<Vec<Value>, String> {
    // A call running on another thread (a background check in the machine) keeps the shared connection: this one
    // gets its own for the time it takes.
    let mut guard = match PIPE.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return exchange(&mut Some(connect()?), cmd, args),
    };
    if guard.is_none() {
        *guard = Some(connect()?);
    }
    exchange(&mut guard, cmd, args)
}

fn exchange(slot: &mut Option<BufReader<File>>, cmd: &str, args: Value) -> Result<Vec<Value>, String> {
    let guard = slot;
    let pipe = guard.as_mut().unwrap();
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = format!("w{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let request = json!({ "id": id, "cmd": cmd, "args": args });
    let mut line = String::new();
    let sent = writeln!(pipe.get_mut(), "{request}").and_then(|_| pipe.get_mut().flush()).is_ok();
    if !sent || pipe.read_line(&mut line).unwrap_or(0) == 0 {
        *guard = None;
        return Err("The GpuVM service closed the connection.".into());
    }
    let reply: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if reply["ok"] != json!(true) {
        return Err(reply["error"].as_str().unwrap_or("The GpuVM service refused the request.").to_string());
    }
    Ok(reply["data"].as_array().cloned().unwrap_or_default())
}

// A machine's agent: the method's result, or the agent's error.
pub fn agent(name: &str, method: &str, params: Value, timeout_sec: u64) -> Result<Value, String> {
    agent_blob(name, method, params, None, timeout_sec).map(|(result, _)| result)
}

// The same with bytes both ways (at most 16 MiB each): the agent's blob comes back saved, read here and deleted.
pub fn agent_blob(name: &str, method: &str, params: Value, blob: Option<&[u8]>, timeout_sec: u64) -> Result<(Value, Option<Vec<u8>>), String> {
    let mut args = json!({ "Name": name, "Method": method, "Params": params, "TimeoutSec": timeout_sec });
    if let Some(b) = blob {
        args["Blob"] = json!(crate::wire::base64(b));
    }
    let replies = call("Invoke-GpuVMAgent", args)?;
    let reply = replies.into_iter().next().ok_or_else(|| format!("No answer from the agent on '{name}'."))?;
    if reply["ok"] != json!(true) {
        return Err(reply["error"]["message"].as_str().unwrap_or("The agent failed.").to_string());
    }
    let bytes = if let Some(b64) = reply["blob"].as_str() {
        Some(crate::wire::unbase64(b64).ok_or("The agent's answer isn't valid.")?)
    } else if let Some(saved) = reply["blobPath"].as_str() {
        let bytes = std::fs::read(saved).map_err(|e| format!("{saved}: {e}"))?;
        let _ = std::fs::remove_file(saved);
        Some(bytes)
    } else {
        None
    };
    Ok((reply["result"].clone(), bytes))
}

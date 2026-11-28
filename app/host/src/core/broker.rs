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
    let mut guard = PIPE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Some(connect()?);
    }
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
    let replies = call("Invoke-GpuVMAgent", json!({ "Name": name, "Method": method, "Params": params, "TimeoutSec": timeout_sec }))?;
    let reply = replies.into_iter().next().ok_or_else(|| format!("No answer from the agent on '{name}'."))?;
    if reply["ok"] != json!(true) {
        return Err(reply["error"]["message"].as_str().unwrap_or("The agent failed.").to_string());
    }
    Ok(reply["result"].clone())
}

// The per-session process the service starts with the user's elevated token. It speaks bridge.ps1's protocol: one
// JSON request per line ({"id","cmd","args"}), one JSON event per line (progress, warning, result). Commands ported
// to Rust run here; the rest go to bridge.ps1, started the first time one is needed.

use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Map, Value};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub type Args = Map<String, Value>;
pub type Native = fn(&Args, &mut Ctx) -> Result<Vec<Value>, String>;

// A ported command returns this when the request needs work only bridge.ps1 does yet: it goes there unchanged.
pub const PASS: &str = "\u{0}pass";

pub struct Ctx<'a> {
    id: &'a Value,
    out: &'a mut dyn Write,
}

impl<'a> Ctx<'a> {
    #[cfg(test)]
    pub fn for_test(id: &'a Value, out: &'a mut dyn Write) -> Self {
        Ctx { id, out }
    }
    pub fn progress(&mut self, message: &str) {
        emit(self.out, &json!({ "id": self.id, "type": "progress", "message": message }));
    }
    pub fn warning(&mut self, message: &str) {
        emit(self.out, &json!({ "id": self.id, "type": "warning", "message": message }));
    }
}

// The same refusal bridge.ps1 gives for a parameter the command doesn't have.
pub fn only(args: &Args, allowed: &[&str]) -> Result<(), String> {
    match args.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(format!("Argument not allowed: {k}")),
        None => Ok(()),
    }
}

// The refusal PowerShell's ValidatePattern gives.
pub fn pattern_error(param: &str, value: &str, pattern: &str) -> String {
    format!("Cannot validate argument on parameter '{param}'. The argument \"{value}\" does not match the \"{pattern}\" pattern. Supply an argument that matches \"{pattern}\" and try the command again.")
}

pub trait Fallback {
    fn call(&mut self, line: &str, id: &Value, out: &mut dyn Write) -> Result<(), String>;
}

fn emit(out: &mut dyn Write, event: &Value) {
    let _ = writeln!(out, "{event}").and_then(|_| out.flush());
}

fn result(out: &mut dyn Write, id: &Value, outcome: Result<Vec<Value>, String>) {
    let event = match outcome {
        Ok(data) => json!({ "id": id, "type": "result", "ok": true, "data": data }),
        Err(error) => json!({ "id": id, "type": "result", "ok": false, "error": error }),
    };
    emit(out, &event);
}

pub fn serve(input: impl BufRead, out: &mut dyn Write, lookup: fn(&str) -> Option<Native>, fallback: &mut dyn Fallback) {
    let mut forwarded = std::collections::HashSet::new();
    let empty = Map::new();
    for line in input.lines() {
        let Ok(line) = line else { return };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            result(out, &Value::Null, Err("Invalid request.".into()));
            continue;
        };
        let id = request["id"].clone();
        let Some(cmd) = request["cmd"].as_str() else {
            result(out, &id, Err("Invalid request.".into()));
            continue;
        };
        let args = match &request["args"] {
            Value::Object(m) => Some(m),
            Value::Null => Some(&empty),
            _ => None,
        };
        let outcome = match (lookup(cmd), args) {
            (None, _) => Err(PASS.to_string()),
            (Some(_), None) => Err("Invalid request.".into()),
            (Some(native), Some(args)) => catch_unwind(AssertUnwindSafe(|| native(args, &mut Ctx { id: &id, out: &mut *out })))
                .unwrap_or_else(|_| Err(format!("{cmd} failed unexpectedly."))),
        };
        match outcome {
            Err(e) if e == PASS => {
                if forwarded.insert(cmd.to_string()) {
                    crate::server::log(&format!("worker: {cmd} runs in PowerShell"));
                }
                if let Err(e) = fallback.call(&line, &id, out) {
                    result(out, &id, Err(e));
                }
            }
            Err(e) => {
                crate::server::log(&format!("worker: {cmd}: {e}"));
                result(out, &id, Err(e));
            }
            ok => result(out, &id, ok),
        }
    }
}

struct Bridge {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

#[derive(Default)]
pub struct PwshBridge(Option<Bridge>);

impl PwshBridge {
    fn start() -> Result<Bridge, String> {
        let dir = crate::server::install_dir();
        let pwsh = dir.join("pwsh").join("pwsh.exe");
        let code = dir.join("gpuvm");
        let script = code.join("src").join("bridge.ps1");
        if !pwsh.exists() || !script.exists() {
            return Err("Some GpuVM files are missing. Install it again.".into());
        }
        let mut child = Command::new(&pwsh)
            .args(["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .current_dir(&code)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Couldn't start PowerShell: {e}"))?;
        let stdin = child.stdin.take().ok_or("PowerShell has no input.")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("PowerShell has no output.")?);
        Ok(Bridge { child, stdin, stdout })
    }
}

impl Fallback for PwshBridge {
    fn call(&mut self, line: &str, id: &Value, out: &mut dyn Write) -> Result<(), String> {
        if self.0.is_none() {
            self.0 = Some(Self::start()?);
        }
        let b = self.0.as_mut().unwrap();
        if writeln!(b.stdin, "{line}").and_then(|_| b.stdin.flush()).is_err() {
            self.0 = None;
            return Err("PowerShell stopped responding.".into());
        }
        let mut event = String::new();
        loop {
            event.clear();
            if b.stdout.read_line(&mut event).unwrap_or(0) == 0 {
                self.0 = None;
                return Err("PowerShell stopped responding.".into());
            }
            let _ = out.write_all(event.as_bytes()).and_then(|_| out.flush());
            let parsed = serde_json::from_str::<Value>(&event).unwrap_or(Value::Null);
            if parsed["type"] == "result" && parsed["id"] == *id {
                return Ok(());
            }
        }
    }
}

pub fn main() -> Result<(), String> {
    let stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    serve(stdin, &mut stdout, crate::commands::find, &mut PwshBridge::default());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo(Vec<String>);
    impl Fallback for Echo {
        fn call(&mut self, line: &str, id: &Value, out: &mut dyn Write) -> Result<(), String> {
            self.0.push(line.to_string());
            emit(out, &json!({ "id": id, "type": "progress", "message": "from pwsh" }));
            emit(out, &json!({ "id": id, "type": "result", "ok": true, "data": ["pwsh"] }));
            Ok(())
        }
    }

    fn hello(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
        only(args, &["Name"])?;
        ctx.progress("saying hello");
        Ok(vec![json!({ "hello": args.get("Name").cloned().unwrap_or(Value::Null) })])
    }
    fn boom(_: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
        panic!("boom")
    }
    fn lookup(cmd: &str) -> Option<Native> {
        match cmd {
            "Get-Hello" => Some(hello),
            "Get-Boom" => Some(boom),
            "Get-Pass" => Some(|_, _| Err(PASS.to_string())),
            _ => None,
        }
    }

    fn run(input: &str) -> (Vec<Value>, Vec<String>) {
        let mut out = Vec::new();
        let mut fallback = Echo(Vec::new());
        serve(input.as_bytes(), &mut out, lookup, &mut fallback);
        let events = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        (events, fallback.0)
    }

    #[test]
    fn native_commands_answer_like_the_bridge() {
        let (events, forwarded) = run("{\"id\":1,\"cmd\":\"Get-Hello\",\"args\":{\"Name\":\"vm\"}}\n");
        assert!(forwarded.is_empty());
        assert_eq!(events[0], json!({ "id": 1, "type": "progress", "message": "saying hello" }));
        assert_eq!(events[1], json!({ "id": 1, "type": "result", "ok": true, "data": [{ "hello": "vm" }] }));
    }

    #[test]
    fn other_commands_go_to_powershell_unchanged() {
        let line = "{\"id\":2,\"cmd\":\"New-GpuVM\",\"args\":{\"Name\":\"x\"}}";
        let (events, forwarded) = run(&format!("{line}\n"));
        assert_eq!(forwarded, vec![line.to_string()]);
        assert_eq!(events[1]["data"], json!(["pwsh"]));
    }

    #[test]
    fn a_native_command_can_hand_the_request_to_powershell() {
        let line = "{\"id\":6,\"cmd\":\"Get-Pass\",\"args\":{}}";
        let (events, forwarded) = run(&format!("{line}\n"));
        assert_eq!(forwarded, vec![line.to_string()]);
        assert_eq!(events[1]["data"], json!(["pwsh"]));
    }

    #[test]
    fn bad_requests_and_panics_become_errors() {
        let (events, _) = run("nope\n{\"id\":3,\"cmd\":\"Get-Hello\",\"args\":{\"Path\":\"x\"}}\n{\"id\":4,\"cmd\":\"Get-Boom\"}\n{\"id\":5}\n");
        assert_eq!(events[0], json!({ "id": null, "type": "result", "ok": false, "error": "Invalid request." }));
        assert_eq!(events[1]["error"], "Argument not allowed: Path");
        assert_eq!(events[2]["error"], "Get-Boom failed unexpectedly.");
        assert_eq!(events[3], json!({ "id": 5, "type": "result", "ok": false, "error": "Invalid request." }));
    }
}

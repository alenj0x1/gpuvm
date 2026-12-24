// The per-session process the service starts with the user's elevated token: one JSON request per line
// ({"id","cmd","args"}), one JSON event per line (progress, warning, result). Only the commands in the table run.

use std::io::{BufRead, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};

use serde_json::{json, Map, Value};

pub type Args = Map<String, Value>;
pub type Native = fn(&Args, &mut Ctx) -> Result<Vec<Value>, String>;

pub struct Ctx<'a> {
    id: &'a Value,
    out: &'a mut dyn Write,
}

impl<'a> Ctx<'a> {
    pub fn new(id: &'a Value, out: &'a mut dyn Write) -> Self {
        Ctx { id, out }
    }
    pub fn progress(&mut self, message: &str) {
        emit(self.out, &json!({ "id": self.id, "type": "progress", "message": message }));
    }
    pub fn warning(&mut self, message: &str) {
        emit(self.out, &json!({ "id": self.id, "type": "warning", "message": message }));
    }
}

pub fn only(args: &Args, allowed: &[&str]) -> Result<(), String> {
    match args.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(format!("Argument not allowed: {k}")),
        None => Ok(()),
    }
}

// Parameters typed as numbers: a number sent as text (as a terminal sends every value) reads as the number,
// as PowerShell's typed parameters did. Names and other text stay text.
const NUMERIC: &[&str] = &[
    "After", "ApprovalTimeoutSec", "BitrateKbps", "Files", "Fps", "Height", "Hz", "Limit", "MaxMinutes", "MaxSteps",
    "MemoryGB", "PromptId", "SizeBytes", "SizeGB", "TimeoutMs", "TimeoutSec", "Width",
];

pub fn typed_args(cmd: &str, args: &mut Value) {
    let Value::Object(map) = args else { return };
    for (key, value) in map.iter_mut() {
        let numeric = NUMERIC.contains(&key.as_str()) || (cmd == "Get-GpuVMAgentCapture" && key == "Action");
        let Some(text) = value.as_str().map(str::trim).filter(|_| numeric) else { continue };
        if let Ok(n) = text.parse::<i64>() {
            *value = json!(n);
        } else if let Some(n) = text.parse::<f64>().ok().filter(|f| f.is_finite()).and_then(serde_json::Number::from_f64) {
            *value = Value::Number(n);
        }
    }
}

pub fn pattern_error(param: &str, value: &str, pattern: &str) -> String {
    format!("Cannot validate argument on parameter '{param}'. The argument \"{value}\" does not match the \"{pattern}\" pattern. Supply an argument that matches \"{pattern}\" and try the command again.")
}

fn emit(out: &mut dyn Write, event: &Value) {
    let _ = writeln!(out, "{event}").and_then(|_| out.flush());
}

/// Commands whose request or answer carries a Windows password: their lines are zeroed once used.
pub const SECRET_COMMANDS: &[&str] = &["Get-GpuVMGuestPassword", "Set-GpuVMGuestCredential", "New-GpuVM", "Import-GpuVM"];

fn result(out: &mut dyn Write, id: &Value, outcome: Result<Vec<Value>, String>) {
    let event = match outcome {
        Ok(data) => json!({ "id": id, "type": "result", "ok": true, "data": data }),
        Err(error) => failed(id, &error),
    };
    emit(out, &event);
}

fn failed(id: &Value, error: &str) -> Value {
    let mut event = json!({ "id": id, "type": "result", "ok": false, "error": error });
    if let Some(code) = crate::fault::code(error) {
        event["code"] = json!(code);
    }
    event
}

// The answer written from a buffer that is zeroed after it, and the answer itself zeroed.
fn secret_result(out: &mut dyn Write, id: &Value, outcome: Result<Vec<Value>, String>) {
    let mut event = match outcome {
        Ok(data) => json!({ "id": id, "type": "result", "ok": true, "data": data }),
        Err(error) => failed(id, &error),
    };
    let mut line = zeroize::Zeroizing::new(event.to_string());
    line.push('\n');
    let _ = out.write_all(line.as_bytes()).and_then(|_| out.flush());
    crate::core::secure::wipe_value(&mut event);
}

pub fn serve(input: impl BufRead, out: &mut dyn Write, lookup: fn(&str) -> Option<Native>) {
    let empty = Map::new();
    for line in input.lines() {
        let Ok(line) = line else { return };
        let mut line = zeroize::Zeroizing::new(line);
        if line.trim().is_empty() {
            continue;
        }
        let Ok(mut request) = serde_json::from_str::<Value>(&line) else {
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
            (None, _) => Err(format!("Command not allowed: {cmd}")),
            (Some(_), None) => Err("Invalid request.".into()),
            (Some(native), Some(args)) => catch_unwind(AssertUnwindSafe(|| native(args, &mut Ctx { id: &id, out: &mut *out })))
                .unwrap_or_else(|_| Err(format!("{cmd} failed unexpectedly."))),
        };
        // A failed creation has its own line, written by the service without the machine's name (creation.rs).
        if let Some(e) = outcome.as_ref().err().filter(|e| !gone_on_read(cmd, e) && cmd != "New-GpuVM") {
            crate::server::log(&failure(cmd, &request["args"], e));
        }
        if SECRET_COMMANDS.contains(&cmd) {
            secret_result(out, &id, outcome);
            crate::core::secure::wipe_value(&mut request);
            zeroize::Zeroize::zeroize(&mut *line);
        } else {
            result(out, &id, outcome);
        }
    }
}

// Says which machine by its id: its name stays out of the log, as a lock taken later hides it.
fn failure(cmd: &str, args: &Value, error: &str) -> String {
    let mut names = crate::lockgate::machines(cmd, args);
    let ids: Vec<String> = names.iter().filter_map(|n| crate::agent::id_of(n)).collect();
    let which = if ids.is_empty() { String::new() } else { format!(" (VM {})", ids.join(", ")) };
    names.extend(crate::lockgate::new_name(cmd, args));
    format!("worker: {cmd}{which}: {}", names.iter().fold(error.to_string(), |e, n| crate::creation::without(&e, n)))
}

// A read about a machine that was just deleted or renamed (the app's pages still asking for it), or an opening that
// stopped because the machine was turned off or deleted meanwhile, is the machine's state, not an error worth a line in
// the log (the app shows it where it was asked).
fn gone_on_read(cmd: &str, error: &str) -> bool {
    match crate::fault::code(error) {
        Some(crate::fault::NO_MACHINE) => cmd.starts_with("Get-") || cmd == "Connect-GpuVM",
        Some(crate::fault::MACHINE_CLOSED) => cmd == "Connect-GpuVM",
        _ => false,
    }
}

fn refused(_: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    Err("GpuVM's data folder isn't protected; restart the GpuVM service.".into())
}

pub fn main() -> Result<(), String> {
    let stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    let protected = crate::core::paths::data_root_is_protected();
    serve(stdin, &mut stdout, if protected { crate::commands::find } else { |_| Some(refused as Native) });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn password(_: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
        Ok(vec![json!({ "name": "w", "user": "gpuvm", "password": "kT7wQm3ZpX9v" })])
    }

    #[test]
    fn a_password_s_answer_goes_out_whole_as_one_line() {
        let mut out = Vec::new();
        let input = "{\"id\":1,\"cmd\":\"Get-GpuVMGuestPassword\",\"args\":{\"Name\":\"w\"}}\n";
        serve(input.as_bytes(), &mut out, |_| Some(password as Native));
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.lines().count(), 1);
        let v: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(v["data"][0]["password"], "kT7wQm3ZpX9v");
        assert!(SECRET_COMMANDS.contains(&"Get-GpuVMGuestPassword") && SECRET_COMMANDS.contains(&"Set-GpuVMGuestCredential"));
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
            _ => None,
        }
    }

    fn run(input: &str) -> Vec<Value> {
        let mut out = Vec::new();
        serve(input.as_bytes(), &mut out, lookup);
        String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn commands_answer_with_progress_then_result() {
        let events = run("{\"id\":1,\"cmd\":\"Get-Hello\",\"args\":{\"Name\":\"vm\"}}\n");
        assert_eq!(events[0], json!({ "id": 1, "type": "progress", "message": "saying hello" }));
        assert_eq!(events[1], json!({ "id": 1, "type": "result", "ok": true, "data": [{ "hello": "vm" }] }));
    }

    #[test]
    fn numbers_sent_as_text_read_as_numbers_only_where_a_number_is_expected() {
        let mut args = json!({ "ApprovalTimeoutSec": "60", "TimeoutSec": " 30 ", "Limit": "5", "SizeGB": "1.5", "Name": "007", "NewName": "12",
            "MaxSteps": "many", "Fps": 60, "Override": { "TimeoutSec": "9" }, "Action": "3" });
        typed_args("Set-GpuVMAgentSettings", &mut args);
        assert_eq!(args, json!({ "ApprovalTimeoutSec": 60, "TimeoutSec": 30, "Limit": 5, "SizeGB": 1.5, "Name": "007", "NewName": "12",
            "MaxSteps": "many", "Fps": 60, "Override": { "TimeoutSec": "9" }, "Action": "3" }));
        let mut capture = json!({ "Connection": "c1", "Action": "2" });
        typed_args("Get-GpuVMAgentCapture", &mut capture);
        assert_eq!(capture, json!({ "Connection": "c1", "Action": 2 }));
        let mut none = Value::Null;
        typed_args("Get-GpuVM", &mut none);
        assert_eq!(none, Value::Null);
    }

    #[test]
    fn a_failed_command_s_line_has_no_machine_name_and_a_creation_leaves_none_here() {
        fn fails(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
            Err(format!("The VM '{}' can't take '{}'.", args["Name"].as_str().unwrap(), args.get("NewName").and_then(Value::as_str).unwrap_or("that")))
        }
        let input = [("Rename-GpuVM", json!({ "Name": "taxes", "NewName": "diary" })), ("New-GpuVM", json!({ "Name": "taxes" }))]
            .map(|(cmd, args)| json!({ "id": 1, "cmd": cmd, "args": args }).to_string()).join("\n");
        let mut out = Vec::new();
        serve(input.as_bytes(), &mut out, |_| Some(fails as Native));
        assert!(String::from_utf8(out).unwrap().contains("The VM 'taxes' can't take 'diary'."), "the person still reads it");
        let lines = crate::server::LOGGED.lock().unwrap().clone();
        assert_eq!(lines, ["worker: Rename-GpuVM: The VM '…' can't take '…'."]);
    }

    #[test]
    fn only_reads_about_a_machine_that_is_gone_stay_out_of_the_log() {
        assert!(gone_on_read("Get-GpuVMRestorePoint", "GpuVM was unable to find a virtual machine with name \"vm\"."));
        assert!(gone_on_read("Get-GpuVMInstalledApp", "The VM 'x-update' wasn't created with GpuVM (gpuvm.json wasn't found)."));
        assert!(!gone_on_read("Remove-GpuVM", "GpuVM was unable to find a virtual machine with name \"vm\"."));
        assert!(!gone_on_read("Get-GpuVMDisk", "Access is denied. (os error 5)"));
        assert!(gone_on_read("Connect-GpuVM", "The VM 'vm' is off. Open it from GpuVM to turn it on."));
        assert!(gone_on_read("Connect-GpuVM", "The VM 'vm' no longer exists."));
        assert!(gone_on_read("Connect-GpuVM", "GpuVM was unable to find a virtual machine with name \"vm\"."));
        assert!(!gone_on_read("Connect-GpuVM", "The viewer didn't ask to pair in time."));
    }

    #[test]
    fn unknown_commands_are_refused() {
        let events = run("{\"id\":2,\"cmd\":\"Update-GpuVMComponent\",\"args\":{}}\n{\"id\":3,\"cmd\":\"get-hello\"}\n");
        assert_eq!(events[0], json!({ "id": 2, "type": "result", "ok": false, "error": "Command not allowed: Update-GpuVMComponent" }));
        assert_eq!(events[1]["error"], "Command not allowed: get-hello");
    }

    #[test]
    fn every_command_the_app_and_service_send_is_in_the_table() {
        fn sources(dir: &std::path::Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                let file = path.file_name().unwrap().to_string_lossy().to_string();
                if path.is_dir() {
                    sources(&path, out);
                } else if (file.ends_with(".rs") || file.ends_with(".ts") || file.ends_with(".tsx")) && !file.starts_with("mock") {
                    out.push(std::fs::read_to_string(&path).unwrap());
                }
            }
        }
        let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        sources(&app.join("src"), &mut files);
        sources(&app.join("src-tauri").join("src"), &mut files);
        assert!(files.len() > 20);
        let mut missing = Vec::new();
        for src in files.iter().flat_map(|f| f.lines()).filter(|l| !l.contains("assert")) {
            for (i, _) in src.match_indices("-GpuVM") {
                let start = src[..i].rfind(|c: char| !c.is_ascii_alphabetic()).map_or(0, |p| p + src[p..].chars().next().map_or(0, char::len_utf8));
                let end = i + 6 + src[i + 6..].find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(0);
                let name = &src[start..end];
                if start < i && src[..start].ends_with('"') && src[end..].starts_with('"') && crate::commands::find(name).is_none() && !crate::agent::is_command(name) && !crate::lock::is_command(name) {
                    missing.push(name.to_string());
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "sent but not run anywhere: {missing:?}");
    }

    #[test]
    fn no_child_program_inherits_the_worker_s_pipes() {
        fn check(dir: &std::path::Path, bad: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    check(&path, bad);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") || path.parent().is_some_and(|p| p.ends_with("bin")) {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text.split("#[cfg(test)]").next().unwrap_or_default();
                // Only win::program starts programs: it holds them back while a worker's pipes can be inherited.
                for (i, _) in code.match_indices("Command::new(").filter(|_| !path.ends_with("win/program.rs")) {
                    // From where it is made to the end of its block, or to the next one.
                    let rest = &code[i + 1..];
                    let near = &rest[..rest.find("\n}").unwrap_or(rest.len()).min(rest.find("Command::new(").unwrap_or(rest.len()))];
                    if !near.contains("program::") && !code[..i].lines().last().is_some_and(|l| l.contains("program::")) {
                        bad.push(format!("{}: {}", path.display(), rest.lines().next().unwrap_or_default()));
                    }
                }
                for (i, _) in code.match_indices("program::start(&mut ") {
                    let name = code[i + "program::start(&mut ".len()..].split(')').next().unwrap_or_default();
                    let made = code[..i].rfind(&format!("let mut {name} = ")).map_or("", |at| &code[at..i]);
                    if !(made.contains(".stdin(") && made.contains(".stdout(")) {
                        bad.push(format!("{}: {name} without its own stdin and stdout", path.display()));
                    }
                }
            }
        }
        let mut bad = Vec::new();
        check(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut bad);
        assert!(bad.is_empty(), "programs started without win::program, or with this process's stdin or stdout: {bad:#?}");
    }

    #[test]
    fn bad_requests_and_panics_become_errors() {
        let events = run("nope\n{\"id\":3,\"cmd\":\"Get-Hello\",\"args\":{\"Path\":\"x\"}}\n{\"id\":4,\"cmd\":\"Get-Boom\"}\n{\"id\":5}\n");
        assert_eq!(events[0], json!({ "id": null, "type": "result", "ok": false, "error": "Invalid request." }));
        assert_eq!(events[1]["error"], "Argument not allowed: Path");
        assert_eq!(events[2]["error"], "Get-Boom failed unexpectedly.");
        assert_eq!(events[3], json!({ "id": 5, "type": "result", "ok": false, "error": "Invalid request." }));
    }
}

// gpuvm.exe <command> [-Parameter value ...]: GpuVM from a terminal, through the GpuVM service like the app.

use serde_json::{json, Map, Value};
use std::io::Write;

struct Command {
    name: &'static str,
    cmd: &'static str,
    action: Option<&'static str>,
    help: &'static str,
}

const fn c(name: &'static str, cmd: &'static str, help: &'static str) -> Command {
    Command { name, cmd, action: None, help }
}

const fn power(name: &'static str, action: &'static str, help: &'static str) -> Command {
    Command { name, cmd: "Invoke-GpuVMPower", action: Some(action), help }
}

const COMMANDS: &[Command] = &[
    c("check", "Test-GpuVMHost", "Checks this PC can run GpuVM's machines [-Profile p] [-Override json]"),
    c("list", "Get-GpuVM", "Lists the machines, or one [-Name n]"),
    c("new", "New-GpuVM", "Creates a machine -Name n (-IsoPath iso | -Template t) [-Profile p] [-Start] [-Disposable]"),
    c("set", "Set-GpuVM", "Changes a machine's profile or settings -Name n [-Profile p] [-Override json]"),
    c("remove", "Remove-GpuVM", "Deletes a machine -Name n [-DeleteDisk]"),
    c("rename", "Rename-GpuVM", "Renames a machine -Name n -NewName m"),
    c("repair", "Repair-GpuVMState", "Rebuilds a machine's saved state -Name n"),
    c("sync-driver", "Sync-GpuVMDriver", "Copies the PC's graphics driver into a turned-off machine -Name n"),
    c("profiles", "Get-GpuVMProfile", "Lists the profiles"),
    c("templates", "Get-GpuVMTemplate", "Lists the templates"),
    power("start", "Start", "Turns a machine on -Name n"),
    power("shutdown", "Shutdown", "Shuts Windows down in a machine -Name n"),
    power("turn-off", "TurnOff", "Turns a machine off at once -Name n"),
    power("restart", "Restart", "Restarts a machine -Name n"),
];

pub fn is_command(arg: &str) -> bool {
    matches!(arg, "help" | "--help" | "-h" | "/?" | "call") || COMMANDS.iter().any(|c| c.name == arg)
}

fn value(text: &str) -> Result<Value, String> {
    match text {
        "true" | "$true" => Ok(json!(true)),
        "false" | "$false" => Ok(json!(false)),
        t if t.starts_with('{') || t.starts_with('[') => serde_json::from_str(t).map_err(|e| format!("Not valid JSON ({e}): {t}")),
        t => Ok(json!(t)),
    }
}

fn is_parameter(token: &str) -> bool {
    let name = token.strip_prefix('-').unwrap_or("");
    name.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && name.split(':').next().unwrap_or("").chars().all(|c| c.is_ascii_alphanumeric())
}

// -Name value, -Switch, -Name:value; a lone first value is the machine's name.
fn parse(tokens: &[String]) -> Result<Map<String, Value>, String> {
    let mut args = Map::new();
    let mut i = 0;
    while i < tokens.len() {
        let token = &tokens[i];
        if !is_parameter(token) {
            if i == 0 {
                args.insert("Name".into(), json!(token));
                i += 1;
                continue;
            }
            return Err(format!("Unexpected argument: {token}"));
        }
        let name = &token[1..];
        if let Some((key, text)) = name.split_once(':') {
            args.insert(key.into(), value(text)?);
        } else if let Some(next) = tokens.get(i + 1).filter(|t| !is_parameter(t)) {
            args.insert(name.into(), value(next)?);
            i += 1;
        } else {
            args.insert(name.into(), json!(true));
        }
        i += 1;
    }
    Ok(args)
}

fn usage() -> String {
    let mut text = String::from("Usage: gpuvm <command> [-Parameter value ...]\n\n");
    for c in COMMANDS {
        text.push_str(&format!("  {:<12} {}\n", c.name, c.help));
    }
    text.push_str(&format!("  {:<12} {}\n", "call", "Runs any command the app sends: call Get-GpuVMTemplate, call Set-GpuVMAgentSettings '{\"ApprovalTimeoutSec\":60}'"));
    text.push_str("\nValues: true/false for switches, JSON for -Override and -Credential. Add -Json for the raw answer.\n");
    text
}

fn table(rows: &Value) -> String {
    let rows = rows.as_array().cloned().unwrap_or_default();
    let cell = |r: &Value, k: &str| match &r[k] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    };
    let width = |k: &str| rows.iter().map(|r| cell(r, k).chars().count()).max().unwrap_or(0).max(k.len());
    let (ws, wn) = (width("Status"), width("Name"));
    let mut out = format!("{:<ws$}  {:<wn$}  Detail\n", "Status", "Name");
    for r in &rows {
        out.push_str(format!("{:<ws$}  {:<wn$}  {}", cell(r, "Status"), cell(r, "Name"), cell(r, "Detail")).trim_end());
        out.push('\n');
    }
    out
}

// A program built for Windows' graphical subsystem has no console of its own: it writes to the terminal that started it.
fn attach_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, GetConsoleWindow, ATTACH_PARENT_PROCESS};
    // SAFETY: plain calls without pointers.
    unsafe {
        if GetConsoleWindow().is_null() {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

fn call(conn: &mut crate::backend::Conn, request: &Value, err: &mut impl Write) -> Result<Value, String> {
    conn.call(request, |event| {
        let message = event["message"].as_str().unwrap_or_default();
        let _ = match event["type"].as_str() {
            Some("warning") => writeln!(err, "WARNING: {message}"),
            Some("progress") => writeln!(err, "{message}"),
            _ => Ok(()),
        };
    })
}

fn execute(cmd: &str, args: Map<String, Value>, err: &mut impl Write) -> Result<Value, String> {
    let mut conn = crate::backend::connect()?;
    let request = json!({ "id": "cli", "cmd": cmd, "args": args });
    let result = call(&mut conn, &request, err)?;
    let Some(code) = result["consent"].as_str().map(str::to_string) else { return crate::into_data(result) };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exit = crate::backend::run_elevated(&exe, &format!("--consent {code}"), "You canceled the administrator permission; nothing was deleted.")?;
    if exit != 0 {
        return Err("Couldn't confirm the administrator permission; nothing was deleted.".into());
    }
    let mut again = request.clone();
    again["consent"] = json!(code);
    crate::into_data(call(&mut conn, &again, err)?)
}

type Request = Option<(String, Map<String, Value>, bool)>;

fn named_request(name: &str, rest: &[String]) -> Result<Request, String> {
    let Some(command) = COMMANDS.iter().find(|c| c.name == name) else { return Ok(None) };
    let mut args = parse(rest)?;
    let raw = args.remove("Json").is_some();
    if let Some(action) = command.action {
        args.insert("Action".into(), json!(action));
    }
    Ok(Some((command.cmd.to_string(), args, command.name == "check" && !raw)))
}

// call <Command> [-Parameter value ...] or call <Command> '<JSON object>': any command the service runs, as the app sends it.
fn raw_request(rest: &[String]) -> Result<Request, String> {
    let Some(cmd) = rest.first() else { return Err("call needs a command, like Get-GpuVM.".into()) };
    let (verb, noun) = cmd.split_once('-').unwrap_or_default();
    if verb.is_empty() || !noun.starts_with("GpuVM") || !cmd.chars().all(|c| c.is_ascii_alphabetic() || c == '-') {
        return Err(format!("Not a GpuVM command: {cmd}"));
    }
    let args = match rest.get(1) {
        Some(json) if rest.len() == 2 && json.starts_with('{') => match value(json)? {
            Value::Object(map) => map,
            _ => return Err(format!("Not a JSON object: {json}")),
        },
        _ => parse(&rest[1..])?,
    };
    Ok(Some((cmd.clone(), args, false)))
}

pub fn run(argv: &[String]) -> i32 {
    attach_console();
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    let name = argv.first().map(String::as_str).unwrap_or("help");
    let request = if name == "call" { raw_request(&argv[1..]) } else { named_request(name, &argv[1..]) };
    let (cmd, args, table_view) = match request {
        Ok(Some(r)) => r,
        Ok(None) => {
            let _ = write!(out, "{}", usage());
            return 0;
        }
        Err(e) => {
            let _ = writeln!(err, "{e}\n\n{}", usage());
            return 2;
        }
    };
    match execute(&cmd, args, &mut err) {
        Ok(data) => {
            let text = if table_view { table(&data) } else { serde_json::to_string_pretty(&data).unwrap_or_default() + "\n" };
            let _ = write!(out, "{text}");
            0
        }
        Err(e) => {
            let _ = writeln!(err, "{e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(t: &[&str]) -> Vec<String> {
        t.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parameters_read_like_powershell_ones() {
        let args = parse(&tokens(&["-Name", "win11", "-Start", "-Profile:gaming", "-Override", r#"{"vm":{"memoryGB":8}}"#, "-DeleteDisk:false"])).unwrap();
        assert_eq!(Value::Object(args), json!({ "Name": "win11", "Start": true, "Profile": "gaming", "Override": { "vm": { "memoryGB": 8 } }, "DeleteDisk": false }));
    }

    #[test]
    fn a_lone_first_value_is_the_name() {
        assert_eq!(Value::Object(parse(&tokens(&["win11", "-Json"])).unwrap()), json!({ "Name": "win11", "Json": true }));
        assert!(parse(&tokens(&["-Name", "a", "b"])).is_err());
        assert!(parse(&tokens(&["-Override", "{nope"])).is_err());
    }

    #[test]
    fn every_command_is_one_the_service_runs() {
        assert!(is_command("list") && is_command("help") && !is_command("--view") && !is_command("--mcp"));
        for c in COMMANDS {
            assert!(c.cmd.contains("-GpuVM"), "{}", c.name);
        }
    }

    #[test]
    fn call_sends_any_gpuvm_command_with_flags_or_a_json_object() {
        let (cmd, args, table) = raw_request(&tokens(&["Set-GpuVMAgentSettings", r#"{"ApprovalTimeoutSec":60}"#])).unwrap().unwrap();
        assert_eq!((cmd.as_str(), Value::Object(args), table), ("Set-GpuVMAgentSettings", json!({ "ApprovalTimeoutSec": 60 }), false));
        let (_, args, _) = raw_request(&tokens(&["Remove-GpuVM", "-Name", "a", "-DeleteDisk"])).unwrap().unwrap();
        assert_eq!(Value::Object(args), json!({ "Name": "a", "DeleteDisk": true }));
        for bad in ["Get-Process", "Get-GpuVM;x", "GpuVM", "-GpuVM"] {
            assert!(raw_request(&tokens(&[bad])).is_err(), "{bad}");
        }
        assert!(raw_request(&[]).is_err());
        let (cmd, args, _) = named_request("turn-off", &tokens(&["win11"])).unwrap().unwrap();
        assert_eq!((cmd.as_str(), Value::Object(args)), ("Invoke-GpuVMPower", json!({ "Name": "win11", "Action": "TurnOff" })));
        assert!(named_request("nope", &[]).unwrap().is_none());
    }

    #[test]
    fn host_checks_print_as_a_table() {
        let text = table(&json!([{ "Status": "Ok", "Name": "Hyper-V", "Detail": "" }, { "Status": "Warn", "Name": "GPU", "Detail": "Integrated" }]));
        assert_eq!(text, "Status  Name     Detail\nOk      Hyper-V\nWarn    GPU      Integrated\n");
    }
}

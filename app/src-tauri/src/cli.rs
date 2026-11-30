// gpuvm.exe <command> [-Parameter value ...]: GpuVM from a terminal, through the GpuVM service like the app.

use serde_json::{json, Map, Value};
use std::io::{IsTerminal, Write};

struct Command {
    name: &'static str,
    cmd: &'static str,
    action: Option<&'static str>,
    positional: Option<&'static str>,
    help: &'static str,
}

const fn c(name: &'static str, cmd: &'static str, help: &'static str) -> Command {
    Command { name, cmd, action: None, positional: Some("Name"), help }
}

const fn bare(name: &'static str, cmd: &'static str, positional: Option<&'static str>, help: &'static str) -> Command {
    Command { name, cmd, action: None, positional, help }
}

const fn power(name: &'static str, action: &'static str, help: &'static str) -> Command {
    Command { name, cmd: "Invoke-GpuVMPower", action: Some(action), positional: Some("Name"), help }
}

const COMMANDS: &[Command] = &[
    bare("check", "Test-GpuVMHost", Some("Profile"), "Checks this PC can run GpuVM's machines [-Profile p] [-Override json]"),
    c("list", "Get-GpuVM", "Lists the machines, or one [-Name n]"),
    c("new", "New-GpuVM", "Creates a machine -Name n (-IsoPath iso | -Template t) [-Profile p] [-Start] [-Disposable]"),
    c("set", "Set-GpuVM", "Changes a machine's profile or settings -Name n [-Profile p] [-Override json]"),
    c("remove", "Remove-GpuVM", "Deletes a machine -Name n [-DeleteDisk]"),
    c("rename", "Rename-GpuVM", "Renames a machine -Name n -NewName m"),
    c("repair", "Repair-GpuVMState", "Rebuilds a machine's saved state -Name n"),
    c("sync-driver", "Sync-GpuVMDriver", "Copies the PC's graphics driver into a turned-off machine -Name n"),
    bare("profiles", "Get-GpuVMProfile", None, "Lists the profiles"),
    bare("templates", "Get-GpuVMTemplate", None, "Lists the templates"),
    power("start", "Start", "Turns a machine on -Name n"),
    power("shutdown", "Shutdown", "Shuts Windows down in a machine -Name n"),
    power("turn-off", "TurnOff", "Turns a machine off at once -Name n"),
    power("restart", "Restart", "Restarts a machine -Name n"),
];

fn is_help(arg: &str) -> bool {
    matches!(arg, "help" | "--help" | "-h" | "/?")
}

pub fn is_command(arg: &str) -> bool {
    is_help(arg) || arg == "call" || COMMANDS.iter().any(|c| c.name == arg)
}

fn value(text: &str) -> Result<Value, String> {
    match text {
        "true" | "$true" => Ok(json!(true)),
        "false" | "$false" => Ok(json!(false)),
        "null" | "$null" => Ok(Value::Null),
        t if t.starts_with('{') || t.starts_with('[') => serde_json::from_str(t).map_err(|e| format!("Not valid JSON ({e}): {t}")),
        t => Ok(json!(t)),
    }
}

fn is_parameter(token: &str) -> bool {
    let name = token.strip_prefix('-').unwrap_or("");
    name.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && name.split(':').next().unwrap_or("").chars().all(|c| c.is_ascii_alphanumeric())
}

// -Name value, -Switch, -Name:value; a lone first value goes to the command's positional parameter.
fn parse(tokens: &[String], positional: Option<&str>) -> Result<Map<String, Value>, String> {
    let mut args = Map::new();
    let mut i = 0;
    while i < tokens.len() {
        let token = &tokens[i];
        if !is_parameter(token) {
            if let Some(key) = positional.filter(|_| i == 0) {
                args.insert(key.into(), value(token)?);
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
    text.push_str(&format!("  {:<12} {}\n", "call", "Runs a command the app sends: call Get-GpuVMTemplate, call Set-GpuVMStreamingClient '{\"Name\":\"win11\",\"Fps\":60}'. Answers to agents and admin prompts, and agent settings, are only in the app"));
    text.push_str("\nA first value without a parameter is the machine's name (the profile for check).\nValues: true/false for switches, null for none, JSON for -Override and -Credential. Add -Json for the raw answer.\n");
    text
}

// Redirected, the reader decodes with its own code page (PowerShell uses the console's): the JSON stays ASCII.
fn json_text(data: &Value, terminal: bool) -> String {
    let text = serde_json::to_string_pretty(data).unwrap_or_default();
    if terminal {
        return text + "\n";
    }
    let mut out = String::with_capacity(text.len() + 1);
    for ch in text.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            let mut units = [0u16; 2];
            for unit in ch.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out + "\n"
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
    // The service pairs the viewer in the machine's sandbox, which only the person's side makes; a refusal (a locked
    // machine) comes from Connect itself.
    if cmd == "Connect-GpuVM" {
        if let Some(name) = args.get("Name").and_then(Value::as_str).filter(|n| !n.is_empty()) {
            if let Err(e) = crate::sandbox::sandbox_for(name) {
                let _ = writeln!(err, "The viewer's sandbox for '{name}' couldn't be prepared: {e}");
            }
        }
    }
    let request = json!({ "id": "cli", "cmd": cmd, "args": args });
    let result = call(&mut conn, &request, err)?;
    let Some(code) = result["consent"].as_str().map(str::to_string) else { return crate::into_data(result) };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exit = crate::backend::run_elevated(&exe, &format!("--consent {code}"), "You canceled the administrator permission; nothing was deleted.")?;
    if exit != 0 {
        return Err(crate::backend::consent_refused(exit));
    }
    let mut again = request.clone();
    again["consent"] = json!(code);
    crate::into_data(call(&mut conn, &again, err)?)
}

type Request = Option<(String, Map<String, Value>, bool)>;

fn named_request(name: &str, rest: &[String]) -> Result<Request, String> {
    let Some(command) = COMMANDS.iter().find(|c| c.name == name) else { return Ok(None) };
    let mut args = parse(rest, command.positional)?;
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
        _ => parse(&rest[1..], Some("Name"))?,
    };
    Ok(Some((cmd.clone(), args, false)))
}

pub fn run(argv: &[String]) -> i32 {
    attach_console();
    let terminal = std::io::stdout().is_terminal();
    run_with(argv, &mut std::io::stdout().lock(), &mut std::io::stderr().lock(), terminal)
}

fn run_with(argv: &[String], out: &mut impl Write, err: &mut impl Write, terminal: bool) -> i32 {
    let name = argv.first().map(String::as_str).unwrap_or("help");
    if is_help(name) {
        let _ = write!(out, "{}", usage());
        return 0;
    }
    let request = if name == "call" { raw_request(&argv[1..]) } else { named_request(name, &argv[1..]) };
    let (cmd, args, table_view) = match request {
        Ok(Some(r)) => r,
        Ok(None) => {
            let _ = writeln!(err, "Unknown command: {name}\n\n{}", usage());
            return 2;
        }
        Err(e) => {
            let _ = writeln!(err, "{e}\n\n{}", usage());
            return 2;
        }
    };
    match execute(&cmd, args, err) {
        Ok(data) => {
            let text = if table_view { table(&data) } else { json_text(&data, terminal) };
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
        let args = parse(&tokens(&["-Name", "win11", "-Start", "-Profile:gaming", "-Override", r#"{"vm":{"memoryGB":8}}"#, "-DeleteDisk:false"]), Some("Name")).unwrap();
        assert_eq!(Value::Object(args), json!({ "Name": "win11", "Start": true, "Profile": "gaming", "Override": { "vm": { "memoryGB": 8 } }, "DeleteDisk": false }));
    }

    #[test]
    fn a_lone_first_value_is_the_name() {
        assert_eq!(Value::Object(parse(&tokens(&["win11", "-Json"]), Some("Name")).unwrap()), json!({ "Name": "win11", "Json": true }));
        assert!(parse(&tokens(&["-Name", "a", "b"]), Some("Name")).is_err());
        assert!(parse(&tokens(&["-Override", "{nope"]), Some("Name")).is_err());
    }

    #[test]
    fn the_lone_first_value_goes_to_each_command_s_own_parameter() {
        let (cmd, args, table) = named_request("check", &tokens(&["balanced"])).unwrap().unwrap();
        assert_eq!((cmd.as_str(), Value::Object(args), table), ("Test-GpuVMHost", json!({ "Profile": "balanced" }), true));
        let (_, args, _) = named_request("start", &tokens(&["win11"])).unwrap().unwrap();
        assert_eq!(Value::Object(args), json!({ "Name": "win11", "Action": "Start" }));
        assert_eq!(named_request("templates", &tokens(&["x"])).unwrap_err(), "Unexpected argument: x");
        assert_eq!(named_request("profiles", &tokens(&["x"])).unwrap_err(), "Unexpected argument: x");
        let (_, args, _) = raw_request(&tokens(&["Get-GpuVM", "win11"])).unwrap().unwrap();
        assert_eq!(Value::Object(args), json!({ "Name": "win11" }));
    }

    #[test]
    fn null_is_sent_as_null_and_numbers_as_text_the_service_reads() {
        let args = parse(&tokens(&["-Profile", "null", "-Override:$null", "-Limit", "5", "-NewName", "007"]), None).unwrap();
        assert_eq!(Value::Object(args), json!({ "Profile": null, "Override": null, "Limit": "5", "NewName": "007" }));
        let (_, args, _) = raw_request(&tokens(&["Set-GpuVMAgentSettings", "-ApprovalTimeoutSec", "60"])).unwrap().unwrap();
        assert_eq!(Value::Object(args), json!({ "ApprovalTimeoutSec": "60" }));
    }

    fn console(argv: &[&str]) -> (i32, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_with(&tokens(argv), &mut out, &mut err, false);
        (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
    }

    #[test]
    fn an_unknown_command_or_unreadable_arguments_answer_code_2() {
        for argv in [&["lsit"][..], &["-Json"], &["win11"], &["--view", "x"]] {
            let (code, out, err) = console(argv);
            assert_eq!(code, 2, "{argv:?}");
            assert!(out.is_empty() && err.starts_with(&format!("Unknown command: {}\n", argv[0])) && err.contains("Usage: gpuvm"), "{err}");
        }
        for argv in [&["list", "a", "b"][..], &["call", "Get-Process"], &["call"], &["set", "-Override", "{nope"]] {
            assert_eq!(console(argv).0, 2, "{argv:?}");
        }
        for argv in [&[][..], &["help"], &["--help"], &["-h"], &["/?"]] {
            let (code, out, err) = console(argv);
            assert!(code == 0 && out.starts_with("Usage: gpuvm") && err.is_empty(), "{argv:?}");
        }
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
    fn redirected_json_is_ascii_with_escapes() {
        let data = json!({ "Name": "máquina", "Detail": "a · b → c 🎮" });
        let text = json_text(&data, false);
        assert!(text.is_ascii(), "{text}");
        let bs = char::from(92);
        for escaped in [format!("m{bs}u00e1quina"), format!("{bs}u00b7"), format!("{bs}u2192"), format!("{bs}ud83c{bs}udfae")] {
            assert!(text.contains(&escaped), "{escaped} in {text}");
        }
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), data);
        assert_eq!(json_text(&data, true), serde_json::to_string_pretty(&data).unwrap() + "\n");
    }

    #[test]
    fn host_checks_print_as_a_table() {
        let text = table(&json!([{ "Status": "Ok", "Name": "Hyper-V", "Detail": "" }, { "Status": "Warn", "Name": "GPU", "Detail": "Integrated" }]));
        assert_eq!(text, "Status  Name     Detail\nOk      Hyper-V\nWarn    GPU      Integrated\n");
    }
}

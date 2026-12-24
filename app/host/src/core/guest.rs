// Windows PowerShell inside a machine, through its agent: a guest script (text embedded with include_str!) runs as
// SYSTEM with its arguments, and what it outputs comes back as JSON. The module's Invoke-Guest, without CliXml.

use serde_json::{json, Value};

use super::broker;

const DIR: &str = r"C:\GpuVM\hcs-run";
const MARK: &str = "@@gpuvm:";
const MARK_FILE: &str = "@@gpuvm-file";

// JSON objects arrive as ordered hashtables and lists as arrays, so scripts index them as they did with CliXml.
const RUNNER: &str = r#"$ProgressPreference = 'SilentlyContinue'
$dir = 'C:\GpuVM\hcs-run'
$id = '@ID@'
function ConvertTo-GpuVMGuestValue($v) {
    if ($v -is [Collections.Generic.IDictionary[string, object]]) {
        $h = [ordered]@{}
        foreach ($k in $v.Keys) { $h[$k] = ConvertTo-GpuVMGuestValue $v[$k] }
        return $h
    }
    if ($v -is [object[]]) {
        $l = [Collections.Generic.List[object]]::new()
        foreach ($x in $v) { $l.Add((ConvertTo-GpuVMGuestValue $x)) }
        return , $l.ToArray()
    }
    $v
}
Add-Type -AssemblyName System.Web.Extensions
$js = [Web.Script.Serialization.JavaScriptSerializer]::new()
$js.MaxJsonLength = [int]::MaxValue
$js.RecursionLimit = 100
$in = Join-Path $dir "$id.in.json"
$out = try {
    $request = $js.DeserializeObject([IO.File]::ReadAllText($in, [Text.Encoding]::UTF8))
    Remove-Item -LiteralPath $in -Force -ErrorAction SilentlyContinue
    $list = [Collections.Generic.List[object]]::new()
    foreach ($x in @($request['args'])) { $list.Add((ConvertTo-GpuVMGuestValue $x)) }
    $a = $list.ToArray()
    $sb = [scriptblock]::Create([string]$request['script'])
    $items = @(& $sb @a | ForEach-Object { if ($_ -is [string]) { [string]::new($_.ToCharArray()) } else { $_ } })
    [ordered]@{ ok = $true; output = $items }
}
catch { [ordered]@{ ok = $false; error = "$_" } }
Remove-Item -LiteralPath $in -Force -ErrorAction SilentlyContinue
$bytes = [Text.Encoding]::UTF8.GetBytes((ConvertTo-Json -InputObject $out -Depth 12 -Compress))
if ($bytes.Length -gt @INLINE@) {
    [IO.File]::WriteAllBytes((Join-Path $dir "$id.out.json"), $bytes)
    [Console]::Out.Write("`n@@gpuvm-file")
}
else { [Console]::Out.Write("`n@@gpuvm:" + [Convert]::ToBase64String($bytes)) }
"#;

// The agent keeps the first and the last part of a long output (guest/agent/src/sys.rs; older agents only the first
// 1 MiB): an answer inline, in base64 after whatever the script printed, must fit in that last part with room to spare.
const INLINE_MAX: usize = 64 << 10;
#[cfg(test)]
const AGENT_OUTPUT_TAIL: usize = 256 << 10;

fn runner(id: &str) -> String {
    RUNNER.replace("@ID@", id).replace("@INLINE@", &INLINE_MAX.to_string())
}

fn encoded(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    crate::wire::base64(&bytes)
}

fn envelope(name: &str, text: &str) -> Result<Vec<Value>, String> {
    let reply: Value = serde_json::from_str(text).map_err(|_| format!("The answer from '{name}' is missing or too large."))?;
    if reply["ok"] != json!(true) {
        return Err(self::text(&reply["error"], 400));
    }
    Ok(match &reply["output"] {
        Value::Array(items) => items.clone(),
        Value::Null => Vec::new(),
        one => vec![one.clone()],
    })
}

static PROTECTED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

// The runner's folder holds a command's arguments (Sunshine's web login among them) while it runs: SYSTEM and
// Administrators only, set once per machine before the first command (machines made before had Users read access).
fn protect_run_dir(name: &str) -> Result<(), String> {
    let key = name.to_lowercase();
    if PROTECTED.lock().map(|p| p.contains(&key)).unwrap_or(false) {
        return Ok(());
    }
    let _ = broker::agent(name, "sys.exec", json!({ "file": "cmd.exe", "args": ["/c", "if", "not", "exist", DIR, "mkdir", DIR], "timeoutMs": 15000 }), 30);
    let set = broker::agent(name, "sys.exec", json!({
        "file": "icacls.exe",
        "args": [DIR, "/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", "/Q"],
        "timeoutMs": 15000,
    }), 30)?;
    if set["exitCode"] != json!(0) {
        return Err(format!("Couldn't protect GpuVM's folder in '{name}'; nothing was sent to it."));
    }
    if let Ok(mut p) = PROTECTED.lock() {
        p.push(key);
    }
    Ok(())
}

/// Runs `script` in machine `name` as SYSTEM with positional `args`, waiting at most `timeout_sec` (1-585); returns its output items.
pub fn run(name: &str, script: &str, args: &[Value], timeout_sec: u64) -> Result<Vec<Value>, String> {
    protect_run_dir(name)?;
    let timeout = timeout_sec.clamp(1, 585);
    let id = crate::wire::hex(&crate::wire::random::<16>());
    // Script text from a file saved with a byte order mark (include_str! keeps it) arrives without it, as
    // Get-Content -Raw gave it: [scriptblock]::Create would read "\u{feff}param" as a command.
    let plain = |s: &str| s.strip_prefix('\u{feff}').unwrap_or(s).to_string();
    let args: Vec<Value> = args.iter().map(|a| match a {
        Value::String(s) => Value::String(plain(s)),
        other => other.clone(),
    }).collect();
    let input = serde_json::to_vec(&json!({ "script": plain(script), "args": args })).map_err(|e| e.to_string())?;
    // In pieces of 8 MiB (the agent takes 16 MiB per call), each written at its place.
    for (i, piece) in input.chunks(8 << 20).enumerate() {
        broker::agent_blob(name, "sys.write", json!({ "path": format!(r"{DIR}\{id}.in.json"), "offset": i << 23 }), Some(piece), 120)?;
    }
    let run = broker::agent(name, "sys.exec", json!({
        "file": r"WindowsPowerShell\v1.0\powershell.exe",
        "args": ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", encoded(&runner(&id))],
        "timeoutMs": timeout * 1000,
    }), timeout + 15)?;
    if run["timedOut"] == json!(true) {
        let _ = broker::agent(name, "sys.exec", json!({ "file": "cmd.exe", "args": ["/c", "del", "/q", format!(r"{DIR}\{id}.in.json")] }), 30);
        return Err(format!("The command in '{name}' didn't finish in {timeout} s."));
    }
    let stdout = run["stdout"].as_str().unwrap_or_default();
    let last = stdout.lines().rev().map(str::trim).find(|l| l.starts_with(MARK) || *l == MARK_FILE).unwrap_or_default();
    if let Some(b64) = last.strip_prefix(MARK) {
        let bytes = crate::wire::unbase64(b64).ok_or_else(|| format!("The answer from '{name}' is missing or too large."))?;
        return envelope(name, &String::from_utf8_lossy(&bytes));
    }
    if last == MARK_FILE {
        let path = format!(r"{DIR}\{id}.out.json");
        let back = broker::agent_blob(name, "sys.read", json!({ "path": path }), None, 60);
        let _ = broker::agent(name, "sys.exec", json!({ "file": "cmd.exe", "args": ["/c", "del", "/q", path] }), 30);
        let bytes = back?.1.ok_or_else(|| format!("The answer from '{name}' is missing or too large."))?;
        return envelope(name, &String::from_utf8_lossy(&bytes));
    }
    let err = text(&run["stderr"], 400).trim().to_string();
    Err(if err.is_empty() { format!("The answer from '{name}' is missing or too large.") } else { err })
}

/// A file of this PC copied to `dest` in machine `name`, in pieces of 8 MiB each written at its place.
pub fn send_file(name: &str, source: &std::path::Path, dest: &str) -> Result<(), String> {
    send_in_pieces(source, &mut |offset, piece| broker::agent_blob(name, "sys.write", json!({ "path": dest, "offset": offset }), Some(piece), 120).map(|_| ()))
}

// An empty file still goes as one empty piece, so the machine gets the file.
type Writer<'a> = dyn FnMut(u64, &[u8]) -> Result<(), String> + 'a;

fn send_in_pieces(source: &std::path::Path, write: &mut Writer) -> Result<(), String> {
    use std::io::Read;
    let mut f = std::fs::File::open(source).map_err(|e| format!("{}: {e}", source.display()))?;
    let length = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut buf = vec![0u8; (8usize << 20).min(length.max(1) as usize)];
    let mut offset = 0u64;
    loop {
        let mut n = 0;
        while n < buf.len() {
            let got = f.read(&mut buf[n..]).map_err(|e| e.to_string())?;
            if got == 0 {
                break;
            }
            n += got;
        }
        write(offset, &buf[..n])?;
        offset += n as u64;
        if n == 0 || offset >= length {
            return Ok(());
        }
    }
}

// The module's ConvertTo-GuestString: a bounded plain text from a value the guest sent.
pub fn text(v: &Value, max: usize) -> String {
    match v {
        Value::String(s) => super::plain::plain(s, max),
        Value::Number(n) => super::plain::plain(&n.to_string(), max),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_runner_goes_as_utf16_base64() {
        let e = encoded("a€");
        assert_eq!(crate::wire::unbase64(&e).unwrap(), vec![0x61, 0, 0xac, 0x20]);
        let r = runner("x");
        assert!(r.contains("$id = 'x'") && !r.contains("@ID@") && !r.contains("@INLINE@"));
        assert!(r.contains(&format!("$bytes.Length -gt {INLINE_MAX})")));
    }

    #[test]
    fn an_inline_answer_fits_in_the_part_of_the_output_the_agent_keeps() {
        let inline = INLINE_MAX.div_ceil(3) * 4 + MARK.len() + 1;
        assert!(inline * 2 <= AGENT_OUTPUT_TAIL, "{inline}");
        // Older agents keep the first 1 MiB: an inline answer leaves most of it to what the script prints.
        assert!(inline <= (1 << 20) / 6);
    }

    #[test]
    fn reads_the_guest_envelope() {
        assert_eq!(envelope("vm", r#"{"ok":true,"output":[1,"a"]}"#).unwrap(), vec![json!(1), json!("a")]);
        assert_eq!(envelope("vm", r#"{"ok":true,"output":[]}"#).unwrap(), Vec::<Value>::new());
        assert_eq!(envelope("vm", r#"{"ok":false,"error":"boom"}"#).unwrap_err(), "boom");
        let forged = json!({ "ok": false, "error": format!("x\r\n[service] fake line\u{202e}{}", "y".repeat(5000)) }).to_string();
        let e = envelope("vm", &forged).unwrap_err();
        assert!(e.starts_with("x  [service] fake line") && !e.contains('\u{202e}') && e.chars().count() == 400, "{e}");
        assert_eq!(envelope("vm", r#"{"ok":false,"error":{"a":1}}"#).unwrap_err(), "");
        assert!(envelope("vm", "nope").is_err());
    }

    // Needs the GpuVM service and a running machine with its agent: GPUVM_TEST_VM=<name> cargo test -- --ignored live
    #[test]
    #[ignore]
    fn live_runs_a_script_in_the_machine() {
        let Ok(vm) = std::env::var("GPUVM_TEST_VM") else { return };
        let script = "param($m, $list, $text)\n$m['n'] + 1\n$m.Contains('n')\n$list.Count\n$text\n[pscustomobject]@{ who = [Security.Principal.WindowsIdentity]::GetCurrent().Name }";
        let out = run(&vm, script, &[json!({ "n": 41 }), json!(["a", "b"]), json!("añ€")], 60).unwrap();
        assert_eq!(out[..4], [json!(42), json!(true), json!(2), json!("añ€")]);
        assert_eq!(out[4]["who"], "NT AUTHORITY\\SYSTEM");
        assert_eq!(run(&vm, "throw 'boom'", &[], 60).unwrap_err(), "boom");
        let bom = "\u{feff}param($x) $x";
        assert_eq!(run(&vm, "param($code) & ([scriptblock]::Create($code)) 7", &[json!(bom)], 60).unwrap(), [json!(7)]);
        let big = run(&vm, "'x' * 1MB", &[], 60).unwrap();
        assert_eq!(big[0].as_str().unwrap().len(), 1 << 20);
        assert_eq!(run(&vm, "param($s) $s.Length", &[json!("y".repeat(20 << 20))], 120).unwrap(), [json!(20 << 20)]);
        assert!(run(&vm, "Start-Sleep 5", &[], 2).unwrap_err().contains("didn't finish in 2 s"));
    }

    #[test]
    fn files_go_in_8_mib_pieces_each_at_its_place_and_an_empty_file_still_goes() {
        let dir = std::env::temp_dir().join(format!("gpuvm-pieces-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sent = |bytes: usize| {
            let f = dir.join(format!("{bytes}.bin"));
            std::fs::write(&f, (0..bytes).map(|i| (i % 251) as u8).collect::<Vec<u8>>()).unwrap();
            let mut pieces = Vec::new();
            let mut joined = Vec::new();
            send_in_pieces(&f, &mut |offset, piece| {
                assert_eq!(offset as usize, joined.len(), "each piece is written at its place");
                pieces.push(piece.len());
                joined.extend_from_slice(piece);
                Ok(())
            }).unwrap();
            assert_eq!(joined, std::fs::read(&f).unwrap());
            pieces
        };
        assert_eq!(sent(0), vec![0]);
        assert_eq!(sent(1), vec![1]);
        assert_eq!(sent(8 << 20), vec![8 << 20]);
        assert_eq!(sent((16 << 20) + 1), vec![8 << 20, 8 << 20, 1]);
        let f = dir.join("1.bin");
        assert_eq!(send_in_pieces(&f, &mut |_, _| Err("the agent went away".into())).unwrap_err(), "the agent went away");
        assert!(send_in_pieces(&dir.join("missing.bin"), &mut |_, _| Ok(())).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn guest_text_is_bounded_and_plain() {
        assert_eq!(text(&json!("a\u{7}b\u{200b}c\u{2067}d"), 200), "a bcd");
        assert_eq!(text(&json!("abcdef"), 3), "abc");
        assert_eq!(text(&json!(5), 10), "5");
        assert_eq!(text(&json!({ "x": 1 }), 10), "");
    }
}

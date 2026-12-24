use crate::capture::CallResult;
use crate::util::wide;
use crate::win::{each_window, inheritable_pipe, open_process, run_in_job, ChildStdio, Owned};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::*;
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Pipes::PeekNamedPipe;
use windows::Win32::System::Threading::*;

const CAP: usize = 1 << 20;
const INLINE: usize = 48 * 1024;

/// MSVC command-line quoting (what CommandLineToArgvW and the C runtime parse back).
fn quote(a: &str) -> String {
    if !a.is_empty() && !a.contains(|c: char| c == ' ' || c == '\t' || c == '"' || c == '\n') {
        return a.to_string();
    }
    let mut o = String::from("\"");
    let mut bs = 0;
    for c in a.chars() {
        match c {
            '\\' => bs += 1,
            '"' => {
                o.push_str(&"\\".repeat(bs * 2 + 1));
                o.push('"');
                bs = 0;
            }
            c => {
                o.push_str(&"\\".repeat(bs));
                o.push(c);
                bs = 0;
            }
        }
    }
    o.push_str(&"\\".repeat(bs * 2));
    o.push('"');
    o
}

fn decode(b: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    // SAFETY: both texts are slices, passed with their lengths; without the second one it only says the size it needs.
    let n = unsafe { MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, None) };
    let mut w = vec![0u16; n.max(0) as usize];
    // SAFETY: the same, with a buffer of the size it asked for.
    unsafe { MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, Some(&mut w)) };
    String::from_utf16_lossy(&w)
}

fn pipe() -> Result<(Owned, Owned), (&'static str, String)> {
    inheritable_pipe(1 << 16).map_err(|e| ("internal", format!("pipe: {e}")))
}

/// What a pipe has now, up to 1 MiB: a program that never stops printing must not keep the caller from its timeout.
/// False when nobody writes to it any more.
fn drain(pipe: &Owned, out: &mut Vec<u8>, dropped: &mut usize) -> bool {
    let mut buf = [0u8; 65536];
    for _ in 0..16 {
        let mut avail = 0u32;
        // SAFETY: a pipe's open reading end; it only writes `avail`, which outlives the call.
        if unsafe { PeekNamedPipe(pipe.raw(), None, 0, None, Some(&mut avail), None) }.is_err() {
            return false;
        }
        if avail == 0 {
            return true;
        }
        let mut n = 0u32;
        let want = (avail as usize).min(buf.len());
        // SAFETY: a synchronous read, done with the buffer and `n` when it returns.
        if unsafe { ReadFile(pipe.raw(), Some(&mut buf[..want]), Some(&mut n), None) }.is_err() || n == 0 {
            return false;
        }
        let keep = (CAP - out.len().min(CAP)).min(n as usize);
        out.extend_from_slice(&buf[..keep]);
        *dropped += n as usize - keep;
    }
    true
}

pub fn exec_run(p: &Value, id: u64) -> CallResult {
    let root = crate::files::root()?;
    let file = p["file"].as_str().filter(|f| !f.is_empty()).ok_or(("bad_request", "file is required".to_string()))?;
    let args: Vec<String> = match &p["args"] {
        Value::Null => vec![],
        Value::Array(a) => a.iter().map(|x| x.as_str().map(str::to_string).ok_or(("bad_request", "args are strings".to_string()))).collect::<Result<_, _>>()?,
        _ => return Err(("bad_request", "args is a list of strings".into())),
    };
    let timeout = p["timeoutMs"].as_u64().unwrap_or(60_000).clamp(100, 600_000);
    let stdin = p["stdin"].as_str().unwrap_or("");
    if stdin.len() > CAP {
        return Err(("too_large", "stdin takes up to 1 MiB".into()));
    }
    let cwd = match p["cwd"].as_str() {
        Some(c) => {
            let path = std::path::PathBuf::from(c);
            if !path.is_absolute() || !path.is_dir() {
                return Err(("bad_request", format!("cwd '{c}' isn't an existing folder")));
            }
            path
        }
        None => root.clone(),
    };
    let mut line = quote(file);
    for a in &args {
        line.push(' ');
        line.push_str(&quote(a));
    }
    if line.len() > 32000 {
        return Err(("too_large", "the command line is over 32000 characters".into()));
    }

    let (in_r, in_w) = pipe()?;
    let (out_r, out_w) = pipe()?;
    let (err_r, err_w) = pipe()?;
    for h in [&in_w, &out_r, &err_r] {
        let _ = h.stop_inheriting();
    }
    // SAFETY: no pointers; the job is owned from here on.
    let job = unsafe { CreateJobObjectW(None, PCWSTR::null()).map(|h| Owned::own(h)) }.map_err(|e| ("internal", format!("job: {e}")))?;
    let t0 = Instant::now();
    let mut pi = PROCESS_INFORMATION::default();
    // exactly these three handles are inherited, never the helper's pipes to the service or another exec.run's
    let mut stdio = ChildStdio::new(&in_r, &out_w, &err_w).map_err(|e| ("internal", e))?;
    let si = stdio.startup_info();
    let mut cmd = wide(&line);
    let cwd_w = wide(&cwd.to_string_lossy());
    // SAFETY: NUL-terminated texts, the command line a buffer of its own that Windows may change, and an extended
    // startup structure (its flag says so) whose list `stdio` keeps; all of them outlive the call.
    unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            true,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB,
            None,
            PCWSTR(cwd_w.as_ptr()),
            (&raw const si).cast(),
            &mut pi,
        )
    }
    .map_err(|e| {
        let code = (e.code().0 & 0xffff) as u32;
        if code == 2 || code == 3 {
            ("not_found", format!("'{file}' wasn't found"))
        } else {
            ("internal", format!("can't start '{file}': {e}"))
        }
    })?;
    drop(stdio);
    // SAFETY: the two handles of the process just created, for this caller to close.
    let (proc_, thread) = unsafe { (Owned::own(pi.hProcess), Owned::own(pi.hThread)) };
    let before = top_windows();
    run_in_job(&proc_, &thread, &job).map_err(|e| ("internal", format!("can't start '{file}': {e}")))?;
    front_new_window(&job, before);
    drop((in_r, out_w, err_w));
    // stdin from its own thread: a child that doesn't read must not block us
    let data = stdin.as_bytes().to_vec();
    let writer = std::thread::spawn(move || {
        let mut off = 0;
        while off < data.len() {
            let mut n = 0u32;
            // SAFETY: a synchronous write, done with the slice and `n` when it returns.
            if unsafe { WriteFile(in_w.raw(), Some(&data[off..]), Some(&mut n), None) }.is_err() || n == 0 {
                break;
            }
            off += n as usize;
        }
    });

    let (mut out, mut err) = (Vec::new(), Vec::new());
    let (mut dout, mut derr) = (0usize, 0usize);
    let mut timed_out = false;
    let mut cancelled = false;
    let deadline = Duration::from_millis(timeout);
    loop {
        drain(&out_r, &mut out, &mut dout);
        drain(&err_r, &mut err, &mut derr);
        if proc_.wait(5) {
            break;
        }
        cancelled = crate::helper::is_cancelled(id);
        if t0.elapsed() >= deadline || cancelled {
            timed_out = !cancelled;
            // SAFETY: plain values: the job is open.
            let _ = unsafe { TerminateJobObject(job.raw(), 1) };
            proc_.wait(2000);
            break;
        }
    }
    // children that inherited the pipes may keep them open: give them 100 ms
    let grace = Instant::now();
    while grace.elapsed() < Duration::from_millis(100) {
        let a = drain(&out_r, &mut out, &mut dout);
        let b = drain(&err_r, &mut err, &mut derr);
        if !a && !b {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut code = 0u32;
    // SAFETY: an open process, and a number that outlives the call.
    let _ = unsafe { GetExitCodeProcess(proc_.raw(), &mut code) };
    drop(job); // no kill-on-close: what the program started on its own keeps running
    // a stdin write can block forever when a grandchild holds stdin and nobody reads: cancel it
    if !writer.is_finished() {
        let th = HANDLE(std::os::windows::io::AsRawHandle::as_raw_handle(&writer) as _);
        let t = Instant::now();
        while !writer.is_finished() && t.elapsed() < Duration::from_millis(500) {
            // SAFETY: `writer` keeps its thread's handle open.
            let _ = unsafe { windows::Win32::System::IO::CancelSynchronousIo(th) };
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    if writer.is_finished() {
        let _ = writer.join();
    }
    if cancelled {
        return Err(("cancelled", "cancelled by the host: the program and what it started were ended".into()));
    }
    let stdout = decode(&out);
    let stderr = decode(&err);
    let truncated = dout > 0 || derr > 0;
    let mut r = json!({
        "exitCode": if timed_out { Value::Null } else { json!(code as i32) },
        "timedOut": timed_out, "truncated": truncated, "ms": t0.elapsed().as_millis() as u64,
    });
    // measured as JSON: escaping can make control characters 6x bigger
    let json_len = serde_json::to_string(&stdout).map(|s| s.len()).unwrap_or(usize::MAX) + serde_json::to_string(&stderr).map(|s| s.len()).unwrap_or(usize::MAX);
    if json_len <= INLINE {
        r["stdout"] = json!(stdout);
        r["stderr"] = json!(stderr);
        Ok((r, None))
    } else {
        r["outputInBlob"] = json!(true);
        r["stdoutBytes"] = json!(stdout.len());
        r["stderrBytes"] = json!(stderr.len());
        let mut blob = stdout.into_bytes();
        blob.extend_from_slice(stderr.as_bytes());
        Ok((r, Some(blob)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_never_stops_printing_is_read_in_parts() {
        let (r, w) = pipe().unwrap();
        let writer = std::thread::spawn(move || {
            use std::io::Write;
            let mut w = std::fs::File::from(w);
            while w.write_all(&[b'x'; 65536]).is_ok() {}
        });
        let (mut out, mut dropped) = (Vec::new(), 0);
        for _ in 0..50 {
            assert!(drain(&r, &mut out, &mut dropped));
        }
        assert!(out.len() <= CAP && out.len() + dropped <= 50 * 16 * 65536);
        drop(r);
        writer.join().unwrap();
    }

    #[test]
    fn quoting() {
        assert_eq!(quote("a"), "a");
        assert_eq!(quote("a b"), "\"a b\"");
        assert_eq!(quote(""), "\"\"");
        assert_eq!(quote(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote(r"C:\dir with space\"), r#""C:\dir with space\\""#);
    }
}

fn top_windows() -> Vec<isize> {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let mut out = Vec::new();
    each_window(|h| {
        // SAFETY: plain values; a window that is gone answers no.
        if unsafe { IsWindowVisible(h).as_bool() && GetWindow(h, GW_OWNER).is_err() && GetWindowTextLengthW(h) > 0 } {
            out.push(h.0 as isize);
        }
    });
    out
}

/// A program started from here can't take the foreground by itself (Windows' focus rules): its first window is
/// brought forward for it, as when a person starts it.
fn front_new_window(job: &Owned, before: Vec<isize>) {
    let mut dup = HANDLE::default();
    // SAFETY: this process, by its constant, and its own open job; the copy is written to `dup`.
    let copied = unsafe {
        let me = GetCurrentProcess();
        DuplicateHandle(me, job.raw(), me, &mut dup, 0, false, DUPLICATE_SAME_ACCESS)
    };
    if copied.is_err() {
        return;
    }
    // SAFETY: the copy just made, for this caller to close.
    let job = unsafe { Owned::own(dup) };
    std::thread::spawn(move || {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        use windows::Win32::UI::WindowsAndMessaging::*;
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(8) {
            std::thread::sleep(Duration::from_millis(120));
            let found = top_windows().into_iter().filter(|h| !before.contains(h)).find(|h| {
                let Some(p) = open_process(crate::state::window_pid(HWND(*h as _))) else { return false };
                let mut inside = FALSE;
                // SAFETY: an open process and an open job; the answer outlives the call.
                unsafe { IsProcessInJob(p.raw(), Some(job.raw()), &mut inside) }.is_ok() && inside.as_bool()
            });
            if let Some(h) = found {
                let h = HWND(h as _);
                // An input event of our own (a move by zero) gives this process the right to set the foreground.
                let nudge = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: MOUSEEVENTF_MOVE, ..Default::default() } } };
                // SAFETY: a slice of one event, with its size; the rest are plain values, and a window that is gone is
                // refused.
                unsafe {
                    SendInput(&[nudge], std::mem::size_of::<INPUT>() as i32);
                    if IsIconic(h).as_bool() {
                        let _ = ShowWindow(h, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(h);
                    let _ = BringWindowToTop(h);
                }
                return;
            }
        }
    });
}

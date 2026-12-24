use std::path::{Path, PathBuf};

const TAIL_LINES: usize = 3000;

fn stamp() -> (String, String) {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut t = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: a structure of ours to fill.
    unsafe { GetLocalTime(&mut t) };
    (
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond),
        format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond),
    )
}

/// One line in app.log (the app's stderr): what failed and where, for the person's diagnostics report and the e2e suite.
pub(crate) fn log_error(context: &str, message: &str) {
    let message: String = message.chars().take(4000).collect::<String>().replace(['\r', '\n'], " ");
    eprintln!("{} ERROR {context}: {message}", stamp().0);
}

#[tauri::command]
pub fn log_ui_error(webview: tauri::WebviewWindow, message: String) {
    log_error(&format!("ui {}", webview.label()), &message);
}

fn tail(path: &Path, lines: usize) -> String {
    match read_end(path, lines) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let all: Vec<&str> = text.lines().collect();
            all[all.len().saturating_sub(lines)..].join("\n")
        }
        Err(e) => format!("(couldn't read it: {e})"),
    }
}

/// The end of the file holding its last `lines` whole lines (or all of it), read backwards in chunks.
fn read_end(path: &Path, lines: usize) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    const CHUNK: u64 = 64 * 1024;
    let mut file = std::fs::File::open(path)?;
    let mut start = file.seek(SeekFrom::End(0))?;
    let (mut end, mut newlines) = (Vec::new(), 0);
    // More newlines than lines: the first, maybe partial, line is left out of the last `lines`.
    while start > 0 && newlines <= lines {
        let step = CHUNK.min(start);
        start -= step;
        file.seek(SeekFrom::Start(start))?;
        let mut chunk = vec![0; step as usize];
        file.read_exact(&mut chunk)?;
        newlines += chunk.iter().filter(|&&b| b == b'\n').count();
        chunk.extend_from_slice(&end);
        end = chunk;
    }
    Ok(end)
}

/// A text file in Downloads with the app's and the service's logs, for the person to look at and attach to a report.
#[tauri::command]
pub async fn save_diagnostics() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| {
        use windows_sys::Win32::UI::Shell::FOLDERID_Downloads;
        let dir = crate::capture::known_folder(&FOLDERID_Downloads).ok_or("Couldn't find the Downloads folder.")?;
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default().join("GpuVM");
        let data = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData")).join("GpuVM");
        let path = write_report(&dir, &local, &data, crate::service::status().state)?;
        let explorer = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows")).join("explorer.exe");
        use std::os::windows::process::CommandExt;
        let mut arg = std::ffi::OsString::from("/select,\"");
        arg.push(path.as_os_str());
        arg.push("\"");
        let _ = std::process::Command::new(explorer).raw_arg(arg).spawn();
        Ok(path.display().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn write_report(dir: &Path, local: &Path, data: &Path, service: &str) -> Result<PathBuf, String> {
    let (now, file_stamp) = stamp();
    let mut out = format!(
        "GpuVM {} diagnostics report\nCreated {now}\nWindows build {}\nService: {service}\n",
        env!("CARGO_PKG_VERSION"),
        windows_build(),
    );
    for (title, file) in [("App (app.log)", local.join("app.log")), ("Service (host.log)", data.join("host.log")), ("Power (power.log)", data.join("power.log"))] {
        out.push_str(&format!("\n===== {title}: {} =====\n{}\n", file.display(), tail(&file, TAIL_LINES)));
    }
    save_new(dir, &file_stamp, &out).map_err(|e| format!("Couldn't save the report: {e}"))
}

/// Never over an earlier report: another one in the same second is `GpuVM-report-<stamp> (2).txt`, and so on.
fn save_new(dir: &Path, file_stamp: &str, text: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let mut n = 1;
    loop {
        let path = dir.join(if n == 1 { format!("GpuVM-report-{file_stamp}.txt") } else { format!("GpuVM-report-{file_stamp} ({n}).txt") });
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => return file.write_all(text.as_bytes()).map(|()| path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

fn windows_build() -> String {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let key: Vec<u16> = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\0".encode_utf16().collect();
    let value: Vec<u16> = "CurrentBuild\0".encode_utf16().collect();
    let mut buf = [0u16; 32];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: reads a string value into a local buffer of the given size.
    let ok = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) } == 0;
    if !ok {
        return "?".into();
    }
    String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section<'a>(report: &'a str, title: &str) -> &'a str {
        let head = format!("\n===== {title}: ");
        let start = report.find(&head).unwrap_or_else(|| panic!("no section {title}"));
        let body = &report[start + head.len()..];
        let body = &body[body.find("=====\n").expect("section head closes") + "=====\n".len()..];
        &body[..body.find("\n===== ").unwrap_or(body.len())]
    }

    #[test]
    fn the_report_holds_the_versions_the_service_state_and_bounded_tails_of_every_log() {
        let root = std::env::temp_dir().join(format!("gpuvm-diag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (downloads, local, data) = (root.join("Downloads"), root.join("Local").join("GpuVM"), root.join("ProgramData").join("GpuVM"));
        for d in [&downloads, &local, &data] {
            std::fs::create_dir_all(d).unwrap();
        }
        let app_log: String = (1..=TAIL_LINES + 500).map(|i| format!("app line {i:05};\n")).collect();
        std::fs::write(local.join("app.log"), app_log).unwrap();
        let mut host_log = b"host first;\r\nhost \xff not utf-8;\r\n".to_vec();
        host_log.extend_from_slice(b"host last;\r\n");
        std::fs::write(data.join("host.log"), host_log).unwrap();

        let path = write_report(&downloads, &local, &data, "running").unwrap();

        assert_eq!(path.parent(), Some(downloads.as_path()));
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("GpuVM-report-") && name.ends_with(".txt") && name.len() == "GpuVM-report-YYYYMMDD-HHMMSS.txt".len(), "{name}");
        assert_eq!(std::fs::read_dir(&downloads).unwrap().count(), 1, "one file in Downloads");
        let report = std::fs::read_to_string(&path).unwrap();
        let head: Vec<&str> = report.lines().take(4).collect();
        assert_eq!(head[0], format!("GpuVM {} diagnostics report", env!("CARGO_PKG_VERSION")));
        assert!(head[1].strip_prefix("Created ").is_some_and(|t| t.len() == "YYYY-MM-DD HH:MM:SS".len()), "{}", head[1]);
        assert!(head[2].strip_prefix("Windows build ").is_some_and(|b| !b.is_empty() && b.chars().all(|c| c.is_ascii_digit())), "{}", head[2]);
        assert_eq!(head[3], "Service: running");

        let titles: Vec<&str> = report.lines().filter(|l| l.starts_with("===== ")).collect();
        assert_eq!(titles, [
            format!("===== App (app.log): {} =====", local.join("app.log").display()),
            format!("===== Service (host.log): {} =====", data.join("host.log").display()),
            format!("===== Power (power.log): {} =====", data.join("power.log").display()),
        ]);

        let app = section(&report, "App (app.log)");
        assert_eq!(app.lines().count(), TAIL_LINES, "the last {TAIL_LINES} lines of app.log");
        assert_eq!(app.lines().next(), Some("app line 00501;"));
        assert_eq!(app.lines().last(), Some(format!("app line {:05};", TAIL_LINES + 500).as_str()));
        assert!(!app.contains("app line 00500;"));

        let host = section(&report, "Service (host.log)");
        assert_eq!(host.lines().collect::<Vec<_>>(), ["host first;", "host \u{fffd} not utf-8;", "host last;"]);

        let power = section(&report, "Power (power.log)");
        assert!(power.starts_with("(couldn't read it: ") && power.lines().count() == 1, "a missing log says so: {power}");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_report_that_cant_be_written_says_so() {
        let root = std::env::temp_dir().join(format!("gpuvm-diag-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let err = write_report(&root.join("no-such-folder"), &root, &root, "missing").unwrap_err();
        assert!(err.starts_with("Couldn't save the report: "), "{err}");
    }

    #[test]
    fn reports_saved_in_the_same_second_each_keep_their_own_file() {
        let root = std::env::temp_dir().join(format!("gpuvm-diag-same-second-{}", std::process::id()));
        let created = |text: &str| text.lines().nth(1).unwrap_or_default().to_string();
        for _ in 0..20 {
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let saved: Vec<(PathBuf, String)> = (0..3).map(|_| {
                let path = write_report(&root, &root, &root, "running").unwrap();
                let text = std::fs::read_to_string(&path).unwrap();
                (path, text)
            }).collect();
            // The three must share one second for the names to collide; a run across a second boundary starts over.
            if saved.iter().any(|(_, text)| created(text) != created(&saved[0].1)) {
                continue;
            }
            let first = saved[0].0.file_stem().unwrap().to_string_lossy().to_string();
            let names: Vec<String> = saved.iter().map(|(p, _)| p.file_name().unwrap().to_string_lossy().to_string()).collect();
            assert_eq!(names, [format!("{first}.txt"), format!("{first} (2).txt"), format!("{first} (3).txt")]);
            for (path, text) in &saved {
                assert_eq!(&std::fs::read_to_string(path).unwrap(), text, "{} was overwritten", path.display());
            }
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 3);
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        panic!("three reports in a row never fell in the same second");
    }

    fn whole_file_tail(path: &Path, lines: usize) -> String {
        match std::fs::read(path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                let all: Vec<&str> = text.lines().collect();
                all[all.len().saturating_sub(lines)..].join("\n")
            }
            Err(e) => format!("(couldn't read it: {e})"),
        }
    }

    #[test]
    fn a_tail_is_the_same_as_the_end_of_the_whole_log() {
        let dir = std::env::temp_dir().join(format!("gpuvm-diag-tail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pieces: [&[u8]; 9] = [b"plain ascii", "ñandú".as_bytes(), "€ euro".as_bytes(), "🙂 emoji".as_bytes(), b"\xff\xfe bad", b"\xe2\x82 cut", b"\r", b"", b"x"];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for case in 0..24 {
            let mut bytes = Vec::new();
            let count = [0, 1, 2, 5, 2999, 3000, 3001, 9000][case % 8];
            for i in 0..count {
                for _ in 0..next() % 12 {
                    bytes.extend_from_slice(pieces[(next() % pieces.len() as u64) as usize]);
                }
                bytes.extend_from_slice(format!(" {i}").as_bytes());
                bytes.extend_from_slice(if next() % 3 == 0 { b"\r\n" } else { b"\n" });
            }
            if case % 3 == 1 {
                bytes.extend_from_slice("last line without a newline 🙂".as_bytes());
            }
            if case % 5 == 2 {
                bytes.splice(0..0, std::iter::repeat_n(b'z', 70_000 + case));
            }
            let path = dir.join(format!("case-{case}.log"));
            std::fs::write(&path, &bytes).unwrap();
            for lines in [0, 1, 2, 3, 100, 2999, TAIL_LINES, 3001, 10_000] {
                assert_eq!(tail(&path, lines), whole_file_tail(&path, lines), "case {case}, {lines} lines");
            }
        }
        let missing = dir.join("missing.log");
        assert_eq!(tail(&missing, TAIL_LINES), whole_file_tail(&missing, TAIL_LINES));
        assert!(tail(&missing, TAIL_LINES).starts_with("(couldn't read it: "));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tail_reads_only_the_end_of_a_long_log() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY};
        let path = std::env::temp_dir().join(format!("gpuvm-diag-tail-end-{}.log", std::process::id()));
        let log: String = (1..=TAIL_LINES * 20).map(|i| format!("line {i:06} of a long log\n")).collect();
        std::fs::write(&path, &log).unwrap();
        // Another handle holds the log's first half: reading it fails, so only a tail that never reads it succeeds.
        let holder = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        let mut overlapped = windows_sys::Win32::System::IO::OVERLAPPED::default();
        // SAFETY: locks part of a file this test has open; it isn't an overlapped handle, so the call ends before it returns.
        let locked = unsafe { LockFileEx(holder.as_raw_handle() as _, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, (log.len() / 2) as u32, 0, &mut overlapped) };
        assert_ne!(locked, 0, "couldn't lock the log's start");
        let got = tail(&path, TAIL_LINES);
        drop(holder);
        let _ = std::fs::remove_file(&path);
        let want: Vec<String> = (TAIL_LINES * 19 + 1..=TAIL_LINES * 20).map(|i| format!("line {i:06} of a long log")).collect();
        assert_eq!(got, want.join("\n"));
    }
}

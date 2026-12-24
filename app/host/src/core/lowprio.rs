// Heavy disk work that must not get in the person's way: a program run at idle CPU, I/O and memory priority (with
// everything it starts, in a job), and a copy paced by how long each write takes.

use std::path::Path;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::IO::*;

use crate::win::{create_file, open_process_for, wide, zeroed, Handle};

#[link(name = "ntdll")]
extern "system" {
    fn NtSetInformationProcess(process: HANDLE, class: u32, info: *const core::ffi::c_void, len: u32) -> i32;
}

// I/O priority Low and memory priority Low: its reads and writes wait behind everyone else's, and the pages it leaves
// in memory are the first ones Windows reuses.
fn lower(process: HANDLE) {
    const PROCESS_IO_PRIORITY: u32 = 33;
    let io: u32 = 1;
    let memory = MEMORY_PRIORITY_INFORMATION { MemoryPriority: MEMORY_PRIORITY_LOW };
    unsafe {
        NtSetInformationProcess(process, PROCESS_IO_PRIORITY, (&io as *const u32).cast(), 4);
        SetProcessInformation(process, ProcessMemoryPriority, (&memory as *const MEMORY_PRIORITY_INFORMATION).cast(), std::mem::size_of::<MEMORY_PRIORITY_INFORMATION>() as u32);
    }
}

// ConvertTo-CommandLineArgument.
pub fn quote(v: &str) -> String {
    if !v.is_empty() && !v.chars().any(|c| c.is_whitespace() || c == '"') {
        return v.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in v.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        if c == '"' {
            out.push_str(&"\\".repeat(slashes * 2 + 1));
        } else {
            out.push_str(&"\\".repeat(slashes));
        }
        slashes = 0;
        out.push(c);
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

// Invoke-LowPriority: runs the program to the end, with no window, and returns its exit code.
pub fn run(program: &str, args: &[&str]) -> Result<u32, String> {
    let line: Vec<String> = std::iter::once(program).chain(args.iter().copied()).map(quote).collect();
    let mut cmd = wide(&line.join(" "));
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(crate::win::last_error("CreateJobObject"));
        }
        let job = Handle::own(job);
        let mut limit: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        limit.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PRIORITY_CLASS | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        limit.BasicLimitInformation.PriorityClass = IDLE_PRIORITY_CLASS;
        if SetInformationJobObject(job.raw(), JobObjectExtendedLimitInformation, (&limit as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32) == 0 {
            return Err(crate::win::last_error("SetInformationJobObject"));
        }
        let port = CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1);
        if port.is_null() {
            return Err(crate::win::last_error("CreateIoCompletionPort"));
        }
        let port = Handle::own(port);
        let link = JOBOBJECT_ASSOCIATE_COMPLETION_PORT { CompletionKey: job.raw(), CompletionPort: port.raw() };
        if SetInformationJobObject(job.raw(), JobObjectAssociateCompletionPortInformation, (&link as *const JOBOBJECT_ASSOCIATE_COMPLETION_PORT).cast(), std::mem::size_of::<JOBOBJECT_ASSOCIATE_COMPLETION_PORT>() as u32) == 0 {
            return Err(crate::win::last_error("SetInformationJobObject"));
        }
        let mut si: STARTUPINFOW = zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi = PROCESS_INFORMATION { hProcess: std::ptr::null_mut(), hThread: std::ptr::null_mut(), dwProcessId: 0, dwThreadId: 0 };
        if CreateProcessW(std::ptr::null(), cmd.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 0, CREATE_SUSPENDED | CREATE_NO_WINDOW | IDLE_PRIORITY_CLASS,
            std::ptr::null(), std::ptr::null(), &si, &mut pi) == 0 {
            return Err(format!("Couldn't start {program}: {}", std::io::Error::last_os_error()));
        }
        let (process, thread) = (Handle::own(pi.hProcess), Handle::own(pi.hThread));
        // Assigned before it runs a single instruction, so nothing it starts can escape the job.
        if AssignProcessToJobObject(job.raw(), process.raw()) == 0 {
            let e = crate::win::last_error("AssignProcessToJobObject");
            TerminateProcess(process.raw(), 1);
            return Err(e);
        }
        lower(process.raw());
        if ResumeThread(thread.raw()) == u32::MAX {
            let e = crate::win::last_error("ResumeThread");
            TerminateProcess(process.raw(), 1);
            return Err(e);
        }
        while WaitForSingleObject(process.raw(), 0) != WAIT_OBJECT_0 {
            let (mut message, mut key, mut data) = (0u32, 0usize, std::ptr::null_mut());
            if GetQueuedCompletionStatus(port.raw(), &mut message, &mut key, &mut data, 250) == 0 || message != 6 {
                continue;
            }
            // The process may have ended meanwhile and its id be another program's, which isn't in the job.
            if let Ok(child) = open_process_for(data as usize as u32, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION) {
                let mut inside = 0;
                if IsProcessInJob(child.raw(), job.raw(), &mut inside) != 0 && inside != 0 {
                    lower(child.raw());
                }
            }
        }
        let mut code = 0u32;
        if GetExitCodeProcess(process.raw(), &mut code) == 0 {
            return Err(crate::win::last_error("GetExitCodeProcess"));
        }
        Ok(code)
    }
}

const CHUNK: usize = 4 << 20;

// Copy-PacedFile: unbuffered 4 MB writes, one in flight, slowed down when a write takes long. (seconds, MB/s, pauses)
pub fn paced_copy(source: &Path, dest: &Path) -> Result<(f64, f64, u32), String> {
    if dest.exists() {
        return Err(format!("{} already exists.", dest.display()));
    }
    let done = copy_unbuffered(source, dest);
    if done.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    done.map_err(|e| format!("Couldn't copy the disk: {e}"))
}

fn copy_unbuffered(source: &Path, dest: &Path) -> Result<(f64, f64, u32), String> {
    let length = std::fs::metadata(source).map_err(|e| e.to_string())?.len();
    let (mut rate, max_rate, min_rate, slow_ms, step_rate) = (200.0f64, 400.0f64, 25.0f64, 40.0f64, 10.0f64);
    let mut backoffs = 0u32;
    let total = Instant::now();
    let src = create_file(source, GENERIC_READ, FILE_SHARE_READ, OPEN_EXISTING, FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN).map_err(|e| e.to_string())?;
    let dst = create_file(dest, GENERIC_WRITE, 0, CREATE_NEW, FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH).map_err(|e| e.to_string())?;
    unsafe {
        let buffer = windows_sys::Win32::System::Memory::VirtualAlloc(std::ptr::null(), CHUNK, 0x3000, 0x04) as *mut u8;
        if buffer.is_null() {
            return Err("out of memory".into());
        }
        let result = (|| {
            let mut done = 0u64;
            while done < length {
                let step = Instant::now();
                let want = (CHUNK as u64).min(length - done) as u32;
                let aligned = (want + 4095) & !4095u32;
                let (mut read, mut written) = (0u32, 0u32);
                if ReadFile(src.raw(), buffer, aligned, &mut read, std::ptr::null_mut()) == 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                if read < want {
                    return Err("The base disk ended sooner than expected.".to_string());
                }
                let write = Instant::now();
                if WriteFile(dst.raw(), buffer, aligned, &mut written, std::ptr::null_mut()) == 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                let ms = write.elapsed().as_secs_f64() * 1000.0;
                done += want as u64;
                if ms > slow_ms {
                    rate = min_rate.max(rate * 0.6);
                    backoffs += 1;
                } else {
                    rate = max_rate.min(rate + step_rate);
                }
                let wait = want as f64 / 1_048_576.0 / rate * 1000.0 - step.elapsed().as_secs_f64() * 1000.0;
                if wait >= 1.0 {
                    std::thread::sleep(Duration::from_millis(wait as u64));
                }
            }
            Ok(())
        })();
        windows_sys::Win32::System::Memory::VirtualFree(buffer.cast(), 0, 0x8000);
        result?;
    }
    // Closed before the file is opened again to give it its exact length.
    drop((src, dst));
    if length % 4096 != 0 {
        let f = std::fs::OpenOptions::new().write(true).open(dest).map_err(|e| e.to_string())?;
        f.set_len(length).map_err(|e| e.to_string())?;
    }
    let mut p = std::fs::metadata(dest).map_err(|e| e.to_string())?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    p.set_readonly(false);
    let _ = std::fs::set_permissions(dest, p);
    let seconds = total.elapsed().as_secs_f64();
    Ok((seconds, length as f64 / 1_048_576.0 / seconds, backoffs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_like_the_module() {
        assert_eq!(quote("/Apply-Image"), "/Apply-Image");
        assert_eq!(quote(r"/ImageFile:C:\a b\x.wim"), r#""/ImageFile:C:\a b\x.wim""#);
        assert_eq!(quote(r"C:\dir\"), r"C:\dir\");
        assert_eq!(quote(r"a b\"), r#""a b\\""#);
        assert_eq!(quote(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote(""), r#""""#);
    }

    #[test]
    fn runs_a_program_and_copies_a_file() {
        assert_eq!(run(r"C:\Windows\System32\cmd.exe", &["/c", "exit", "3"]).unwrap(), 3);
        let dir = std::env::temp_dir().join(format!("gpuvm-paced-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data: Vec<u8> = (0..5_000_123u32).map(|i| i as u8).collect();
        std::fs::write(dir.join("a"), &data).unwrap();
        paced_copy(&dir.join("a"), &dir.join("b")).unwrap();
        assert!(std::fs::read(dir.join("b")).unwrap() == data);
        assert!(paced_copy(&dir.join("a"), &dir.join("b")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

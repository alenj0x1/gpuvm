// Heavy disk work that must not get in the person's way: a program run at idle CPU, I/O and memory priority (with
// everything it starts, in a job), and a copy paced by how long each write takes.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::IO::*;

use crate::win::{create_file, last_error, open_process_for, wide, zeroed, Handle};

#[link(name = "ntdll")]
extern "system" {
    fn NtSetInformationProcess(process: HANDLE, class: u32, info: *const core::ffi::c_void, len: u32) -> i32;
}

// I/O priority Low and memory priority Low: its reads and writes wait behind everyone else's, and the pages it leaves
// in memory are the first ones Windows reuses.
fn lower(process: &Handle) {
    const PROCESS_IO_PRIORITY: u32 = 33;
    let io: u32 = 1;
    let memory = MEMORY_PRIORITY_INFORMATION { MemoryPriority: MEMORY_PRIORITY_LOW };
    // SAFETY: this class takes a u32 of ours, with its size. If it's refused the process only runs at a higher priority.
    unsafe { NtSetInformationProcess(process.raw(), PROCESS_IO_PRIORITY, (&raw const io).cast(), 4) };
    // SAFETY: the structure of this class, with its size; the same if it's refused.
    unsafe { SetProcessInformation(process.raw(), ProcessMemoryPriority, (&raw const memory).cast(), std::mem::size_of::<MEMORY_PRIORITY_INFORMATION>() as u32) };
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

// A job that keeps everything started in it at idle priority and ends it when the job closes, and the port where it tells
// what starts.
fn idle_job() -> Result<(Handle, Handle), String> {
    // SAFETY: no attributes and no name; owned by Handle from here on.
    let job = unsafe { Handle::own(CreateJobObjectW(std::ptr::null(), std::ptr::null())) };
    if job.raw().is_null() {
        return Err(last_error("CreateJobObject"));
    }
    let mut limit: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
    limit.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PRIORITY_CLASS | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    limit.BasicLimitInformation.PriorityClass = IDLE_PRIORITY_CLASS;
    // SAFETY: an open job, and the structure of this class with its size.
    if unsafe { SetInformationJobObject(job.raw(), JobObjectExtendedLimitInformation, (&raw const limit).cast(), std::mem::size_of_val(&limit) as u32) } == 0 {
        return Err(last_error("SetInformationJobObject"));
    }
    // SAFETY: a new port, of no file; owned by Handle from here on.
    let port = unsafe { Handle::own(CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1)) };
    if port.raw().is_null() {
        return Err(last_error("CreateIoCompletionPort"));
    }
    let link = JOBOBJECT_ASSOCIATE_COMPLETION_PORT { CompletionKey: job.raw(), CompletionPort: port.raw() };
    // SAFETY: an open job, and the structure of this class with its size; the job keeps its own reference to the port.
    if unsafe { SetInformationJobObject(job.raw(), JobObjectAssociateCompletionPortInformation, (&raw const link).cast(), std::mem::size_of_val(&link) as u32) } == 0 {
        return Err(last_error("SetInformationJobObject"));
    }
    Ok((job, port))
}

// The id of the next process that starts in the job; None after a moment without one, or at anything else it tells.
fn next_started(port: &Handle) -> Option<u32> {
    const JOB_OBJECT_MSG_NEW_PROCESS: u32 = 6;
    let (mut message, mut key, mut data) = (0u32, 0usize, std::ptr::null_mut());
    // SAFETY: an open port and three places of ours to fill.
    let told = unsafe { GetQueuedCompletionStatus(port.raw(), &mut message, &mut key, &mut data, 250) } != 0;
    // A job sends the id where a file would send a pointer.
    (told && message == JOB_OBJECT_MSG_NEW_PROCESS).then_some(data as usize as u32)
}

// Whether a process belongs to the job; one whose id was reused after it ended doesn't.
fn in_job(process: &Handle, job: &Handle) -> bool {
    let mut inside = 0;
    // SAFETY: two open handles and a flag of ours to fill.
    unsafe { IsProcessInJob(process.raw(), job.raw(), &mut inside) != 0 && inside != 0 }
}

// Ends a process that couldn't be put to work, and gives the error of the call that has just failed.
fn abandon(process: &Handle, what: &str) -> String {
    let error = last_error(what);
    // SAFETY: an open process that we started.
    unsafe { TerminateProcess(process.raw(), 1) };
    error
}

// Invoke-LowPriority: runs the program to the end, with no window, and returns its exit code.
pub fn run(program: &str, args: &[&str]) -> Result<u32, String> {
    let line: Vec<String> = std::iter::once(program).chain(args.iter().copied()).map(quote).collect();
    let mut cmd = wide(&line.join(" "));
    let (job, port) = idle_job()?;
    let mut si: STARTUPINFOW = zeroed();
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut pi = PROCESS_INFORMATION { hProcess: std::ptr::null_mut(), hThread: std::ptr::null_mut(), dwProcessId: 0, dwThreadId: 0 };
    // SAFETY: a NUL-terminated command line of ours, which the call may write in, and structures that outlive it.
    if unsafe {
        CreateProcessW(std::ptr::null(), cmd.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 0, CREATE_SUSPENDED | CREATE_NO_WINDOW | IDLE_PRIORITY_CLASS,
            std::ptr::null(), std::ptr::null(), &si, &mut pi)
    } == 0
    {
        return Err(format!("Couldn't start {program}: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: the two handles of the process just started, which are ours to close.
    let (process, thread) = unsafe { (Handle::own(pi.hProcess), Handle::own(pi.hThread)) };
    // Assigned before it runs a single instruction, so nothing it starts can escape the job.
    // SAFETY: an open job and an open process.
    if unsafe { AssignProcessToJobObject(job.raw(), process.raw()) } == 0 {
        return Err(abandon(&process, "AssignProcessToJobObject"));
    }
    lower(&process);
    // SAFETY: the open thread of the process, suspended until now.
    if unsafe { ResumeThread(thread.raw()) } == u32::MAX {
        return Err(abandon(&process, "ResumeThread"));
    }
    // SAFETY: an open process.
    while unsafe { WaitForSingleObject(process.raw(), 0) } != WAIT_OBJECT_0 {
        let child = next_started(&port).and_then(|pid| open_process_for(pid, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION).ok());
        if let Some(child) = child.filter(|c| in_job(c, &job)) {
            lower(&child);
        }
    }
    let mut code = 0u32;
    // SAFETY: an open process and a u32 of ours to fill.
    if unsafe { GetExitCodeProcess(process.raw(), &mut code) } == 0 {
        return Err(last_error("GetExitCodeProcess"));
    }
    Ok(code)
}

const CHUNK: usize = 4 << 20;
const PAGE: usize = 4096;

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
    let mut src = File::from(create_file(source, GENERIC_READ, FILE_SHARE_READ, OPEN_EXISTING, FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN).map_err(|e| e.to_string())?);
    let mut dst = File::from(create_file(dest, GENERIC_WRITE, 0, CREATE_NEW, FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH).map_err(|e| e.to_string())?);
    // Unbuffered reads and writes take whole pages, from memory that starts at one.
    let mut memory = vec![0u8; CHUNK + PAGE];
    let start = memory.as_ptr().align_offset(PAGE);
    let buffer = &mut memory[start..start + CHUNK];
    let mut done = 0u64;
    while done < length {
        let step = Instant::now();
        let want = (CHUNK as u64).min(length - done) as usize;
        let pages = &mut buffer[..want.next_multiple_of(PAGE)];
        if src.read(pages).map_err(|e| e.to_string())? < want {
            return Err("The base disk ended sooner than expected.".to_string());
        }
        let write = Instant::now();
        dst.write_all(pages).map_err(|e| e.to_string())?;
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

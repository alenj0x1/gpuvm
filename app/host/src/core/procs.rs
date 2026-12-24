// Processes: names and memory, a process's command line, and GPU use per process from the "GPU Engine" counters.

use std::collections::HashMap;
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, INVALID_HANDLE_VALUE, WAIT_TIMEOUT};
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::Performance::*;
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};

use crate::win::{open_process, open_process_for, process_arguments, text_of, wide, zeroed, Handle};

pub struct Process {
    pub pid: u32,
    pub name: String,
}

pub fn list() -> Vec<Process> {
    let mut out = Vec::new();
    // SAFETY: plain values; owned by Handle from here on.
    let snap = unsafe { Handle::own(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)) };
    if snap.raw() == INVALID_HANDLE_VALUE {
        return out;
    }
    let mut e: PROCESSENTRY32W = zeroed();
    e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: the open list and a structure of ours that says its size.
    let mut more = unsafe { Process32FirstW(snap.raw(), &mut e) } != 0;
    while more {
        let end = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
        out.push(Process { pid: e.th32ProcessID, name: String::from_utf16_lossy(&e.szExeFile[..end]) });
        // SAFETY: the same.
        more = unsafe { Process32NextW(snap.raw(), &mut e) } != 0;
    }
    out
}

pub fn working_set(pid: u32) -> u64 {
    let Ok(h) = open_process(pid) else { return 0 };
    let mut c: PROCESS_MEMORY_COUNTERS = zeroed();
    c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: an open process and a structure of ours with its size.
    if unsafe { K32GetProcessMemoryInfo(h.raw(), &mut c, c.cb) } == 0 { 0 } else { c.WorkingSetSize as u64 }
}

pub fn alive(pid: u32) -> bool {
    use windows_sys::Win32::System::Threading::{WaitForSingleObject, PROCESS_SYNCHRONIZE};
    let Ok(h) = open_process_for(pid, PROCESS_SYNCHRONIZE) else { return false };
    // Its exit code wouldn't tell: a program can end with the number that stands for one still running.
    // SAFETY: an open process.
    unsafe { WaitForSingleObject(h.raw(), 0) == WAIT_TIMEOUT }
}

/// What a process was started with, its program first, joined by spaces (without the quotes).
pub fn command_line(pid: u32) -> Option<String> {
    process_arguments(open_process(pid).ok()?.raw()).ok().map(|args| args.join(" "))
}

/// The "GPU Engine" counters, open for as long as GpuVM runs.
struct GpuQuery {
    query: isize,
    counter: isize,
}

static GPU: Mutex<Option<GpuQuery>> = Mutex::new(None);

impl GpuQuery {
    fn open() -> Option<GpuQuery> {
        let (mut query, mut counter) = (0isize, 0isize);
        // SAFETY: the live counters, not a log's, and a query of ours to fill.
        if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != ERROR_SUCCESS {
            return None;
        }
        // SAFETY: the open query, a NUL-terminated path and a counter of ours to fill, which goes with the query.
        if unsafe { PdhAddEnglishCounterW(query, wide(r"\GPU Engine(*)\Utilization Percentage").as_ptr(), 0, &mut counter) } != ERROR_SUCCESS {
            // SAFETY: the query opened above, closed once.
            unsafe { PdhCloseQuery(query) };
            return None;
        }
        Some(GpuQuery { query, counter })
    }

    fn collect(&self) -> bool {
        // SAFETY: a query that is never closed.
        unsafe { PdhCollectQueryData(self.query) == ERROR_SUCCESS }
    }

    /// The name and use of each engine in the last two samples.
    fn engines(&self) -> Option<Vec<(String, f64)>> {
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: a counter that is never closed; without a buffer it only says the size it needs, in bytes.
        if unsafe { PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut()) } != PDH_MORE_DATA {
            return None;
        }
        // As u64, so the items are aligned.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // SAFETY: a buffer of at least `size` bytes.
        if unsafe { PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, items) } != ERROR_SUCCESS {
            return None;
        }
        // SAFETY: a filled buffer starts with as many items as it counts.
        let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
        let valid = items.iter().filter(|i| i.FmtValue.CStatus == PDH_CSTATUS_VALID_DATA && !i.szName.is_null());
        // SAFETY: each name is in the same buffer, NUL-terminated, and the value is the double that was asked for.
        Some(valid.map(|i| unsafe { (text_of(i.szName), i.FmtValue.Anonymous.doubleValue) }).collect())
    }
}

// GPU use per process id, summed over its engines (at most 100). The first call only takes the starting sample.
pub fn gpu_by_process() -> HashMap<u32, f64> {
    let mut usage = HashMap::new();
    let mut guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(gpu) = guard.as_ref() else {
        *guard = GpuQuery::open();
        if let Some(gpu) = guard.as_ref() {
            gpu.collect();
        }
        return usage;
    };
    if !gpu.collect() {
        return usage;
    }
    for (name, percent) in gpu.engines().unwrap_or_default() {
        let Some(pid) = name.strip_prefix("pid_").and_then(|r| r.split('_').next()).and_then(|p| p.parse::<u32>().ok()) else { continue };
        let total = usage.entry(pid).or_insert(0.0);
        *total = f64::min(100.0, *total + percent);
    }
    usage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_listed_alive_with_its_memory_and_command_line() {
        let me = std::process::id();
        let exe = std::env::current_exe().unwrap();
        let listed = list().into_iter().find(|p| p.pid == me).expect("this process");
        assert!(exe.file_name().unwrap().to_string_lossy().eq_ignore_ascii_case(&listed.name), "{}", listed.name);
        assert!(alive(me) && working_set(me) > 0);
        let line = command_line(me).unwrap();
        assert!(line.to_lowercase().contains(&listed.name.to_lowercase()), "{line}");
        assert!(!alive(0) && working_set(0) == 0 && command_line(0).is_none());
    }

    #[test]
    fn a_program_that_ended_isnt_alive_whatever_it_said() {
        let mut child = std::process::Command::new("cmd.exe").args(["/c", "exit 259"]).spawn().unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(259));
        // `child` still holds the process, so its id is still its own.
        assert!(!alive(child.id()));
    }
}

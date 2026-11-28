// Processes: names and memory, a process's command line, and GPU use per process from the "GPU Engine" counters.

use std::collections::HashMap;
use std::sync::Mutex;

use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
use windows_sys::Win32::Foundation::{CloseHandle, UNICODE_STRING};
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::Performance::*;
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

use crate::win::wide;

pub struct Process {
    pub pid: u32,
    pub name: String,
}

pub fn list() -> Vec<Process> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let end = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            out.push(Process { pid: e.th32ProcessID, name: String::from_utf16_lossy(&e.szExeFile[..end]) });
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

pub fn working_set(pid: u32) -> u64 {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return 0;
        }
        let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = K32GetProcessMemoryInfo(h, &mut c, c.cb);
        CloseHandle(h);
        if ok == 0 { 0 } else { c.WorkingSetSize as u64 }
    }
}

pub fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::STILL_ACTIVE;
    use windows_sys::Win32::System::Threading::GetExitCodeProcess;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code);
        CloseHandle(h);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

pub fn command_line(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = vec![0u64; 4096];
        let mut len = 0u32;
        let status = NtQueryInformationProcess(h, ProcessCommandLineInformation, buf.as_mut_ptr() as *mut _, (buf.len() * 8) as u32, &mut len);
        CloseHandle(h);
        if status != 0 {
            return None;
        }
        let s = &*(buf.as_ptr() as *const UNICODE_STRING);
        if s.Buffer.is_null() {
            return None;
        }
        Some(String::from_utf16_lossy(std::slice::from_raw_parts(s.Buffer, s.Length as usize / 2)))
    }
}

struct GpuQuery {
    query: isize,
    counter: isize,
}
unsafe impl Send for GpuQuery {}

static GPU: Mutex<Option<GpuQuery>> = Mutex::new(None);

// GPU use per process id, summed over its engines (at most 100). The first call only takes the starting sample.
pub fn gpu_by_process() -> HashMap<u32, f64> {
    let mut usage = HashMap::new();
    let mut guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        if guard.is_none() {
            let (mut query, mut counter) = (0isize, 0isize);
            if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                return usage;
            }
            if PdhAddEnglishCounterW(query, wide(r"\GPU Engine(*)\Utilization Percentage").as_ptr(), 0, &mut counter) != 0 {
                PdhCloseQuery(query);
                return usage;
            }
            PdhCollectQueryData(query);
            *guard = Some(GpuQuery { query, counter });
            return usage;
        }
        let q = guard.as_ref().unwrap();
        if PdhCollectQueryData(q.query) != 0 {
            return usage;
        }
        let (mut size, mut count) = (0u32, 0u32);
        if PdhGetFormattedCounterArrayW(q.counter, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut()) != PDH_MORE_DATA {
            return usage;
        }
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        if PdhGetFormattedCounterArrayW(q.counter, PDH_FMT_DOUBLE, &mut size, &mut count, items) != 0 {
            return usage;
        }
        for item in std::slice::from_raw_parts(items, count as usize) {
            if item.FmtValue.CStatus != 0 || item.szName.is_null() {
                continue;
            }
            let mut n = 0;
            while *item.szName.add(n) != 0 {
                n += 1;
            }
            let name = String::from_utf16_lossy(std::slice::from_raw_parts(item.szName, n));
            let Some(pid) = name.strip_prefix("pid_").and_then(|r| r.split('_').next()).and_then(|p| p.parse::<u32>().ok()) else { continue };
            let total = usage.entry(pid).or_insert(0.0);
            *total = f64::min(100.0, *total + item.FmtValue.Anonymous.doubleValue);
        }
    }
    usage
}

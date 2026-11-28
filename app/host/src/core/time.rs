// Times written the way .NET's ToString('o') writes a local DateTime: 2026-10-26T22:32:08.0360944-05:00.

use std::time::SystemTime;

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime};

const UNIX_TO_FILETIME: u64 = 116_444_736_000_000_000;

fn ticks_of(t: SystemTime) -> u64 {
    match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => UNIX_TO_FILETIME + d.as_nanos() as u64 / 100,
        Err(_) => 0,
    }
}

fn to_system(ticks: u64) -> SYSTEMTIME {
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { FileTimeToSystemTime(&ft, &mut st) };
    st
}

fn to_ticks(st: &SYSTEMTIME) -> u64 {
    let mut ft = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    unsafe { SystemTimeToFileTime(st, &mut ft) };
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

pub fn local_iso(t: SystemTime) -> String {
    let utc = ticks_of(t);
    let mut local = unsafe { std::mem::zeroed() };
    unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &to_system(utc), &mut local) };
    let local_ticks = to_ticks(&local) + utc % 10_000;
    let offset_min = (local_ticks as i64 - utc as i64) / 600_000_000;
    let (sign, off) = if offset_min < 0 { ('-', -offset_min) } else { ('+', offset_min) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:07}{}{:02}:{:02}",
        local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond, local_ticks % 10_000_000, sign, off / 60, off % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_every_tick() {
        let t = SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(1_795_800_000_123_456_700);
        let s = local_iso(t);
        assert_eq!(s.len(), 33);
        assert_eq!(&s[19..27], ".1234567");
    }
}

// Times written the way .NET's ToString('o') writes a local DateTime: 2026-10-26T22:32:08.0360944-05:00.

use std::time::SystemTime;

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime};
use crate::win::zeroed;

const UNIX_TO_FILETIME: u64 = 116_444_736_000_000_000;

fn ticks_of(t: SystemTime) -> u64 {
    match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => UNIX_TO_FILETIME + d.as_nanos() as u64 / 100,
        Err(_) => 0,
    }
}

fn to_system(ticks: u64) -> SYSTEMTIME {
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut st: SYSTEMTIME = zeroed();
    // SAFETY: two structures of ours; one that can't be converted leaves the zeros.
    unsafe { FileTimeToSystemTime(&ft, &mut st) };
    st
}

fn to_ticks(st: &SYSTEMTIME) -> u64 {
    let mut ft = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: the same.
    unsafe { SystemTimeToFileTime(st, &mut ft) };
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

pub fn local_iso(t: SystemTime) -> String {
    let utc = ticks_of(t);
    let mut local = zeroed();
    // SAFETY: the same; without a time zone it takes this PC's.
    unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &to_system(utc), &mut local) };
    let local_ticks = to_ticks(&local) + utc % 10_000;
    let offset_min = (local_ticks as i64 - utc as i64) / 600_000_000;
    let (sign, off) = if offset_min < 0 { ('-', -offset_min) } else { ('+', offset_min) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:07}{}{:02}:{:02}",
        local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond, local_ticks % 10_000_000, sign, off / 60, off % 60
    )
}

// A UTC DateTime's ToString('o'): 2026-11-28T03:32:08.0360944Z.
pub fn utc_iso(t: SystemTime) -> String {
    let utc = ticks_of(t);
    let s = to_system(utc);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:07}Z", s.wYear, s.wMonth, s.wDay, s.wHour, s.wMinute, s.wSecond, utc % 10_000_000)
}

fn digits(s: &str) -> Option<i64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

// Days from 0001-01-01 to the given date (proleptic Gregorian), for ordering times written in different offsets.
fn days(y: i64, m: i64, d: i64) -> i64 {
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d
}

// An ISO 8601 time (2026-11-27T21:21:18.4332526-05:00, or ending in Z) as UTC ticks; without an offset, as written.
pub fn utc_ticks(s: &str) -> Option<i64> {
    let (date, rest) = s.split_once('T')?;
    let mut d = date.split('-');
    let (y, mo, da) = (digits(d.next()?)?, digits(d.next()?)?, digits(d.next()?)?);
    let (clock, offset) = if let Some(c) = rest.strip_suffix('Z') {
        (c, 0)
    } else if let Some(i) = rest.rfind(['+', '-']) {
        let (c, o) = rest.split_at(i);
        let (h, m) = o[1..].split_once(':')?;
        let minutes = digits(h)? * 60 + digits(m)?;
        (c, if o.starts_with('-') { -minutes } else { minutes })
    } else {
        (rest, 0)
    };
    let (hms, frac) = clock.split_once('.').unwrap_or((clock, ""));
    let mut t = hms.split(':');
    let (h, mi, se) = (digits(t.next()?)?, digits(t.next()?)?, digits(t.next()?)?);
    let frac_ticks = if frac.is_empty() { 0 } else { digits(&format!("{frac:0<7}")[..7])? };
    let secs = days(y, mo, da) * 86_400 + h * 3600 + mi * 60 + se - offset * 60;
    Some(secs * 10_000_000 + frac_ticks)
}

pub fn now_ticks() -> i64 {
    let unix = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos() as i64 / 100).unwrap_or(0);
    days(1970, 1, 1) * 86_400 * 10_000_000 + unix
}

pub const MINUTE: i64 = 600_000_000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_is_on_the_same_scale() {
        let ticks = utc_ticks("2026-01-01T00:00:00Z").unwrap();
        assert!(now_ticks() > ticks);
    }

    #[test]
    fn orders_times_in_any_offset() {
        let a = utc_ticks("2026-11-27T21:21:18.4332526-05:00").unwrap();
        let b = utc_ticks("2026-11-28T02:21:18.4332526Z").unwrap();
        assert_eq!(a, b);
        assert!(utc_ticks("2026-11-28T02:21:19Z").unwrap() > b);
        assert!(utc_ticks("yesterday").is_none());
    }

    #[test]
    fn keeps_every_tick() {
        let t = SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(1_795_800_000_123_456_700);
        let s = local_iso(t);
        assert_eq!(s.len(), 33);
        assert_eq!(&s[19..27], ".1234567");
    }
}

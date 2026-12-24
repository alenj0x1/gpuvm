use std::io::Write;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::System::Registry::*;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn wstr(w: &[u16]) -> String {
    let n = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..n])
}

pub fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

pub fn iso_now() -> String {
    // days -> civil date (Howard Hinnant's algorithm)
    let s = (now_ms() / 1000) as i64;
    let (days, rem) = (s.div_euclid(86400), s.rem_euclid(86400));
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem / 60 % 60, rem % 60)
}

pub struct Log {
    path: Option<std::path::PathBuf>,
    file: Option<std::fs::File>,
    size: u64,
}

const MAX: u64 = 1 << 20;

pub static LOG: Mutex<Log> = Mutex::new(Log { path: None, file: None, size: 0 });

pub fn log_to(path: &std::path::Path) {
    let mut l = LOG.lock().unwrap();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    l.size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    l.file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok();
    l.path = Some(path.to_path_buf());
}

/// Control characters (newlines included) as \u escapes: text from the helper or the guest can't forge log lines.
pub fn escape_controls(msg: &str) -> String {
    let mut o = String::with_capacity(msg.len());
    for c in msg.chars() {
        if c.is_control() {
            o.push_str(&format!("\\u{:04x}", c as u32));
        } else {
            o.push(c);
        }
    }
    o
}

pub fn log(msg: &str) {
    let line = format!("{} {}\n", iso_now(), escape_controls(&msg.chars().take(2000).collect::<String>()));
    let mut l = match LOG.lock() {
        Ok(l) => l,
        Err(p) => p.into_inner(),
    };
    if l.path.is_none() {
        eprint!("{line}");
        return;
    }
    if l.size + line.len() as u64 > MAX {
        let p = l.path.clone().unwrap();
        l.file = None;
        let _ = std::fs::rename(&p, p.with_extension("old"));
        l.file = std::fs::OpenOptions::new().create(true).append(true).open(&p).ok();
        l.size = 0;
    }
    if let Some(f) = l.file.as_mut() {
        let _ = f.write_all(line.as_bytes());
        l.size += line.len() as u64;
    }
}

#[macro_export]
macro_rules! logf {
    ($($a:tt)*) => { $crate::util::log(&format!($($a)*)) };
}

/// A value under HKLM of one of the types allowed, when it fits in `max` UTF-16 units, its NUL included.
pub fn reg_read(key: &str, value: &str, types: REG_ROUTINE_FLAGS, max: usize) -> Option<(REG_VALUE_TYPE, Vec<u16>)> {
    let (k, v) = (wide(key), wide(value));
    let mut buf = vec![0u16; max];
    let mut len = (max * 2) as u32;
    let mut ty = REG_VALUE_TYPE::default();
    // SAFETY: NUL-terminated names, and a buffer valid for the size given, in bytes.
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), types, Some(&mut ty), Some(buf.as_mut_ptr().cast()), Some(&mut len)) }.ok().ok()?;
    Some((ty, buf))
}

pub fn reg_delete(key: &str, value: &str) -> windows::core::Result<()> {
    let (k, v) = (wide(key), wide(value));
    // SAFETY: NUL-terminated names that outlive the call.
    unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr())) }.ok()
}

pub fn reg_hklm(key: &str, value: &str) -> Option<String> {
    let (ty, buf) = reg_read(key, value, RRF_RT_REG_SZ | RRF_RT_REG_DWORD, 512)?;
    if ty == REG_DWORD {
        return Some(u32::from_le_bytes([buf[0] as u8, (buf[0] >> 8) as u8, buf[1] as u8, (buf[1] >> 8) as u8]).to_string());
    }
    Some(wstr(&buf))
}

pub fn os_info() -> (String, String) {
    const CV: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let product = reg_hklm(CV, "ProductName").unwrap_or_else(|| "Windows".into());
    let build = reg_hklm(CV, "CurrentBuild").unwrap_or_default();
    // Windows 11 still says "Windows 10" in ProductName; the build number tells.
    let product = if build.parse::<u32>().unwrap_or(0) >= 22000 { product.replace("Windows 10", "Windows 11") } else { product };
    let os = format!(
        "{} {} ({}.{})",
        product,
        reg_hklm(CV, "DisplayVersion").unwrap_or_default(),
        build,
        reg_hklm(CV, "UBR").unwrap_or_default()
    );
    (os, ui_language())
}

fn ui_language() -> String {
    use windows::Win32::Globalization::*;
    let mut b = [0u16; 85];
    // SAFETY: a buffer passed with its length; the language is a plain value.
    let n = unsafe { LCIDToLocaleName(GetUserDefaultUILanguage() as u32, Some(&mut b), 0) };
    if n > 0 { wstr(&b) } else { String::new() }
}

pub fn random<const N: usize>() -> [u8; N] {
    use windows::Win32::Security::Cryptography::*;
    let mut b = [0u8; N];
    // SAFETY: a buffer passed with its length; the flag asks for the system's generator, so no provider is needed.
    unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().expect("BCryptGenRandom");
    b
}

#[cfg(test)]
mod tests {
    #[test]
    fn log_lines_cant_be_forged() {
        assert_eq!(super::escape_controls("a\nb\r\u{1b}[31m"), "a\\u000ab\\u000d\\u001b[31m");
        assert_eq!(super::escape_controls("ñ ok"), "ñ ok");
    }

    #[test]
    fn texts_and_numbers_are_read_from_the_registry() {
        let cv = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        assert!(super::reg_hklm(cv, "CurrentBuild").unwrap().parse::<u32>().unwrap() >= 10240);
        assert_eq!(super::reg_hklm(cv, "CurrentMajorVersionNumber").as_deref(), Some("10"));
        assert_eq!(super::reg_hklm(cv, "gpuvm-no-such-value"), None);
        assert!(super::reg_read(cv, "CurrentBuild", super::RRF_RT_REG_SZ, 2).is_none(), "it doesn't fit");
    }
}

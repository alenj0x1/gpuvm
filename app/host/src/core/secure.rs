// Passwords kept in GpuVM's state files the way ConvertFrom-SecureString writes them: DPAPI for the current user over
// the UTF-16 text, as lowercase hex. ConvertTo-SecureString reads them back.

use std::io;

use windows_sys::Win32::Security::Cryptography::*;
use zeroize::Zeroizing;

use crate::win::{wide, Local};

pub fn protect(text: &str) -> Result<String, String> {
    // Room for all of it from the start: growing would leave copies behind.
    let mut bytes = Zeroizing::new(Vec::with_capacity(text.len() * 2));
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    match dpapi_protect(&bytes, Some(""), &[], CRYPTPROTECT_UI_FORBIDDEN) {
        Ok(p) => Ok(crate::wire::hex(&p)),
        Err(e) => Err(crate::win::failed("CryptProtectData", &e)),
    }
}

pub fn unprotect(hex: &str) -> Result<String, String> {
    if hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("The saved password can't be read.".into());
    }
    let data: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let Ok(plain) = dpapi_unprotect(&data, &[]) else {
        return Err("The saved password can't be read.".into());
    };
    let units: Zeroizing<Vec<u16>> = Zeroizing::new(plain.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect());
    Ok(String::from_utf16_lossy(&units))
}

/// `data` encrypted by Windows for the current user, or for this PC with `CRYPTPROTECT_LOCAL_MACHINE` in `flags`. The
/// same `entropy` (none when empty) opens it again.
pub fn dpapi_protect(data: &[u8], description: Option<&str>, entropy: &[u8], flags: u32) -> io::Result<Zeroizing<Vec<u8>>> {
    let description = description.map(wide);
    let description = description.as_ref().map_or(std::ptr::null(), |d| d.as_ptr());
    let (data, entropy) = (lent(data)?, lent(entropy)?);
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    // SAFETY: a NUL-terminated text or null, and blobs over slices alive during the call, which it only reads.
    let ok = unsafe { CryptProtectData(&data, description, optional(&entropy), std::ptr::null(), std::ptr::null(), flags, &mut out) };
    // SAFETY: `out` is as the call left it.
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { taken(out) }) }
}

/// What `dpapi_protect` encrypted.
pub fn dpapi_unprotect(data: &[u8], entropy: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
    let (data, entropy) = (lent(data)?, lent(entropy)?);
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    // SAFETY: blobs over slices alive during the call, which it only reads; no description is asked for.
    let ok = unsafe { CryptUnprotectData(&data, std::ptr::null_mut(), optional(&entropy), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) };
    // SAFETY: `out` is as the call left it.
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { taken(out) }) }
}

/// A blob over `data`, for a call that only reads it.
fn lent(data: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
    let len = u32::try_from(data.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    Ok(CRYPT_INTEGER_BLOB { cbData: len, pbData: data.as_ptr().cast_mut() })
}

fn optional(blob: &CRYPT_INTEGER_BLOB) -> *const CRYPT_INTEGER_BLOB {
    if blob.cbData == 0 { std::ptr::null() } else { blob }
}

/// A copy of what DPAPI gave; its own memory is wiped and freed.
///
/// # Safety
/// `out` is what a successful DPAPI call wrote, not freed yet.
unsafe fn taken(out: CRYPT_INTEGER_BLOB) -> Zeroizing<Vec<u8>> {
    // SAFETY: the caller promises LocalFree's memory that nobody else frees.
    let memory = unsafe { Local::new(out.pbData) };
    if memory.as_ptr().is_null() {
        return Zeroizing::default();
    }
    // SAFETY: `cbData` bytes that DPAPI wrote, only ours until `memory` is dropped.
    let bytes = unsafe { std::slice::from_raw_parts_mut(memory.as_ptr(), out.cbData as usize) };
    let copy = Zeroizing::new(bytes.to_vec());
    zeroize::Zeroize::zeroize(bytes);
    copy
}

// New-RandomPassword: 24 characters from an alphabet without look-alikes.
/// Every text in a value zeroed in place, once what carried a password was used.
pub fn wipe_value(v: &mut serde_json::Value) {
    use serde_json::Value;
    use zeroize::Zeroize;
    match v {
        Value::String(s) => s.zeroize(),
        Value::Array(a) => a.iter_mut().for_each(wipe_value),
        Value::Object(o) => o.values_mut().for_each(wipe_value),
        _ => {}
    }
}

pub fn random_password() -> String {
    const ALPHABET: &[u8] = b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    password_from(ALPHABET, 24, || crate::wire::random::<32>())
}

// A machine's Windows password: 32 characters (about 186 bits), with lower and upper case letters and digits, so it
// passes Windows' complexity rule when a machine has it on.
pub fn windows_password() -> String {
    const ALPHABET: &[u8] = b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    loop {
        let p = password_from(ALPHABET, 32, crate::wire::random::<32>);
        if complex(&p) {
            return p;
        }
    }
}

fn complex(p: &str) -> bool {
    p.bytes().any(|b| b.is_ascii_lowercase()) && p.bytes().any(|b| b.is_ascii_uppercase()) && p.bytes().any(|b| b.is_ascii_digit())
}

// Every character equally likely: bytes at or above the largest multiple of the alphabet's size are dropped.
fn password_from(alphabet: &[u8], len: usize, mut random: impl FnMut() -> [u8; 32]) -> String {
    let limit = 256 - 256 % alphabet.len();
    let mut out = String::with_capacity(len);
    while out.len() < len {
        for b in random() {
            if (b as usize) < limit && out.len() < len {
                out.push(alphabet[b as usize % alphabet.len()] as char);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_and_reads_back() {
        let hex = protect("pässword").unwrap();
        assert!(hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(unprotect(&hex).unwrap(), "pässword");
        assert!(unprotect("zz").is_err());
        let p = random_password();
        assert_eq!(p.len(), 24);
        assert!(!p.contains(['l', 'I', 'O', '0', '1']));
    }

    #[test]
    fn dpapi_opens_only_what_it_protected_with_the_same_entropy() {
        for data in [&b"secret"[..], &[7; 32], &[]] {
            let protected = dpapi_protect(data, None, b"gpuvm", CRYPTPROTECT_UI_FORBIDDEN).unwrap();
            assert_eq!(*dpapi_unprotect(&protected, b"gpuvm").unwrap(), data);
            assert!(dpapi_unprotect(&protected, b"other").is_err() && dpapi_unprotect(&protected, &[]).is_err());
        }
        assert!(dpapi_unprotect(b"not protected", &[]).is_err());
    }

    #[test]
    fn a_used_value_keeps_no_text() {
        let mut v = serde_json::json!({ "user": "gpuvm", "password": { "old": "OldOne" }, "list": ["x"], "n": 2 });
        wipe_value(&mut v);
        assert_eq!(v, serde_json::json!({ "user": "", "password": { "old": "" }, "list": [""], "n": 2 }));
    }

    #[test]
    fn a_windows_password_is_long_mixed_and_never_repeats() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            let p = windows_password();
            assert_eq!(p.len(), 32);
            assert!(complex(&p), "{p}");
            assert!(p.bytes().all(|b| b.is_ascii_alphanumeric()) && !p.contains(['l', 'I', 'O', '0', '1']));
            assert!(seen.insert(p));
        }
        // 32 characters from 57: log2(57) * 32 bits.
        assert!((57f64).log2() * 32.0 > 180.0);
        assert!(!complex("abcdefgh") && !complex("ABCD1234") && complex("aB3"));
    }

    // Every byte value fed once: with plain modulo the first 256 % 57 = 28 letters came up 5 times and the rest 4.
    #[test]
    fn every_password_character_is_equally_likely() {
        let alphabet = b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let mut next = 0u8;
        let bytes = || std::array::from_fn::<u8, 32, _>(|_| { let b = next; next = next.wrapping_add(1); b });
        let text = password_from(alphabet, 57 * 4, bytes);
        for c in alphabet {
            assert_eq!(text.bytes().filter(|b| b == c).count(), 4, "{}", *c as char);
        }
    }
}

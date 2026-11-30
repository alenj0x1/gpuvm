// Passwords kept in GpuVM's state files the way ConvertFrom-SecureString writes them: DPAPI for the current user over
// the UTF-16 text, as lowercase hex. ConvertTo-SecureString reads them back.

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::*;

pub fn protect(text: &str) -> Result<String, String> {
    let mut bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let input = CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_mut_ptr() };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let description = crate::win::wide("");
    let ok = unsafe { CryptProtectData(&input, description.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output) };
    bytes.iter_mut().for_each(|b| *b = 0);
    if ok == 0 {
        return Err(crate::win::last_error("CryptProtectData"));
    }
    let hex = crate::wire::hex(unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) });
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(hex)
}

pub fn unprotect(hex: &str) -> Result<String, String> {
    if hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("The saved password can't be read.".into());
    }
    let data: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    if unsafe { CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output) } == 0 {
        return Err("The saved password can't be read.".into());
    }
    let plain = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let units: Vec<u16> = plain.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    unsafe {
        std::ptr::write_bytes(output.pbData, 0, output.cbData as usize);
        LocalFree(output.pbData.cast());
    }
    Ok(String::from_utf16_lossy(&units))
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

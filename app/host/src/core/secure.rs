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

#[cfg(test)]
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
pub fn random_password() -> String {
    const ALPHABET: &[u8] = b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    crate::wire::random::<24>().iter().map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char).collect()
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
}

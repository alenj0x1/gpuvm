// The registry's machine-wide values.

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS};

use super::wide;

/// A text of HKEY_LOCAL_MACHINE of the types `flags` takes (RRF_RT_...), up to 519 characters.
pub fn machine_text(key: &str, value: &str, flags: REG_ROUTINE_FLAGS) -> Option<String> {
    let mut buf = [0u16; 520];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: NUL-terminated names, and a buffer of `size` bytes, of which Windows says how many it wrote.
    let code = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, wide(key).as_ptr(), wide(value).as_ptr(), flags, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) };
    (code == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buf[..size as usize / 2]).trim_end_matches('\0').to_string())
}

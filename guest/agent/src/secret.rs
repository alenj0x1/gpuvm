//! K is refused unless only SYSTEM and Administrators can reach it: any other reader could pose as the agent.
use crate::util::wide;
use crate::win::Local;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;

pub const DIR: &str = r"C:\ProgramData\GpuVM\Agent";
pub const FILE: &str = r"C:\ProgramData\GpuVM\Agent\secret";

/// # Safety
/// `sid` is null or points at a valid SID.
unsafe fn trusted(sid: PSID) -> bool {
    // SAFETY: not null, so what the caller promises.
    !sid.is_invalid() && unsafe { IsWellKnownSid(sid, WinLocalSystemSid).as_bool() || IsWellKnownSid(sid, WinBuiltinAdministratorsSid).as_bool() }
}

pub fn check_acl(path: &str) -> Result<(), String> {
    let w = wide(path);
    // SAFETY: a NUL-terminated path that outlives the call.
    let attrs = unsafe { GetFileAttributesW(PCWSTR(w.as_ptr())) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        return Err(format!("{path} is missing"));
    }
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(format!("{path} is a link"));
    }
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: a NUL-terminated path and places for the three answers, all outliving the call.
    let r = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(w.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            &mut sd,
        )
    };
    if r.is_err() {
        return Err(format!("{path}: can't read its security ({})", r.0));
    }
    // SAFETY: a successful call leaves a descriptor for this caller to free with LocalFree; `owner` and `dacl` point into it.
    let _descriptor = unsafe { Local::own(sd.0) };
    // SAFETY: null when the file has no owner, or a SID in the descriptor, still alive.
    if !unsafe { trusted(owner) } {
        return Err(format!("{path} is owned by someone other than SYSTEM or Administrators"));
    }
    if dacl.is_null() {
        return Err(format!("{path} has no DACL (everyone has access)"));
    }
    let mut info = ACL_SIZE_INFORMATION::default();
    // SAFETY: an ACL in the descriptor, still alive, and the structure this class writes, with its size.
    unsafe { GetAclInformation(dacl, (&raw mut info).cast(), std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32, AclSizeInformation) }
        .map_err(|e| format!("{path}: {e}"))?;
    for i in 0..info.AceCount {
        let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: the same ACL, and an index below its count.
        unsafe { GetAce(dacl, i, &mut ace) }.map_err(|e| format!("{path}: {e}"))?;
        // SAFETY: every ACE starts with its header, in the descriptor.
        match unsafe { (*ace.cast::<ACE_HEADER>()).AceType } {
            1 => {} // ACCESS_DENIED_ACE_TYPE
            0 => { // ACCESS_ALLOWED_ACE_TYPE
                // SAFETY: the type says it is an ACCESS_ALLOWED_ACE, whose SID starts at SidStart and goes on after it.
                if !unsafe { trusted(PSID((&raw mut (*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart).cast())) } {
                    return Err(format!("{path} grants access to an account other than SYSTEM or Administrators"));
                }
            }
            t => return Err(format!("{path} has an ACE of type {t} the agent doesn't accept")),
        }
    }
    Ok(())
}

pub fn load() -> Result<[u8; 32], String> {
    check_acl(DIR)?;
    check_acl(FILE)?;
    let raw = std::fs::read(Path::new(FILE)).map_err(|e| format!("{FILE}: {e}"))?;
    if raw.len() == 32 {
        let mut k = [0u8; 32];
        k.copy_from_slice(&raw);
        return Ok(k);
    }
    let text = String::from_utf8_lossy(&raw).trim().to_ascii_lowercase();
    match crate::proto::unhex(&text) {
        Some(v) if v.len() == 32 => {
            let mut k = [0u8; 32];
            k.copy_from_slice(&v);
            Ok(k)
        }
        _ => Err(format!("{FILE} must hold 32 bytes (raw or 64 hex characters), it has {}", raw.len())),
    }
}

pub const VMID_FILE: &str = r"C:\ProgramData\GpuVM\Agent\vmid";

/// The machine id GpuVM wrote for machines without KVP (HCS); protected like the secret, since a forged id would
/// only make the handshake fail, but a readable folder must not let others plant it.
pub fn load_vm_id() -> Result<String, String> {
    check_acl(DIR)?;
    check_acl(VMID_FILE)?;
    let text = std::fs::read_to_string(VMID_FILE).map_err(|e| format!("{VMID_FILE}: {e}"))?;
    Ok(text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::check_acl;

    #[test]
    fn only_what_system_and_administrators_alone_reach_passes() {
        assert!(check_acl(r"C:\gpuvm-no-such-file").unwrap_err().ends_with("is missing"));
        // Users read Windows' own programs, and TrustedInstaller owns them.
        assert!(check_acl(r"C:\Windows\System32\ntdll.dll").unwrap_err().contains("owned by someone other"));
        // SYSTEM owns the folder of the users' profiles, and everyone reads it.
        assert!(check_acl(r"C:\Users").unwrap_err().contains("grants access to an account other"));
    }
}

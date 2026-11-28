// A disk file made again at a disk's path keeps the old one's explicit Allow entries.

use std::path::Path;

use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS};
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::*;

use crate::win::wide_path;

const ACCESS_ALLOWED_ACE_TYPE: u32 = 0;

pub fn copy_allow_entries(from: &Path, to: &Path) -> Result<(), String> {
    unsafe {
        let (mut src_acl, mut src_sd) = (std::ptr::null_mut(), std::ptr::null_mut());
        let r = GetNamedSecurityInfoW(wide_path(from).as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), &mut src_acl, std::ptr::null_mut(), &mut src_sd);
        if r != ERROR_SUCCESS {
            return Err(format!("{}: security read failed ({r})", from.display()));
        }
        let mut entries: Vec<EXPLICIT_ACCESS_W> = Vec::new();
        if !src_acl.is_null() {
            for i in 0..(*src_acl).AceCount as u32 {
                let mut ace = std::ptr::null_mut();
                if GetAce(src_acl, i, &mut ace) == 0 {
                    continue;
                }
                let header = &*(ace as *const ACE_HEADER);
                if header.AceType as u32 != ACCESS_ALLOWED_ACE_TYPE || header.AceFlags as u32 & INHERITED_ACE != 0 {
                    continue;
                }
                let allowed = &*(ace as *const ACCESS_ALLOWED_ACE);
                entries.push(EXPLICIT_ACCESS_W {
                    grfAccessPermissions: allowed.Mask,
                    grfAccessMode: GRANT_ACCESS,
                    grfInheritance: NO_INHERITANCE,
                    Trustee: TRUSTEE_W {
                        pMultipleTrustee: std::ptr::null_mut(),
                        MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                        TrusteeForm: TRUSTEE_IS_SID,
                        TrusteeType: TRUSTEE_IS_UNKNOWN,
                        ptstrName: std::ptr::addr_of!(allowed.SidStart) as *mut u16,
                    },
                });
            }
        }
        let result = (|| {
            if entries.is_empty() {
                return Ok(());
            }
            let (mut dst_acl, mut dst_sd) = (std::ptr::null_mut(), std::ptr::null_mut());
            let target = wide_path(to);
            let r = GetNamedSecurityInfoW(target.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), &mut dst_acl, std::ptr::null_mut(), &mut dst_sd);
            if r != ERROR_SUCCESS {
                return Err(format!("{}: security read failed ({r})", to.display()));
            }
            let mut merged = std::ptr::null_mut();
            let r = SetEntriesInAclW(entries.len() as u32, entries.as_ptr(), dst_acl, &mut merged);
            let out = if r != ERROR_SUCCESS {
                Err(format!("{}: entries not merged ({r})", to.display()))
            } else {
                let r = SetNamedSecurityInfoW(target.as_ptr() as *mut u16, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), merged, std::ptr::null());
                LocalFree(merged as _);
                if r == ERROR_SUCCESS { Ok(()) } else { Err(format!("{}: security write failed ({r})", to.display())) }
            };
            LocalFree(dst_sd);
            out
        })();
        LocalFree(src_sd);
        result
    }
}

const ADMIN_SIDS: &[&str] = &["S-1-5-32-544", "S-1-5-18"];
// WriteData, AppendData, WriteEA, DeleteChild, WriteAttributes, Delete, WRITE_DAC, WRITE_OWNER, GENERIC_ALL, GENERIC_WRITE.
const WRITE_RIGHTS: u32 = 0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x10000 | 0x40000 | 0x80000 | 0x1000_0000 | 0x4000_0000;
const ROOT_SDDL: &str = "O:BAD:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)";

fn sid_text(sid: PSID) -> String {
    let mut s = std::ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut s) } == 0 {
        return String::new();
    }
    let len = (0..).take_while(|&i| unsafe { *s.add(i) } != 0).count();
    let out = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(s, len) });
    unsafe { LocalFree(s as _) };
    out
}

// Owned by Administrators or SYSTEM, protected, and nobody else may write.
fn root_acl_ok(path: &Path) -> bool {
    unsafe {
        let (mut owner, mut dacl, mut sd) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        if GetNamedSecurityInfoW(wide_path(path).as_ptr(), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, &mut owner, std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut sd) != ERROR_SUCCESS {
            return false;
        }
        let mut control = 0u16;
        let mut revision = 0u32;
        GetSecurityDescriptorControl(sd, &mut control, &mut revision);
        let mut ok = ADMIN_SIDS.contains(&sid_text(owner).as_str()) && control & SE_DACL_PROTECTED != 0 && !dacl.is_null();
        if ok {
            for i in 0..(*dacl).AceCount as u32 {
                let mut ace = std::ptr::null_mut();
                if GetAce(dacl, i, &mut ace) == 0 {
                    continue;
                }
                let header = &*(ace as *const ACE_HEADER);
                if header.AceType as u32 != ACCESS_ALLOWED_ACE_TYPE {
                    continue;
                }
                let allowed = &*(ace as *const ACCESS_ALLOWED_ACE);
                let sid = sid_text(std::ptr::addr_of!(allowed.SidStart) as PSID);
                if !ADMIN_SIDS.contains(&sid.as_str()) && allowed.Mask & WRITE_RIGHTS != 0 {
                    ok = false;
                }
            }
        }
        LocalFree(sd);
        ok
    }
}

// Protect-GpuVMSharedFolder: only Administrators and SYSTEM, nothing inherited (one machine's worker can't read another's
// template or shared disk).
pub fn protect_shared(path: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(path).map(|m| {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }).map_err(|e| format!("{}: {e}", path.display()))? {
        return Err(format!("{} is a link; GpuVM doesn't use it.", path.display()));
    }
    unsafe {
        let mut sd = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(crate::win::wide(ROOT_SDDL).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 {
            return Err(format!("Couldn't set the permissions of {}.", path.display()));
        }
        let (mut dacl, mut present, mut defaulted) = (std::ptr::null_mut(), 0, 0);
        GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted);
        let r = SetNamedSecurityInfoW(wide_path(path).as_ptr() as *mut u16, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(), std::ptr::null_mut(), dacl, std::ptr::null());
        LocalFree(sd);
        if r != ERROR_SUCCESS {
            return Err(format!("Couldn't set the permissions of {}.", path.display()));
        }
    }
    Ok(())
}

// Initialize-GpuVMRoot: the folder exists, isn't a link, and only Administrators and SYSTEM write to it.
pub fn init_root(path: &Path) -> Result<(), String> {
    let shown = path.display();
    std::fs::create_dir_all(path).map_err(|e| format!("{shown}: {e}"))?;
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{shown}: {e}"))?;
    if meta.file_type().is_symlink() || {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    } {
        return Err(format!("{shown} is a link to another folder; GpuVM won't use it. Delete it and try again."));
    }
    if root_acl_ok(path) {
        return Ok(());
    }
    unsafe {
        let mut sd = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(crate::win::wide(ROOT_SDDL).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 {
            return Err(format!("Couldn't restrict the permissions of {shown}."));
        }
        let (mut owner, mut dacl, mut d1, mut d2, mut present) = (std::ptr::null_mut(), std::ptr::null_mut(), 0, 0, 0);
        GetSecurityDescriptorOwner(sd, &mut owner, &mut d1);
        GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut d2);
        let r = SetNamedSecurityInfoW(wide_path(path).as_ptr() as *mut u16, SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, owner, std::ptr::null_mut(), dacl, std::ptr::null());
        LocalFree(sd);
        if r != ERROR_SUCCESS {
            return Err(format!("Couldn't take back ownership of {shown} for Administrators."));
        }
    }
    if !root_acl_ok(path) {
        return Err(format!("Couldn't restrict the permissions of {shown}."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elevated() -> bool {
        std::process::Command::new("net").arg("session").output().is_ok_and(|o| o.status.success())
    }

    #[test]
    fn the_root_folder_is_taken_back_for_administrators_and_a_link_is_refused() {
        let base = std::env::temp_dir().join(format!("gpuvm-acl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("GpuVM");
        std::fs::create_dir_all(&root).unwrap();
        assert!(!root_acl_ok(&root), "a folder anyone in the profile may write to isn't GpuVM's");
        if elevated() {
            init_root(&root).unwrap();
            assert!(root_acl_ok(&root));
            // Someone adds write access for Users: it is taken back.
            let granted = std::process::Command::new("icacls.exe").arg(&root).args(["/grant", "*S-1-5-32-545:(OI)(CI)M", "/Q"]).output().is_ok_and(|o| o.status.success());
            assert!(granted && !root_acl_ok(&root));
            init_root(&root).unwrap();
            assert!(root_acl_ok(&root));
        } else {
            assert!(init_root(&root).is_err(), "without administrator rights it can't be made safe, and says so");
        }
        let link = base.join("Linked");
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&root).output().is_ok_and(|o| o.status.success());
        assert!(made, "the test could not create a junction");
        assert!(init_root(&link).unwrap_err().contains("is a link"));
        assert!(protect_shared(&link).unwrap_err().contains("is a link"));
        let _ = std::process::Command::new("cmd").args(["/c", "rmdir"]).arg(&link).output();
        let _ = std::process::Command::new("icacls.exe").arg(&root).args(["/reset", "/Q"]).output();
        let _ = std::fs::remove_dir_all(&base);
    }
}

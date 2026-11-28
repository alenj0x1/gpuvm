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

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

fn is_link(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
}

// Made with its Administrators + SYSTEM descriptor from birth, so nobody else ever held a handle into it. False when
// something already has the name.
fn create_protected(path: &Path) -> Result<bool, String> {
    use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
    unsafe {
        let mut sd = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(crate::win::wide(ROOT_SDDL).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 {
            return Err(crate::win::last_error("SDDL"));
        }
        let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
        let ok = CreateDirectoryW(wide_path(path).as_ptr(), &sa);
        let code = windows_sys::Win32::Foundation::GetLastError();
        LocalFree(sd);
        match (ok, code) {
            (0, 183) => Ok(false),
            (0, _) => Err(format!("{}: Windows error {code}", path.display())),
            _ => Ok(true),
        }
    }
}

// GpuVM's data folder as the service finds it. Only a folder owned by Administrators or SYSTEM, protected and written by
// nobody else, is used as it is. Anything else at that name (a folder a user made before GpuVM did, a link) is moved
// aside with its contents, never used, and a new folder is made: what a user planted there, and any handle they kept
// open into it, stays in the moved one.
pub fn secure_root(path: &Path) -> Result<Option<std::path::PathBuf>, String> {
    let mut moved = None;
    for _ in 0..4 {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
                }
                if create_protected(path)? {
                    return Ok(moved);
                }
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
            Ok(meta) if !is_link(&meta) && meta.is_dir() && root_acl_ok(path) => return Ok(moved),
            Ok(meta) if is_link(&meta) => {
                let removed = remove_link(path, is_dir_entry(&meta));
                removed.map_err(|e| format!("{} is a link GpuVM can't remove: {e}", path.display()))?;
            }
            Ok(meta) if meta.is_dir() && owned_by_admins(path) => {
                // Made by GpuVM before its permissions were set: protected now, and whatever someone else made in it
                // meanwhile moved aside.
                take_back(path)?;
                let mut aside = None;
                sweep(path, path, &mut aside)?;
                return Ok(aside);
            }
            Ok(_) => {
                // Taken back first (the service may set any owner), so it can be renamed whatever its permissions say.
                privileges();
                let _ = take_back(path);
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let aside = path.with_file_name(format!("{name}.untrusted-{}", crate::win::random_hex()));
                std::fs::rename(path, &aside).map_err(|e| format!("{} isn't protected and couldn't be moved aside: {e}", path.display()))?;
                moved = Some(aside);
            }
        }
    }
    Err(format!("{} keeps being made by another program; GpuVM won't use it.", path.display()))
}

// A junction reads as a link, not a folder, in Rust's file type: the attribute tells which removal it takes.
fn is_dir_entry(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x10 != 0
}

// The link itself, never what it points to.
fn remove_link(path: &Path, dir: bool) -> std::io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{DeleteFileW, RemoveDirectoryW};
    let p = wide_path(path);
    let ok = unsafe { if dir { RemoveDirectoryW(p.as_ptr()) } else { DeleteFileW(p.as_ptr()) } };
    if ok != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

fn privileges() {
    let _ = crate::win::enable_privilege("SeTakeOwnershipPrivilege");
    let _ = crate::win::enable_privilege("SeRestorePrivilege");
}

fn owned_by_admins(path: &Path) -> bool {
    unsafe {
        let (mut owner, mut sd) = (std::ptr::null_mut(), std::ptr::null_mut());
        if GetNamedSecurityInfoW(wide_path(path).as_ptr(), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, &mut owner, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), &mut sd) != ERROR_SUCCESS {
            return false;
        }
        let ok = ADMIN_SIDS.contains(&sid_text(owner).as_str());
        LocalFree(sd);
        ok
    }
}

// Links are removed and entries someone else owns are moved to a folder beside the root; the mount folder holds
// GpuVM's own volume mount points.
fn sweep(root: &Path, dir: &Path, aside: &mut Option<std::path::PathBuf>) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
        let path = entry.path();
        if dir == root && entry.file_name().eq_ignore_ascii_case("mount") {
            continue;
        }
        let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if is_link(&meta) {
            let removed = remove_link(&path, is_dir_entry(&meta));
            removed.map_err(|e| format!("{} is a link GpuVM can't remove: {e}", path.display()))?;
        } else if !owned_by_admins(&path) {
            privileges();
            let _ = take_back(&path);
            let folder = match aside {
                Some(f) => f.clone(),
                None => {
                    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let f = root.with_file_name(format!("{name}.untrusted-{}", crate::win::random_hex()));
                    create_protected(&f)?;
                    *aside = Some(f.clone());
                    f
                }
            };
            let to = folder.join(format!("{}-{}", entry.file_name().to_string_lossy(), crate::win::random_hex()));
            std::fs::rename(&path, &to).map_err(|e| format!("{} wasn't made by GpuVM and couldn't be moved aside: {e}", path.display()))?;
        } else if meta.is_dir() {
            sweep(root, &path, aside)?;
        }
    }
    Ok(())
}

// Owner Administrators and the protected Administrators + SYSTEM permissions, on this folder only.
fn take_back(path: &Path) -> Result<(), String> {
    unsafe {
        let mut sd = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(crate::win::wide(ROOT_SDDL).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 {
            return Err(crate::win::last_error("SDDL"));
        }
        let (mut owner, mut dacl, mut d1, mut d2, mut present) = (std::ptr::null_mut(), std::ptr::null_mut(), 0, 0, 0);
        GetSecurityDescriptorOwner(sd, &mut owner, &mut d1);
        GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut d2);
        let r = SetNamedSecurityInfoW(wide_path(path).as_ptr() as *mut u16, SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, owner, std::ptr::null_mut(), dacl, std::ptr::null());
        LocalFree(sd);
        if r == ERROR_SUCCESS { Ok(()) } else { Err(format!("{}: Windows error {r}", path.display())) }
    }
}

// Whether a data folder can be trusted as it is: what a worker checks before it reads or writes there.
pub fn root_is_protected(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| !is_link(&m) && m.is_dir()) && root_acl_ok(path)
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

    fn set_sddl(path: &Path, sddl: &str) {
        let _ = crate::win::enable_privilege("SeRestorePrivilege");
        unsafe {
            let mut sd = std::ptr::null_mut();
            assert!(ConvertStringSecurityDescriptorToSecurityDescriptorW(crate::win::wide(sddl).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) != 0);
            let (mut owner, mut dacl, mut d1, mut d2, mut present) = (std::ptr::null_mut(), std::ptr::null_mut(), 0, 0, 0);
            GetSecurityDescriptorOwner(sd, &mut owner, &mut d1);
            GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut d2);
            let r = SetNamedSecurityInfoW(wide_path(path).as_ptr() as *mut u16, SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION, owner, std::ptr::null_mut(), dacl, std::ptr::null());
            LocalFree(sd);
            assert_eq!(r, ERROR_SUCCESS, "{}", path.display());
        }
    }

    // Only the owner: files a test makes take the shell's default owner (the user's own account from some shells).
    fn set_owner(path: &Path, sid: &str) {
        let _ = crate::win::enable_privilege("SeRestorePrivilege");
        unsafe {
            let mut psid = std::ptr::null_mut();
            assert!(ConvertStringSidToSidW(crate::win::wide(sid).as_ptr(), &mut psid) != 0);
            let r = SetNamedSecurityInfoW(wide_path(path).as_ptr() as *mut u16, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, psid, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
            LocalFree(psid);
            assert_eq!(r, ERROR_SUCCESS, "{}", path.display());
        }
    }

    fn junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new(crate::core::paths::system_exe("cmd.exe")).args(["/c", "mklink", "/J"]).arg(link).arg(target).output().is_ok_and(|o| o.status.success())
    }

    fn base(tag: &str) -> std::path::PathBuf {
        let b = std::env::temp_dir().join(format!("gpuvm-secure-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&b);
        std::fs::create_dir_all(&b).unwrap();
        b
    }

    fn cleanup(b: &Path) {
        for e in std::fs::read_dir(b).into_iter().flatten().flatten() {
            let _ = take_back(&e.path());
        }
        let _ = std::fs::remove_dir_all(b);
    }

    #[test]
    fn a_missing_data_folder_is_born_protected() {
        let b = base("new");
        let root = b.join("GpuVM");
        assert_eq!(secure_root(&root).unwrap(), None);
        assert!(root_is_protected(&root));
        assert_eq!(secure_root(&root).unwrap(), None, "a protected folder is used as it is");
        cleanup(&b);
    }

    // A user made the folder before GpuVM did and left a manifest and a link in it.
    #[test]
    fn a_folder_someone_else_made_is_moved_aside_whole() {
        let b = base("planted");
        let (root, outside) = (b.join("GpuVM"), b.join("outside"));
        std::fs::create_dir_all(root.join("streaming")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("streaming").join("components.json"), "{}").unwrap();
        assert!(junction(&root.join("cache"), &outside));
        set_sddl(&root, "O:BUD:(A;OICI;FA;;;WD)");
        let aside = secure_root(&root).unwrap().expect("moved aside");
        assert!(root_is_protected(&root));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        assert!(aside.join("streaming").join("components.json").exists());
        assert!(outside.exists());
        cleanup(&b);
    }

    // GpuVM's own folder from before its permissions were set: kept, with what others put in it moved aside.
    #[test]
    fn gpuvms_own_open_folder_keeps_its_files_and_loses_the_rest() {
        let b = base("open");
        let (root, outside) = (b.join("GpuVM"), b.join("outside"));
        std::fs::create_dir_all(root.join("user-profiles")).unwrap();
        std::fs::create_dir_all(root.join("streaming")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "x").unwrap();
        std::fs::write(root.join("isos.json"), "[]").unwrap();
        std::fs::write(root.join("streaming").join("components.json"), "{}").unwrap();
        assert!(junction(&root.join("cache"), &outside));
        set_sddl(&root, "O:BAD:(A;OICI;FA;;;WD)");
        set_sddl(&root.join("streaming"), "O:BUD:(A;OICI;FA;;;WD)");
        for own in [root.join("user-profiles"), root.join("isos.json")] {
            set_owner(&own, "BA");
        }
        let aside = secure_root(&root).unwrap().expect("something moved aside");
        assert!(root_is_protected(&root));
        assert!(root.join("isos.json").exists() && root.join("user-profiles").is_dir());
        assert!(!root.join("streaming").exists() && !root.join("cache").exists());
        assert!(outside.join("keep.txt").exists(), "a link is removed, never followed");
        assert_eq!(std::fs::read_dir(&aside).unwrap().count(), 1);
        cleanup(&b);
    }

    #[test]
    fn a_link_in_place_of_the_folder_is_removed() {
        let b = base("link");
        let (root, outside) = (b.join("GpuVM"), b.join("outside"));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "x").unwrap();
        assert!(junction(&root, &outside));
        assert!(!root_is_protected(&root));
        secure_root(&root).unwrap();
        assert!(root_is_protected(&root) && outside.join("keep.txt").exists());
        cleanup(&b);
    }
}

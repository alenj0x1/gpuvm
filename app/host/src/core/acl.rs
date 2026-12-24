// A disk file made again at a disk's path keeps the old one's explicit Allow entries.

use std::path::Path;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_SUCCESS};
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::*;

use crate::win::{failed, last_code, sid_text, wide_path, Local, SecurityDescriptor};

const ACCESS_ALLOWED_ACE_TYPE: u32 = 0;
const ACCESS_DENIED_ACE_TYPE: u32 = 1;
const ACCESS_DENIED_OBJECT_ACE_TYPE: u32 = 6;
const ACCESS_DENIED_CALLBACK_ACE_TYPE: u32 = 10;
const ACCESS_DENIED_CALLBACK_OBJECT_ACE_TYPE: u32 = 12;

/// An entry of an access list.
enum Ace {
    /// The plain form that allows. Its SID is inside the descriptor: valid only while that lives.
    Allow { mask: u32, inherited: bool, sid: PSID },
    Deny,
    /// Any other form, or one that can't be read.
    Other,
}

/// The entries of a descriptor's access list; none without a list.
fn aces(sd: &SecurityDescriptor) -> Vec<Ace> {
    const DENIED: [u32; 4] = [ACCESS_DENIED_ACE_TYPE, ACCESS_DENIED_OBJECT_ACE_TYPE, ACCESS_DENIED_CALLBACK_ACE_TYPE, ACCESS_DENIED_CALLBACK_OBJECT_ACE_TYPE];
    let dacl = sd.dacl();
    // SAFETY: null, or a list inside a descriptor that is alive.
    let count = unsafe { dacl.as_ref() }.map_or(0, |list| u32::from(list.AceCount));
    let entry = |i| {
        let mut ace = std::ptr::null_mut();
        // SAFETY: the same list, which isn't null; the entry it gives is inside it.
        if unsafe { GetAce(dacl, i, &mut ace) } == 0 {
            return Ace::Other;
        }
        // SAFETY: every entry starts with this header.
        let header = unsafe { ace.cast::<ACE_HEADER>().read() };
        match u32::from(header.AceType) {
            ACCESS_ALLOWED_ACE_TYPE => {
                let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
                // SAFETY: an entry of this kind has a mask and then a whole SID.
                let (mask, sid) = unsafe { ((*allowed).Mask, (&raw mut (*allowed).SidStart).cast()) };
                Ace::Allow { mask, inherited: u32::from(header.AceFlags) & INHERITED_ACE != 0, sid }
            }
            kind if DENIED.contains(&kind) => Ace::Deny,
            _ => Ace::Other,
        }
    };
    (0..count).map(entry).collect()
}

pub fn copy_allow_entries(from: &Path, to: &Path) -> Result<(), String> {
    let source = SecurityDescriptor::of_file(from, DACL_SECURITY_INFORMATION).map_err(|r| format!("{}: security read failed ({r})", from.display()))?;
    let own = aces(&source).into_iter().filter_map(|ace| match ace {
        Ace::Allow { mask, inherited: false, sid } => Some(EXPLICIT_ACCESS_W {
            grfAccessPermissions: mask,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: NO_INHERITANCE,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: sid.cast(),
            },
        }),
        _ => None,
    });
    let entries: Vec<EXPLICIT_ACCESS_W> = own.collect();
    if entries.is_empty() {
        return Ok(());
    }
    let target = SecurityDescriptor::of_file(to, DACL_SECURITY_INFORMATION).map_err(|r| format!("{}: security read failed ({r})", to.display()))?;
    let mut merged = Local::default();
    // SAFETY: entries whose SIDs are inside `source`, and a list inside `target` (or null), all alive; the new list is
    // allocated for `merged` to free.
    let r = unsafe { SetEntriesInAclW(entries.len() as u32, entries.as_ptr(), target.dacl(), merged.out()) };
    if r != ERROR_SUCCESS {
        return Err(format!("{}: entries not merged ({r})", to.display()));
    }
    let path = wide_path(to);
    // SAFETY: a NUL-terminated path, which the call only reads, and the list just made (with entries, so not a null, which
    // would let everyone in).
    let r = unsafe {
        SetNamedSecurityInfoW(path.as_ptr().cast_mut(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), merged.as_ptr(), std::ptr::null())
    };
    if r == ERROR_SUCCESS { Ok(()) } else { Err(format!("{}: security write failed ({r})", to.display())) }
}

const ADMIN_SIDS: &[&str] = &["S-1-5-32-544", "S-1-5-18"];
// WriteData, AppendData, WriteEA, DeleteChild, WriteAttributes, Delete, WRITE_DAC, WRITE_OWNER, GENERIC_ALL, GENERIC_WRITE.
const WRITE_RIGHTS: u32 = 0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x10000 | 0x40000 | 0x80000 | 0x1000_0000 | 0x4000_0000;
const ROOT_SDDL: &str = "O:BAD:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)";

fn admins_own(sd: &SecurityDescriptor) -> bool {
    sd.owner_sid().is_some_and(|sid| ADMIN_SIDS.contains(&sid.as_str()))
}

// Owned by Administrators or SYSTEM, protected, and nobody else may write.
fn root_acl_ok(path: &Path) -> bool {
    SecurityDescriptor::of_file(path, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION).is_ok_and(|sd| only_admins_write(&sd))
}

// An entry that can't be read, or that allows something in a form other than the plain one (with a condition, or for one
// kind of object), counts as one that lets others in: GpuVM never writes those.
fn only_admins_write(sd: &SecurityDescriptor) -> bool {
    let (mut control, mut revision) = (0u16, 0u32);
    // SAFETY: a descriptor that is alive and two numbers of ours; on failure `control` stays 0, which isn't protected.
    unsafe { GetSecurityDescriptorControl(sd.as_ptr(), &mut control, &mut revision) };
    if !admins_own(sd) || control & SE_DACL_PROTECTED == 0 || sd.dacl().is_null() {
        return false;
    }
    aces(sd).into_iter().all(|ace| match ace {
        // SAFETY: a SID inside `sd`, which is alive.
        Ace::Allow { mask, sid, .. } => mask & WRITE_RIGHTS == 0 || unsafe { sid_text(sid) }.is_ok_and(|sid| ADMIN_SIDS.contains(&sid.as_str())),
        Ace::Deny => true,
        Ace::Other => false,
    })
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
    let done = SecurityDescriptor::from_sddl(ROOT_SDDL).is_ok_and(|sd| sd.apply_to(path, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION).is_ok());
    if done { Ok(()) } else { Err(format!("Couldn't set the permissions of {}.", path.display())) }
}

fn is_link(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
}

// Made with its Administrators + SYSTEM descriptor from birth, so nobody else ever held a handle into it. False when
// something already has the name.
fn create_protected(path: &Path) -> Result<bool, String> {
    use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
    let sd = SecurityDescriptor::from_sddl(ROOT_SDDL).map_err(|e| failed("SDDL", &e))?;
    // SAFETY: a NUL-terminated path and attributes whose descriptor is alive.
    if unsafe { CreateDirectoryW(wide_path(path).as_ptr(), sd.attributes().as_ptr()) } != 0 {
        return Ok(true);
    }
    match last_code() {
        ERROR_ALREADY_EXISTS => Ok(false),
        code => Err(format!("{}: Windows error {code}", path.display())),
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
    if dir { std::fs::remove_dir(path) } else { std::fs::remove_file(path) }
}

fn privileges() {
    let _ = crate::win::enable_privilege("SeTakeOwnershipPrivilege");
    let _ = crate::win::enable_privilege("SeRestorePrivilege");
}

fn owned_by_admins(path: &Path) -> bool {
    SecurityDescriptor::of_file(path, OWNER_SECURITY_INFORMATION).is_ok_and(|sd| admins_own(&sd))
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

const OWNER_AND_ACCESS: OBJECT_SECURITY_INFORMATION = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;

// Owner Administrators and the protected Administrators + SYSTEM permissions, on this folder only.
fn take_back(path: &Path) -> Result<(), String> {
    let sd = SecurityDescriptor::from_sddl(ROOT_SDDL).map_err(|e| failed("SDDL", &e))?;
    sd.apply_to(path, OWNER_AND_ACCESS).map_err(|r| format!("{}: Windows error {r}", path.display()))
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
    let sd = SecurityDescriptor::from_sddl(ROOT_SDDL).map_err(|_| format!("Couldn't restrict the permissions of {shown}."))?;
    if sd.apply_to(path, OWNER_AND_ACCESS).is_err() {
        return Err(format!("Couldn't take back ownership of {shown} for Administrators."));
    }
    if !root_acl_ok(path) {
        return Err(format!("Couldn't restrict the permissions of {shown}."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_made_again_keeps_only_the_old_one_s_own_allow_entries() {
        let dir = std::env::temp_dir().join(format!("gpuvm-allow-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("open")).unwrap();
        let (old, new) = (dir.join("open").join("old"), dir.join("new"));
        std::fs::write(&old, "").unwrap();
        std::fs::write(&new, "").unwrap();
        let me = crate::win::own_sid().unwrap();
        let give = |path: &Path, sddl: &str, how| SecurityDescriptor::from_sddl(sddl).unwrap().apply_to(path, DACL_SECURITY_INFORMATION | how).unwrap();
        give(&dir.join("open"), &format!("D:P(A;OICI;FA;;;{me})(A;OICI;FR;;;WD)"), PROTECTED_DACL_SECURITY_INFORMATION);
        give(&old, "D:(D;;FW;;;BG)(A;;FR;;;S-1-5-83-1-1-2-3-4)", UNPROTECTED_DACL_SECURITY_INFORMATION);
        give(&new, &format!("D:P(A;;FA;;;{me})"), PROTECTED_DACL_SECURITY_INFORMATION);
        let inherited = |sd| aces(sd).iter().any(|a| matches!(a, Ace::Allow { inherited: true, .. }));
        assert!(inherited(&SecurityDescriptor::of_file(&old, DACL_SECURITY_INFORMATION).unwrap()));
        copy_allow_entries(&old, &new).unwrap();
        let read = SecurityDescriptor::of_file(&new, DACL_SECURITY_INFORMATION).unwrap();
        // SAFETY: SIDs inside a descriptor that is alive.
        let mut now: Vec<String> = aces(&read).into_iter().map(|a| match a { Ace::Allow { sid, .. } => unsafe { sid_text(sid) }.unwrap(), _ => "other".into() }).collect();
        now.sort();
        assert_eq!(now, [me, "S-1-5-83-1-1-2-3-4".to_string()], "neither what it inherited nor what it denied");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn elevated() -> bool {
        std::process::Command::new("net").arg("session").output().is_ok_and(|o| o.status.success())
    }

    #[test]
    fn only_plain_entries_of_administrators_may_write() {
        let ok = |dacl: &str| only_admins_write(&SecurityDescriptor::from_sddl(&format!("O:BA{dacl}")).unwrap());
        assert!(ok("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"));
        assert!(ok("D:P(A;;FA;;;BA)(A;;FR;;;BU)(D;;FA;;;WD)"), "reading is fine, and so is refusing");
        assert!(!ok("D:P(A;;FA;;;BA)(A;;FW;;;BU)"));
        assert!(!ok("D:(A;;FA;;;BA)"), "it could inherit more");
        assert!(!ok("D:P(A;;FA;;;BA)(XA;;FA;;;BU;(Member_of {SID(BU)}))"), "a condition can hold for anyone");
        assert!(!ok("D:P(A;;FA;;;BA)(OA;;WP;bf967aba-0de6-11d0-a285-00aa003049e2;;BU)"));
        assert!(!only_admins_write(&SecurityDescriptor::from_sddl("O:BUD:P(A;;FA;;;BA)").unwrap()), "its owner may change it");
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
        let info = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION;
        assert_eq!(SecurityDescriptor::from_sddl(sddl).unwrap().apply_to(path, info), Ok(()), "{}", path.display());
    }

    // Only the owner: files a test makes take the shell's default owner (the user's own account from some shells).
    fn set_owner(path: &Path, sid: &str) {
        let _ = crate::win::enable_privilege("SeRestorePrivilege");
        let sd = SecurityDescriptor::from_sddl(&format!("O:{sid}")).unwrap();
        assert_eq!(sd.apply_to(path, OWNER_SECURITY_INFORMATION), Ok(()), "{}", path.display());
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

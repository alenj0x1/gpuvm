// Security descriptors and SIDs.

use std::io;
use std::marker::PhantomData;
use std::path::Path;

use windows_sys::Win32::Foundation::{ERROR_INVALID_ACL, ERROR_SUCCESS};
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::*;

use super::{wide, wide_path, Handle, Local, LocalText};

/// A security descriptor Windows built or read, freed when dropped.
pub struct SecurityDescriptor(Local<core::ffi::c_void>);

impl SecurityDescriptor {
    pub fn from_sddl(sddl: &str) -> io::Result<SecurityDescriptor> {
        let mut sd = Local::default();
        // SAFETY: a NUL-terminated text; the descriptor is allocated for `sd` to free, and its size isn't asked for.
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(sddl).as_ptr(), SDDL_REVISION_1, sd.out(), std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(SecurityDescriptor(sd))
    }

    /// The parts of a file's or folder's descriptor that `info` asks for, or Windows' error.
    pub fn of_file(path: &Path, info: OBJECT_SECURITY_INFORMATION) -> Result<SecurityDescriptor, u32> {
        let mut sd = Local::default();
        // SAFETY: a NUL-terminated path; the descriptor is allocated for `sd` to free, and its parts are read from it
        // later, so none is asked for here.
        let code = unsafe {
            GetNamedSecurityInfoW(wide_path(path).as_ptr(), SE_FILE_OBJECT, info, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), sd.out())
        };
        if code == ERROR_SUCCESS { Ok(SecurityDescriptor(sd)) } else { Err(code) }
    }

    /// Valid only while this value lives.
    pub fn as_ptr(&self) -> PSECURITY_DESCRIPTOR {
        self.0.as_ptr()
    }

    /// Its owner's SID, inside the descriptor; null without one.
    fn owner(&self) -> PSID {
        let (mut owner, mut defaulted) = (std::ptr::null_mut(), 0);
        // SAFETY: the descriptor this value owns; on failure the owner stays null.
        unsafe { GetSecurityDescriptorOwner(self.as_ptr(), &mut owner, &mut defaulted) };
        owner
    }

    pub fn owner_sid(&self) -> Option<String> {
        // SAFETY: null, or a SID inside the descriptor this value owns.
        unsafe { sid_text(self.owner()) }.ok()
    }

    /// Its access list, inside the descriptor (valid only while this value lives); null without one.
    pub fn dacl(&self) -> *mut ACL {
        let (mut dacl, mut present, mut defaulted) = (std::ptr::null_mut(), 0, 0);
        // SAFETY: the descriptor this value owns; on failure the list stays null.
        unsafe { GetSecurityDescriptorDacl(self.as_ptr(), &mut present, &mut dacl, &mut defaulted) };
        dacl
    }

    /// The owner and access list to set, when `info` names them. A descriptor without an access list is refused:
    /// setting none would let everyone in.
    fn parts(&self, info: OBJECT_SECURITY_INFORMATION) -> Result<(PSID, *mut ACL), u32> {
        let owner = if info & OWNER_SECURITY_INFORMATION != 0 { self.owner() } else { std::ptr::null_mut() };
        if info & DACL_SECURITY_INFORMATION == 0 {
            return Ok((owner, std::ptr::null_mut()));
        }
        let dacl = self.dacl();
        if dacl.is_null() { Err(ERROR_INVALID_ACL) } else { Ok((owner, dacl)) }
    }

    /// Gives a file or folder this descriptor's owner and access list, whichever `info` names, or says Windows' error.
    pub fn apply_to(&self, path: &Path, info: OBJECT_SECURITY_INFORMATION) -> Result<(), u32> {
        let (owner, dacl) = self.parts(info)?;
        // SAFETY: a NUL-terminated path, which the call only reads, and parts of the descriptor this value owns.
        let code = unsafe { SetNamedSecurityInfoW(wide_path(path).as_ptr().cast_mut(), SE_FILE_OBJECT, info, owner, std::ptr::null_mut(), dacl, std::ptr::null()) };
        if code == ERROR_SUCCESS { Ok(()) } else { Err(code) }
    }

    /// `apply_to`, for a file or folder that is already open.
    pub fn apply_to_open(&self, file: &Handle, info: OBJECT_SECURITY_INFORMATION) -> Result<(), u32> {
        let (owner, dacl) = self.parts(info)?;
        // SAFETY: an open handle and parts of the descriptor this value owns.
        let code = unsafe { SetSecurityInfo(file.0, SE_FILE_OBJECT, info, owner, std::ptr::null_mut(), dacl, std::ptr::null()) };
        if code == ERROR_SUCCESS { Ok(()) } else { Err(code) }
    }

    /// Attributes that give a new object this descriptor, with a handle no child process inherits.
    pub fn attributes(&self) -> Attributes<'_> {
        Attributes(
            SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: self.as_ptr(), bInheritHandle: 0 },
            PhantomData,
        )
    }
}

/// SECURITY_ATTRIBUTES that can't outlive the descriptor they point at.
pub struct Attributes<'a>(SECURITY_ATTRIBUTES, PhantomData<&'a SecurityDescriptor>);

impl Attributes<'_> {
    /// Valid only while this value lives.
    pub fn as_ptr(&self) -> *const SECURITY_ATTRIBUTES {
        &self.0
    }
}

/// A SID as text ("S-1-5-18").
///
/// # Safety
/// `sid` is null or points at a whole SID, alive during the call.
pub unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = LocalText::default();
    // SAFETY: the caller's SID (a null is refused by Windows); the text is allocated for `text` to free.
    if unsafe { ConvertSidToStringSidW(sid, text.out()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(text.text())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_descriptor_is_built_from_its_text() {
        let sd = SecurityDescriptor::from_sddl("O:SYD:P(A;;FA;;;SY)").unwrap();
        assert_eq!(sd.owner_sid().as_deref(), Some("S-1-5-18"));
        assert!(!sd.dacl().is_null());
        let bare = SecurityDescriptor::from_sddl("G:SY").unwrap();
        assert_eq!(bare.owner_sid(), None);
        assert!(bare.dacl().is_null());
        assert!(SecurityDescriptor::from_sddl("not a descriptor").is_err());
    }

    #[test]
    fn the_attributes_point_at_the_descriptor_and_are_not_inherited() {
        let sd = SecurityDescriptor::from_sddl("D:P(A;;GA;;;SY)").unwrap();
        let attributes = sd.attributes();
        // SAFETY: the attributes are alive.
        let raw = unsafe { &*attributes.as_ptr() };
        assert_eq!(raw.nLength as usize, std::mem::size_of::<SECURITY_ATTRIBUTES>());
        assert_eq!((raw.lpSecurityDescriptor, raw.bInheritHandle), (sd.as_ptr(), 0));
    }

    #[test]
    fn a_file_takes_a_descriptor_s_access_list_and_gives_it_back() {
        let file = std::env::temp_dir().join(format!("gpuvm-descriptor-{}", std::process::id()));
        std::fs::write(&file, "x").unwrap();
        // The owner of a file may always change its permissions, whatever they say.
        let own = crate::win::own_sid().unwrap();
        let sd = SecurityDescriptor::from_sddl(&format!("D:P(A;;FA;;;{own})")).unwrap();
        assert_eq!(sd.apply_to(&file, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION), Ok(()));
        let read = SecurityDescriptor::of_file(&file, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION).unwrap();
        assert!(read.owner_sid().is_some_and(|s| s.starts_with("S-1-")));
        // SAFETY: an access list inside a descriptor that is still alive.
        assert_eq!(unsafe { (*read.dacl()).AceCount }, 1);

        let bare = SecurityDescriptor::from_sddl("O:SY").unwrap();
        assert_eq!(bare.apply_to(&file, DACL_SECURITY_INFORMATION), Err(ERROR_INVALID_ACL), "no list would mean everyone");
        std::fs::remove_file(&file).unwrap();
        assert!(SecurityDescriptor::of_file(&file, DACL_SECURITY_INFORMATION).is_err());
    }

    #[test]
    fn a_missing_sid_has_no_text() {
        // SAFETY: a null is allowed.
        assert!(unsafe { sid_text(std::ptr::null_mut()) }.is_err());
    }
}

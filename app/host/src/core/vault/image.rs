//! The vault's VHDX on this PC: attached for good (until detached) with a device descriptor that lets only SYSTEM,
//! Administrators and Hyper-V's machine accounts open the disk, mounted on a folder without a drive letter.

use std::path::Path;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::Storage::Vhd::*;

use crate::win::{wide, wide_path, Handle};

/// SYSTEM, Administrators and `NT VIRTUAL MACHINE\Virtual Machines` (S-1-5-83-0): without the last one HCS can't use
/// files on the volume (labs/083). Standard users can't open the disk device at all.
pub const DEVICE_SDDL: &str = "O:BAG:BAD:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;S-1-5-83-0)";

const VENDOR_MICROSOFT: GUID = GUID::from_u128(0xec984aec_a0f9_47e9_901f_71415a66345b);

fn storage_type() -> VIRTUAL_STORAGE_TYPE {
    VIRTUAL_STORAGE_TYPE { DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_VHDX, VendorId: VENDOR_MICROSOFT }
}

fn win32(code: u32, what: &str) -> Result<(), String> {
    if code == ERROR_SUCCESS { Ok(()) } else { Err(format!("{what}: {} (Windows error {code})", std::io::Error::from_raw_os_error(code as i32))) }
}

fn open(path: &Path, access: VIRTUAL_DISK_ACCESS_MASK, info_only: bool) -> Result<Handle, u32> {
    let mut params: OPEN_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
    let (access, flags) = if info_only {
        params.Version = OPEN_VIRTUAL_DISK_VERSION_2;
        params.Anonymous.Version2.GetInfoOnly = 1;
        (VIRTUAL_DISK_ACCESS_NONE, OPEN_VIRTUAL_DISK_FLAG_NO_PARENTS)
    } else {
        params.Version = OPEN_VIRTUAL_DISK_VERSION_1;
        params.Anonymous.Version1.RWDepth = 1;
        (access, OPEN_VIRTUAL_DISK_FLAG_NONE)
    };
    let mut h: HANDLE = std::ptr::null_mut();
    let code = unsafe { OpenVirtualDisk(&storage_type(), wide_path(path).as_ptr(), access, flags, &params, &mut h) };
    if code == ERROR_SUCCESS { Ok(Handle(h)) } else { Err(code) }
}

fn physical_number(h: &Handle) -> Option<u32> {
    let mut buf = [0u16; 260];
    let mut bytes = (buf.len() * 2) as u32;
    if unsafe { GetVirtualDiskPhysicalPath(h.0, &mut bytes, buf.as_mut_ptr()) } != ERROR_SUCCESS {
        return None;
    }
    let physical = String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]).to_ascii_uppercase();
    physical.strip_prefix(r"\\.\PHYSICALDRIVE")?.parse().ok()
}

/// The disk number while the image is attached on this PC.
pub fn attached_number(path: &Path) -> Option<u32> {
    let h = open(path, VIRTUAL_DISK_ACCESS_NONE, true).ok()?;
    physical_number(&h)
}

/// Attaches the image with `DEVICE_SDDL`, no drive letter, and a lifetime of its own (it stays attached after this
/// handle closes, until `detach` or a restart). Returns the disk number.
pub fn attach(path: &Path) -> Result<u32, String> {
    if let Some(n) = attached_number(path) {
        return Ok(n);
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let disk = loop {
        match open(path, VIRTUAL_DISK_ACCESS_ALL, false) {
            Ok(h) => break h,
            Err(c) if (c == ERROR_SHARING_VIOLATION || c == ERROR_ACCESS_DENIED) && std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(250)),
            Err(c) => return Err(format!("open the vault {}: {} (Windows error {c})", path.display(), std::io::Error::from_raw_os_error(c as i32))),
        }
    };
    unsafe {
        let mut sd = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(DEVICE_SDDL).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 {
            return Err(crate::win::last_error("the vault's device descriptor"));
        }
        let mut params: ATTACH_VIRTUAL_DISK_PARAMETERS = std::mem::zeroed();
        params.Version = ATTACH_VIRTUAL_DISK_VERSION_1;
        let code = AttachVirtualDisk(disk.0, sd, ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER | ATTACH_VIRTUAL_DISK_FLAG_PERMANENT_LIFETIME, 0, &params, std::ptr::null());
        LocalFree(sd);
        win32(code, "attach the vault")?;
    }
    match physical_number(&disk) {
        Some(n) => Ok(n),
        None => {
            unsafe { DetachVirtualDisk(disk.0, DETACH_VIRTUAL_DISK_FLAG_NONE, 0) };
            Err("The attached vault has no disk number.".into())
        }
    }
}

/// Takes the image off this PC; an image that isn't attached is left as it is.
pub fn detach(path: &Path) -> Result<(), String> {
    if attached_number(path).is_none() {
        return Ok(());
    }
    let h = open(path, VIRTUAL_DISK_ACCESS_DETACH, false).map_err(|c| format!("open the vault to detach it: Windows error {c}"))?;
    win32(unsafe { DetachVirtualDisk(h.0, DETACH_VIRTUAL_DISK_FLAG_NONE, 0) }, "detach the vault")
}

fn point(folder: &Path) -> Vec<u16> {
    wide(&format!("{}\\", folder.display().to_string().trim_end_matches('\\')))
}

/// The volume (`\\?\Volume{...}\`) mounted on `folder`, if one is.
pub fn mounted_volume(folder: &Path) -> Option<String> {
    let mut buf = [0u16; 64];
    if unsafe { GetVolumeNameForVolumeMountPointW(point(folder).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]))
}

/// Whether a volume (`\\?\Volume{...}\`) is present on this PC now, locked or not.
pub fn volume_exists(volume: &str) -> bool {
    let h = unsafe { CreateFileW(wide(volume.trim_end_matches('\\')).as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE {
        return false;
    }
    drop(Handle(h));
    true
}

pub fn mount(folder: &Path, volume: &str) -> Result<(), String> {
    if unsafe { SetVolumeMountPointW(point(folder).as_ptr(), wide(volume).as_ptr()) } == 0 {
        return Err(format!("mount the vault on {}: {}", folder.display(), std::io::Error::last_os_error()));
    }
    Ok(())
}

pub fn unmount(folder: &Path) -> Result<(), String> {
    if unsafe { DeleteVolumeMountPointW(point(folder).as_ptr()) } == 0 {
        return Err(format!("unmount the vault from {}: {}", folder.display(), std::io::Error::last_os_error()));
    }
    Ok(())
}

pub fn is_reparse(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

/// Windows' product type (GetProductInfo), e.g. 0x30 Pro, 0xA1 Pro for Workstations, 0x65 Home.
pub fn product_type() -> u32 {
    let mut kind = 0u32;
    unsafe { windows_sys::Win32::System::SystemInformation::GetProductInfo(10, 0, 0, 0, &mut kind) };
    kind
}

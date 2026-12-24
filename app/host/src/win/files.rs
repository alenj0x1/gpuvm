// Files, folders and volumes, by handle.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::*;

use super::{zeroed, Handle, SecurityDescriptor};

/// CreateFileW with the security Windows gives by default and a handle no child process inherits.
pub fn create_file(path: impl AsRef<OsStr>, access: u32, share: FILE_SHARE_MODE, disposition: FILE_CREATION_DISPOSITION, flags: FILE_FLAGS_AND_ATTRIBUTES) -> io::Result<Handle> {
    open(path.as_ref(), access, share, None, disposition, flags)
}

/// `create_file`, giving the file these permissions when it is made (one that already exists keeps its own).
pub fn create_file_for(sd: &SecurityDescriptor, path: impl AsRef<OsStr>, access: u32, share: FILE_SHARE_MODE, disposition: FILE_CREATION_DISPOSITION, flags: FILE_FLAGS_AND_ATTRIBUTES) -> io::Result<Handle> {
    open(path.as_ref(), access, share, Some(sd), disposition, flags)
}

fn open(path: &OsStr, access: u32, share: FILE_SHARE_MODE, sd: Option<&SecurityDescriptor>, disposition: FILE_CREATION_DISPOSITION, flags: FILE_FLAGS_AND_ATTRIBUTES) -> io::Result<Handle> {
    let path: Vec<u16> = path.encode_wide().chain(Some(0)).collect();
    let attributes = sd.map(SecurityDescriptor::attributes);
    // SAFETY: a NUL-terminated path, and attributes that are null or alive during the call.
    let h = unsafe { CreateFileW(path.as_ptr(), access, share, attributes.as_ref().map_or(std::ptr::null(), |a| a.as_ptr()), disposition, flags, std::ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE { Err(io::Error::last_os_error()) } else { Ok(Handle(h)) }
}

/// What Windows says of an open file or folder: its attributes, its links and the numbers that identify it.
pub fn file_info(file: &impl AsRawHandle) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info: BY_HANDLE_FILE_INFORMATION = zeroed();
    // SAFETY: an open handle and a structure of ours to fill.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 { Err(io::Error::last_os_error()) } else { Ok(info) }
}

/// Where an open file or folder really is (`\\?\C:\...`), every link of the path it was opened with resolved.
pub fn final_path(file: &impl AsRawHandle) -> io::Result<String> {
    let mut buf = vec![0u16; 32768];
    // SAFETY: an open handle and a buffer valid for the length given.
    let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, FILE_NAME_NORMALIZED) } as usize;
    if n == 0 || n >= buf.len() { Err(io::Error::last_os_error()) } else { Ok(String::from_utf16_lossy(&buf[..n])) }
}

/// Deletes a file or folder, opened with the DELETE right, once its handles close.
pub fn delete_on_close(file: &impl AsRawHandle) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    let size = std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32;
    // SAFETY: an open handle, and the structure of this class with its size.
    if unsafe { SetFileInformationByHandle(file.as_raw_handle(), FileDispositionInfo, (&raw const info).cast(), size) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// Every volume of this PC (`\\?\Volume{...}\`), mounted or not.
pub fn volume_names() -> Vec<String> {
    let mut out = Vec::new();
    let mut name = [0u16; 64];
    // SAFETY: a buffer valid for the length given.
    let find = unsafe { FindFirstVolumeW(name.as_mut_ptr(), name.len() as u32) };
    if find == INVALID_HANDLE_VALUE {
        return out;
    }
    loop {
        out.push(String::from_utf16_lossy(&name[..name.iter().position(|&c| c == 0).unwrap_or(0)]));
        // SAFETY: the search opened above and the same buffer.
        if unsafe { FindNextVolumeW(find, name.as_mut_ptr(), name.len() as u32) } == 0 {
            break;
        }
    }
    // SAFETY: the search opened above, closed once.
    unsafe { FindVolumeClose(find) };
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use windows_sys::Win32::Foundation::{ERROR_FILE_EXISTS, ERROR_FILE_NOT_FOUND, GENERIC_READ, GENERIC_WRITE};

    #[test]
    fn a_file_is_made_known_and_deleted_by_its_handle() {
        let path = std::env::temp_dir().join(format!("gpuvm-by-handle-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let missing = create_file(&path, GENERIC_READ, 0, OPEN_EXISTING, 0).err().unwrap();
        assert_eq!(missing.raw_os_error(), Some(ERROR_FILE_NOT_FOUND as i32));

        let new = || create_file(&path, GENERIC_READ | GENERIC_WRITE | DELETE, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, CREATE_NEW, FILE_ATTRIBUTE_NORMAL);
        let mut file = std::fs::File::from(new().unwrap());
        assert_eq!(new().err().unwrap().raw_os_error(), Some(ERROR_FILE_EXISTS as i32));
        file.write_all(b"GpuVM").unwrap();

        let info = file_info(&file).unwrap();
        assert_eq!((info.nFileSizeLow, info.nNumberOfLinks, info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY), (5, 1, 0));
        let real = final_path(&file).unwrap();
        assert!(real.starts_with(r"\\?\") && real.ends_with(&*path.file_name().unwrap().to_string_lossy()), "{real}");
        let mut text = String::new();
        std::fs::File::open(&path).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "GpuVM");

        delete_on_close(&file).unwrap();
        drop(file);
        assert!(!path.exists());
    }

    #[test]
    fn what_isn_t_open_has_no_information() {
        let none = Handle(std::ptr::null_mut());
        assert!(file_info(&none).is_err() && final_path(&none).is_err() && delete_on_close(&none).is_err());
    }

    #[test]
    fn the_system_s_volume_is_listed() {
        let names = volume_names();
        assert!(!names.is_empty() && names.iter().all(|n| n.starts_with(r"\\?\Volume{") && n.ends_with(r"}\")), "{names:?}");
    }
}

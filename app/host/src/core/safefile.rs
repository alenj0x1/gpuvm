// A file the user named, opened once as administrator and checked by its handle's real path: a folder of the path
// swapped for a link after the check can't redirect anything, since all later work goes through the handle.

use std::fs::File;
use std::os::windows::io::FromRawHandle;
use std::path::Path;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;

use crate::win::wide;

fn final_path(h: HANDLE) -> Result<String, u32> {
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetFinalPathNameByHandleW(h, buf.as_mut_ptr(), buf.len() as u32, 0) } as usize;
    if n == 0 || n >= buf.len() {
        return Err(unsafe { GetLastError() });
    }
    let p = String::from_utf16_lossy(&buf[..n]);
    Ok(if let Some(rest) = p.strip_prefix(r"\\?\UNC\") { format!(r"\\{rest}") } else { p.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(p) })
}

// The long form of a path whose folder exists (8.3 names expanded), to compare with the handle's path.
fn long_path(full: &str) -> String {
    let p = Path::new(full);
    let (Some(dir), Some(file)) = (p.parent(), p.file_name()) else { return full.to_string() };
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetLongPathNameW(wide(&dir.to_string_lossy()).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return full.to_string();
    }
    Path::new(&String::from_utf16_lossy(&buf[..n])).join(file).to_string_lossy().into_owned()
}

fn error_text(code: u32, path: &str) -> String {
    match code {
        80 | 183 => format!("{path} already exists. Choose another name."),
        2 | 3 => format!("{path} doesn't exist."),
        5 => format!("There's no permission to use {path}."),
        _ => format!("Couldn't open {path}."),
    }
}

fn mark_delete(h: HANDLE) {
    let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    unsafe { SetFileInformationByHandle(h, FileDispositionInfo, (&info as *const FILE_DISPOSITION_INFO).cast(), 1) };
}

fn open(path: &str, create: bool) -> Result<File, String> {
    let expected = long_path(path);
    let (access, share, disposition, flags) = if create {
        (GENERIC_READ | GENERIC_WRITE | DELETE, 0, CREATE_NEW, FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT)
    } else {
        (GENERIC_READ, FILE_SHARE_READ, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT)
    };
    let h = unsafe { CreateFileW(wide(&expected).as_ptr(), access, share, std::ptr::null(), disposition, flags, std::ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE {
        return Err(error_text(unsafe { GetLastError() }, path));
    }
    let file = unsafe { File::from_raw_handle(h as _) };
    match final_path(h) {
        Ok(real) if real.trim_end_matches('\\').eq_ignore_ascii_case(expected.trim_end_matches('\\')) => Ok(file),
        Ok(_) => {
            if create {
                mark_delete(h);
            }
            Err(format!("{path} goes through a link to another folder; choose the real location."))
        }
        Err(code) => {
            if create {
                mark_delete(h);
            }
            Err(error_text(code, path))
        }
    }
}

// A new file (never an existing one, never through a link), that can be thrown away by its handle.
pub fn create_new(path: &str) -> Result<File, String> {
    open(path, true)
}

pub fn open_read(path: &str) -> Result<File, String> {
    open(path, false)
}

// Deletes a file made with create_new once its handle closes.
pub fn discard(file: &File) {
    use std::os::windows::io::AsRawHandle;
    mark_delete(file.as_raw_handle() as HANDLE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_once_refuses_links_and_discards() {
        let dir = std::env::temp_dir().join(format!("gpuvm-safefile-{}", std::process::id()));
        let outside = dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let target = dir.join("a.gpuvm").to_string_lossy().into_owned();
        let f = create_new(&target).unwrap();
        assert_eq!(create_new(&target).unwrap_err(), format!("{target} already exists. Choose another name."));
        discard(&f);
        drop(f);
        assert!(!Path::new(&target).exists());
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(dir.join("link")).arg(&outside).output().map(|o| o.status.success()).unwrap_or(false);
        assert!(made);
        let through = dir.join("link").join("b.gpuvm").to_string_lossy().into_owned();
        assert!(create_new(&through).unwrap_err().contains("goes through a link"));
        assert!(std::fs::read_dir(&outside).unwrap().next().is_none(), "nothing left behind the link");
        let missing = dir.join("none.gpuvm").to_string_lossy().into_owned();
        assert_eq!(open_read(&missing).unwrap_err(), format!("{missing} doesn't exist."));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

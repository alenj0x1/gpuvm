//! Files opened as SYSTEM at a path the host named: the file opened must be the one at that path. A link put there, or in
//! place of one of its folders, by someone who uses the machine would lead to a file only SYSTEM can read or write.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::*;

/// What a call that fills a text gives: the size it needs when the one it got is too short, 0 when it fails.
fn filled(call: impl Fn(&mut [u16]) -> u32) -> io::Result<String> {
    let mut buf = vec![0u16; 32768];
    match call(&mut buf) as usize {
        0 => Err(io::Error::last_os_error()),
        n if n >= buf.len() => Err(io::Error::other("the path is too long")),
        n => Ok(String::from_utf16_lossy(&buf[..n])),
    }
}

fn plain(path: &str) -> String {
    path.strip_prefix(r"\\?\").unwrap_or(path).trim_end_matches('\\').to_lowercase()
}

/// `path` with its 8.3 names written in full; the links in it stay as they are.
fn long_path(path: &Path) -> io::Result<String> {
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a NUL-terminated name and a buffer passed with its length.
    filled(|buf| unsafe { GetLongPathNameW(PCWSTR(name.as_ptr()), Some(buf)) })
}

/// An error unless what was opened is what is at `path`, with no link on the way.
fn check(opened: &File, path: &Path) -> io::Result<()> {
    // SAFETY: the handle is open while `opened` lives, and the buffer is passed with its length.
    let real = filled(|buf| unsafe { GetFinalPathNameByHandleW(HANDLE(opened.as_raw_handle()), buf, FILE_NAME_NORMALIZED) })?;
    if plain(&real) == plain(&long_path(path)?) { Ok(()) } else { Err(linked()) }
}

fn linked() -> io::Error {
    io::Error::other("goes through a link to another folder; choose the real location.")
}

pub fn open(path: &Path) -> io::Result<File> {
    let file = File::open(path)?;
    check(&file, path)?;
    Ok(file)
}

/// Opened to write, made if it isn't there with the folders it needs, and emptied if `anew`.
pub fn create(path: &Path, anew: bool) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        // The folders that exist are looked at first: making the others through a link would leave them behind it.
        if let Some(there) = dir.ancestors().find(|d| d.exists()) {
            check(&OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(there)?, there)?;
        }
        std::fs::create_dir_all(dir)?;
    }
    // A link at the path itself is opened, not followed, and refused.
    let file = OpenOptions::new().write(true).create(true).truncate(false).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path)?;
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(linked());
    }
    check(&file, path)?;
    if anew {
        file.set_len(0)?;
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::path::PathBuf;

    fn junction(link: &Path, to: &Path) {
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(to).output().unwrap();
        assert!(made.status.success());
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gpuvm-plainfile-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn nothing_is_read_or_written_through_a_link() {
        let dir = folder("links");
        let (inside, outside) = (dir.join("inside"), dir.join("outside"));
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        junction(&inside.join("link"), &outside);

        let refused = |r: io::Result<File>| assert!(r.unwrap_err().to_string().contains("goes through a link"));
        refused(open(&inside.join(r"link\secret.txt")));
        refused(create(&inside.join(r"link\secret.txt"), true));
        refused(create(&inside.join(r"link\new.txt"), true));
        refused(create(&inside.join(r"link\folder\new.txt"), true));
        assert_eq!(std::fs::read_to_string(outside.join("secret.txt")).unwrap(), "secret", "not emptied");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1, "nothing made behind the link");
        std::fs::remove_dir(inside.join("link")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_plain_file_is_made_with_its_folders_and_emptied_only_when_asked() {
        let dir = folder("plain");
        let path = dir.join(r"Año nuevo\b.bin");
        create(&path, true).unwrap().write_all(b"abcdef").unwrap();
        create(&path, false).unwrap().write_all(b"x").unwrap();
        // the same file, however its letters are written
        let other_case = dir.join(r"AÑO NUEVO\B.BIN");
        let mut text = String::new();
        open(&other_case).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "xbcdef");
        assert_eq!(create(&path, true).unwrap().metadata().unwrap().len(), 0);
        assert_eq!(open(&dir.join("none")).unwrap_err().kind(), io::ErrorKind::NotFound);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

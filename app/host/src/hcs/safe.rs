//! Writing into a guest-controlled volume without following its links. Every part of the path is opened relative to
//! the handle of its parent and without following reparse points, then checked: a folder swapped for a junction
//! after a check can't redirect the write, because nothing is ever looked up by path again.

use std::path::{Component, Path};

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

use crate::win::wide;

const OBJ_CASE_INSENSITIVE: u32 = 0x40;

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn attributes(h: HANDLE) -> Result<u32, String> {
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(h, &mut info) } == 0 {
        return Err(format!("read attributes: {}", std::io::Error::last_os_error()));
    }
    Ok(info.dwFileAttributes)
}

fn is_link(h: HANDLE) -> Result<bool, String> {
    Ok(attributes(h)? & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

/// STATUS_OBJECT_NAME_NOT_FOUND or STATUS_OBJECT_PATH_NOT_FOUND: a part of the path isn't there.
fn missing(e: &str) -> bool {
    e.contains("0xC0000034") || e.contains("0xC000003A")
}

#[derive(Clone, Copy, PartialEq)]
enum Open {
    Folder,
    WriteFile,
    /// Only look: the part must exist (folder or file) and is opened for its attributes.
    Existing,
    /// A brand-new file (fails if the name exists), born with the security descriptor given.
    NewFile,
    /// An existing folder kept open so nobody can rename or replace it (no delete sharing) while it is used.
    Hold,
    /// An existing file, opened to read it.
    ReadFile,
    /// An existing file, opened to delete it.
    DeleteFile,
    /// An existing folder opened to list what it holds.
    List,
    /// An existing folder opened to list and then delete it.
    RemoveFolder,
    /// An existing file or folder opened to rename it.
    Move,
}

fn open_child(parent: &Handle, name: &str, how: Open, secure: bool) -> Result<Handle, String> {
    open_child_sd(parent, name, how, secure, std::ptr::null())
}

fn open_child_sd(parent: &Handle, name: &str, how: Open, secure: bool, sd: *const core::ffi::c_void) -> Result<Handle, String> {
    let w: Vec<u16> = name.encode_utf16().collect();
    open_child_w(parent, &w, how, secure, sd)
}

/// Whether `w` is one plain name: FILE_OPEN_REPARSE_POINT covers only the last part of a relative name, so a name
/// holding a separator (as a crafted entry on a guest's disk can) would let a link earlier in it redirect the open.
fn plain_name(w: &[u16]) -> bool {
    let dot = b'.' as u16;
    !w.is_empty() && w.len() <= 255 && w != [dot] && w != [dot, dot] && !w.iter().any(|&c| matches!(c, 0 | 0x2F | 0x3A | 0x5C))
}

/// Opens `name` (UTF-16, as a directory listing gives it) under `parent` without following a reparse point. Only
/// one exception: a reparse point opened to be deleted (`raw_delete`) is the link itself, never its target.
fn nt_open(parent: &Handle, w: &[u16], access: u32, share: u32, disposition: u32, options: u32, sd: *const core::ffi::c_void) -> Result<Handle, String> {
    nt_create(parent, w, Req { access, share, disposition, options: options | FILE_OPEN_REPARSE_POINT, attrs: FILE_ATTRIBUTE_NORMAL }, sd)
}

#[derive(Clone, Copy)]
struct Req {
    access: u32,
    share: u32,
    disposition: u32,
    options: u32,
    attrs: u32,
}

/// NtCreateFile of one plain name relative to `parent`; follows a reparse point unless `req.options` says not to.
fn nt_create(parent: &Handle, w: &[u16], req: Req, sd: *const core::ffi::c_void) -> Result<Handle, String> {
    if !plain_name(w) {
        return Err(format!("not a plain name: {:?}", String::from_utf16_lossy(w)));
    }
    let us = UNICODE_STRING { Length: (w.len() * 2) as u16, MaximumLength: (w.len() * 2) as u16, Buffer: w.as_ptr() as *mut u16 };
    let oa = OBJECT_ATTRIBUTES {
        Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.0,
        ObjectName: &us,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: sd,
        SecurityQualityOfService: std::ptr::null(),
    };
    let mut io: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
    let mut h: HANDLE = std::ptr::null_mut();
    let status = unsafe {
        NtCreateFile(&mut h, req.access, &oa, &mut io, std::ptr::null(), req.attrs, req.share, req.disposition,
            req.options | FILE_SYNCHRONOUS_IO_NONALERT, std::ptr::null(), 0)
    };
    if status < 0 {
        return Err(format!("open {}: NTSTATUS 0x{:08X}", String::from_utf16_lossy(w), status as u32));
    }
    Ok(Handle(h))
}

fn open_child_w(parent: &Handle, w: &[u16], how: Open, secure: bool, sd: *const core::ffi::c_void) -> Result<Handle, String> {
    let name = String::from_utf16_lossy(w);
    let list = FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    let (mut access, disposition, kind) = match how {
        Open::Folder => (FILE_TRAVERSE | FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE, FILE_OPEN_IF, FILE_DIRECTORY_FILE),
        Open::WriteFile => (FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | SYNCHRONIZE, FILE_OVERWRITE_IF, FILE_NON_DIRECTORY_FILE),
        Open::Existing => (FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE, FILE_OPEN, 0),
        Open::NewFile => (FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | DELETE | SYNCHRONIZE, FILE_CREATE, FILE_NON_DIRECTORY_FILE),
        Open::Hold => (FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE, FILE_OPEN, FILE_DIRECTORY_FILE),
        Open::ReadFile => (FILE_GENERIC_READ | SYNCHRONIZE, FILE_OPEN, FILE_NON_DIRECTORY_FILE),
        Open::DeleteFile => (DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE, FILE_OPEN, FILE_NON_DIRECTORY_FILE),
        Open::List => (list, FILE_OPEN, FILE_DIRECTORY_FILE),
        Open::RemoveFolder => (list | DELETE | FILE_WRITE_ATTRIBUTES, FILE_OPEN, FILE_DIRECTORY_FILE),
        Open::Move => (DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE, FILE_OPEN, 0),
    };
    if secure {
        access |= WRITE_DAC | WRITE_OWNER | READ_CONTROL;
    }
    // A part only looked at must not block whoever opens it next (the registry loading a hive needs it alone).
    // A folder must let the rename we do inside it write to it.
    let share = match how {
        Open::Existing => FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        Open::Folder | Open::Hold | Open::List | Open::RemoveFolder => FILE_SHARE_READ | FILE_SHARE_WRITE,
        Open::WriteFile | Open::NewFile | Open::ReadFile => FILE_SHARE_READ,
        Open::DeleteFile | Open::Move => 0,
    };
    let h = nt_open(parent, w, access, share, disposition, kind, sd)?;
    if is_link(h.0)? {
        return Err(format!("{name} is a link; GpuVM won't write through it"));
    }
    Ok(h)
}

fn plain_parts(relative: &Path) -> Result<Vec<String>, String> {
    let parts: Vec<String> = relative.components().map(|c| match c {
        Component::Normal(n) => n.to_str().map(String::from).ok_or_else(|| format!("not a valid name in {}", relative.display())),
        _ => Err(format!("not a plain relative path: {}", relative.display())),
    }).collect::<Result<_, _>>()?;
    if parts.is_empty() || parts.iter().any(|p| p.contains(':')) {
        return Err(format!("not a plain relative path: {}", relative.display()));
    }
    Ok(parts)
}

fn open_root(root: &Path) -> Result<Handle, String> {
    let root_w = wide(&root.to_string_lossy());
    let h = unsafe {
        CreateFileW(root_w.as_ptr(), FILE_TRAVERSE | FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, std::ptr::null_mut())
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(format!("open {}: {}", root.display(), std::io::Error::last_os_error()));
    }
    let h = Handle(h);
    if is_link(h.0)? {
        return Err(format!("{} is a link", root.display()));
    }
    Ok(h)
}

/// Sets an owner and a protected DACL from SDDL on an open handle.
fn apply_sddl(h: &Handle, sddl: &str, what: &str) -> Result<(), String> {
    use windows_sys::Win32::Security::Authorization::*;
    use windows_sys::Win32::Security::*;
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(sddl).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
        return Err(format!("SDDL {sddl}: {}", std::io::Error::last_os_error()));
    }
    let (mut owner, mut dacl) = (std::ptr::null_mut(), std::ptr::null_mut());
    let (mut defaulted, mut present) = (0, 0);
    let code = unsafe {
        GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted);
        GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted);
        SetSecurityInfo(h.0, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            owner, std::ptr::null_mut(), dacl, std::ptr::null())
    };
    unsafe { LocalFree(sd) };
    if code != 0 {
        return Err(format!("protect {what}: {} (Windows error {code})", std::io::Error::from_raw_os_error(code as i32)));
    }
    Ok(())
}

/// Writes `bytes` to `relative` under `root` (a volume or folder of a disk a guest controls), creating folders as
/// needed. Refuses links anywhere on the way and anything but a plain relative path.
pub fn write_file(root: &Path, relative: &Path, bytes: &[u8]) -> Result<(), String> {
    write_file_protected(root, relative, bytes, None)
}

/// Like `write_file`, and when `sddl` is given it becomes the owner and protected DACL of both the file and the
/// folder that holds it (as the agent's secret needs: SYSTEM and Administrators only).
pub fn write_file_protected(root: &Path, relative: &Path, bytes: &[u8], sddl: Option<&str>) -> Result<(), String> {
    let parts = plain_parts(relative)?;
    let mut cur = open_root(root)?;
    let (last, folders) = parts.split_last().unwrap();
    // What this creates in the guest's Windows is owned by its Administrators, its access inherited from the parent:
    // the host's own account means nothing in there (the agent's installer refuses folders owned by anyone else).
    let owned = Sddl::parse("O:BA")?;
    for (i, f) in folders.iter().enumerate() {
        let holder = sddl.is_some() && i + 1 == folders.len();
        cur = open_child_sd(&cur, f, Open::Folder, holder, owned.0)?;
        if holder {
            apply_sddl(&cur, sddl.unwrap(), f)?;
        }
    }
    let Some(s) = sddl else {
        let file = open_child_sd(&cur, last, Open::WriteFile, false, owned.0)?;
        return write_all(&file, bytes, last);
    };
    // A protected file is born with its final ACL under a fresh name, then renamed over the target by handle: no one
    // can have opened it beforehand, as they could a file prepared at the target's name.
    let sd = Sddl::parse(s)?;
    let temp = format!(".gpuvm-{}.tmp", crate::win::random_hex());
    let file = open_child_sd(&cur, &temp, Open::NewFile, false, sd.0)?;
    let written = write_all(&file, bytes, last).and_then(|_| rename_by_handle(&file, &cur, last));
    if written.is_err() {
        let _ = delete_by_handle(&file);
    }
    written
}

/// Opens the folders of `relative` under `root` (all must exist), never through a link, and returns the last one and
/// the file's name.
fn existing_folder(root: &Path, relative: &Path) -> Result<(Handle, String), String> {
    let parts = plain_parts(relative)?;
    let mut cur = open_root_read(root)?;
    let (last, folders) = parts.split_last().unwrap();
    for f in folders {
        cur = open_child(&cur, f, Open::Hold, false)?;
    }
    Ok((cur, last.clone()))
}

/// Gives an existing folder under `root` (a guest's volume) the guest's Administrators as owner, its access left as it
/// is; nothing when it isn't there. For folders an earlier GpuVM created owned by the host's account.
pub fn own_folder(root: &Path, relative: &Path) -> Result<(), String> {
    use windows_sys::Win32::Security::Authorization::*;
    let (parent, name) = existing_folder(root, relative)?;
    let folder = match open_child(&parent, &name, Open::Hold, true) {
        Ok(f) => f,
        Err(e) if e.contains("0xC0000034") => return Ok(()),
        Err(e) => return Err(e),
    };
    let sd = Sddl::parse("O:BA")?;
    let (mut owner, mut defaulted) = (std::ptr::null_mut(), 0);
    let code = unsafe {
        windows_sys::Win32::Security::GetSecurityDescriptorOwner(sd.0, &mut owner, &mut defaulted);
        SetSecurityInfo(folder.0, SE_FILE_OBJECT, windows_sys::Win32::Security::OWNER_SECURITY_INFORMATION, owner, std::ptr::null_mut(), std::ptr::null(), std::ptr::null())
    };
    if code != 0 {
        return Err(format!("owner of {name}: Windows error {code}"));
    }
    Ok(())
}

/// Reads a file under `root` (a guest's volume) without following links; None when it doesn't exist. At most `limit`
/// bytes: a larger file is refused.
pub fn read_file(root: &Path, relative: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    let Some(file) = open_existing(root, relative)? else { return Ok(None) };
    let name = relative.display();
    let mut size = 0i64;
    if unsafe { GetFileSizeEx(file.0, &mut size) } == 0 {
        return Err(format!("size of {name}: {}", std::io::Error::last_os_error()));
    }
    if size as u64 > limit {
        let mb = |b: u64| b.div_ceil(1 << 20);
        return Err(format!("{name} is {} MB, more than the {} MB GpuVM reads from it", mb(size as u64), mb(limit)));
    }
    let mut buf = vec![0u8; size as usize];
    let mut done = 0usize;
    while done < buf.len() {
        let mut got = 0u32;
        let want = (buf.len() - done).min(1 << 24) as u32;
        if unsafe { ReadFile(file.0, buf[done..].as_mut_ptr(), want, &mut got, std::ptr::null_mut()) } == 0 {
            return Err(format!("read {name}: {}", std::io::Error::last_os_error()));
        }
        if got == 0 {
            break;
        }
        done += got as usize;
    }
    buf.truncate(done);
    Ok(Some(buf))
}

/// Replaces a file under `root` whole: written under a fresh name in the same folder, then renamed over it by handle,
/// so the file is never seen half-written.
pub fn replace_file(root: &Path, relative: &Path, bytes: &[u8]) -> Result<(), String> {
    let (folder, name) = existing_folder(root, relative)?;
    let temp = format!(".gpuvm-{}.tmp", crate::win::random_hex());
    let file = open_child(&folder, &temp, Open::NewFile, false)?;
    let done = write_all(&file, bytes, &name)
        .and_then(|_| if unsafe { FlushFileBuffers(file.0) } == 0 { Err(format!("flush {name}: {}", std::io::Error::last_os_error())) } else { Ok(()) })
        .and_then(|_| rename_by_handle(&file, &folder, &name));
    if done.is_err() {
        let _ = delete_by_handle(&file);
    }
    done
}

/// Deletes a file under `root` if it is there, never through a link.
pub fn delete_file(root: &Path, relative: &Path) -> Result<(), String> {
    let (folder, name) = match existing_folder(root, relative) {
        Ok(v) => v,
        Err(e) if missing(&e) => return Ok(()),
        Err(e) => return Err(e),
    };
    match open_child(&folder, &name, Open::DeleteFile, false) {
        Ok(f) => delete_by_handle(&f).map_err(|e| format!("delete {name}: {e}")),
        Err(e) if missing(&e) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Opens an existing file under `root` to read it, never through a link; None when it or a folder on the way
/// isn't there.
fn open_existing(root: &Path, relative: &Path) -> Result<Option<Handle>, String> {
    let (folder, name) = match existing_folder(root, relative) {
        Ok(v) => v,
        Err(e) if missing(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    match open_child(&folder, &name, Open::ReadFile, false) {
        Ok(f) => Ok(Some(f)),
        Err(e) if missing(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

/// An existing file under `root` opened to read it as a stream (large files: hashes), never through a link.
pub fn open_file(root: &Path, relative: &Path) -> Result<Option<std::fs::File>, String> {
    use std::os::windows::io::FromRawHandle;
    Ok(open_existing(root, relative)?.map(|h| {
        let raw = h.0;
        std::mem::forget(h);
        unsafe { std::fs::File::from_raw_handle(raw) }
    }))
}

/// A JSON file under `root`, read whole up to `limit` bytes; None when it isn't there.
pub fn read_json(root: &Path, relative: &Path, limit: u64) -> Result<Option<serde_json::Value>, String> {
    let Some(bytes) = read_file(root, relative, limit)? else { return Ok(None) };
    let text = String::from_utf8_lossy(&bytes);
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map(Some).map_err(|e| format!("{}: {e}", relative.display()))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    File,
    Folder,
}

/// What is at `relative` under `root`, checked by handle without ever following a reparse point (a guest's link to a
/// network share or pipe is never opened); None when a part isn't there. A link anywhere is an error.
pub fn kind(root: &Path, relative: &Path) -> Result<Option<Kind>, String> {
    let parts = plain_parts(relative)?;
    let mut cur = open_root_read(root)?;
    for p in &parts {
        cur = match open_child(&cur, p, Open::Existing, false) {
            Ok(h) => h,
            Err(e) if missing(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
    }
    Ok(Some(if attributes(cur.0)? & FILE_ATTRIBUTE_DIRECTORY != 0 { Kind::Folder } else { Kind::File }))
}

/// Whether `relative` under `root` is a plain file; false for anything missing, a folder or a link on the way.
pub fn is_file(root: &Path, relative: &Path) -> bool {
    matches!(kind(root, relative), Ok(Some(Kind::File)))
}

/// Whether `relative` under `root` is a plain folder; false for anything missing, a file or a link on the way.
pub fn is_dir(root: &Path, relative: &Path) -> bool {
    matches!(kind(root, relative), Ok(Some(Kind::Folder)))
}

/// The entries of an open folder (names as UTF-16, attributes), read by handle.
fn entries(dir: &Handle) -> Result<Vec<(Vec<u16>, u32)>, String> {
    let mut buf = vec![0u64; 8192];
    let mut out = Vec::new();
    let mut class = FileFullDirectoryRestartInfo;
    loop {
        let ok = unsafe { GetFileInformationByHandleEx(dir.0, class, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32) };
        if ok == 0 {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                return Ok(out);
            }
            return Err(format!("list a folder: {e}"));
        }
        class = FileFullDirectoryInfo;
        parse_entries(&buf, &mut out)?;
    }
}

/// One batch of FILE_FULL_DIR_INFO records. A name that isn't one plain name stops the listing: the disk is a
/// guest's, and its raw bytes can hold any name.
fn parse_entries(buf: &[u64], out: &mut Vec<(Vec<u16>, u32)>) -> Result<(), String> {
    let base = buf.as_ptr() as *const u8;
    let total = buf.len() * 8;
    let header = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
    let mut off = 0usize;
    loop {
        if !off.is_multiple_of(8) || off + header > total {
            return Err("list a folder: bad entry".into());
        }
        let info = unsafe { &*(base.add(off) as *const FILE_FULL_DIR_INFO) };
        let len = info.FileNameLength as usize / 2;
        if off + header + len * 2 > total {
            return Err("list a folder: bad entry".into());
        }
        let name = unsafe { std::slice::from_raw_parts(base.add(off + header) as *const u16, len) }.to_vec();
        let dot = name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16];
        if !dot {
            if !plain_name(&name) {
                return Err(format!("list a folder: an entry has an unsafe name ({:?})", String::from_utf16_lossy(&name)));
            }
            out.push((name, info.FileAttributes));
        }
        if info.NextEntryOffset == 0 {
            return Ok(());
        }
        off += info.NextEntryOffset as usize;
    }
}

const COPY_ATTRIBUTES: u32 = FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_ARCHIVE | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;

/// What a copy brought over.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Copied {
    pub files: u64,
    pub bytes: u64,
}

fn copy_data(from: &Handle, to: &Handle, what: &str, copied: &mut Copied, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let mut got = 0u32;
        if unsafe { ReadFile(from.0, buf.as_mut_ptr(), buf.len() as u32, &mut got, std::ptr::null_mut()) } == 0 {
            return Err(format!("read {what}: {}", std::io::Error::last_os_error()));
        }
        if got == 0 {
            break;
        }
        write_all(to, &buf[..got as usize], what)?;
        copied.bytes += got as u64;
        progress(copied.bytes);
    }
    // The file's times and plain attributes, like robocopy /COPY:DAT.
    let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<FILE_BASIC_INFO>() as u32;
    if unsafe { GetFileInformationByHandleEx(from.0, FileBasicInfo, (&mut basic as *mut FILE_BASIC_INFO).cast(), size) } != 0 {
        basic.ChangeTime = 0;
        basic.FileAttributes &= COPY_ATTRIBUTES;
        if basic.FileAttributes == 0 {
            basic.FileAttributes = FILE_ATTRIBUTE_NORMAL;
        }
        unsafe { SetFileInformationByHandle(to.0, FileBasicInfo, (&basic as *const FILE_BASIC_INFO).cast(), size) };
    }
    copied.files += 1;
    Ok(())
}

/// A reparse tag that names another file or folder (junction, symbolic link, WSL link...): IsReparseTagNameSurrogate.
fn is_link_tag(tag: u32) -> bool {
    tag & 0x2000_0000 != 0
}

fn reparse_tag(h: &Handle) -> Result<u32, String> {
    let mut info: FILE_ATTRIBUTE_TAG_INFO = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32;
    if unsafe { GetFileInformationByHandleEx(h.0, FileAttributeTagInfo, (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(), size) } == 0 {
        return Err(format!("read a reparse tag: {}", std::io::Error::last_os_error()));
    }
    Ok(if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 { info.ReparseTag } else { 0 })
}

fn file_id(h: &Handle) -> Result<(u32, u32, u32), String> {
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(h.0, &mut info) } == 0 {
        return Err(format!("read a file id: {}", std::io::Error::last_os_error()));
    }
    Ok((info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow))
}

/// Opens an entry of a source folder on this PC to copy it; None for a link (left out, as robocopy /XJ does: it
/// would copy what it points at). Other reparse points (cloud placeholders, deduplicated files) are files like any
/// other: the entry is held open without delete sharing while it is opened again through its filter, and both opens
/// must be the same file.
fn open_source(parent: &Handle, name: &[u16], attrs: u32, folder: bool) -> Result<Option<Handle>, String> {
    let how = if folder { Open::List } else { Open::ReadFile };
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return open_child_w(parent, name, how, false, std::ptr::null()).map(Some);
    }
    let held = nt_open(parent, name, FILE_READ_ATTRIBUTES | SYNCHRONIZE, FILE_SHARE_READ | FILE_SHARE_WRITE, FILE_OPEN, 0, std::ptr::null())?;
    if is_link_tag(reparse_tag(&held)?) {
        return Ok(None);
    }
    let req = if folder {
        Req { access: FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE, share: FILE_SHARE_READ | FILE_SHARE_WRITE, disposition: FILE_OPEN, options: FILE_DIRECTORY_FILE, attrs: 0 }
    } else {
        Req { access: FILE_GENERIC_READ | SYNCHRONIZE, share: FILE_SHARE_READ, disposition: FILE_OPEN, options: FILE_NON_DIRECTORY_FILE, attrs: 0 }
    };
    let h = nt_create(parent, name, req, std::ptr::null())?;
    if file_id(&h)? != file_id(&held)? {
        return Err(format!("{} changed while it was being copied", String::from_utf16_lossy(name)));
    }
    Ok(Some(h))
}

const STICKY_ATTRIBUTES: u32 = FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;

fn set_attributes(h: &Handle, attrs: u32) -> Result<(), String> {
    let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
    basic.FileAttributes = if attrs == 0 { FILE_ATTRIBUTE_NORMAL } else { attrs };
    let size = std::mem::size_of::<FILE_BASIC_INFO>() as u32;
    if unsafe { SetFileInformationByHandle(h.0, FileBasicInfo, (&basic as *const FILE_BASIC_INFO).cast(), size) } == 0 {
        return Err(format!("set attributes: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

/// Opens `name` under `parent` (a guest's side, never through a link) to write it whole, created with the source's
/// attributes. Windows won't overwrite a read-only, hidden or system file (desktop.ini) otherwise, so an existing one
/// is stripped of those first, by handle.
fn open_target(parent: &Handle, name: &[u16], source_attrs: u32, sd: *const core::ffi::c_void) -> Result<Handle, String> {
    let shown = String::from_utf16_lossy(name);
    let access = FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE;
    match nt_open(parent, name, access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, FILE_OPEN, FILE_NON_DIRECTORY_FILE, std::ptr::null()) {
        Ok(h) => {
            let attrs = attributes(h.0)?;
            if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(format!("{shown} is a link; GpuVM won't write through it"));
            }
            if attrs & STICKY_ATTRIBUTES != 0 {
                set_attributes(&h, attrs & COPY_ATTRIBUTES & !STICKY_ATTRIBUTES).map_err(|e| format!("{shown}: {e}"))?;
            }
        }
        Err(e) if missing(&e) => {}
        Err(e) => return Err(e),
    }
    let attrs = match source_attrs & COPY_ATTRIBUTES & !FILE_ATTRIBUTE_READONLY {
        0 => FILE_ATTRIBUTE_NORMAL,
        a => a,
    };
    let req = Req {
        access: FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        share: FILE_SHARE_READ,
        disposition: FILE_OVERWRITE_IF,
        options: FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        attrs,
    };
    let h = nt_create(parent, name, req, sd)?;
    if is_link(h.0)? {
        return Err(format!("{shown} is a link; GpuVM won't write through it"));
    }
    Ok(h)
}

fn copy_folder(from: &Handle, to: &Handle, copied: &mut Copied, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
    let owned = Sddl::parse("O:BA")?;
    for (name, attrs) in entries(from)? {
        let shown = String::from_utf16_lossy(&name);
        let folder = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
        let Some(src) = open_source(from, &name, attrs, folder)? else { continue };
        if folder {
            let dst = open_child_w(to, &name, Open::Folder, false, owned.0)?;
            copy_folder(&src, &dst, copied, progress)?;
        } else {
            let dst = open_target(to, &name, attributes(src.0)?, owned.0)?;
            copy_data(&src, &dst, &shown, copied, progress)?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Entry {
    File,
    Folder,
    Link,
}

/// What the folder `relative` under `root` holds, listed by handle; links are named as links, never opened. None
/// when the folder isn't there.
pub fn list(root: &Path, relative: &Path) -> Result<Option<Vec<(String, Entry)>>, String> {
    let (parent, name) = match existing_folder(root, relative) {
        Ok(v) => v,
        Err(e) if missing(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let dir = match open_child(&parent, &name, Open::List, false) {
        Ok(d) => d,
        Err(e) if missing(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(Some(entries(&dir)?.into_iter().map(|(n, a)| {
        let kind = if a & FILE_ATTRIBUTE_REPARSE_POINT != 0 { Entry::Link } else if a & FILE_ATTRIBUTE_DIRECTORY != 0 { Entry::Folder } else { Entry::File };
        (String::from_utf16_lossy(&n), kind)
    }).collect()))
}

/// Deletes a link (junction or symbolic link) under `root` as a link, never touching what it points at.
pub fn delete_link(root: &Path, relative: &Path) -> Result<(), String> {
    let (folder, name) = existing_folder(root, relative)?;
    let w: Vec<u16> = name.encode_utf16().collect();
    let h = nt_open(&folder, &w, DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE, 0, FILE_OPEN, 0, std::ptr::null())?;
    if !is_link(h.0)? {
        return Err(format!("{name} is not a link"));
    }
    delete_by_handle(&h).map_err(|e| format!("delete {name}: {e}"))
}

/// Opens a folder on this PC (one the person picked) to read it. A link there (a Steam library moved with a
/// junction) is resolved this once; everything inside is then walked by handle.
fn open_dir_read(path: &Path) -> Result<Handle, String> {
    let h = unsafe {
        CreateFileW(wide(&path.to_string_lossy()).as_ptr(), FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, std::ptr::null_mut())
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(format!("open {}: {}", path.display(), std::io::Error::last_os_error()));
    }
    let h = Handle(h);
    if attributes(h.0)? & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(format!("{} is not a folder", path.display()));
    }
    Ok(h)
}

/// Creates (or opens) the folders of `relative` under `root`, never through a link, and returns the last one.
fn make_folders(root: &Path, relative: &Path, sddl: Option<&str>) -> Result<Handle, String> {
    let parts = plain_parts(relative)?;
    let owned = Sddl::parse("O:BA")?;
    let mut cur = open_root(root)?;
    for (i, f) in parts.iter().enumerate() {
        let last = sddl.is_some() && i + 1 == parts.len();
        cur = open_child_sd(&cur, f, Open::Folder, last, owned.0)?;
        if last {
            apply_sddl(&cur, sddl.unwrap(), f)?;
        }
    }
    Ok(cur)
}

/// Makes the folder `relative` under `root` (a guest's volume) and its parents, never through a link; with `sddl`, the
/// folder gets that owner and protected DACL (what it holds later inherits from it).
pub fn make_folder(root: &Path, relative: &Path, sddl: Option<&str>) -> Result<(), String> {
    make_folders(root, relative, sddl).map(drop)
}

/// Copies the folder `source` on this PC into `relative` under `root` (a guest's volume), folders made as needed and
/// files replaced. Both sides are walked by handle: a link in the source is skipped, a link on the guest's side stops
/// the copy, and nothing is looked up by path again. `progress` gets the bytes copied so far.
pub fn copy_tree(source: &Path, root: &Path, relative: &Path, progress: &mut dyn FnMut(u64)) -> Result<Copied, String> {
    let from = open_dir_read(source)?;
    let to = make_folders(root, relative, None)?;
    let mut copied = Copied::default();
    copy_folder(&from, &to, &mut copied, progress)?;
    Ok(copied)
}

/// Copies one file on this PC (a link to it resolved once, like a picked folder) to `relative` under `root`, folders
/// made as needed; the guest's side is never written through a link.
pub fn copy_file(source: &Path, root: &Path, relative: &Path) -> Result<u64, String> {
    let parts = plain_parts(relative)?;
    let h = unsafe {
        CreateFileW(wide(&source.to_string_lossy()).as_ptr(), FILE_GENERIC_READ, FILE_SHARE_READ, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut())
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(format!("open {}: {}", source.display(), std::io::Error::last_os_error()));
    }
    let src = Handle(h);
    let source_attrs = attributes(src.0)?;
    if source_attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return Err(format!("{} is not a file", source.display()));
    }
    let folder = match parts.len() {
        1 => open_root(root)?,
        _ => make_folders(root, &parts[..parts.len() - 1].iter().collect::<std::path::PathBuf>(), None)?,
    };
    let owned = Sddl::parse("O:BA")?;
    let last = parts.last().unwrap();
    let dst = open_target(&folder, &last.encode_utf16().collect::<Vec<_>>(), source_attrs, owned.0)?;
    let mut copied = Copied::default();
    copy_data(&src, &dst, last, &mut copied, &mut |_| {})?;
    Ok(copied.bytes)
}

fn remove_contents(dir: &Handle) -> Result<(), String> {
    for (name, attrs) in entries(dir)? {
        let shown = String::from_utf16_lossy(&name);
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            // The link itself goes, never what it points at.
            let link = nt_open(dir, &name, DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE, 0, FILE_OPEN, 0, std::ptr::null())?;
            delete_by_handle(&link).map_err(|e| format!("delete {shown}: {e}"))?;
        } else if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
            let sub = open_child_w(dir, &name, Open::RemoveFolder, false, std::ptr::null())?;
            remove_contents(&sub)?;
            delete_by_handle(&sub).map_err(|e| format!("delete {shown}: {e}"))?;
        } else {
            let f = open_child_w(dir, &name, Open::DeleteFile, false, std::ptr::null())?;
            delete_by_handle(&f).map_err(|e| format!("delete {shown}: {e}"))?;
        }
    }
    Ok(())
}

/// Deletes the folder `relative` under `root` and all it holds, walked by handle: links inside are deleted as links,
/// never followed. Nothing when it isn't there.
pub fn remove_tree(root: &Path, relative: &Path) -> Result<(), String> {
    let (parent, name) = match existing_folder(root, relative) {
        Ok(v) => v,
        Err(e) if missing(&e) => return Ok(()),
        Err(e) => return Err(e),
    };
    let dir = match open_child(&parent, &name, Open::RemoveFolder, false) {
        Ok(d) => d,
        Err(e) if missing(&e) => return Ok(()),
        Err(e) => return Err(e),
    };
    remove_contents(&dir)?;
    delete_by_handle(&dir).map_err(|e| format!("delete {name}: {e}"))
}

/// Renames `from` to `to` (both under `root`, the target's folder must exist and the target must not), by handle.
pub fn rename(root: &Path, from: &Path, to: &Path) -> Result<(), String> {
    let (src_folder, src_name) = existing_folder(root, from)?;
    let item = open_child(&src_folder, &src_name, Open::Move, false)?;
    let (dst_folder, dst_name) = existing_folder(root, to)?;
    rename_by_handle_with(&item, &dst_folder, &dst_name, false)
}

/// Opens the root of a volume or folder only to look, refusing a link.
fn open_root_read(root: &Path) -> Result<Handle, String> {
    let h = unsafe {
        CreateFileW(wide(&root.to_string_lossy()).as_ptr(), FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, std::ptr::null_mut())
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(format!("open {}: {}", root.display(), std::io::Error::last_os_error()));
    }
    let h = Handle(h);
    if is_link(h.0)? {
        return Err(format!("{} is a link", root.display()));
    }
    Ok(h)
}

struct Sddl(*mut core::ffi::c_void);

impl Sddl {
    fn parse(s: &str) -> Result<Self, String> {
        use windows_sys::Win32::Security::Authorization::*;
        let mut sd = std::ptr::null_mut();
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(s).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
            return Err(format!("SDDL {s}: {}", std::io::Error::last_os_error()));
        }
        Ok(Sddl(sd))
    }
}

impl Drop for Sddl {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

fn write_all(file: &Handle, bytes: &[u8], what: &str) -> Result<(), String> {
    let mut written = 0u32;
    let ok = unsafe { WriteFile(file.0, bytes.as_ptr(), bytes.len() as u32, &mut written, std::ptr::null_mut()) };
    if ok == 0 || written as usize != bytes.len() {
        return Err(format!("write {what}: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

/// Renames an open file to `name` inside `folder`, both by handle (NT semantics: the name is relative to the folder's
/// handle; Win32's rename would read a bare name against the process's current directory), replacing what is there.
fn rename_by_handle(file: &Handle, folder: &Handle, name: &str) -> Result<(), String> {
    rename_by_handle_with(file, folder, name, true)
}

fn rename_by_handle_with(file: &Handle, folder: &Handle, name: &str, replace: bool) -> Result<(), String> {
    let w: Vec<u16> = name.encode_utf16().collect();
    let header = std::mem::size_of::<FILE_RENAME_INFORMATION>();
    let mut buf = vec![0u64; (header + w.len() * 2).div_ceil(8)];
    let mut io: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
    let status = unsafe {
        let info = buf.as_mut_ptr() as *mut FILE_RENAME_INFORMATION;
        (*info).Anonymous.ReplaceIfExists = replace as _;
        (*info).RootDirectory = folder.0;
        (*info).FileNameLength = (w.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(w.as_ptr(), (*info).FileName.as_mut_ptr(), w.len());
        NtSetInformationFile(file.0, &mut io, buf.as_ptr().cast(), (header + w.len() * 2) as u32, FileRenameInformation)
    };
    if status < 0 {
        return Err(format!("rename to {name}: NTSTATUS 0x{:08X}", status as u32));
    }
    Ok(())
}

fn delete_by_handle(file: &Handle) -> Result<(), String> {
    // A read-only file (as a guest or a driver package may leave one) is deleted all the same.
    let ex = FILE_DISPOSITION_INFO_EX { Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE };
    if unsafe { SetFileInformationByHandle(file.0, FileDispositionInfoEx, (&ex as *const FILE_DISPOSITION_INFO_EX).cast(), std::mem::size_of::<FILE_DISPOSITION_INFO_EX>() as u32) } != 0 {
        return Ok(());
    }
    // FAT (the EFI partition) doesn't take the extended form.
    let info =FILE_DISPOSITION_INFO { DeleteFile: 1 };
    if unsafe { SetFileInformationByHandle(file.0, FileDispositionInfo, (&info as *const FILE_DISPOSITION_INFO).cast(), std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}

/// Gives an existing folder (a machine's own folder on the host) an owner and protected DACL from SDDL.
pub fn protect_folder(path: &Path, sddl: &str) -> Result<(), String> {
    let h = unsafe {
        CreateFileW(wide(&path.to_string_lossy()).as_ptr(), WRITE_DAC | WRITE_OWNER | READ_CONTROL | FILE_READ_ATTRIBUTES, FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, std::ptr::null_mut())
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(format!("open {}: {}", path.display(), std::io::Error::last_os_error()));
    }
    let h = Handle(h);
    if is_link(h.0)? {
        return Err(format!("{} is a link", path.display()));
    }
    apply_sddl(&h, sddl, &path.to_string_lossy())
}

/// Checks by handle that every part of an existing path is a plain folder or file, never a link, and returns the
/// handle of the last part (kept open while the caller uses the path, so the object can't be swapped away).
pub fn existing_plain(root: &Path, relative: &Path) -> Result<Held, String> {
    let parts = plain_parts(relative)?;
    let mut held = vec![open_root(root)?];
    for (i, p) in parts.iter().enumerate() {
        // Folders stay open without delete sharing, so none can be swapped for a link while the caller works with the
        // path by name; the last part only needs to be checked and left for whoever opens it next.
        let how = if i + 1 < parts.len() { Open::Hold } else { Open::Existing };
        let next = open_child(held.last().unwrap(), p, how, false)?;
        held.push(next);
    }
    // The file itself is only checked: whoever opens it next (the registry loading a hive) needs it alone.
    drop(held.pop());
    Ok(Held(held))
}

/// The handles that keep a checked path as it was; drop it once done with the path.
pub struct Held(Vec<Handle>);

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().map(|o| o.status.success()).unwrap_or(false)
    }

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// One FILE_FULL_DIR_INFO record per name, laid out as a listing returns them.
    fn listing(names: &[&str]) -> Vec<u64> {
        let header = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
        let mut bytes = Vec::new();
        for (i, n) in names.iter().enumerate() {
            let name = w(n);
            let len = (header + name.len() * 2).div_ceil(8) * 8;
            let mut rec = vec![0u8; len];
            let next = if i + 1 == names.len() { 0 } else { len as u32 };
            rec[0..4].copy_from_slice(&next.to_le_bytes());
            let info = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileAttributes);
            rec[info..info + 4].copy_from_slice(&FILE_ATTRIBUTE_NORMAL.to_le_bytes());
            let name_len = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileNameLength);
            rec[name_len..name_len + 4].copy_from_slice(&((name.len() * 2) as u32).to_le_bytes());
            for (j, c) in name.iter().enumerate() {
                rec[header + j * 2..header + j * 2 + 2].copy_from_slice(&c.to_le_bytes());
            }
            bytes.extend(rec);
        }
        bytes.chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect()
    }

    #[test]
    fn only_single_plain_names_are_listed_or_opened() {
        for good in ["a.txt", "desktop.ini", ".gpuvm-1.tmp", "..a", "x y"] {
            assert!(plain_name(&w(good)), "{good:?}");
        }
        for bad in ["", ".", "..", r"J\Users\victim", "a/b", "a:b", "a\0b", r"\", &"x".repeat(256)] {
            assert!(!plain_name(&w(bad)), "{bad:?}");
        }
        let mut out = Vec::new();
        parse_entries(&listing(&[".", "..", "a.txt", "sub"]), &mut out).unwrap();
        assert_eq!(out.iter().map(|(n, _)| String::from_utf16_lossy(n)).collect::<Vec<_>>(), ["a.txt", "sub"]);
        for bad in [r"J\Users\victim", "J/x", "a:stream", "a\0b"] {
            let mut out = Vec::new();
            assert!(parse_entries(&listing(&["a.txt", bad, "z"]), &mut out).is_err(), "{bad:?} stops the listing");
        }
    }

    #[test]
    fn a_name_with_a_separator_never_reaches_past_a_link() {
        let root = std::env::temp_dir().join(format!("gpuvm-safe-sep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (vol, outside) = (root.join("vol"), root.join("outside"));
        fs::create_dir_all(&vol).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("victim.txt"), b"host").unwrap();
        assert!(junction(&vol.join("J"), &outside));
        let dir = open_root(&vol).unwrap();
        for how in [Open::DeleteFile, Open::ReadFile, Open::WriteFile, Open::Existing] {
            assert!(open_child_w(&dir, &w(r"J\victim.txt"), how, false, std::ptr::null()).is_err());
            assert!(open_child_w(&dir, &w("J/victim.txt"), how, false, std::ptr::null()).is_err());
        }
        assert!(nt_open(&dir, &w(r"J\victim.txt"), DELETE | SYNCHRONIZE, 0, FILE_OPEN, 0, std::ptr::null()).is_err());
        drop(dir);
        remove_tree(&root, Path::new("vol")).unwrap();
        assert_eq!(fs::read(outside.join("victim.txt")).unwrap(), b"host");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn writes_plain_paths_and_refuses_links_and_escapes() {
        let root = std::env::temp_dir().join(format!("gpuvm-safe-{}", std::process::id()));
        let (vol, outside) = (root.join("vol"), root.join("outside"));
        fs::create_dir_all(&vol).unwrap();
        fs::create_dir_all(&outside).unwrap();

        write_file(&vol, Path::new(r"GpuVM\setup\a.txt"), b"one").unwrap();
        write_file(&vol, Path::new(r"GpuVM\setup\a.txt"), b"two").unwrap();
        assert_eq!(fs::read(vol.join(r"GpuVM\setup\a.txt")).unwrap(), b"two");

        for bad in [r"..\outside\x.txt", r"C:\x.txt", r"\x.txt", r"a.txt:stream", ""] {
            assert!(write_file(&vol, Path::new(bad), b"no").is_err(), "{bad:?}");
        }

        assert!(junction(&vol.join("Planted"), &outside), "could not create a junction");
        assert!(write_file(&vol, Path::new(r"Planted\x.txt"), b"no").is_err());
        assert!(junction(&vol.join(r"GpuVM\Deep"), &outside));
        assert!(write_file(&vol, Path::new(r"GpuVM\Deep\sub\x.txt"), b"no").is_err());
        assert!(fs::read_dir(&outside).unwrap().next().is_none(), "nothing may land outside");
        assert!(write_file(&vol.join("Planted"), Path::new("x.txt"), b"no").is_err(), "a link as the root itself");

        assert!(existing_plain(&vol, Path::new(r"GpuVM\setup\a.txt")).is_ok());
        assert!(existing_plain(&vol, Path::new(r"GpuVM\missing.txt")).is_err());
        assert!(existing_plain(&vol, Path::new(r"Planted")).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn protected_writes_set_owner_and_a_protected_dacl() {
        let root = std::env::temp_dir().join(format!("gpuvm-safe-acl-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        write_file_protected(&root, Path::new(r"ProgramData\GpuVM\Agent\secret"), &[7u8; 32], Some("O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)")).unwrap();
        let acl = |p: &Path| String::from_utf8_lossy(&std::process::Command::new("icacls").arg(p).output().unwrap().stdout).to_string();
        for p in [root.join(r"ProgramData\GpuVM\Agent"), root.join(r"ProgramData\GpuVM\Agent\secret")] {
            let a = acl(&p).replace(&p.display().to_string(), "");
            assert!(!a.contains("(I)"), "nothing inherited: {a}");
            assert!(!a.to_lowercase().contains("users") && !a.contains("Everyone"), "{a}");
        }
        assert_eq!(fs::read(root.join(r"ProgramData\GpuVM\Agent\secret")).unwrap(), [7u8; 32]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_already_in_the_protected_folder_stays_readable() {
        let root = std::env::temp_dir().join(format!("gpuvm-safe-inherit-{}", std::process::id()));
        fs::create_dir_all(root.join(r"ProgramData\GpuVM\Agent")).unwrap();
        fs::write(root.join(r"ProgramData\GpuVM\Agent\winget"), b"stamp").unwrap();
        write_file_protected(&root, Path::new(r"ProgramData\GpuVM\Agent\secret"), &[7u8; 32], Some("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)")).unwrap();
        assert_eq!(fs::read(root.join(r"ProgramData\GpuVM\Agent\winget")).unwrap(), b"stamp");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_prepared_and_held_open_at_the_target_never_sees_the_secret() {
        use std::io::Read;
        let root = std::env::temp_dir().join(format!("gpuvm-safe-held-{}", std::process::id()));
        fs::create_dir_all(root.join(r"Agent")).unwrap();
        fs::write(root.join(r"Agent\secret"), b"planted").unwrap();
        let mut held = fs::File::open(root.join(r"Agent\secret")).unwrap();
        // Windows won't replace a file someone holds open: the write fails instead of exposing anything.
        assert!(write_file_protected(&root, Path::new(r"Agent\secret"), &[9u8; 32], Some("O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)")).is_err());
        let mut seen = Vec::new();
        held.read_to_end(&mut seen).unwrap();
        assert_eq!(seen, b"planted");
        assert_eq!(fs::read_dir(root.join("Agent")).unwrap().count(), 1, "no temporary file left");
        drop(held);
        write_file_protected(&root, Path::new(r"Agent\secret"), &[9u8; 32], Some("O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)")).unwrap();
        assert_eq!(fs::read(root.join(r"Agent\secret")).unwrap(), [9u8; 32], "replaced once nobody holds it");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn existence_checks_never_follow_links() {
        let root = std::env::temp_dir().join(format!("gpuvm-safe-kind-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (vol, outside) = (root.join("vol"), root.join("outside"));
        fs::create_dir_all(vol.join(r"Windows\System32\config")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(vol.join(r"Windows\System32\config\SOFTWARE"), b"x").unwrap();
        fs::write(outside.join("SOFTWARE"), b"host").unwrap();
        assert!(is_file(&vol, Path::new(r"Windows\System32\config\SOFTWARE")));
        assert!(is_dir(&vol, Path::new(r"Windows\System32")));
        assert!(!is_dir(&vol, Path::new(r"Windows\System32\config\SOFTWARE")));
        assert_eq!(kind(&vol, Path::new(r"Windows\nothing\x")).unwrap(), None);
        assert!(junction(&vol.join("Linked"), &outside));
        assert!(!is_file(&vol, Path::new(r"Linked\SOFTWARE")), "a file behind a link doesn't count");
        assert!(kind(&vol, Path::new(r"Linked\SOFTWARE")).is_err());
        assert!(read_json(&vol, Path::new(r"Windows\nothing.json"), 10).unwrap().is_none());
        fs::write(vol.join("a.json"), "\u{feff}{\"k\":1}").unwrap();
        assert_eq!(read_json(&vol, Path::new("a.json"), 100).unwrap().unwrap()["k"], 1);
        assert!(read_json(&vol, Path::new("a.json"), 3).is_err(), "larger than the limit");
        let mut f = open_file(&vol, Path::new(r"Windows\System32\config\SOFTWARE")).unwrap().unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut f, &mut s).unwrap();
        assert_eq!(s, "x");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copies_trees_by_handle_skipping_source_links_and_refusing_guest_links() {
        let root = std::env::temp_dir().join(format!("gpuvm-safe-copy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (src, vol, outside) = (root.join("src"), root.join("vol"), root.join("outside"));
        fs::create_dir_all(src.join(r"a\b")).unwrap();
        fs::create_dir_all(&vol).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(src.join("top.txt"), b"top").unwrap();
        fs::write(src.join(r"a\b\deep.bin"), vec![7u8; 3 << 20]).unwrap();
        fs::write(outside.join("secret.txt"), b"host only").unwrap();
        assert!(junction(&src.join("skip"), &outside));
        let mut seen = 0;
        let copied = copy_tree(&src, &vol, Path::new(r"Lib\steamapps"), &mut |b| seen = b).unwrap();
        assert_eq!(copied, Copied { files: 2, bytes: 3 + (3 << 20) });
        assert_eq!(seen, copied.bytes);
        assert_eq!(fs::read(vol.join(r"Lib\steamapps\top.txt")).unwrap(), b"top");
        assert_eq!(fs::read(vol.join(r"Lib\steamapps\a\b\deep.bin")).unwrap().len(), 3 << 20);
        assert!(!vol.join(r"Lib\steamapps\skip").exists(), "links in the source are left out");
        // Copied again: files are replaced, nothing doubles.
        assert_eq!(copy_tree(&src, &vol, Path::new(r"Lib\steamapps"), &mut |_| {}).unwrap().files, 2);

        // The guest planted a link where the copy goes, at the top or deep inside.
        assert!(junction(&vol.join("Planted"), &outside));
        assert!(copy_tree(&src, &vol, Path::new(r"Planted\x"), &mut |_| {}).is_err());
        fs::remove_dir_all(vol.join(r"Lib\steamapps\a\b")).unwrap();
        assert!(junction(&vol.join(r"Lib\steamapps\a\b"), &outside));
        assert!(copy_tree(&src, &vol, Path::new(r"Lib\steamapps"), &mut |_| {}).is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 1, "nothing lands outside");
        assert_eq!(copy_tree(&src.join("skip"), &vol, Path::new("y"), &mut |_| {}).unwrap().files, 1, "a picked folder may be a link");
        assert_eq!(fs::read(vol.join(r"y\secret.txt")).unwrap(), b"host only");

        copy_file(&src.join("top.txt"), &vol, Path::new(r"Windows\System32\top.txt")).unwrap();
        assert_eq!(fs::read(vol.join(r"Windows\System32\top.txt")).unwrap(), b"top");
        assert!(copy_file(&src.join("top.txt"), &vol, Path::new(r"Planted\top.txt")).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    fn set_attrs(p: &Path, attrs: u32) {
        assert!(unsafe { SetFileAttributesW(wide(&p.to_string_lossy()).as_ptr(), attrs) } != 0, "{}", p.display());
    }

    fn attrs_of(p: &Path) -> u32 {
        use std::os::windows::fs::MetadataExt;
        fs::metadata(p).unwrap().file_attributes()
    }

    #[test]
    fn copies_again_over_read_only_hidden_and_system_files() {
        let root = std::env::temp_dir().join(format!("gpuvm-safe-attrs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (src, vol) = (root.join("src"), root.join("vol"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&vol).unwrap();
        fs::write(src.join("desktop.ini"), b"one").unwrap();
        fs::write(src.join("ro.txt"), b"one").unwrap();
        set_attrs(&src.join("desktop.ini"), FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM);
        set_attrs(&src.join("ro.txt"), FILE_ATTRIBUTE_READONLY);
        copy_tree(&src, &vol, Path::new("Lib"), &mut |_| {}).unwrap();
        let ini = vol.join(r"Lib\desktop.ini");
        assert_eq!(attrs_of(&ini) & STICKY_ATTRIBUTES, FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM);
        assert_eq!(attrs_of(&vol.join(r"Lib\ro.txt")) & STICKY_ATTRIBUTES, FILE_ATTRIBUTE_READONLY);

        set_attrs(&src.join("desktop.ini"), FILE_ATTRIBUTE_NORMAL);
        set_attrs(&src.join("ro.txt"), FILE_ATTRIBUTE_NORMAL);
        fs::write(src.join("desktop.ini"), b"two").unwrap();
        fs::write(src.join("ro.txt"), b"two").unwrap();
        set_attrs(&src.join("desktop.ini"), FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM);
        assert_eq!(copy_tree(&src, &vol, Path::new("Lib"), &mut |_| {}).unwrap().files, 2, "imported again");
        assert_eq!(fs::read(&ini).unwrap(), b"two");
        assert_eq!(fs::read(vol.join(r"Lib\ro.txt")).unwrap(), b"two");
        assert_eq!(attrs_of(&vol.join(r"Lib\ro.txt")) & STICKY_ATTRIBUTES, 0);

        let driver = vol.join(r"Windows\System32\drv.sys");
        fs::create_dir_all(driver.parent().unwrap()).unwrap();
        fs::write(&driver, b"old").unwrap();
        set_attrs(&driver, FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_SYSTEM);
        copy_file(&src.join("ro.txt"), &vol, Path::new(r"Windows\System32\drv.sys")).unwrap();
        assert_eq!(fs::read(&driver).unwrap(), b"two");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn only_name_surrogate_reparse_tags_count_as_links() {
        for link in [0xA000_0003u32, 0xA000_000C, 0xA000_001D, 0xA000_0027] {
            assert!(is_link_tag(link), "{link:#x}");
        }
        for placeholder in [0x9000_001Au32, 0x9000_601A, 0x8000_0013, 0x8000_0017, 0x0000_0000] {
            assert!(!is_link_tag(placeholder), "{placeholder:#x}");
        }
    }

    #[test]
    fn symbolic_links_in_the_source_are_left_out_too() {
        let root = std::env::temp_dir().join(format!("gpuvm-safe-symlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (src, vol, outside) = (root.join("src"), root.join("vol"), root.join("outside"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&vol).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), b"host").unwrap();
        fs::write(src.join("keep.txt"), b"k").unwrap();
        if std::os::windows::fs::symlink_file(outside.join("secret.txt"), src.join("file-link")).is_err()
            || std::os::windows::fs::symlink_dir(&outside, src.join("dir-link")).is_err()
        {
            eprintln!("symbolic links need the privilege to create them; skipped");
            let _ = fs::remove_dir_all(&root);
            return;
        }
        assert_eq!(copy_tree(&src, &vol, Path::new("Lib"), &mut |_| {}).unwrap().files, 1);
        assert!(!vol.join(r"Lib\file-link").exists() && !vol.join(r"Lib\dir-link").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn removes_trees_deleting_links_as_links_and_renames_by_handle() {
        let root = std::env::temp_dir().join(format!("gpuvm-safe-remove-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (vol, outside) = (root.join("vol"), root.join("outside"));
        fs::create_dir_all(vol.join(r"Store\new\x\y")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"host").unwrap();
        fs::write(vol.join(r"Store\new\x\y\f.txt"), b"f").unwrap();
        let ro = vol.join(r"Store\new\x\ro.txt");
        fs::write(&ro, b"r").unwrap();
        let mut p = fs::metadata(&ro).unwrap().permissions();
        p.set_readonly(true);
        fs::set_permissions(&ro, p).unwrap();
        assert!(junction(&vol.join(r"Store\new\x\link"), &outside));
        fs::create_dir_all(vol.join(r"Store\old")).unwrap();
        fs::write(vol.join(r"Store\old\o.txt"), b"o").unwrap();

        remove_tree(&vol, Path::new(r"Store\old")).unwrap();
        assert!(!vol.join(r"Store\old").exists());
        rename(&vol, Path::new(r"Store\new"), Path::new(r"Store\old")).unwrap();
        assert!(vol.join(r"Store\old\x\y\f.txt").is_file() && !vol.join(r"Store\new").exists());
        fs::create_dir_all(vol.join(r"Store\other")).unwrap();
        assert!(rename(&vol, Path::new(r"Store\other"), Path::new(r"Store\old")).is_err(), "never over something there");

        remove_tree(&vol, Path::new(r"Store\old")).unwrap();
        assert!(!vol.join(r"Store\old").exists(), "read-only files and links inside go too");
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"host", "a link is deleted, never followed");
        remove_tree(&vol, Path::new(r"Store\gone")).unwrap();
        remove_tree(&vol, Path::new(r"Nothing\gone")).unwrap();
        assert!(junction(&vol.join("Top"), &outside));
        assert!(remove_tree(&vol, Path::new(r"Top\x")).is_err());
        assert!(remove_tree(&vol, Path::new("Top")).is_err(), "a link isn't removed as a folder");
        assert!(outside.join("keep.txt").exists());

        make_folder(&vol, Path::new(r"GpuVM\hcs-run"), Some("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)")).unwrap();
        let acl = String::from_utf8_lossy(&std::process::Command::new("icacls").arg(vol.join(r"GpuVM\hcs-run")).output().unwrap().stdout).to_string();
        assert!(!acl.contains("(I)") && acl.matches("(OI)(CI)(F)").count() == 2, "{acl}");
        assert!(make_folder(&vol, Path::new(r"Top\x"), None).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_replaces_and_deletes_without_following_links() {
        let root = std::env::temp_dir().join(format!("gpuvm-safe-rw-{}", std::process::id()));
        let outside = root.join("outside");
        let vol = root.join("vol");
        fs::create_dir_all(vol.join(r"Windows\config")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(vol.join(r"Windows\config\SYSTEM"), b"old").unwrap();
        fs::write(vol.join(r"Windows\config\SYSTEM.LOG1"), b"log").unwrap();
        fs::write(outside.join("SYSTEM"), b"host").unwrap();
        let rel = Path::new(r"Windows\config\SYSTEM");
        assert_eq!(read_file(&vol, rel, 100).unwrap().unwrap(), b"old");
        assert!(read_file(&vol, Path::new(r"Windows\config\nothing"), 100).unwrap().is_none());
        assert!(read_file(&vol, rel, 2).is_err(), "larger than the limit");
        replace_file(&vol, rel, b"new").unwrap();
        assert_eq!(fs::read(vol.join(rel)).unwrap(), b"new");
        delete_file(&vol, Path::new(r"Windows\config\SYSTEM.LOG1")).unwrap();
        assert!(!vol.join(r"Windows\config\SYSTEM.LOG1").exists());
        delete_file(&vol, Path::new(r"Windows\config\SYSTEM.LOG2")).unwrap();
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(vol.join("Linked")).arg(&outside).output().map(|o| o.status.success()).unwrap_or(false);
        assert!(made, "the test could not create a junction");
        assert!(read_file(&vol, Path::new(r"Linked\SYSTEM"), 100).is_err());
        assert!(replace_file(&vol, Path::new(r"Linked\SYSTEM"), b"x").is_err());
        assert!(delete_file(&vol, Path::new(r"Linked\SYSTEM")).is_err());
        assert_eq!(fs::read(outside.join("SYSTEM")).unwrap(), b"host");
        let _ = fs::remove_dir_all(&root);
    }
}

use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::RemoteDesktop::*;
use windows_sys::Win32::System::Threading::*;

mod client;
mod files;
pub mod http;
mod memory;
mod pipe;
pub mod program;
mod registry;
mod security;

pub use client::{known_folder, AsClient};
pub use files::{create_file, create_file_for, delete_on_close, file_info, final_path, volume_names};
pub use memory::{text_of, zeroed, Local, LocalText, Zeroed};
pub use pipe::{client_pid, end_client, new_pipe, wait_client};
pub use registry::machine_text;
pub use security::{sid_text, SecurityDescriptor};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn wide_path(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// The code of this thread's last Windows error. Dropping a handle or any other call in between can change it.
pub fn last_code() -> u32 {
    code_of(&io::Error::last_os_error())
}

/// Windows' code of an error; 0 when it didn't come from Windows.
pub fn code_of(e: &io::Error) -> u32 {
    e.raw_os_error().unwrap_or(0) as u32
}

pub fn last_error(what: &str) -> String {
    failed(what, &io::Error::last_os_error())
}

/// `last_error`, for an error read before something else could change it.
pub fn failed(what: &str, e: &io::Error) -> String {
    format!("{what} failed (error {})", code_of(e))
}

/// A kernel handle, closed when dropped.
pub struct Handle(HANDLE);

impl Handle {
    /// # Safety
    /// `h` is null, INVALID_HANDLE_VALUE, or an open handle that CloseHandle closes and that nobody else closes.
    pub unsafe fn own(h: HANDLE) -> Handle {
        Handle(h)
    }

    /// Valid only while this value lives.
    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

// SAFETY: a kernel handle belongs to the process, not to the thread that opened it, and only its owner closes it.
unsafe impl Send for Handle {}
// SAFETY: the same; sharing it shares only its value.
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: a valid handle this value owns, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

impl AsRawHandle for Handle {
    fn as_raw_handle(&self) -> RawHandle {
        self.0
    }
}

impl From<Handle> for File {
    fn from(h: Handle) -> File {
        let h = std::mem::ManuallyDrop::new(h);
        // SAFETY: the handle was `h`'s alone, and `h` no longer closes it: the file does.
        unsafe { File::from_raw_handle(h.0) }
    }
}

/// OpenProcess with exactly these rights and a handle no child process inherits.
pub fn open_process_for(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> io::Result<Handle> {
    // SAFETY: plain values; the handle is owned by Handle from here on.
    let h = unsafe { OpenProcess(access, 0, pid) };
    if h.is_null() { Err(io::Error::last_os_error()) } else { Ok(Handle(h)) }
}

pub fn open_process(pid: u32) -> Result<Handle, String> {
    open_process_for(pid, PROCESS_QUERY_LIMITED_INFORMATION).map_err(|e| failed("OpenProcess", &e))
}

pub fn process_image(process: HANDLE) -> Result<PathBuf, String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: the buffer is valid for the length given, and Windows says how much of it it wrote.
    if unsafe { QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) } == 0 {
        return Err(last_error("QueryFullProcessImageNameW"));
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

// The command line Windows recorded when the process was started, split as the program itself reads it.
pub fn process_arguments(process: HANDLE) -> Result<Vec<String>, String> {
    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
    let mut len = 0u32;
    // SAFETY: without a buffer it only says the size it needs.
    unsafe { NtQueryInformationProcess(process, ProcessCommandLineInformation, std::ptr::null_mut(), 0, &mut len) };
    if len < 16 || len > 1 << 20 {
        return Err("The program's command line couldn't be read.".into());
    }
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: the buffer holds at least `len` bytes.
    if unsafe { NtQueryInformationProcess(process, ProcessCommandLineInformation, buf.as_mut_ptr().cast(), len, &mut len) } < 0 {
        return Err("The program's command line couldn't be read.".into());
    }
    // SAFETY: a successful query leaves a UNICODE_STRING at the start of the buffer (aligned, and at least its 16 bytes
    // long), whose text is in the same buffer.
    let text = unsafe {
        let us = &*(buf.as_ptr() as *const windows_sys::Win32::Foundation::UNICODE_STRING);
        if us.Buffer.is_null() { String::new() } else { String::from_utf16_lossy(std::slice::from_raw_parts(us.Buffer, us.Length as usize / 2)) }
    };
    Ok(split_arguments(&text))
}

pub fn split_arguments(text: &str) -> Vec<String> {
    use windows_sys::Win32::UI::Shell::CommandLineToArgvW;
    if text.trim().is_empty() {
        return Vec::new();
    }
    let mut n = 0;
    // SAFETY: a NUL-terminated text; the array it returns is one block for the caller to free.
    let argv = unsafe { Local::new(CommandLineToArgvW(wide(text).as_ptr(), &mut n)) };
    if argv.as_ptr().is_null() {
        return Vec::new();
    }
    // SAFETY: the array has `n` NUL-terminated texts, alive until it is dropped.
    (0..n as usize).map(|i| unsafe { text_of(*argv.as_ptr().add(i)) }).collect()
}

pub fn process_token(process: HANDLE) -> Result<Handle, String> {
    let mut token = std::ptr::null_mut();
    // SAFETY: the token it opens is owned by Handle from here on.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(last_error("OpenProcessToken"));
    }
    Ok(Handle(token))
}

pub fn session_of(pid: u32) -> u32 {
    let mut session = u32::MAX;
    // SAFETY: writes one u32; on failure the value stays "no session".
    unsafe { ProcessIdToSessionId(pid, &mut session) };
    session
}

/// What Windows says of a token: one of its structures, which can point at SIDs further on in the same buffer. Kept as
/// u64 so any of them is aligned.
struct TokenInfo(Vec<u64>);

impl TokenInfo {
    /// # Safety
    /// `T` is the structure Windows documents for the class that was asked for.
    unsafe fn read<T>(&self) -> &T {
        assert!(std::mem::size_of::<T>() <= self.0.len() * 8 && std::mem::align_of::<T>() <= 8);
        // SAFETY: aligned and inside the buffer (checked above), and written by Windows as a T (the caller's part).
        unsafe { &*self.0.as_ptr().cast() }
    }
}

fn token_info(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> Result<TokenInfo, String> {
    let mut len = 0u32;
    // SAFETY: without a buffer it only says the size it needs.
    unsafe { GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut len) };
    let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
    // SAFETY: the buffer holds at least `len` bytes.
    if unsafe { GetTokenInformation(token, class, buf.as_mut_ptr().cast(), len, &mut len) } == 0 {
        return Err(last_error("GetTokenInformation"));
    }
    Ok(TokenInfo(buf))
}

fn elevation_type(token: HANDLE) -> Result<TOKEN_ELEVATION_TYPE, String> {
    // SAFETY: TokenElevationType answers a TOKEN_ELEVATION_TYPE.
    Ok(unsafe { *token_info(token, TokenElevationType)?.read::<TOKEN_ELEVATION_TYPE>() })
}

fn linked_token(token: HANDLE) -> Result<Handle, String> {
    // SAFETY: TokenLinkedToken answers a TOKEN_LINKED_TOKEN, whose handle is the caller's to close.
    Ok(Handle(unsafe { token_info(token, TokenLinkedToken)?.read::<TOKEN_LINKED_TOKEN>().LinkedToken }))
}

pub fn token_sid(token: HANDLE) -> Result<String, String> {
    let info = token_info(token, TokenUser)?;
    // SAFETY: TokenUser answers a TOKEN_USER, whose SID is in the same buffer, still alive.
    unsafe { sid_text(info.read::<TOKEN_USER>().User.Sid) }.map_err(|e| failed("ConvertSidToStringSidW", &e))
}

fn token_groups(token: HANDLE) -> Result<Vec<(String, u32)>, String> {
    let info = token_info(token, TokenGroups)?;
    // SAFETY: TokenGroups answers a TOKEN_GROUPS.
    let count = unsafe { info.read::<TOKEN_GROUPS>() }.GroupCount as usize;
    let groups = info.0.as_ptr().cast::<TOKEN_GROUPS>();
    // SAFETY: the structure declares one group and is followed, in the same buffer, by as many as it counts.
    let list = unsafe { std::slice::from_raw_parts((&raw const (*groups).Groups).cast::<SID_AND_ATTRIBUTES>(), count) };
    // SAFETY: each group's SID is in the same buffer, still alive.
    list.iter().map(|g| unsafe { sid_text(g.Sid) }.map(|s| (s, g.Attributes)).map_err(|e| failed("ConvertSidToStringSidW", &e))).collect()
}

const ADMINISTRATORS: &str = "S-1-5-32-544";
const SE_GROUP_ENABLED: u32 = 0x4;
const SE_GROUP_USE_FOR_DENY_ONLY: u32 = 0x10;

/// Whether a token's groups grant Administrators (present and enabled, not deny-only as in a UAC filtered token).
pub fn groups_grant_admin(groups: &[(String, u32)]) -> bool {
    groups.iter().any(|(sid, attr)| {
        sid == ADMINISTRATORS && attr & SE_GROUP_ENABLED != 0 && attr & SE_GROUP_USE_FOR_DENY_ONLY == 0
    })
}

/// The same rule the worker's token follows: a UAC filtered token counts through its linked (full) token; any other
/// token through its own groups.
pub fn admin_decision(elevation_type: i32, own: &[(String, u32)], linked: Option<&[(String, u32)]>) -> bool {
    if elevation_type == TokenElevationTypeLimited { linked.is_some_and(groups_grant_admin) } else { groups_grant_admin(own) }
}

/// Whether the user behind `token` is an administrator of this PC, elevated now or through UAC.
pub fn token_is_admin(token: HANDLE) -> Result<bool, String> {
    let kind = elevation_type(token)?;
    let own = token_groups(token)?;
    let linked = if kind == TokenElevationTypeLimited {
        Some(token_groups(linked_token(token)?.0)?)
    } else {
        None
    };
    Ok(admin_decision(kind, &own, linked.as_deref()))
}

pub fn token_elevated(token: HANDLE) -> Result<bool, String> {
    // SAFETY: TokenElevation answers a TOKEN_ELEVATION.
    Ok(unsafe { token_info(token, TokenElevation)?.read::<TOKEN_ELEVATION>().TokenIsElevated } != 0)
}

// The linked token of their filtered token: the rights a UAC "Yes" gives; non-administrators have none.
pub fn elevated_user_token(session: u32, expected_sid: &str) -> Result<Handle, String> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: the token it opens is owned by Handle from here on.
    if unsafe { WTSQueryUserToken(session, &mut raw) } == 0 {
        return Err(last_error("WTSQueryUserToken"));
    }
    let token = Handle(raw);
    if token_sid(token.0)? != expected_sid {
        return Err("The Windows session belongs to another user.".into());
    }
    let source = if elevation_type(token.0)? == TokenElevationTypeLimited {
        linked_token(token.0)?
    } else if token_elevated(token.0)? {
        token
    } else {
        return Err("GpuVM needs an administrator account on this PC.".into());
    };
    let mut primary = std::ptr::null_mut();
    // SAFETY: an open token; the copy is owned by Handle from here on.
    if unsafe { DuplicateTokenEx(source.0, TOKEN_ALL_ACCESS, std::ptr::null(), SecurityImpersonation, TokenPrimary, &mut primary) } == 0 {
        return Err(last_error("DuplicateTokenEx"));
    }
    Ok(Handle(primary))
}

/// Turns on a privilege the process token holds but has off (administrators hold SeRestorePrivilege, which lets a
/// file be created with SYSTEM as its owner).
pub fn enable_privilege(name: &str) -> Result<(), String> {
    // SAFETY: this process's own token (owned by Handle), a NUL-terminated name and structures that outlive the calls.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
            return Err(last_error("OpenProcessToken"));
        }
        let token = Handle(token);
        let mut luid = LUID { LowPart: 0, HighPart: 0 };
        if LookupPrivilegeValueW(std::ptr::null(), wide(name).as_ptr(), &mut luid) == 0 {
            return Err(last_error(name));
        }
        let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
        AdjustTokenPrivileges(token.0, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut());
        if last_code() != ERROR_SUCCESS {
            return Err(format!("{name} is not held by this process"));
        }
        Ok(())
    }
}

/// The session at this PC's screen and the SID of whoever is signed in to it.
pub fn console_user() -> Option<(u32, String)> {
    // SAFETY: no arguments.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    if session == u32::MAX {
        return None;
    }
    let mut raw = std::ptr::null_mut();
    // SAFETY: the token it opens is owned by Handle from here on.
    if unsafe { WTSQueryUserToken(session, &mut raw) } == 0 {
        return None;
    }
    let token = Handle(raw);
    token_sid(token.0).ok().map(|sid| (session, sid))
}

/// The SID of the user signed in to `session`, while Windows still has their token.
pub fn session_sid(session: u32) -> Option<String> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: the token it opens is owned by Handle from here on.
    if unsafe { WTSQueryUserToken(session, &mut raw) } == 0 {
        return None;
    }
    let token = Handle(raw);
    token_sid(token.0).ok()
}

pub fn own_sid() -> Result<String, String> {
    // SAFETY: no arguments; a constant that stands for this process and is never closed.
    token_sid(process_token(unsafe { GetCurrentProcess() })?.0)
}

pub fn random_hex() -> String {
    crate::wire::hex(&crate::wire::random::<16>())
}

pub fn is_plain_local_path(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' && !path.contains("\\\\") && !path.contains('/')
        && !path.split('\\').any(|part| part == ".." || part == ".")
}

// A link anywhere in the path (junction, symbolic link) changes the final path, so the open is checked against it.
#[derive(Clone, Copy)]
pub enum PathAccess {
    ReadFile,
    ListFolder,
    WriteFolder,
}

pub fn check_access(path: &str, kind: PathAccess) -> Result<(), String> {
    let (access, flags) = match kind {
        PathAccess::ReadFile => (GENERIC_READ, 0),
        PathAccess::ListFolder => (FILE_LIST_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS),
        PathAccess::WriteFolder => (FILE_ADD_FILE, FILE_FLAG_BACKUP_SEMANTICS),
    };
    let h = create_file(path, access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, OPEN_EXISTING, flags).map_err(|e| match code_of(&e) {
        ERROR_ACCESS_DENIED => format!("Your user has no access to {path}."),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => format!("{path} doesn't exist."),
        code => format!("{path} couldn't be opened (error {code})."),
    })?;
    let real = final_path(&h).map_err(|e| failed("GetFinalPathNameByHandleW", &e))?;
    let real = real.strip_prefix(r"\\?\").unwrap_or(&real);
    if !same_place(real, &long_path(path)) {
        return Err(format!("{path} goes through a link to another folder; choose the real location."));
    }
    Ok(())
}

/// The path with its 8.3 short names (C:\Users\ABCDEF~1) written out long. Links are not followed: a junction keeps its
/// own name, so a path through one still differs from the opened handle's final path. Unchanged when it can't be read.
pub fn long_path(path: &str) -> String {
    let mut buf = vec![0u16; 32768];
    // SAFETY: a NUL-terminated path and a buffer valid for the length given.
    let n = unsafe { GetLongPathNameW(wide(path).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n > 0 && n < buf.len() { String::from_utf16_lossy(&buf[..n]) } else { path.to_string() }
}

/// Whether an opened handle's final path is the path that was asked for, written out long.
pub fn same_place(real: &str, long: &str) -> bool {
    real.trim_end_matches('\\').eq_ignore_ascii_case(long.trim_end_matches('\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_is_told_with_its_code_even_after_another_call() {
        assert_eq!(failed("Opening", &io::Error::from_raw_os_error(5)), "Opening failed (error 5)");
        // SAFETY: plain values.
        unsafe { SetLastError(ERROR_PIPE_CONNECTED) };
        assert_eq!((last_code(), last_error("x")), (535, "x failed (error 535)".into()));
        // SAFETY: plain values.
        unsafe { SetLastError(0) };
        assert_eq!(last_error("x"), "x failed (error 0)");
    }

    #[test]
    fn a_process_is_opened_by_its_id_or_says_why_not() {
        let own = open_process(std::process::id()).unwrap();
        assert!(process_image(own.0).unwrap().is_absolute());
        assert_eq!(open_process(0).err().unwrap(), "OpenProcess failed (error 87)");
        assert_eq!(code_of(&open_process_for(0, PROCESS_SYNCHRONIZE).err().unwrap()), ERROR_INVALID_PARAMETER);
    }

    #[test]
    fn a_command_line_is_split_as_programs_read_it() {
        assert_eq!(split_arguments(r#""C:\a b\x.exe" one "two words" "" "#), [r"C:\a b\x.exe", "one", "two words", ""]);
        assert!(split_arguments("  ").is_empty());
    }

    const ENABLED: u32 = SE_GROUP_ENABLED | 0x2 | 0x1;
    const DENY_ONLY: u32 = SE_GROUP_USE_FOR_DENY_ONLY;

    fn groups(list: &[(&str, u32)]) -> Vec<(String, u32)> {
        list.iter().map(|(s, a)| (s.to_string(), *a)).collect()
    }

    #[test]
    fn this_process_reads_its_own_token() {
        // SAFETY: no arguments; the constant that stands for this process.
        let token = process_token(unsafe { GetCurrentProcess() }).unwrap();
        let sid = own_sid().unwrap();
        assert!(sid.starts_with("S-1-") && sid == token_sid(token.0).unwrap(), "{sid}");
        let groups = token_groups(token.0).unwrap();
        assert!(groups.iter().any(|(sid, _)| sid == "S-1-1-0"), "Everyone is a group of any token: {groups:?}");
        assert!([TokenElevationTypeDefault, TokenElevationTypeFull, TokenElevationTypeLimited].contains(&elevation_type(token.0).unwrap()));
    }

    #[test]
    fn only_administrators_pass() {
        let users = groups(&[("S-1-5-32-545", ENABLED), ("S-1-5-4", ENABLED), ("S-1-5-11", ENABLED)]);
        let filtered = groups(&[("S-1-5-32-544", DENY_ONLY), ("S-1-5-32-545", ENABLED)]);
        let full = groups(&[("S-1-5-32-544", ENABLED | 0x8), ("S-1-5-32-545", ENABLED)]);
        let disabled = groups(&[("S-1-5-32-544", 0)]);

        assert!(!admin_decision(TokenElevationTypeDefault, &users, None), "a standard user");
        assert!(admin_decision(TokenElevationTypeLimited, &filtered, Some(&full)), "an administrator through UAC");
        assert!(!admin_decision(TokenElevationTypeLimited, &filtered, None), "a filtered token whose linked token can't be read");
        assert!(!admin_decision(TokenElevationTypeLimited, &users, Some(&users)), "a split token that isn't an administrator's");
        assert!(admin_decision(TokenElevationTypeFull, &full, None), "an elevated administrator");
        assert!(admin_decision(TokenElevationTypeDefault, &full, None), "an administrator with UAC off");
        assert!(!admin_decision(TokenElevationTypeDefault, &filtered, None), "deny-only Administrators");
        assert!(!admin_decision(TokenElevationTypeFull, &disabled, None), "a disabled group");
        assert!(!admin_decision(TokenElevationTypeDefault, &groups(&[("S-1-5-32-5440", ENABLED)]), None), "a lookalike SID");
    }
}

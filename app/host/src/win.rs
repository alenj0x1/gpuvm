use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::Cryptography::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::RemoteDesktop::*;
use windows_sys::Win32::System::Threading::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn wide_path(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

pub fn last_error(what: &str) -> String {
    format!("{what} failed (error {})", unsafe { GetLastError() })
}

pub struct Handle(pub HANDLE);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.0) };
        }
    }
}

pub fn open_process(pid: u32) -> Result<Handle, String> {
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() { Err(last_error("OpenProcess")) } else { Ok(Handle(h)) }
}

pub fn process_image(process: HANDLE) -> Result<PathBuf, String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) } == 0 {
        return Err(last_error("QueryFullProcessImageNameW"));
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

// The command line Windows recorded when the process was started, split as the program itself reads it.
pub fn process_arguments(process: HANDLE) -> Result<Vec<String>, String> {
    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
    let mut len = 0u32;
    unsafe { NtQueryInformationProcess(process, ProcessCommandLineInformation, std::ptr::null_mut(), 0, &mut len) };
    if len < 16 || len > 1 << 20 {
        return Err("The program's command line couldn't be read.".into());
    }
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    if unsafe { NtQueryInformationProcess(process, ProcessCommandLineInformation, buf.as_mut_ptr().cast(), len, &mut len) } < 0 {
        return Err("The program's command line couldn't be read.".into());
    }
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
    let argv = unsafe { CommandLineToArgvW(wide(text).as_ptr(), &mut n) };
    if argv.is_null() {
        return Vec::new();
    }
    let out = (0..n as usize).map(|i| unsafe {
        let p = *argv.add(i);
        let len = (0..).take_while(|&j| *p.add(j) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
    }).collect();
    unsafe { windows_sys::Win32::Foundation::LocalFree(argv.cast()) };
    out
}

pub fn process_token(process: HANDLE) -> Result<Handle, String> {
    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(last_error("OpenProcessToken"));
    }
    Ok(Handle(token))
}

pub fn session_of(pid: u32) -> u32 {
    let mut session = u32::MAX;
    unsafe { ProcessIdToSessionId(pid, &mut session) };
    session
}

fn token_info(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> Result<Vec<u8>, String> {
    let mut len = 0u32;
    unsafe { GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut len) };
    let mut buf = vec![0u8; len.max(8) as usize];
    if unsafe { GetTokenInformation(token, class, buf.as_mut_ptr().cast(), len, &mut len) } == 0 {
        return Err(last_error("GetTokenInformation"));
    }
    Ok(buf)
}

fn sid_text(sid: PSID) -> Result<String, String> {
    let mut text: *mut u16 = std::ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(last_error("ConvertSidToStringSidW"));
    }
    let len = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    let out = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    unsafe { LocalFree(text.cast()) };
    Ok(out)
}

pub fn token_sid(token: HANDLE) -> Result<String, String> {
    let buf = token_info(token, TokenUser)?;
    let user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
    sid_text(user.User.Sid)
}

fn token_groups(token: HANDLE) -> Result<Vec<(String, u32)>, String> {
    let buf = token_info(token, TokenGroups)?;
    let groups = unsafe { &*(buf.as_ptr() as *const TOKEN_GROUPS) };
    let list = unsafe { std::slice::from_raw_parts(groups.Groups.as_ptr(), groups.GroupCount as usize) };
    list.iter().map(|g| sid_text(g.Sid).map(|s| (s, g.Attributes as u32))).collect()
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
    let kind = i32::from_ne_bytes(token_info(token, TokenElevationType)?[..4].try_into().unwrap());
    let own = token_groups(token)?;
    let linked = if kind == TokenElevationTypeLimited {
        let buf = token_info(token, TokenLinkedToken)?;
        let linked = Handle(unsafe { (*(buf.as_ptr() as *const TOKEN_LINKED_TOKEN)).LinkedToken });
        Some(token_groups(linked.0)?)
    } else {
        None
    };
    Ok(admin_decision(kind, &own, linked.as_deref()))
}

pub fn token_elevated(token: HANDLE) -> Result<bool, String> {
    let buf = token_info(token, TokenElevation)?;
    Ok(unsafe { (*(buf.as_ptr() as *const TOKEN_ELEVATION)).TokenIsElevated } != 0)
}

// The linked token of their filtered token: the rights a UAC "Yes" gives; non-administrators have none.
pub fn elevated_user_token(session: u32, expected_sid: &str) -> Result<Handle, String> {
    let mut raw = std::ptr::null_mut();
    if unsafe { WTSQueryUserToken(session, &mut raw) } == 0 {
        return Err(last_error("WTSQueryUserToken"));
    }
    let token = Handle(raw);
    if token_sid(token.0)? != expected_sid {
        return Err("The Windows session belongs to another user.".into());
    }
    let kind = i32::from_ne_bytes(token_info(token.0, TokenElevationType)?[..4].try_into().unwrap());
    let source = if kind == TokenElevationTypeLimited {
        let buf = token_info(token.0, TokenLinkedToken)?;
        Handle(unsafe { (*(buf.as_ptr() as *const TOKEN_LINKED_TOKEN)).LinkedToken })
    } else if token_elevated(token.0)? {
        token
    } else {
        return Err("GpuVM needs an administrator account on this PC.".into());
    };
    let mut primary = std::ptr::null_mut();
    if unsafe { DuplicateTokenEx(source.0, TOKEN_ALL_ACCESS, std::ptr::null(), SecurityImpersonation, TokenPrimary, &mut primary) } == 0 {
        return Err(last_error("DuplicateTokenEx"));
    }
    Ok(Handle(primary))
}

/// Turns on a privilege the process token holds but has off (administrators hold SeRestorePrivilege, which lets a
/// file be created with SYSTEM as its owner).
pub fn enable_privilege(name: &str) -> Result<(), String> {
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
        if GetLastError() != 0 {
            return Err(format!("{name} is not held by this process"));
        }
        Ok(())
    }
}

/// The session at this PC's screen and the SID of whoever is signed in to it.
pub fn console_user() -> Option<(u32, String)> {
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    if session == u32::MAX {
        return None;
    }
    let mut raw = std::ptr::null_mut();
    if unsafe { WTSQueryUserToken(session, &mut raw) } == 0 {
        return None;
    }
    let token = Handle(raw);
    token_sid(token.0).ok().map(|sid| (session, sid))
}

/// The SID of the user signed in to `session`, while Windows still has their token.
pub fn session_sid(session: u32) -> Option<String> {
    let mut raw = std::ptr::null_mut();
    if unsafe { WTSQueryUserToken(session, &mut raw) } == 0 {
        return None;
    }
    let token = Handle(raw);
    token_sid(token.0).ok()
}

pub fn own_sid() -> Result<String, String> {
    let own = Handle(unsafe { GetCurrentProcess() });
    let t = process_token(own.0);
    std::mem::forget(own);
    token_sid(t?.0)
}

pub fn random_hex() -> String {
    let mut bytes = [0u8; 16];
    unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), bytes.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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
    let h = unsafe {
        CreateFileW(wide(path).as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, std::ptr::null(),
            OPEN_EXISTING, flags, std::ptr::null_mut())
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(match unsafe { GetLastError() } {
            ERROR_ACCESS_DENIED => format!("Your user has no access to {path}."),
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => format!("{path} doesn't exist."),
            code => format!("{path} couldn't be opened (error {code})."),
        });
    }
    let h = Handle(h);
    let mut buf = [0u16; 1024];
    let len = unsafe { GetFinalPathNameByHandleW(h.0, buf.as_mut_ptr(), buf.len() as u32, FILE_NAME_NORMALIZED) } as usize;
    if len == 0 || len >= buf.len() {
        return Err(last_error("GetFinalPathNameByHandleW"));
    }
    let real = String::from_utf16_lossy(&buf[..len]);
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

    const ENABLED: u32 = SE_GROUP_ENABLED | 0x2 | 0x1;
    const DENY_ONLY: u32 = SE_GROUP_USE_FOR_DENY_ONLY;

    fn groups(list: &[(&str, u32)]) -> Vec<(String, u32)> {
        list.iter().map(|(s, a)| (s.to_string(), *a)).collect()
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

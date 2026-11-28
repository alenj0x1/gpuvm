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

pub fn token_sid(token: HANDLE) -> Result<String, String> {
    let buf = token_info(token, TokenUser)?;
    let user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
    let mut text: *mut u16 = std::ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 {
        return Err(last_error("ConvertSidToStringSidW"));
    }
    let len = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    unsafe { LocalFree(text.cast()) };
    Ok(sid)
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

// The person's own unelevated token in this session: their shell's (the one a "Limited" scheduled task would get).
fn shell_token() -> Result<Handle, String> {
    let me = unsafe { GetCurrentProcessId() };
    let session = session_of(me);
    let my_sid = {
        let own = Handle(unsafe { GetCurrentProcess() });
        let t = process_token(own.0)?;
        std::mem::forget(own);
        token_sid(t.0)?
    };
    for p in crate::core::procs::list().iter().filter(|p| p.name.eq_ignore_ascii_case("explorer.exe") && session_of(p.pid) == session) {
        let Ok(process) = open_process(p.pid) else { continue };
        let mut raw = std::ptr::null_mut();
        if unsafe { OpenProcessToken(process.0, TOKEN_QUERY | TOKEN_DUPLICATE, &mut raw) } == 0 {
            continue;
        }
        let token = Handle(raw);
        if token_sid(token.0).ok().as_deref() != Some(my_sid.as_str()) || token_elevated(token.0).unwrap_or(true) {
            continue;
        }
        let mut primary = std::ptr::null_mut();
        if unsafe { DuplicateTokenEx(token.0, TOKEN_ALL_ACCESS, std::ptr::null(), SecurityImpersonation, TokenPrimary, &mut primary) } == 0 {
            continue;
        }
        return Ok(Handle(primary));
    }
    Err("Windows' desktop (Explorer) isn't running for your user, so the viewer can't be started without administrator rights.".into())
}

/// Starts a program as the person without elevation, in their desktop; the process handle comes back.
pub fn spawn_unelevated(exe: &Path, args: &[String]) -> Result<Handle, String> {
    use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    let token = shell_token()?;
    let mut line = wide(&format!("\"{}\" {}", exe.display(), args.join(" ")));
    let mut desktop = wide("winsta0\\default");
    let dir = exe.parent().map(wide_path);
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        si.lpDesktop = desktop.as_mut_ptr();
        let mut env = std::ptr::null_mut();
        if CreateEnvironmentBlock(&mut env, token.0, 0) == 0 {
            return Err(last_error("CreateEnvironmentBlock"));
        }
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessWithTokenW(token.0, LOGON_WITH_PROFILE, wide_path(exe).as_ptr(), line.as_mut_ptr(), CREATE_UNICODE_ENVIRONMENT, env,
            dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()), &si, &mut pi);
        DestroyEnvironmentBlock(env);
        if ok == 0 {
            return Err(last_error("CreateProcessWithTokenW"));
        }
        CloseHandle(pi.hThread);
        Ok(Handle(pi.hProcess))
    }
}

/// The profile folder of the person the viewer runs as (their shell's user).
pub fn shell_profile_dir() -> Result<PathBuf, String> {
    let token = shell_token()?;
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    if unsafe { windows_sys::Win32::UI::Shell::GetUserProfileDirectoryW(token.0, buf.as_mut_ptr(), &mut len) } == 0 {
        return Err(last_error("GetUserProfileDirectoryW"));
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Ok(PathBuf::from(String::from_utf16_lossy(&buf[..end])))
}

/// The process's exit code once it ended, or None while it runs.
pub fn exit_code(process: &Handle) -> Option<u32> {
    let mut code = 0u32;
    if unsafe { GetExitCodeProcess(process.0, &mut code) } == 0 || code == STILL_ACTIVE as u32 {
        return None;
    }
    Some(code)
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
    if !real.trim_end_matches('\\').eq_ignore_ascii_case(path.trim_end_matches('\\')) {
        return Err(format!("{path} goes through a link to another folder; choose the real location."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Opens a program as the person, unelevated: GPUVM_TEST_SPAWN="<exe>|<arg> <arg>..." cargo test -- --ignored live_spawn
    #[test]
    #[ignore]
    fn live_spawn_unelevated() {
        let Ok(spec) = std::env::var("GPUVM_TEST_SPAWN") else { return };
        let (exe, args) = spec.split_once('|').unwrap_or((&spec, ""));
        let args: Vec<String> = args.split(' ').filter(|a| !a.is_empty()).map(str::to_string).collect();
        let p = spawn_unelevated(Path::new(exe), &args).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(25));
        assert!(exit_code(&p).is_none(), "it ended early");
        unsafe { TerminateProcess(p.0, 0) };
    }
}
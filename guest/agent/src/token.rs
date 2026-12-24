use crate::util::wstr;
use crate::win::{open_process, text_of, Local, Owned};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::*;
use windows::Win32::System::Threading::*;

pub const IL_LOW: u32 = 0x1000;
pub const IL_MEDIUM: u32 = 0x2000;
pub const IL_HIGH: u32 = 0x3000;
pub const IL_SYSTEM: u32 = 0x4000;

pub fn il_name(il: u32) -> &'static str {
    match il {
        x if x >= IL_SYSTEM => "system",
        x if x >= IL_HIGH => "high",
        x if x >= IL_MEDIUM => "medium",
        x if x >= IL_LOW => "low",
        _ => "untrusted",
    }
}

/// What Windows says of a token: one of its structures, which can point at a SID further on in the same buffer. Kept
/// as u64 so any of them is aligned.
struct TokenInfo(Vec<u64>);

impl TokenInfo {
    fn of(tok: &Owned, class: TOKEN_INFORMATION_CLASS) -> Option<TokenInfo> {
        let mut len = 0u32;
        // SAFETY: without a buffer it only says the size it needs.
        let _ = unsafe { GetTokenInformation(tok.raw(), class, None, 0, &mut len) };
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        // SAFETY: the buffer holds at least `len` bytes.
        unsafe { GetTokenInformation(tok.raw(), class, Some(buf.as_mut_ptr().cast()), len, &mut len) }.ok()?;
        Some(TokenInfo(buf))
    }

    /// # Safety
    /// `T` is the structure Windows documents for the class that was asked for.
    unsafe fn read<T>(&self) -> &T {
        assert!(std::mem::size_of::<T>() <= self.0.len() * 8 && std::mem::align_of::<T>() <= 8);
        // SAFETY: aligned and inside the buffer (checked above), and written by Windows as a T (the caller's part).
        unsafe { &*self.0.as_ptr().cast() }
    }
}

pub fn token_integrity(tok: &Owned) -> Option<u32> {
    let info = TokenInfo::of(tok, TokenIntegrityLevel)?;
    // SAFETY: TokenIntegrityLevel answers a TOKEN_MANDATORY_LABEL.
    let sid = unsafe { info.read::<TOKEN_MANDATORY_LABEL>() }.Label.Sid;
    // SAFETY: a valid SID in the same buffer, still alive; the count is one of its bytes.
    let n = unsafe { *GetSidSubAuthorityCount(sid) } as u32;
    // SAFETY: the same SID, and the last of the `n` sub-authorities it has.
    (n > 0).then(|| unsafe { *GetSidSubAuthority(sid, n - 1) })
}

/// None when Windows doesn't say.
pub fn token_elevated(tok: &Owned) -> Option<bool> {
    // SAFETY: TokenElevation answers a TOKEN_ELEVATION.
    TokenInfo::of(tok, TokenElevation).map(|i| unsafe { i.read::<TOKEN_ELEVATION>() }.TokenIsElevated != 0)
}

pub fn token_user(tok: &Owned) -> (String, String) {
    let unknown = || ("?".to_string(), "?".to_string());
    let Some(info) = TokenInfo::of(tok, TokenUser) else { return unknown() };
    // SAFETY: TokenUser answers a TOKEN_USER.
    let sid = unsafe { info.read::<TOKEN_USER>() }.User.Sid;
    let mut name = [0u16; 256];
    let mut dom = [0u16; 256];
    let (mut nl, mut dl) = (256u32, 256u32);
    let mut use_ = SID_NAME_USE::default();
    // SAFETY: a valid SID in `info`, still alive, and two buffers of the lengths given, in characters.
    let found = unsafe { LookupAccountSidW(PCWSTR::null(), sid, Some(PWSTR(name.as_mut_ptr())), &mut nl, Some(PWSTR(dom.as_mut_ptr())), &mut dl, &mut use_) };
    if found.is_ok() {
        (format!("{}\\{}", wstr(&dom), wstr(&name)), wstr(&name))
    } else {
        unknown()
    }
}

pub fn token_sid(tok: &Owned) -> Option<String> {
    let info = TokenInfo::of(tok, TokenUser)?;
    // SAFETY: TokenUser answers a TOKEN_USER.
    let sid = unsafe { info.read::<TOKEN_USER>() }.User.Sid;
    let mut text = PWSTR::null();
    // SAFETY: a valid SID in `info`, still alive.
    unsafe { ConvertSidToStringSidW(sid, &mut text) }.ok()?;
    // SAFETY: a successful call leaves a text for this caller to free with LocalFree.
    let _freed = unsafe { Local::own(text.0.cast()) };
    // SAFETY: that text, NUL-terminated and alive until `_freed` is dropped.
    unsafe { text_of(text) }
}

/// TokenElevationType: 1 default (no split token), 2 full (elevated admin), 3 limited (an administrator's filtered token);
/// 0 when Windows doesn't say.
pub fn token_elevation_type(tok: &Owned) -> u32 {
    // SAFETY: TokenElevationType answers a TOKEN_ELEVATION_TYPE.
    TokenInfo::of(tok, TokenElevationType).map_or(0, |i| unsafe { i.read::<TOKEN_ELEVATION_TYPE>() }.0 as u32)
}

pub fn token_uiaccess(tok: &Owned) -> bool {
    // SAFETY: TokenUIAccess answers a DWORD.
    TokenInfo::of(tok, TokenUIAccess).is_some_and(|i| *unsafe { i.read::<u32>() } != 0)
}

pub fn agent_mode() -> (Option<String>, String) {
    const K: &str = r"SOFTWARE\GpuVM\Agent";
    (crate::util::reg_hklm(K, "AgentSid"), crate::util::reg_hklm(K, "SignInAs").unwrap_or_else(|| "agent".into()))
}

/// Never an administrator's filtered token when the machine signs in as the person: UAC would be one consent away.
pub fn helper_allowed(agent_sid: Option<&str>, mode: &str, user_sid: &str, elevation_type: u32) -> Result<(), String> {
    let Some(agent) = agent_sid else { return Err("the agent isn't installed (no agent user recorded)".into()) };
    if user_sid.eq_ignore_ascii_case(agent) {
        return Ok(());
    }
    if mode == "agent" {
        return Err("the signed-in user isn't the agent user: the agent only works in the agent's own session".into());
    }
    match elevation_type {
        1 => Ok(()),
        2 => Err("the signed-in user's session is elevated".into()),
        3 => Err("the signed-in user is an administrator: the agent doesn't work in an administrator's session".into()),
        _ => Err("can't tell whether the signed-in user is an administrator".into()),
    }
}

/// True when this process runs as the agent user (by SID, never by name).
pub fn is_agent_process() -> bool {
    static A: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *A.get_or_init(|| {
        let (agent, _) = agent_mode();
        match (agent, token_sid(&self_token())) {
            (Some(a), Some(me)) => a.eq_ignore_ascii_case(&me),
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "S-1-5-21-1-2-3-1001";
    const P: &str = "S-1-5-21-1-2-3-1000";
    #[test]
    fn who_gets_a_helper() {
        assert!(helper_allowed(Some(A), "agent", A, 1).is_ok());
        assert!(helper_allowed(Some(A), "agent", P, 1).is_err(), "agent mode: only the agent");
        assert!(helper_allowed(Some(A), "agent", P, 3).is_err());
        assert!(helper_allowed(Some(A), "previous", P, 1).is_ok(), "person mode: a standard person");
        assert!(helper_allowed(Some(A), "previous", P, 3).is_err(), "never an admin's filtered token");
        assert!(helper_allowed(Some(A), "previous", P, 2).is_err());
        assert!(helper_allowed(Some(A), "previous", P, 0).is_err(), "a token that can't be read is not a standard person's");
        assert!(helper_allowed(None, "agent", A, 1).is_err(), "not installed");
        assert!(helper_allowed(Some(A), "previous", A, 1).is_ok());
    }

    #[test]
    fn this_process_reads_its_own_token() {
        let tok = self_token();
        assert!(token_integrity(&tok).is_some_and(|il| il >= IL_LOW));
        assert!(token_sid(&tok).unwrap().starts_with("S-1-5-"));
        assert!((1..=3).contains(&token_elevation_type(&tok)));
        assert!(token_elevated(&tok).is_some());
        // SAFETY: a null, which stands for a token that couldn't be opened.
        let none = unsafe { Owned::own(HANDLE::default()) };
        assert_eq!((token_elevated(&none), token_elevation_type(&none), token_integrity(&none)), (None, 0, None));
        assert!(!token_uiaccess(&tok));
        let own = process_info(std::process::id());
        assert_eq!(own.integrity, token_integrity(&tok));
        assert!(own.image.ends_with(".exe"), "{}", own.image);
    }
}

pub fn self_token() -> Owned {
    // SAFETY: no arguments; a constant that stands for this process and is never closed.
    process_token(unsafe { GetCurrentProcess() }).unwrap_or_else(|| {
        // SAFETY: a null, which stands for a token that couldn't be opened.
        unsafe { Owned::own(HANDLE::default()) }
    })
}

fn process_token(process: HANDLE) -> Option<Owned> {
    let mut t = HANDLE::default();
    // SAFETY: a handle that isn't an open process's is refused, and `t` outlives the call.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut t) }.ok()?;
    // SAFETY: the token it just opened for this caller alone.
    Some(unsafe { Owned::own(t) })
}

pub struct ProcInfo {
    pub integrity: Option<u32>,
    pub image: String,
    pub uiaccess: bool,
}

pub fn process_info(pid: u32) -> ProcInfo {
    let Some(p) = open_process(pid) else { return ProcInfo { integrity: None, image: String::new(), uiaccess: false } };
    let mut buf = [0u16; 520];
    let mut n = buf.len() as u32;
    // SAFETY: the buffer is valid for the length given, and Windows says how much of it it wrote.
    let image = if unsafe { QueryFullProcessImageNameW(p.raw(), PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n) }.is_ok() {
        let full = String::from_utf16_lossy(&buf[..n as usize]);
        full.rsplit('\\').next().unwrap_or("").to_string()
    } else {
        String::new()
    };
    let (integrity, uiaccess) = match process_token(p.raw()) {
        Some(t) => (token_integrity(&t), token_uiaccess(&t)),
        None => (None, false),
    };
    ProcInfo { integrity, image, uiaccess }
}

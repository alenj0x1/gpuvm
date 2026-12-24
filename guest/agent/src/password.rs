//! The machine's own Windows password. Copies of a template start with the template's password; the host gives each
//! one its own: the account's password is changed with the old one (a change, not a reset, so what Windows keeps under
//! the account's password stays readable), and the automatic sign-in follows it. The password arrives only in the
//! authenticated request: never on disk, on a command line or in a log.

use serde_json::{json, Value};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HANDLE, NTSTATUS};
use windows::Win32::NetworkManagement::NetManagement::{NetApiBufferFree, NetUserChangePassword, NetUserGetInfo};
use windows::Win32::Security::Authentication::Identity::{
    LsaClose, LsaFreeMemory, LsaNtStatusToWinError, LsaOpenPolicy, LsaRetrievePrivateData, LsaStorePrivateData, LSA_HANDLE,
    LSA_OBJECT_ATTRIBUTES, LSA_UNICODE_STRING, POLICY_CREATE_SECRET, POLICY_GET_PRIVATE_INFORMATION,
};
use windows::Win32::Security::{LogonUserW, LOGON32_LOGON_NETWORK, LOGON32_PROVIDER_DEFAULT};

use crate::sys::Reply;
use crate::util::wide;
use crate::win::Owned;

const WINLOGON: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
// Where GpuVM's agent installer keeps the sign-in it replaced (guest/agent/install.ps1), to give it back later.
const AGENT_BACKUP: &str = r"SOFTWARE\GpuVM\Agent\Backup";
const AGENT_BACKUP_USER: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon|DefaultUserName";
const AGENT_SECRETS: [&str; 2] = ["GpuVMAgent_PreviousDefaultPassword", "GpuVMAgent_PreviousPlainDefaultPassword"];

const ERROR_INVALID_PASSWORD: u32 = 86;
const NERR_USER_NOT_FOUND: u32 = 2221;
const NERR_PASSWORD_TOO_SHORT: u32 = 2245;

/// A local account's name as Windows takes it: 1-20 characters, none of the ones it refuses.
pub fn valid_user(user: &str) -> bool {
    let n = user.chars().count();
    (1..=20).contains(&n) && !user.ends_with('.') && user.chars().all(|c| !c.is_control() && !"\"/\\[]:;|=,+*?<>@".contains(c))
}

/// A new password the host made: long, printable and plain.
pub fn valid_new(password: &str) -> bool {
    (16..=127).contains(&password.chars().count()) && password.chars().all(|c| c.is_ascii_graphic())
}

/// The automatic sign-in's account names `user` (with or without its computer's name in front).
pub fn same_user(recorded: &str, user: &str) -> bool {
    recorded.rsplit('\\').next().is_some_and(|r| r.trim().eq_ignore_ascii_case(user))
}

/// The agent installer's record of the account the machine signed in as before it.
pub fn backed_up_user(record: &str) -> Option<&str> {
    record.strip_prefix("String|")
}

/// Every text in a request zeroed in place once it was used.
pub fn wipe_value(v: &mut Value) {
    match v {
        Value::String(s) => {
            // SAFETY: zeros keep the string valid UTF-8.
            wipe(unsafe { s.as_bytes_mut() })
        }
        Value::Array(a) => a.iter_mut().for_each(wipe_value),
        Value::Object(o) => o.values_mut().for_each(wipe_value),
        _ => {}
    }
}

pub fn wipe<T: Copy + From<u8>>(w: &mut [T]) {
    for c in w.iter_mut() {
        // SAFETY: an exclusive reference to one item; volatile, so the write stays even if nobody reads it later.
        unsafe { std::ptr::write_volatile(c, 0.into()) };
    }
}

fn computer() -> Vec<u16> {
    wide(&std::env::var("COMPUTERNAME").unwrap_or_default())
}

fn signs_in(user: &[u16], password: &[u16]) -> bool {
    let mut token = HANDLE::default();
    // SAFETY: NUL-terminated texts (`wide`'s) that outlive the call.
    let ok = unsafe { LogonUserW(PCWSTR(user.as_ptr()), PCWSTR(wide(".").as_ptr()), PCWSTR(password.as_ptr()), LOGON32_LOGON_NETWORK, LOGON32_PROVIDER_DEFAULT, &mut token) }.is_ok();
    // SAFETY: null, or the token it just opened for this caller to close.
    drop(unsafe { Owned::own(token) });
    ok
}

// Windows answers a wrong password for an account that doesn't exist too.
fn exists(host: &[u16], user: &[u16]) -> bool {
    let mut info: *mut u8 = std::ptr::null_mut();
    // SAFETY: NUL-terminated texts (`wide`'s) that outlive the call.
    let code = unsafe { NetUserGetInfo(PCWSTR(host.as_ptr()), PCWSTR(user.as_ptr()), 0, &mut info) };
    if !info.is_null() {
        // SAFETY: the buffer the call left for this caller to free, once.
        unsafe { NetApiBufferFree(Some(info.cast())) };
    }
    code == 0
}

struct Lsa(LSA_HANDLE);

impl Lsa {
    fn open() -> Result<Lsa, String> {
        let attrs = LSA_OBJECT_ATTRIBUTES { Length: std::mem::size_of::<LSA_OBJECT_ATTRIBUTES>() as u32, ..Default::default() };
        let mut h = LSA_HANDLE::default();
        // SAFETY: this PC's policy; a structure that says its size, and the handle's place, both outliving the call.
        let s = unsafe { LsaOpenPolicy(None, &attrs, (POLICY_CREATE_SECRET | POLICY_GET_PRIVATE_INFORMATION) as u32, &mut h) };
        Lsa::check(s).map_err(|e| format!("LsaOpenPolicy: error {e}"))?;
        Ok(Lsa(h))
    }

    /// Windows' error code of a failed call.
    fn check(s: NTSTATUS) -> Result<(), u32> {
        // SAFETY: a plain value.
        if s.0 == 0 { Ok(()) } else { Err(unsafe { LsaNtStatusToWinError(s) }) }
    }

    /// The text as LSA takes it, without the NUL `wide` ends it with. Valid only while `w` lives.
    fn name(w: &mut [u16]) -> LSA_UNICODE_STRING {
        let chars = w.len().saturating_sub(1);
        LSA_UNICODE_STRING { Length: (chars * 2) as u16, MaximumLength: (chars * 2) as u16, Buffer: PWSTR(w.as_mut_ptr()) }
    }

    fn exists(&self, key: &str) -> bool {
        let mut k = wide(key);
        let name = Lsa::name(&mut k);
        let mut data: *mut LSA_UNICODE_STRING = std::ptr::null_mut();
        // SAFETY: an open policy, and a name whose text `k` keeps.
        let s = unsafe { LsaRetrievePrivateData(self.0, &name, &mut data) };
        if s.0 != 0 || data.is_null() {
            return false;
        }
        // SAFETY: a successful call leaves a text of `Length` bytes, this caller's: zeroed, and freed once.
        unsafe {
            let LSA_UNICODE_STRING { Length, Buffer, .. } = *data;
            if !Buffer.is_null() {
                std::ptr::write_bytes(Buffer.0.cast::<u8>(), 0, Length as usize);
            }
            let _ = LsaFreeMemory(Some(data.cast()));
        }
        true
    }

    fn store(&self, key: &str, value: &mut [u16]) -> Result<(), String> {
        let mut k = wide(key);
        let name = Lsa::name(&mut k);
        let data = Lsa::name(value);
        // SAFETY: an open policy, and a name and a value whose texts `k` and `value` keep.
        let s = unsafe { LsaStorePrivateData(self.0, &name, Some(&data)) };
        Lsa::check(s).map_err(|e| format!("{key}: error {e}"))
    }
}

impl Drop for Lsa {
    fn drop(&mut self) {
        // SAFETY: the policy `open` opened, closed once.
        let _ = unsafe { LsaClose(self.0) };
    }
}

fn value_exists(key: &str, value: &str) -> bool {
    use windows::Win32::System::Registry::*;
    let (k, v) = (wide(key), wide(value));
    // SAFETY: NUL-terminated names that outlive the call; without a buffer it only says whether the value is there.
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_ANY, None, None, None) }.is_ok()
}

// The automatic sign-in as `user` (and the one GpuVM's agent keeps to give back) gets the new password, in LSA's
// protected storage only: a copy of the old one in plain text in the registry goes.
fn keep_sign_in(user: &str, password: &mut [u16]) -> Result<bool, String> {
    let lsa = Lsa::open()?;
    let mut kept = false;
    if crate::util::reg_hklm(WINLOGON, "DefaultUserName").is_some_and(|u| same_user(&u, user)) {
        let on = crate::util::reg_hklm(WINLOGON, "AutoAdminLogon").as_deref() == Some("1");
        let plain = value_exists(WINLOGON, "DefaultPassword");
        if on || plain || lsa.exists("DefaultPassword") {
            lsa.store("DefaultPassword", password)?;
            if plain {
                crate::util::reg_delete(WINLOGON, "DefaultPassword").map_err(|e| format!("DefaultPassword: {e}"))?;
            }
            kept = true;
        }
    }
    if crate::util::reg_hklm(AGENT_BACKUP, AGENT_BACKUP_USER).is_some_and(|r| backed_up_user(&r).is_some_and(|u| same_user(u, user))) {
        for secret in AGENT_SECRETS {
            if lsa.exists(secret) {
                lsa.store(secret, password)?;
                kept = true;
            }
        }
    }
    Ok(kept)
}

/// sys.password: { user, password: { old, new } } changes it; `changed` is false when the account already had the new
/// password (an earlier change whose answer never reached the host). { user, password: { check } } only says whether
/// that is the account's password.
pub fn change(params: &Value) -> Reply {
    let bad = |m: &str| ("bad_request".to_string(), m.to_string());
    let user = params["user"].as_str().filter(|u| valid_user(u)).ok_or_else(|| bad("user is a local account's name"))?;
    if let Some(check) = params["password"]["check"].as_str() {
        let mut w = wide(check);
        let valid = signs_in(&wide(user), &w);
        wipe(&mut w);
        return Ok((json!({ "valid": valid }), None));
    }
    let old = params["password"]["old"].as_str().ok_or_else(|| bad("password.old is required"))?;
    let new = params["password"]["new"].as_str().filter(|p| valid_new(p)).ok_or_else(|| bad("password.new is 16-127 printable characters"))?;
    let w_user = wide(user);
    let mut w_old = wide(old);
    let mut w_new = wide(new);
    let host = computer();
    // SAFETY: NUL-terminated texts (`wide`'s) that outlive the call.
    let code = unsafe { NetUserChangePassword(PCWSTR(host.as_ptr()), PCWSTR(w_user.as_ptr()), PCWSTR(w_old.as_ptr()), PCWSTR(w_new.as_ptr())) };
    wipe(&mut w_old);
    let changed = match code {
        0 => true,
        ERROR_INVALID_PASSWORD if signs_in(&w_user, &w_new) => false,
        other => {
            let other = if other == ERROR_INVALID_PASSWORD && !exists(&host, &w_user) { NERR_USER_NOT_FOUND } else { other };
            wipe(&mut w_new);
            return Err(match other {
                ERROR_INVALID_PASSWORD => ("wrong_password".into(), "wrong password: the saved password isn't the account's".into()),
                NERR_USER_NOT_FOUND => ("not_found".into(), format!("there's no local account called {user}")),
                NERR_PASSWORD_TOO_SHORT => ("failed".into(), "Windows' password rules refused the new password".into()),
                c => ("failed".into(), format!("the password couldn't be changed (error {c})")),
            });
        }
    };
    let sign_in = keep_sign_in(user, &mut w_new);
    wipe(&mut w_new);
    let mut out = json!({ "changed": changed, "autoLogon": sign_in.as_ref().is_ok_and(|k| *k) });
    if let Err(e) = sign_in {
        out["autoLogonError"] = json!(e);
    }
    Ok((out, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_names_follow_windows_rules() {
        for ok in ["gpuvm", "Ana María", "user_1", "a-b", "x"] {
            assert!(valid_user(ok), "{ok}");
        }
        for bad in ["", "a/b", "a\\b", "a@b", "dot.", "a\u{7}b", "abcdefghijklmnopqrstu", "a\"b", "a:b"] {
            assert!(!valid_user(bad), "{bad}");
        }
    }

    #[test]
    fn a_new_password_is_long_and_plain() {
        assert!(valid_new("abcdefghijkmnopqrstuvwxyzABCD234"));
        assert!(!valid_new("short"));
        assert!(!valid_new("has a space in it ok"));
        assert!(!valid_new(&"x".repeat(128)));
        assert!(!valid_new("contraseñacontraseña"));
    }

    #[test]
    fn the_sign_in_s_account_is_matched_with_or_without_the_computer() {
        assert!(same_user("gpuvm", "gpuvm"));
        assert!(same_user("GPUVM", "gpuvm"));
        assert!(same_user(r"WIN-ABC\gpuvm", "gpuvm"));
        assert!(!same_user("agent", "gpuvm"));
        assert!(!same_user("gpuvm2", "gpuvm"));
        assert_eq!(backed_up_user("String|gpuvm"), Some("gpuvm"));
        assert_eq!(backed_up_user("<absent>"), None);
    }

    #[test]
    fn bad_requests_are_refused_before_anything_changes() {
        let pw = "abcdefghijkmnopqrstuvwxyzABCD234";
        let refused = |p: Value| change(&p).unwrap_err().0;
        assert_eq!(refused(json!({ "password": { "old": "x", "new": pw } })), "bad_request");
        assert_eq!(refused(json!({ "user": "a/b", "password": { "old": "x", "new": pw } })), "bad_request");
        assert_eq!(refused(json!({ "user": "gpuvm", "password": { "new": pw } })), "bad_request");
        assert_eq!(refused(json!({ "user": "gpuvm", "password": { "old": "x", "new": "short" } })), "bad_request");
    }

    #[test]
    fn a_used_request_is_zeroed() {
        let mut v = json!({ "user": "gpuvm", "password": { "old": "OldOne", "new": "NewOne" }, "n": 1 });
        wipe_value(&mut v);
        assert_eq!(v["password"]["old"], json!("\0\0\0\0\0\0"));
        assert_eq!(v["user"], json!("\0\0\0\0\0"));
        assert_eq!(v["n"], json!(1));
    }

    #[test]
    fn a_check_says_no_for_an_account_that_doesn_t_exist() {
        let (r, _) = change(&json!({ "user": "gpuvm-no-such-1", "password": { "check": "whatever-it-is" } })).unwrap();
        assert_eq!(r, json!({ "valid": false }));
    }

    #[test]
    fn a_missing_account_is_reported_without_the_password() {
        let pw = "abcdefghijkmnopqrstuvwxyzABCD234";
        let (code, message) = change(&json!({ "user": "gpuvm-no-such-1", "password": { "old": "old-one", "new": pw } })).unwrap_err();
        assert_eq!(code, "not_found");
        assert!(!message.contains(pw) && !message.contains("old-one"), "{message}");
    }
}

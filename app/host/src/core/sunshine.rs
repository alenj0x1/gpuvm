// Sunshine's web API inside a machine: HTTPS with basic authentication on its self-signed certificate, never
// following a redirect, which would send the credentials elsewhere. The certificate is the machine's own: GpuVM
// keeps its SHA-256 from the first contact and checks it before each request is sent, so another machine taking
// the address on the network never receives the login.

use std::cell::RefCell;

use serde_json::Value;
use windows_sys::Win32::Networking::WinHttp::*;

use crate::win::wide;

pub const WEB_PORT: u16 = 47990;
const STREAM_PORT: u16 = 47989;
// The largest answers GpuVM reads: Sunshine's log through the API, and serverinfo.
const MAX_API_ANSWER: usize = 16 << 20;
const MAX_SERVERINFO: usize = 1 << 20;

pub struct Api {
    pub address: String,
    pub user: String,
    pub password: String,
    // The certificate's SHA-256 (hex) this machine's Sunshine must show; None until the first contact.
    pub pin: Option<String>,
    // What the last connection showed, to keep after a first contact.
    pub seen: RefCell<Option<String>>,
}

struct Check {
    expected: Option<String>,
    seen: Option<String>,
    refused: bool,
}

unsafe fn server_sha256(request: *mut core::ffi::c_void) -> Option<String> {
    use windows_sys::Win32::Security::Cryptography::{CertFreeCertificateContext, CERT_CONTEXT};
    let mut cert: *const CERT_CONTEXT = std::ptr::null();
    let mut size = std::mem::size_of::<*const CERT_CONTEXT>() as u32;
    if WinHttpQueryOption(request, WINHTTP_OPTION_SERVER_CERT_CONTEXT, (&mut cert as *mut *const CERT_CONTEXT).cast(), &mut size) == 0 || cert.is_null() {
        return None;
    }
    let der = std::slice::from_raw_parts((*cert).pbCertEncoded, (*cert).cbCertEncoded as usize);
    let hex = crate::wire::hex(&crate::wire::sha256(der));
    CertFreeCertificateContext(cert);
    Some(hex)
}

// Called once the TLS handshake is done and before the request (with its login) is written: a certificate other than
// the kept one closes the request there.
unsafe extern "system" fn on_status(handle: *mut core::ffi::c_void, context: usize, status: u32, _: *mut core::ffi::c_void, _: u32) {
    if status != WINHTTP_CALLBACK_STATUS_SENDING_REQUEST || context == 0 {
        return;
    }
    let check = &mut *(context as *mut Check);
    let seen = server_sha256(handle);
    let ok = match (&check.expected, &seen) {
        (Some(expected), Some(s)) => expected.eq_ignore_ascii_case(s),
        (None, Some(_)) => true,
        _ => false,
    };
    check.seen = seen;
    if !ok {
        check.refused = true;
        WinHttpCloseHandle(handle);
    }
}

struct Net(*mut core::ffi::c_void);
impl Drop for Net {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

const TIMED_OUT: &str = "The request was canceled due to the configured HttpClient.Timeout of 15 seconds elapsing.";
const REFUSED: &str = "No connection could be made because the target machine actively refused it.";

fn os_error(what: &str) -> String {
    let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
    let reason = match code {
        ERROR_WINHTTP_TIMEOUT => TIMED_OUT.to_string(),
        ERROR_WINHTTP_CANNOT_CONNECT => REFUSED.to_string(),
        _ => format!("{what} failed (WinHTTP error {code})"),
    };
    reason
}

/// Sunshine gave no answer (not running yet, its machine restarting, the connection dropped), as opposed to an
/// answer GpuVM refuses.
pub fn is_no_answer(e: &str) -> bool {
    e.contains(TIMED_OUT) || e.contains(REFUSED) || e.contains("WinHTTP error")
}

// A certificate check is given for the web API, whose requests carry the login; serverinfo (plain HTTP) has none.
fn send(address: &str, port: u16, secure: bool, method: &str, path: &str, headers: &str, payload: Option<&[u8]>, check: Option<&mut Check>) -> Result<String, String> {
    unsafe {
        let session = WinHttpOpen(wide("GpuVM").as_ptr(), WINHTTP_ACCESS_TYPE_NO_PROXY, std::ptr::null(), std::ptr::null(), 0);
        if session.is_null() {
            return Err(os_error("WinHttpOpen"));
        }
        let session = Net(session);
        WinHttpSetTimeouts(session.0, 15000, 15000, 15000, 15000);
        if check.is_some() {
            WinHttpSetStatusCallback(session.0, Some(on_status), WINHTTP_CALLBACK_STATUS_SENDING_REQUEST, 0);
        }
        let connect = WinHttpConnect(session.0, wide(address).as_ptr(), port, 0);
        if connect.is_null() {
            return Err(os_error("connect"));
        }
        let connect = Net(connect);
        let request = WinHttpOpenRequest(connect.0, wide(method).as_ptr(), wide(path).as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), if secure { WINHTTP_FLAG_SECURE } else { 0 });
        if request.is_null() {
            return Err(os_error("request"));
        }
        let check_ptr = check.map(|c| c as *mut Check);
        if let Some(c) = check_ptr {
            let mut context = c as usize;
            WinHttpSetOption(request, WINHTTP_OPTION_CONTEXT_VALUE, (&mut context as *mut usize).cast(), std::mem::size_of::<usize>() as u32);
        }
        let request = Net(request);
        if secure {
            let mut flags = SECURITY_FLAG_IGNORE_UNKNOWN_CA | SECURITY_FLAG_IGNORE_CERT_DATE_INVALID | SECURITY_FLAG_IGNORE_CERT_CN_INVALID | SECURITY_FLAG_IGNORE_CERT_WRONG_USAGE;
            WinHttpSetOption(request.0, WINHTTP_OPTION_SECURITY_FLAGS, (&mut flags as *mut u32).cast(), 4);
        }
        let mut feature = WINHTTP_DISABLE_REDIRECTS;
        WinHttpSetOption(request.0, WINHTTP_OPTION_DISABLE_FEATURE, (&mut feature as *mut u32).cast(), 4);
        // A machine answering 401 with NTLM or Negotiate never gets this user's Windows logon.
        let mut autologon = WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH;
        if WinHttpSetOption(request.0, WINHTTP_OPTION_AUTOLOGON_POLICY, (&mut autologon as *mut u32).cast(), 4) == 0 {
            return Err(os_error("autologon policy"));
        }
        let h = wide(headers);
        let (data, len) = match payload {
            Some(p) => (p.as_ptr() as *const core::ffi::c_void, p.len() as u32),
            None => (std::ptr::null(), 0),
        };
        if WinHttpSendRequest(request.0, h.as_ptr(), (h.len() - 1) as u32, data, len, len, 0) == 0 || WinHttpReceiveResponse(request.0, std::ptr::null_mut()) == 0 {
            let e = os_error("request");
            if check_ptr.is_some_and(|c| (*c).refused) {
                // Already closed by the check.
                std::mem::forget(request);
            }
            return Err(e);
        }
        let mut status = 0u32;
        let mut size = 4u32;
        WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), (&mut status as *mut u32).cast(), &mut size, std::ptr::null_mut());
        let limit = if secure { MAX_API_ANSWER } else { MAX_SERVERINFO };
        let mut out = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut got = 0u32;
            if WinHttpReadData(request.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut got) == 0 {
                return Err(os_error("read"));
            }
            if got == 0 {
                break;
            }
            if out.len() + got as usize > limit {
                return Err(format!("Sunshine at {address} answered more than {} MB; the answer was refused.", limit >> 20));
            }
            out.extend_from_slice(&buf[..got as usize]);
        }
        if !(200..300).contains(&status) {
            return Err(format!("Response status code does not indicate success: {status} ({}).", reason(status)));
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }
}

/// The id the machine's Sunshine streams under (serverinfo's uniqueid): the viewer pairs with and opens that host,
/// whatever other machine once had this address.
pub fn host_id(address: &str) -> Result<String, String> {
    let info = send(address, STREAM_PORT, false, "GET", "/serverinfo", "", None, None)?;
    server_unique_id(&info).ok_or_else(|| format!("Sunshine at {address} didn't say its id."))
}

fn server_unique_id(info: &str) -> Option<String> {
    let start = info.find("<uniqueid>")? + "<uniqueid>".len();
    let id = &info[start..start + info[start..].find("</uniqueid>")?];
    host_id_shape(id).then(|| id.to_string())
}

/// What a Sunshine host id looks like (hex and dashes); nothing else reaches the viewer's command line.
pub fn host_id_shape(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

const CERTIFICATE_CHANGED: &str = "showed another certificate than the one GpuVM keeps";

pub fn is_certificate_error(e: &str) -> bool {
    e.contains(CERTIFICATE_CHANGED)
}

impl Api {
    pub fn new(address: &str, user: &str, password: String, pin: Option<String>) -> Api {
        Api { address: address.to_string(), user: user.to_string(), password, pin, seen: RefCell::new(None) }
    }

    /// The answer's text, or an error like Invoke-RestMethod's for a failed status.
    pub fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<String, String> {
        self.request_at(WEB_PORT, method, path, body)
    }

    fn request_at(&self, port: u16, method: &str, path: &str, body: Option<&Value>) -> Result<String, String> {
        let token = crate::wire::base64(format!("{}:{}", self.user, self.password).as_bytes());
        let mut headers = format!("Authorization: Basic {token}\r\n");
        let payload = body.map(|b| serde_json::to_vec(b).unwrap_or_default());
        if payload.is_some() {
            headers.push_str("Content-Type: application/json\r\n");
        }
        // In the first seconds of a machine's first boot Sunshine's web server sometimes closes a connection without an
        // answer (WinHTTP error 12152): a read is asked again.
        let mut attempt = 1;
        loop {
            let mut check = Box::new(Check { expected: self.pin.clone(), seen: None, refused: false });
            let result = send(&self.address, port, true, method, path, &headers, payload.as_deref(), Some(&mut check));
            if check.refused {
                return Err(format!("Sunshine at {} {CERTIFICATE_CHANGED} for this machine; the login wasn't sent. If streaming was reinstalled in it, pair the viewer again.", self.address));
            }
            if check.seen.is_some() {
                *self.seen.borrow_mut() = check.seen.clone();
            }
            match result {
                Err(e) if e.contains("WinHTTP error") && method == "GET" && attempt < 3 => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
                Err(e) if e.contains("WinHTTP error") => return Err(format!("{e} ({method} {path})")),
                other => return other,
            }
        }
    }

    pub fn get(&self, path: &str) -> Result<String, String> {
        self.request("GET", path, None)
    }

    pub fn get_json(&self, path: &str) -> Result<Value, String> {
        let text = self.get(path)?;
        serde_json::from_str(&text).map_err(|e| format!("Sunshine's answer to {path} isn't JSON: {e}"))
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        let text = self.request("POST", path, Some(body))?;
        Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }
}

fn reason(status: u32) -> &'static str {
    match status {
        301 => "Moved Permanently",
        302 => "Found",
        307 => "Temporary Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "",
    }
}

/// Sunshine logs the display list as JSON after "Currently available display devices:" (ConvertFrom-SunshineDisplayLog).
pub fn display_log(lines: &[&str]) -> Vec<Value> {
    let Some(start) = lines.iter().rposition(|l| l.contains("Currently available display devices:")) else { return Vec::new() };
    let mut text = Vec::new();
    for l in &lines[start + 1..] {
        if is_log_line(l) {
            break;
        }
        text.push(*l);
    }
    match serde_json::from_str::<Value>(&text.join("\n")) {
        Ok(Value::Array(a)) => a,
        Ok(Value::Null) | Err(_) => Vec::new(),
        Ok(one) => vec![one],
    }
}

fn is_log_line(l: &str) -> bool {
    let b = l.as_bytes();
    b.len() >= 5 && b[0] == b'[' && b[1..5].iter().all(u8::is_ascii_digit) && b.get(5) == Some(&b'-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Lab (needs the internet): the certificate check runs on a real TLS server. A wrong pin stops the request
    // before it is written; the certificate seen at first contact lets later requests through.
    #[test]
    #[ignore]
    fn lab_certificate_pin_on_a_real_server() {
        let host = "www.microsoft.com";
        let first = Api::new(host, "gpuvm-lab", "x".into(), None);
        let _ = first.request_at(443, "GET", "/robots.txt", None);
        let seen = first.seen.borrow().clone().expect("a certificate at first contact");
        assert_eq!(seen.len(), 64);
        let wrong = Api::new(host, "gpuvm-lab", "x".into(), Some("0".repeat(64)));
        let e = wrong.request_at(443, "GET", "/robots.txt", None).unwrap_err();
        assert!(is_certificate_error(&e), "{e}");
        let kept = Api::new(host, "gpuvm-lab", "x".into(), Some(seen.to_uppercase()));
        assert!(kept.request_at(443, "GET", "/robots.txt", None).is_ok_and(|t| !t.is_empty()));
        println!("@@pinned {seen}: wrong pin refused, kept pin answered");
    }

    #[test]
    fn reads_the_last_display_list_from_the_log() {
        let log = "[2026-11-28 10:00:00.000]: Info: Currently available display devices:\n[{\"device_id\":\"old\"}]\n[2026-11-28 10:00:01.000]: Info: x\n[2026-11-28 10:00:02.000]: Info: Currently available display devices:\n[\n  {\"device_id\":\"{a}\",\"display_name\":\"\\\\\\\\.\\\\DISPLAY2\",\"edid\":{\"manufacturer_id\":\"MTT\"}}\n]\n[2026-11-28 10:00:03.000]: Info: done";
        let lines: Vec<&str> = log.split('\n').collect();
        let list = display_log(&lines);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["edid"]["manufacturer_id"], json!("MTT"));
        assert!(display_log(&["nothing"]).is_empty());
    }

    #[test]
    fn reads_the_host_id_from_serverinfo() {
        let info = r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><hostname>FORK01</hostname><appversion>7.1.431.-1</appversion><uniqueid>516AFF44-EE0C-7B0F-7710-915CB530A26B</uniqueid><HttpsPort>47984</HttpsPort></root>"#;
        assert_eq!(server_unique_id(info).as_deref(), Some("516AFF44-EE0C-7B0F-7710-915CB530A26B"));
        assert_eq!(server_unique_id("<root><uniqueid>x y</uniqueid></root>"), None);
        assert_eq!(server_unique_id("<root><uniqueid></uniqueid></root>"), None);
        assert_eq!(server_unique_id("<root></root>"), None);
    }
}

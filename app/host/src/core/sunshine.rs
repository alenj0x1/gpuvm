// Sunshine's web API inside a machine: HTTPS with basic authentication on its self-signed certificate (accepted: the
// connection is to the local machine), never following a redirect, which would send the credentials elsewhere.

use serde_json::Value;
use windows_sys::Win32::Networking::WinHttp::*;

use crate::win::wide;

pub const WEB_PORT: u16 = 47990;

pub struct Api {
    pub address: String,
    pub user: String,
    pub password: String,
}

struct Net(*mut core::ffi::c_void);
impl Drop for Net {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn os_error(what: &str) -> String {
    let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
    let reason = match code {
        ERROR_WINHTTP_TIMEOUT => "The request was canceled due to the configured HttpClient.Timeout of 15 seconds elapsing.".to_string(),
        ERROR_WINHTTP_CANNOT_CONNECT => "No connection could be made because the target machine actively refused it.".to_string(),
        _ => format!("{what} failed (WinHTTP error {code})"),
    };
    reason
}

impl Api {
    /// The answer's text, or an error like Invoke-RestMethod's for a failed status.
    pub fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<String, String> {
        unsafe {
            let session = WinHttpOpen(wide("GpuVM").as_ptr(), WINHTTP_ACCESS_TYPE_NO_PROXY, std::ptr::null(), std::ptr::null(), 0);
            if session.is_null() {
                return Err(os_error("WinHttpOpen"));
            }
            let session = Net(session);
            WinHttpSetTimeouts(session.0, 15000, 15000, 15000, 15000);
            let connect = WinHttpConnect(session.0, wide(&self.address).as_ptr(), WEB_PORT, 0);
            if connect.is_null() {
                return Err(os_error("connect"));
            }
            let connect = Net(connect);
            let request = WinHttpOpenRequest(connect.0, wide(method).as_ptr(), wide(path).as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
            if request.is_null() {
                return Err(os_error("request"));
            }
            let request = Net(request);
            let mut flags = SECURITY_FLAG_IGNORE_UNKNOWN_CA | SECURITY_FLAG_IGNORE_CERT_DATE_INVALID | SECURITY_FLAG_IGNORE_CERT_CN_INVALID | SECURITY_FLAG_IGNORE_CERT_WRONG_USAGE;
            WinHttpSetOption(request.0, WINHTTP_OPTION_SECURITY_FLAGS, (&mut flags as *mut u32).cast(), 4);
            let mut feature = WINHTTP_DISABLE_REDIRECTS;
            WinHttpSetOption(request.0, WINHTTP_OPTION_DISABLE_FEATURE, (&mut feature as *mut u32).cast(), 4);
            let token = crate::wire::base64(format!("{}:{}", self.user, self.password).as_bytes());
            let mut headers = format!("Authorization: Basic {token}\r\n");
            let payload = body.map(|b| serde_json::to_vec(b).unwrap_or_default());
            if payload.is_some() {
                headers.push_str("Content-Type: application/json\r\n");
            }
            let h = wide(&headers);
            let (data, len) = match &payload {
                Some(p) => (p.as_ptr() as *const core::ffi::c_void, p.len() as u32),
                None => (std::ptr::null(), 0),
            };
            if WinHttpSendRequest(request.0, h.as_ptr(), (h.len() - 1) as u32, data, len, len, 0) == 0 || WinHttpReceiveResponse(request.0, std::ptr::null_mut()) == 0 {
                return Err(os_error("request"));
            }
            let mut status = 0u32;
            let mut size = 4u32;
            WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), (&mut status as *mut u32).cast(), &mut size, std::ptr::null_mut());
            let mut out = Vec::new();
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let mut got = 0u32;
                if WinHttpReadData(request.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut got) == 0 {
                    return Err(os_error("read"));
                }
                if got == 0 || out.len() > 64 << 20 {
                    break;
                }
                out.extend_from_slice(&buf[..got as usize]);
            }
            if !(200..300).contains(&status) {
                return Err(format!("Response status code does not indicate success: {status} ({}).", reason(status)));
            }
            Ok(String::from_utf8_lossy(&out).into_owned())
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

    #[test]
    fn reads_the_last_display_list_from_the_log() {
        let log = "[2026-11-28 10:00:00.000]: Info: Currently available display devices:\n[{\"device_id\":\"old\"}]\n[2026-11-28 10:00:01.000]: Info: x\n[2026-11-28 10:00:02.000]: Info: Currently available display devices:\n[\n  {\"device_id\":\"{a}\",\"display_name\":\"\\\\\\\\.\\\\DISPLAY2\",\"edid\":{\"manufacturer_id\":\"MTT\"}}\n]\n[2026-11-28 10:00:03.000]: Info: done";
        let lines: Vec<&str> = log.split('\n').collect();
        let list = display_log(&lines);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["edid"]["manufacturer_id"], json!("MTT"));
        assert!(display_log(&["nothing"]).is_empty());
    }
}

// HTTP requests through WinHTTP, one after another on the thread that asks.

use std::io;

use windows_sys::Win32::Networking::WinHttp::*;

use super::wide;

type Internet = *mut core::ffi::c_void;

/// A WinHTTP session, connection or request, closed when dropped.
pub struct Http(Internet);

impl Http {
    fn made(h: Internet) -> io::Result<Http> {
        if h.is_null() { Err(io::Error::last_os_error()) } else { Ok(Http(h)) }
    }

    pub fn session(proxy: WINHTTP_ACCESS_TYPE) -> io::Result<Http> {
        // SAFETY: a NUL-terminated name, and no proxy named.
        Http::made(unsafe { WinHttpOpen(wide("GpuVM").as_ptr(), proxy, std::ptr::null(), std::ptr::null(), 0) })
    }

    /// A connection of this session. Nothing is sent yet.
    pub fn connect(&self, host: &str, port: u16) -> io::Result<Http> {
        // SAFETY: an open session and a NUL-terminated name.
        Http::made(unsafe { WinHttpConnect(self.0, wide(host).as_ptr(), port, 0) })
    }

    /// A request of this connection. Nothing is sent yet.
    pub fn request(&self, method: &str, path: &str, secure: bool) -> io::Result<Http> {
        let flags = if secure { WINHTTP_FLAG_SECURE } else { 0 };
        // SAFETY: an open connection and NUL-terminated texts; the rest is left to its default.
        Http::made(unsafe { WinHttpOpenRequest(self.0, wide(method).as_ptr(), wide(path).as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), flags) })
    }

    /// Valid only while this value lives.
    pub fn raw(&self) -> *mut core::ffi::c_void {
        self.0
    }

    /// The longest each step (name, connection, sending, receiving) can take.
    pub fn time_out(&self, ms: i32) {
        // SAFETY: an open handle and plain values.
        unsafe { WinHttpSetTimeouts(self.0, ms, ms, ms, ms) };
    }

    /// Sets one of the options whose value is a number of 32 bits.
    pub fn set(&self, option: u32, value: u32) -> io::Result<()> {
        // SAFETY: an open handle; Windows copies the four bytes, and refuses an option of another size.
        if unsafe { WinHttpSetOption(self.0, option, (&raw const value).cast(), std::mem::size_of::<u32>() as u32) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    /// Sends the request and waits for the start of its answer.
    pub fn send(&self, headers: &str, body: &[u8]) -> io::Result<()> {
        let text = wide(headers);
        let (text, chars) = if headers.is_empty() { (std::ptr::null(), 0) } else { (text.as_ptr(), text.len() as u32 - 1) };
        let (data, len) = if body.is_empty() { (std::ptr::null(), 0) } else { (body.as_ptr().cast(), body.len() as u32) };
        // SAFETY: an open request, and headers and a body of the lengths given, alive until the answer starts.
        let ok = unsafe { WinHttpSendRequest(self.0, text, chars, data, len, len, 0) != 0 && WinHttpReceiveResponse(self.0, std::ptr::null_mut()) != 0 };
        if ok { Ok(()) } else { Err(io::Error::last_os_error()) }
    }

    /// The answer's status (200, 404...), or 0 when it has none.
    pub fn status(&self) -> u32 {
        let (mut status, mut size) = (0u32, std::mem::size_of::<u32>() as u32);
        // SAFETY: an open request; a status asked for as a number is four bytes, as `size` says.
        unsafe { WinHttpQueryHeaders(self.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, std::ptr::null(), (&raw mut status).cast(), &mut size, std::ptr::null_mut()) };
        status
    }

    /// The next part of the answer; 0 at its end.
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let mut got = 0u32;
        // SAFETY: an open request and a buffer valid for the length given.
        if unsafe { WinHttpReadData(self.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut got) } == 0 { Err(io::Error::last_os_error()) } else { Ok(got as usize) }
    }
}

impl Drop for Http {
    fn drop(&mut self) {
        // SAFETY: owned by this value and closed once.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

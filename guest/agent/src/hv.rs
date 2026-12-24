use std::io::{self, Read, Write};
use std::sync::Once;
use windows::core::GUID;
use windows::Win32::Networking::WinSock::*;

pub const AF_HYPERV: u16 = 34;
const HV_PROTOCOL_RAW: i32 = 1;
const HVSOCKET_CONNECT_TIMEOUT: i32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SockaddrHv {
    pub family: u16,
    pub reserved: u16,
    pub vm_id: GUID,
    pub service_id: GUID,
}

pub fn guid_u128(g: &GUID) -> u128 {
    ((g.data1 as u128) << 96) | ((g.data2 as u128) << 80) | ((g.data3 as u128) << 64) | u64::from_be_bytes(g.data4) as u128
}

pub fn fmt_guid(g: &GUID) -> String {
    let h = format!("{:032x}", guid_u128(g));
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

pub fn parse_guid(s: &str) -> Option<GUID> {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 32 {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok().map(GUID::from_u128)
}

fn startup() {
    static S: Once = Once::new();
    S.call_once(|| {
        let mut d = WSADATA::default();
        // SAFETY: writes one structure, which outlives the call. It is never undone: sockets work until the process ends.
        unsafe { WSAStartup(0x0202, &mut d) };
    });
}

/// This thread's last socket error: dropping a socket or any other call in between can change it.
fn last() -> io::Error {
    // SAFETY: no arguments.
    io::Error::from_raw_os_error(unsafe { WSAGetLastError() }.0)
}

const ADDRESS_LEN: i32 = std::mem::size_of::<SockaddrHv>() as i32;

/// A Hyper-V socket, closed when dropped. Any of its calls can be made from several threads at once.
struct Socket(SOCKET);

impl Socket {
    fn new() -> io::Result<Socket> {
        startup();
        // SAFETY: plain values; the socket is owned from here on.
        unsafe { socket(AF_HYPERV as i32, SOCK_STREAM, HV_PROTOCOL_RAW) }.map(Socket).map_err(|_| last())
    }

    fn set(&self, level: i32, option: i32, value: u32) -> io::Result<()> {
        // SAFETY: an open socket and an option's bytes, passed with their length.
        if unsafe { setsockopt(self.0, level, option, Some(&value.to_le_bytes())) } != 0 {
            return Err(last());
        }
        Ok(())
    }

    fn shutdown(&self, how: WINSOCK_SHUTDOWN_HOW) {
        // SAFETY: an open socket.
        unsafe { shutdown(self.0, how) };
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        // SAFETY: a socket this value owns, closed once.
        unsafe { closesocket(self.0) };
    }
}

pub struct HvStream(Socket);

impl HvStream {
    pub fn set_timeouts(&self, recv_ms: u32, send_ms: u32) {
        if let Err(e) = self.0.set(SOL_SOCKET, SO_RCVTIMEO, recv_ms).and_then(|_| self.0.set(SOL_SOCKET, SO_SNDTIMEO, send_ms)) {
            crate::logf!("socket timeouts of {recv_ms} and {send_ms} ms refused, a silent host won't be noticed: {e}");
        }
    }

    /// Ends the connection in both directions (wakes a reader blocked on another thread).
    pub fn shutdown(&self) {
        self.0.shutdown(SD_BOTH);
    }

    /// Ends the sending direction only: the peer reads end-of-stream and can still send.
    pub fn shutdown_send(&self) {
        self.0.shutdown(SD_SEND);
    }

    /// Local address as Windows reports it (on the guest side the VmId may or may not be filled in).
    pub fn local(&self) -> Option<SockaddrHv> {
        let mut a = SockaddrHv::default();
        let mut n = ADDRESS_LEN;
        // SAFETY: an open socket, and a Hyper-V address with its size, which is all Windows writes.
        let r = unsafe { getsockname(self.0 .0, (&raw mut a).cast(), &mut n) };
        (r == 0).then_some(a)
    }
}

impl Read for &HvStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let want = buf.len().min(1 << 30);
        // SAFETY: an open socket and a slice passed with its length, done with when it returns.
        let n = unsafe { recv(self.0 .0, &mut buf[..want], SEND_RECV_FLAGS(0)) };
        if n < 0 {
            return Err(last());
        }
        Ok(n as usize)
    }
}

impl Write for &HvStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let want = buf.len().min(1 << 30);
        // SAFETY: an open socket and a slice passed with its length, done with when it returns.
        let n = unsafe { send(self.0 .0, &buf[..want], SEND_RECV_FLAGS(0)) };
        if n < 0 {
            return Err(last());
        }
        Ok(n as usize)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn dial(vm: u128, service: u128, timeout_ms: u32) -> io::Result<HvStream> {
    let s = Socket::new()?;
    let _ = s.set(HV_PROTOCOL_RAW, HVSOCKET_CONNECT_TIMEOUT, timeout_ms); // refused, it only waits Windows' own time
    let a = SockaddrHv { family: AF_HYPERV, reserved: 0, vm_id: GUID::from_u128(vm), service_id: GUID::from_u128(service) };
    // SAFETY: an open socket and a Hyper-V address with its size.
    if unsafe { connect(s.0, (&raw const a).cast(), ADDRESS_LEN) } != 0 {
        return Err(last());
    }
    Ok(HvStream(s))
}

pub struct HvListener(Socket);

impl HvListener {
    pub fn bind(vm: u128, service: u128) -> io::Result<HvListener> {
        let s = Socket::new()?;
        let a = SockaddrHv { family: AF_HYPERV, reserved: 0, vm_id: GUID::from_u128(vm), service_id: GUID::from_u128(service) };
        // SAFETY: an open socket and a Hyper-V address with its size.
        if unsafe { bind(s.0, (&raw const a).cast(), ADDRESS_LEN) } != 0 {
            return Err(last());
        }
        // SAFETY: an open socket.
        if unsafe { listen(s.0, 16) } != 0 {
            return Err(last());
        }
        Ok(HvListener(s))
    }

    pub fn accept_timeout(&self, ms: i32) -> io::Result<Option<(HvStream, GUID)>> {
        let mut fd = WSAPOLLFD { fd: self.0 .0, events: POLLRDNORM, revents: WSAPOLL_EVENT_FLAGS(0) };
        // SAFETY: one structure, as the count says, which outlives the call.
        let n = unsafe { WSAPoll(&mut fd, 1, ms) };
        if n < 0 {
            return Err(last());
        }
        if n == 0 {
            return Ok(None);
        }
        self.accept().map(Some)
    }

    pub fn accept(&self) -> io::Result<(HvStream, GUID)> {
        let mut a = SockaddrHv::default();
        let mut n = ADDRESS_LEN;
        // SAFETY: an open socket and a Hyper-V address with its size, which is all Windows writes; the new socket is
        // owned from here on.
        let s = unsafe { accept(self.0 .0, Some((&raw mut a).cast()), Some(&mut n)) }.map(Socket).map_err(|_| last())?;
        Ok((HvStream(s), a.vm_id))
    }
}

#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::windows::io::{AsRawSocket, FromRawSocket};
use std::time::Duration;

use windows_sys::core::GUID;
use windows_sys::Win32::Networking::WinSock::*;
use crate::win::{zeroed, Zeroed};

const AF_HYPERV: u16 = 34;
const HV_PROTOCOL_RAW: i32 = 1;
const HVSOCKET_CONNECT_TIMEOUT: i32 = 1;
pub const HV_GUID_CHILDREN: u128 = 0x90db8b89_0d35_4f79_8ce9_49ea0ac8b7cd;
pub const HV_GUID_PARENT: u128 = 0xa42e7cda_d03f_480c_9cc2_a4de20abb878;

#[repr(C)]
#[derive(Clone, Copy)]
struct SockaddrHv {
    family: u16,
    reserved: u16,
    vm_id: GUID,
    service_id: GUID,
}
// SAFETY: numbers and arrays of them.
unsafe impl Zeroed for SockaddrHv {}
const ADDR_LEN: i32 = std::mem::size_of::<SockaddrHv>() as i32;

fn addr(vm: u128, service: u128) -> SockaddrHv {
    SockaddrHv { family: AF_HYPERV, reserved: 0, vm_id: GUID::from_u128(vm), service_id: GUID::from_u128(service) }
}

pub fn guid_to_u128(g: &GUID) -> u128 {
    ((g.data1 as u128) << 96) | ((g.data2 as u128) << 80) | ((g.data3 as u128) << 64) | u64::from_be_bytes(g.data4) as u128
}

pub fn fmt_guid(v: u128) -> String {
    let h = format!("{v:032x}");
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

pub fn parse_guid(s: &str) -> Option<u128> {
    let s = s.trim_matches(|c| c == '{' || c == '}');
    let hex: String = s.chars().filter(|&c| c != '-').collect();
    if s.len() != 36 || hex.len() != 32 {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok()
}

pub fn wsa_error() -> i32 {
    // SAFETY: no arguments; the last socket error of this thread.
    unsafe { WSAGetLastError() }
}

pub fn startup() {
    let mut data: WSADATA = zeroed();
    // SAFETY: a structure of ours to fill. Without Winsock every socket fails with its own error.
    unsafe { WSAStartup(0x0202, &mut data) };
}

/// A new stream socket of any family, which no child process inherits (one that did would keep the connection open
/// after it is closed here). TcpStream only sends, receives, sets timeouts and closes, which is the same for all.
pub fn stream_socket(family: u16, protocol: i32) -> Result<TcpStream, i32> {
    // SAFETY: plain values and no protocol description.
    let s = unsafe { WSASocketW(family as i32, SOCK_STREAM, protocol, std::ptr::null(), 0, WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT) };
    if s == INVALID_SOCKET {
        return Err(wsa_error());
    }
    // SAFETY: just opened, and nobody else closes it.
    Ok(unsafe { TcpStream::from_raw_socket(s as u64) })
}

/// Sets an option whose value is 32 bits; false when Windows refuses it.
pub fn set_option(s: &impl AsRawSocket, level: i32, name: i32, value: u32) -> bool {
    let value = value.to_ne_bytes();
    // SAFETY: an open socket and a value with its length.
    unsafe { setsockopt(s.as_raw_socket() as SOCKET, level, name, value.as_ptr(), value.len() as i32) == 0 }
}

/// A Hyper-V socket.
pub struct Sock(TcpStream);

impl Sock {
    fn new() -> Result<Sock, i32> {
        stream_socket(AF_HYPERV, HV_PROTOCOL_RAW).map(Sock)
    }

    fn raw(&self) -> SOCKET {
        self.0.as_raw_socket() as SOCKET
    }

    pub fn listen(vm: u128, service: u128) -> Result<Sock, i32> {
        let s = Sock::new()?;
        let a = addr(vm, service);
        // SAFETY: an open socket and an address of its family with its size.
        if unsafe { bind(s.raw(), (&raw const a).cast(), ADDR_LEN) } != 0 {
            return Err(wsa_error());
        }
        // SAFETY: an open socket.
        if unsafe { listen(s.raw(), 64) } != 0 {
            return Err(wsa_error());
        }
        Ok(s)
    }

    // The peer's VmId is filled in by the hypervisor, never by the guest. Like the listener, no child inherits it.
    pub fn accept(&self) -> Result<(Sock, u128), i32> {
        let mut peer: SockaddrHv = zeroed();
        let mut len = ADDR_LEN;
        // SAFETY: an open socket, and an address of ours with its size, which bounds what is written.
        let c = unsafe { accept(self.raw(), (&raw mut peer).cast(), &mut len) };
        if c == INVALID_SOCKET {
            return Err(wsa_error());
        }
        // SAFETY: just opened, and nobody else closes it.
        let c = Sock(unsafe { TcpStream::from_raw_socket(c as u64) });
        if len != ADDR_LEN || peer.family != AF_HYPERV {
            return Err(-1);
        }
        Ok((c, guid_to_u128(&peer.vm_id)))
    }

    pub fn connect(vm: u128, service: u128, timeout_ms: u32) -> Result<Sock, i32> {
        let s = Sock::new()?;
        set_option(&s.0, HV_PROTOCOL_RAW, HVSOCKET_CONNECT_TIMEOUT, timeout_ms);
        let a = addr(vm, service);
        // SAFETY: an open socket and an address of its family with its size.
        if unsafe { connect(s.raw(), (&raw const a).cast(), ADDR_LEN) } != 0 {
            return Err(wsa_error());
        }
        Ok(s)
    }

    /// 0 waits for as long as it takes.
    pub fn set_timeouts(&self, recv_ms: u32, send_ms: u32) {
        let wait = |ms: u32| (ms != 0).then(|| Duration::from_millis(ms as u64));
        let _ = self.0.set_read_timeout(wait(recv_ms));
        let _ = self.0.set_write_timeout(wait(send_ms));
    }

    pub fn shutdown(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }

    /// Ends the sending direction only: the peer reads end-of-stream and can still send.
    pub fn shutdown_send(&self) {
        let _ = self.0.shutdown(Shutdown::Write);
    }
}

impl Read for &Sock {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        (&self.0).read(buf)
    }
}

impl Write for &Sock {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        (&self.0).write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This PC as a partition of its own: what listens there is reached only from here.
    const HV_GUID_LOOPBACK: u128 = 0xe0e16197_dd56_4a10_9195_5ee7a155a838;

    /// Two ends of a Hyper-V socket on this PC, or None where Windows has none (no Virtual Machine Platform).
    fn pair() -> Option<(Sock, Sock, Sock)> {
        startup();
        let service = u128::from_be_bytes(crate::wire::random());
        let listener = match Sock::listen(HV_GUID_LOOPBACK, service) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("no Hyper-V sockets here (error {e}); skipped");
                return None;
            }
        };
        let near = Sock::connect(HV_GUID_LOOPBACK, service, 2_000).unwrap();
        let (far, _) = listener.accept().unwrap();
        Some((listener, near, far))
    }

    #[test]
    fn a_hyper_v_socket_carries_bytes_both_ways_and_ends() {
        let Some((_listener, near, far)) = pair() else { return };
        near.set_timeouts(2_000, 2_000);
        far.set_timeouts(50, 0);
        assert!((&far).read(&mut [0; 4]).is_err(), "nothing came within its time");
        far.set_timeouts(2_000, 0);
        (&near).write_all(b"ping").unwrap();
        let mut got = [0; 4];
        (&far).read_exact(&mut got).unwrap();
        assert_eq!(&got, b"ping");
        near.shutdown_send();
        assert_eq!((&far).read(&mut got).unwrap(), 0, "the end of what it sends");
        (&far).write_all(b"pong").unwrap();
        (&near).read_exact(&mut got).unwrap();
        assert_eq!(&got, b"pong", "it still receives");
        drop(far);
        assert_eq!((&near).read(&mut got).unwrap_or(0), 0);
    }

    fn inherited(s: &impl AsRawSocket) -> bool {
        use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};
        let mut flags = 0;
        // SAFETY: an open socket, which is a handle of the kernel, and a number of ours.
        assert!(unsafe { GetHandleInformation(s.as_raw_socket() as _, &mut flags) } != 0);
        flags & HANDLE_FLAG_INHERIT != 0
    }

    #[test]
    fn no_child_process_inherits_a_socket() {
        startup();
        assert!(!inherited(&stream_socket(AF_INET, IPPROTO_TCP).unwrap()));
        let Some((listener, near, far)) = pair() else { return };
        assert!([&listener, &near, &far].iter().all(|s| !inherited(&s.0)));
    }

    #[test]
    fn an_option_is_set_or_refused() {
        let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        assert!(set_option(&s, SOL_SOCKET, SO_RCVTIMEO, 1_500));
        assert_eq!(s.read_timeout().unwrap(), Some(Duration::from_millis(1_500)));
        assert!(!set_option(&s, SOL_SOCKET, -1, 1));
    }
}

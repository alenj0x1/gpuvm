//! The host's own IPv4 addresses, routes and interfaces, copied out of Windows' tables. Always this PC's, also with the
//! tests' platform: the machines' networks are read in net.rs, through platform.rs.

use std::ffi::c_void;
use std::net::Ipv4Addr;
use std::sync::mpsc::SyncSender;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN, SOCKADDR_INET};
use crate::win::zeroed;

/// A table Windows allocated (or null), freed when dropped.
struct Table<T>(*mut T);

impl<T> Drop for Table<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: allocated by the call that filled it, owned by this value and freed once.
            unsafe { FreeMibTable(self.0.cast()) };
        }
    }
}

/// An address of the host and the interface that has it.
#[derive(Debug, Clone, PartialEq)]
pub struct Address {
    pub ip: Ipv4Addr,
    pub prefix: u8,
    pub luid: u64,
    pub index: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    /// The length of its destination's prefix: 0 for a default route.
    pub prefix: u8,
    /// Unspecified when it is on the link.
    pub next_hop: Ipv4Addr,
    pub index: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Interface {
    pub luid: u64,
    pub index: u32,
    pub alias: String,
}

pub(super) fn ipv4(a: &SOCKADDR_INET) -> Ipv4Addr {
    // SAFETY: every member of the union is plain numbers, valid whatever it holds.
    Ipv4Addr::from(u32::from_be(unsafe { a.Ipv4.sin_addr.S_un.S_addr }))
}

/// Every IPv4 address of the host, loopback's too, or Windows' error.
pub fn addresses() -> Result<Vec<Address>, u32> {
    let mut table = Table(std::ptr::null_mut());
    // SAFETY: a pointer of ours for the table it allocates, which `table` frees.
    match unsafe { GetUnicastIpAddressTable(AF_INET, &mut table.0) } {
        ERROR_SUCCESS => {}
        code => return Err(code),
    }
    // SAFETY: a filled table holds as many rows as it counts, one after another, alive until it is dropped.
    let rows: &[MIB_UNICASTIPADDRESS_ROW] = unsafe { std::slice::from_raw_parts((&raw const (*table.0).Table).cast(), (*table.0).NumEntries as usize) };
    Ok(rows.iter().map(|r| Address {
        ip: ipv4(&r.Address),
        prefix: r.OnLinkPrefixLength,
        // SAFETY: both members of the union are the same 64 bits.
        luid: unsafe { r.InterfaceLuid.Value },
        index: r.InterfaceIndex,
    }).collect())
}

/// Every IPv4 route of the host, or Windows' error.
pub fn routes() -> Result<Vec<Route>, u32> {
    let mut table = Table(std::ptr::null_mut());
    // SAFETY: a pointer of ours for the table it allocates, which `table` frees.
    match unsafe { GetIpForwardTable2(AF_INET, &mut table.0) } {
        ERROR_SUCCESS => {}
        code => return Err(code),
    }
    // SAFETY: a filled table holds as many rows as it counts, one after another, alive until it is dropped.
    let rows: &[MIB_IPFORWARD_ROW2] = unsafe { std::slice::from_raw_parts((&raw const (*table.0).Table).cast(), (*table.0).NumEntries as usize) };
    Ok(rows.iter().map(|r| Route { prefix: r.DestinationPrefix.PrefixLength, next_hop: ipv4(&r.NextHop), index: r.InterfaceIndex }).collect())
}

/// Every network interface of the host, or Windows' error.
pub fn interfaces() -> Result<Vec<Interface>, u32> {
    let mut table = Table(std::ptr::null_mut());
    // SAFETY: a pointer of ours for the table it allocates, which `table` frees.
    match unsafe { GetIfTable2(&mut table.0) } {
        ERROR_SUCCESS => {}
        code => return Err(code),
    }
    // SAFETY: a filled table holds as many rows as it counts, one after another, alive until it is dropped.
    let rows: &[MIB_IF_ROW2] = unsafe { std::slice::from_raw_parts((&raw const (*table.0).Table).cast(), (*table.0).NumEntries as usize) };
    Ok(rows.iter().map(|r| {
        let len = r.Alias.iter().position(|c| *c == 0).unwrap_or(r.Alias.len());
        // SAFETY: both members of the union are the same 64 bits.
        Interface { luid: unsafe { r.InterfaceLuid.Value }, index: r.InterfaceIndex, alias: String::from_utf16_lossy(&r.Alias[..len]) }
    }).collect())
}

/// How the host reaches an address.
#[derive(Debug, Clone, PartialEq)]
pub struct BestRoute {
    pub prefix: u8,
    pub index: u32,
    /// The host's address it is reached from.
    pub from: Ipv4Addr,
}

/// The host's best route to `to`: out of the interface `index`, or of any when it is 0.
pub fn best_route(to: Ipv4Addr, index: u32) -> Option<BestRoute> {
    let (mut dst, mut row, mut src) = (zeroed::<SOCKADDR_INET>(), zeroed::<MIB_IPFORWARD_ROW2>(), zeroed::<SOCKADDR_INET>());
    // SAFETY: an IPv4 address inside the union, which was all zeros.
    dst.Ipv4 = SOCKADDR_IN { sin_family: AF_INET, ..unsafe { dst.Ipv4 } };
    dst.Ipv4.sin_addr.S_un.S_addr = u32::from(to).to_be();
    // SAFETY: an address and two structures of ours that outlive the call; no interface nor source is asked for by pointer.
    let rc = unsafe { GetBestRoute2(std::ptr::null(), index, std::ptr::null(), &dst, 0, &mut row, &mut src) };
    (rc == ERROR_SUCCESS).then(|| BestRoute { prefix: row.DestinationPrefix.PrefixLength, index: row.InterfaceIndex, from: ipv4(&src) })
}

/// # Safety
/// `wake` is the sender `follow_addresses` or `follow_routes` was given.
unsafe fn nudge(wake: *const c_void) {
    // SAFETY: that sender is never dropped, and any thread can use it.
    let _ = unsafe { &*wake.cast::<SyncSender<()>>() }.try_send(());
}

unsafe extern "system" fn address_changed(wake: *const c_void, _: *const MIB_UNICASTIPADDRESS_ROW, _: MIB_NOTIFICATION_TYPE) {
    // SAFETY: what `follow_addresses` asked Windows to pass.
    unsafe { nudge(wake) }
}

unsafe extern "system" fn route_changed(wake: *const c_void, _: *const MIB_IPFORWARD_ROW2, _: MIB_NOTIFICATION_TYPE) {
    // SAFETY: what `follow_routes` asked Windows to pass.
    unsafe { nudge(wake) }
}

/// Sends to `wake`, unless something already waits there, whenever an IPv4 address of the host comes, goes or changes,
/// for as long as this process runs; or Windows' error.
pub fn follow_addresses(wake: &'static SyncSender<()>) -> Result<(), u32> {
    let mut handle = std::ptr::null_mut();
    // SAFETY: a function that takes this context, which is never dropped, and a pointer of ours for the handle.
    let rc = unsafe { NotifyUnicastIpAddressChange(AF_INET, Some(address_changed), (&raw const *wake).cast(), 0, &mut handle) };
    if rc == ERROR_SUCCESS { Ok(()) } else { Err(rc) }
}

/// The same for its IPv4 routes.
pub fn follow_routes(wake: &'static SyncSender<()>) -> Result<(), u32> {
    let mut handle = std::ptr::null_mut();
    // SAFETY: a function that takes this context, which is never dropped, and a pointer of ours for the handle.
    let rc = unsafe { NotifyRouteChange2(AF_INET, Some(route_changed), (&raw const *wake).cast(), 0, &mut handle) };
    if rc == ERROR_SUCCESS { Ok(()) } else { Err(rc) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_wakes_whoever_follows_it_once() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let wake: &'static SyncSender<()> = Box::leak(Box::new(tx));
        assert_eq!((follow_addresses(wake), follow_routes(wake)), (Ok(()), Ok(())));
        let context = (&raw const *wake).cast();
        // SAFETY: the sender they are registered with; they don't look at the row.
        unsafe {
            address_changed(context, std::ptr::null(), MibAddInstance);
            route_changed(context, std::ptr::null(), MibDeleteInstance);
        }
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn the_host_s_loopback_is_in_every_table() {
        let loopback = addresses().unwrap().into_iter().find(|a| a.ip == Ipv4Addr::LOCALHOST).expect("127.0.0.1");
        assert_eq!(loopback.prefix, 8);
        let interface = interfaces().unwrap().into_iter().find(|i| i.index == loopback.index).expect("its interface");
        assert!(interface.luid == loopback.luid && !interface.alias.is_empty(), "{interface:?}");
        assert!(routes().unwrap().iter().any(|r| r.index == loopback.index && r.prefix == 8 && r.next_hop.is_unspecified()));
    }

    #[test]
    fn the_host_reaches_itself_by_its_loopback() {
        let route = best_route(Ipv4Addr::LOCALHOST, 0).unwrap();
        assert_eq!(route.from, Ipv4Addr::LOCALHOST);
        assert_eq!(best_route(Ipv4Addr::LOCALHOST, route.index), Some(route));
        assert_eq!(best_route(Ipv4Addr::LOCALHOST, u32::MAX), None, "no such interface");
    }
}

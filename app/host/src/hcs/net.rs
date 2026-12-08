//! GpuVM's own networks for HCS machines (Host Compute Network), which exist on editions without Hyper-V:
//! - "GpuVM", an ICS network like Hyper-V's Default Switch (DHCP, DNS and NAT), for machines that are not isolated:
//!   they reach the LAN and the internet, and on the host only its DHCP and DNS (wfp.rs);
//! - one Internal network per running isolated machine, a slot "GpuVM.slot<n>" (no NAT, no forwarding): its only
//!   other member is the host, locked by the host's filters (wfp.rs), so isolated machines reach neither the LAN nor
//!   each other. They reach the internet only through the relay (relay.rs). A slot is kept when its machine stops
//!   and reset for the next one.
//!
//! Client Windows does not enforce HCN endpoint ACLs and its NAT engines skip every filter (labs 070-072).

use std::net::Ipv4Addr;

use serde_json::{json, Value};
use windows_sys::core::{GUID, PWSTR};
use windows_sys::Win32::Foundation::{LocalFree, ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
use windows_sys::Win32::NetworkManagement::IpHelper::{GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH, MIB_IPFORWARD_TABLE2};
use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
use windows_sys::Win32::System::Com::CoCreateGuid;

use super::platform::{
    private_temp, revoke_address, sleep, wfp, windows_powershell, FlushIpNetTable2, FreeMibTable, GetAdaptersAddresses, GetIpForwardTable2, HcnCloseEndpoint,
    HcnCloseNetwork, HcnCreateEndpoint, HcnCreateNetwork, HcnDeleteEndpoint, HcnDeleteNetwork, HcnEnumerateEndpoints, HcnEnumerateNetworks, HcnOpenEndpoint,
    HcnOpenNetwork, HcnQueryEndpointProperties, HcnQueryNetworkProperties, Instant,
};

use crate::win::wide;

/// The network's id is fixed so every part of GpuVM finds the same one.
pub const NETWORK_ID: GUID = GUID::from_u128(0x6e1a3c5f_1d2b_4f0e_9a65_0657b0c0e7a1);
const NETWORK_NAME: &str = "GpuVM";

/// Private /24 subnets tried in order; the first one no host interface already uses is taken.
const CANDIDATES: [[u8; 3]; 6] = [[192, 168, 165], [192, 168, 185], [172, 31, 165], [172, 30, 185], [10, 165, 65], [10, 185, 65]];

fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        LocalFree(p.cast());
        s
    }
}

fn check(hr: i32, record: PWSTR, what: &str) -> Result<(), String> {
    let detail = take(record);
    if hr < 0 {
        let msg = serde_json::from_str::<Value>(&detail).ok().and_then(|v| v["Error"].as_str().or(v["ErrorMessage"].as_str()).map(String::from)).unwrap_or(detail);
        return Err(format!("{what}: 0x{:08X} {msg}", hr as u32));
    }
    Ok(())
}

pub fn guid_string(g: &GUID) -> String {
    format!("{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1, g.data2, g.data3, g.data4[0], g.data4[1], g.data4[2], g.data4[3], g.data4[4], g.data4[5], g.data4[6], g.data4[7])
}

fn new_guid() -> GUID {
    let mut g = GUID::from_u128(0);
    unsafe { CoCreateGuid(&mut g) };
    g
}

/// A MAC in Microsoft's Hyper-V range (00-15-5D) with random low bytes.
pub fn new_mac() -> String {
    let b = new_guid().data4;
    format!("00-15-5D-{:02X}-{:02X}-{:02X}", b[5], b[6], b[7])
}

pub fn network_document(subnet: [u8; 3]) -> Value {
    let prefix = format!("{}.{}.{}", subnet[0], subnet[1], subnet[2]);
    json!({
        "SchemaVersion": { "Major": 2, "Minor": 0 },
        "Name": NETWORK_NAME,
        "Type": "ICS",
        // DNS proxy + DHCP server + isolated switch, as Windows sets up its Default Switch; without them guests get no address.
        "Flags": 11,
        "Ipams": [{ "Type": "Static", "Subnets": [{
            "IpAddressPrefix": format!("{prefix}.0/24"),
            "Routes": [{ "NextHop": format!("{prefix}.1"), "DestinationPrefix": "0.0.0.0/0" }]
        }] }]
    })
}

/// The first candidate subnet that overlaps none of the host's IPv4 networks.
pub fn pick_subnet(host: &[(Ipv4Addr, u8)]) -> Option<[u8; 3]> {
    pick_from(CANDIDATES.into_iter(), host)
}

/// /24s for isolated machines' networks, one each.
fn isolated_candidates() -> impl Iterator<Item = [u8; 3]> {
    (0..=255u8).map(|n| [172, 29, n]).chain((0..=255u8).map(|n| [10, 229, n]))
}

fn pick_from(mut candidates: impl Iterator<Item = [u8; 3]>, host: &[(Ipv4Addr, u8)]) -> Option<[u8; 3]> {
    candidates.find(|c| {
        let ours = u32::from(Ipv4Addr::new(c[0], c[1], c[2], 0));
        host.iter().all(|(addr, len)| {
            let len = (*len).min(32);
            let shorter = len.min(24) as u32;
            let mask = if shorter == 0 { 0 } else { u32::MAX << (32 - shorter) };
            (u32::from(*addr) & mask) != (ours & mask)
        })
    })
}

fn host_networks() -> Vec<(Ipv4Addr, u8)> {
    adapter_networks(None)
}

/// The host's IPv4 addresses (with their prefix), on every adapter or on the one with this name ("vEthernet (GpuVM)").
pub fn adapter_networks(alias: Option<&str>) -> Vec<(Ipv4Addr, u8)> {
    let mut out = Vec::new();
    let mut size = 16 * 1024u32;
    for _ in 0..3 {
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let first = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        let code = unsafe { GetAdaptersAddresses(AF_INET as u32, GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER, std::ptr::null(), first, &mut size) };
        if code == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if code != ERROR_SUCCESS {
            return out;
        }
        unsafe {
            let mut a = first;
            while !a.is_null() {
                if let Some(want) = alias {
                    let name = (*a).FriendlyName;
                    let len = (0..).take_while(|&i| *name.add(i) != 0).count();
                    if !String::from_utf16_lossy(std::slice::from_raw_parts(name, len)).eq_ignore_ascii_case(want) {
                        a = (*a).Next;
                        continue;
                    }
                }
                let mut u = (*a).FirstUnicastAddress;
                while !u.is_null() {
                    let sa = (*u).Address.lpSockaddr as *const SOCKADDR_IN;
                    if !sa.is_null() && (*sa).sin_family == AF_INET {
                        let ip = Ipv4Addr::from(u32::from_be((*sa).sin_addr.S_un.S_addr));
                        out.push((ip, (*u).OnLinkPrefixLength));
                    }
                    u = (*u).Next;
                }
                a = (*a).Next;
            }
        }
        return out;
    }
    out
}

pub fn network_exists() -> bool {
    let mut net: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnOpenNetwork(&NETWORK_ID, &mut net, &mut record) };
    take(record);
    if hr >= 0 && !net.is_null() {
        unsafe { HcnCloseNetwork(net) };
        return true;
    }
    false
}

/// Makes sure GpuVM's network exists (it survives restarts of the host's network service, not always a reboot).
/// Its host adapter gets the host's filters (wfp.rs) and loses the services a guest could reach or poison, every
/// time a machine starts on it and the adapter doesn't have them yet (after a reboot it can be a new adapter).
pub fn ensure_network() -> Result<(), String> {
    if !network_exists() {
        let subnet = pick_subnet(&host_networks()).ok_or("every subnet GpuVM can use is already taken on this PC")?;
        let doc = wide(&network_document(subnet).to_string());
        let mut net: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut record: PWSTR = std::ptr::null_mut();
        let hr = unsafe { HcnCreateNetwork(&NETWORK_ID, doc.as_ptr(), &mut net, &mut record) };
        if !net.is_null() {
            unsafe { HcnCloseNetwork(net) };
        }
        // Two machines starting at once can both try: the one that loses finds the network made by the other.
        match check(hr, record, "create GpuVM's network") {
            Err(_) if network_exists() => {}
            other => other?,
        }
    }
    secure_shared_network()
}

/// The shared network's host adapter, checked to hold its gateway address and no other adapter to hold it.
fn shared_adapter(gateway: &str) -> Result<(u64, u32), String> {
    let alias = wfp::SHARED_ADAPTER;
    let (luid, index) = wfp::interface_by_alias(alias)?;
    match wfp::interfaces_with(gateway).as_slice() {
        [only] if *only == luid => Ok((luid, index)),
        [] => Err(format!("{alias} has no address yet")),
        _ => Err(format!("{gateway} is not only on {alias}")),
    }
}

fn secure_shared_network() -> Result<(), String> {
    use wfp::Kind;
    let gateway = gateway()?;
    let lock = wfp::HostLock::take()?;
    let deadline = Instant::now() + std::time::Duration::from_secs(15);
    let (luid, index) = loop {
        match shared_adapter(&gateway) {
            Ok(found) => break found,
            Err(e) if Instant::now() > deadline => return Err(format!("GpuVM's network has no host filters: {e}")),
            Err(_) => sleep(std::time::Duration::from_millis(250)),
        }
    };
    if wfp::has_filters(luid, Kind::Shared) {
        return wfp::refresh_hairpin();
    }
    wfp::filter_interface(luid, index, Kind::Shared)?;
    wfp::refresh_hairpin()?;
    // The hardening script takes seconds: other starts don't wait on it.
    drop(lock);
    harden_adapter(wfp::SHARED_ADAPTER);
    Ok(())
}

pub fn delete_network() -> Result<(), String> {
    let _lock = wfp::HostLock::take()?;
    let adapter = gateway().ok().and_then(|g| shared_adapter(&g).ok());
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnDeleteNetwork(&NETWORK_ID, &mut record) };
    check(hr, record, "delete GpuVM's network")?;
    if let Some((luid, _)) = adapter {
        let _ = wfp::release_interface(luid);
    }
    let _ = wfp::refresh_hairpin();
    Ok(())
}

fn open_network(id: &GUID) -> Option<*mut core::ffi::c_void> {
    let mut net: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnOpenNetwork(id, &mut net, &mut record) };
    take(record);
    (hr >= 0 && !net.is_null()).then_some(net)
}

fn network_properties(id: &GUID, what: &str) -> Result<Value, String> {
    let net = open_network(id).ok_or_else(|| format!("{what} doesn't exist"))?;
    let query = wide(r#"{"SchemaVersion":{"Major":2,"Minor":0}}"#);
    let mut props: PWSTR = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnQueryNetworkProperties(net, query.as_ptr(), &mut props, &mut record) };
    unsafe { HcnCloseNetwork(net) };
    let text = take(props);
    check(hr, record, &format!("read {what}"))?;
    serde_json::from_str(&text).map_err(|e| format!("network properties: {e}"))
}

/// The isolated network of machine `name`: its id comes from the name, so it is found again after a crash.
pub fn isolated_network_id(name: &str) -> GUID {
    let h = crate::wire::sha256(format!("gpuvm-isolated-network/{name}").as_bytes());
    let mut v = u128::from_be_bytes(h[..16].try_into().unwrap());
    v = (v & !(0xF << 76)) | (0x5 << 76);
    v = (v & !(0x3 << 62)) | (0x2 << 62);
    GUID::from_u128(v)
}

/// The host's adapter on it is "vEthernet (<network name>)", and Windows cuts an adapter's name at 15 characters:
/// a longer machine name gives its network a short, stable stand-in from the name ("GpuVM." and 8 hex digits). The dot
/// can't be in a machine name, so no short name can produce another machine's stand-in (the host's filters are found
/// by that adapter name).
pub fn isolated_network_name(name: &str) -> String {
    if NETWORK_NAME.len() + 1 + name.len() <= 15 {
        return format!("{NETWORK_NAME}-{name}");
    }
    let h = crate::wire::sha256(format!("gpuvm-isolated-network/{name}").as_bytes());
    format!("{NETWORK_NAME}.{:02x}{:02x}{:02x}{:02x}", h[0], h[1], h[2], h[3])
}

pub fn isolated_network_document(name: &str, subnet: [u8; 3]) -> Value {
    internal_network_document(&isolated_network_name(name), subnet)
}

fn internal_network_document(label: &str, subnet: [u8; 3]) -> Value {
    let prefix = format!("{}.{}.{}", subnet[0], subnet[1], subnet[2]);
    json!({
        "SchemaVersion": { "Major": 2, "Minor": 0 },
        "Name": label,
        "Type": "Internal",
        "Ipams": [{ "Type": "Static", "Subnets": [{ "IpAddressPrefix": format!("{prefix}.0/24") }] }]
    })
}

/// Isolated networks are slots kept between machines: deleting a switch made this PC's Intel Ethernet adapter
/// restart about 6 s later (lab 088), so a power-off only frees its slot and the next isolated start takes it.
const SLOT_PREFIX: &str = "GpuVM.slot";
/// One slot per running isolated machine, never more than the subnets they can use.
const MAX_SLOTS: u16 = 512;

fn slot_name(n: u16) -> String {
    format!("{SLOT_PREFIX}{n}")
}

fn slot_id(n: u16) -> GUID {
    let h = crate::wire::sha256(format!("gpuvm-isolated-slot/{n}").as_bytes());
    let mut v = u128::from_be_bytes(h[..16].try_into().unwrap());
    v = (v & !(0xF << 76)) | (0x5 << 76);
    v = (v & !(0x3 << 62)) | (0x2 << 62);
    GUID::from_u128(v)
}

/// The slot number of a network named `label`, only when its id is that slot's own.
fn slot_of(label: &str, id: &GUID) -> Option<u16> {
    let digits = label.strip_prefix(SLOT_PREFIX)?;
    if digits.is_empty() || digits.len() > 3 || !digits.chars().all(|c| c.is_ascii_digit()) || (digits.len() > 1 && digits.starts_with('0')) {
        return None;
    }
    let n: u16 = digits.parse().ok().filter(|n| *n < MAX_SLOTS)?;
    (guid_string(&slot_id(n)) == guid_string(id)).then_some(n)
}

struct Slot {
    n: u16,
    id: GUID,
    subnet: Option<[u8; 3]>,
}

impl Slot {
    fn adapter(&self) -> String {
        format!("vEthernet ({})", slot_name(self.n))
    }
}

fn network_ids() -> Vec<GUID> {
    let query = wide("{}");
    let mut list: PWSTR = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnEnumerateNetworks(query.as_ptr(), &mut list, &mut record) };
    take(record);
    let text = take(list);
    if hr < 0 {
        return Vec::new();
    }
    serde_json::from_str::<Vec<String>>(&text).unwrap_or_default().iter().filter_map(|i| parse_guid(i)).collect()
}

fn slots() -> Vec<Slot> {
    let mut out: Vec<Slot> = network_ids()
        .into_iter()
        .filter_map(|id| {
            let v = network_properties(&id, "network").ok()?;
            if v["Type"].as_str() != Some("Internal") {
                return None;
            }
            let n = slot_of(v["Name"].as_str()?, &id)?;
            let subnet = v["Ipams"][0]["Subnets"][0]["IpAddressPrefix"].as_str().and_then(subnet_of_prefix);
            Some(Slot { n, id, subnet })
        })
        .collect();
    out.sort_by_key(|s| s.n);
    out
}

fn endpoint_ids() -> Option<Vec<GUID>> {
    let query = wide("{}");
    let mut list: PWSTR = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnEnumerateEndpoints(query.as_ptr(), &mut list, &mut record) };
    take(record);
    let text = take(list);
    if hr < 0 {
        return None;
    }
    serde_json::from_str::<Vec<String>>(&text).ok().map(|ids| ids.iter().filter_map(|i| parse_guid(i)).collect())
}

/// The ports on network `id`. None when that can't be told for sure (HCN can't list its ports, or a port that is
/// still listed can't be read): a slot is never handed out on a guess.
fn endpoints_on(id: &GUID) -> Option<Vec<GUID>> {
    let net = guid_string(id);
    let mut on = Vec::new();
    for e in endpoint_ids()? {
        match endpoint_network(&e) {
            Some(n) if n == net => on.push(e),
            Some(_) => {}
            // Gone in between is fine; still listed and unreadable is not.
            None if endpoint_ids()?.iter().any(|x| guid_string(x) == guid_string(&e)) => return None,
            None => {}
        }
    }
    Some(on)
}

/// Makes a free slot ready for a new machine as if it were new: its adapter holds its host address and nothing else
/// does, no other host network overlaps it, its filters are put again, the host forgets the last machine's MAC and no
/// viewer keeps a permit to its machine address.
fn reset_slot(s: &Slot, subnet: [u8; 3], routes: &[(Ipv4Addr, u8, u32)]) -> Result<(), String> {
    let alias = s.adapter();
    let (luid, index) = wfp::interface_by_alias(&alias)?;
    let host_ip = host_part(subnet, 1);
    if wfp::interfaces_with(&host_ip) != [luid] {
        return Err(format!("{host_ip} is not only on {alias}"));
    }
    if overlaps(subnet, &in_use_except(routes, Some(index))) {
        return Err(format!("another host network now overlaps {}.0/24", subnet_text(subnet)));
    }
    wfp::filter_interface(luid, index, wfp::Kind::Isolated)?;
    let rc = unsafe { FlushIpNetTable2(AF_INET, index) };
    if rc != ERROR_SUCCESS {
        return Err(format!("forget {alias}'s neighbours failed ({rc})"));
    }
    forget_viewers_of(subnet)
}

/// No viewer sandbox keeps a permit to the machine address (.2) of `subnet`.
fn forget_viewers_of(subnet: [u8; 3]) -> Result<(), String> {
    revoke_address(Ipv4Addr::new(subnet[0], subnet[1], subnet[2], 2))
}

/// A port with the machine's fixed address (.2) on slot `s`, which must be its only one.
fn port_on(s: &Slot, mac: &str, subnet: [u8; 3]) -> Result<Endpoint, String> {
    let id = new_guid();
    let settings = json!({
        "SchemaVersion": { "Major": 2, "Minor": 0 },
        "HostComputeNetwork": guid_string(&s.id),
        "MacAddress": mac,
        "IpConfigurations": [{ "IpAddress": host_part(subnet, 2), "PrefixLength": 24 }]
    });
    let doc = wide(&settings.to_string());
    let net = open_network(&s.id).ok_or("the isolated network doesn't exist")?;
    let mut ep: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnCreateEndpoint(net, &id, doc.as_ptr(), &mut ep, &mut record) };
    unsafe {
        if !ep.is_null() {
            HcnCloseEndpoint(ep);
        }
        HcnCloseNetwork(net);
    }
    check(hr, record, "create the machine's isolated network port")?;
    if endpoints_on(&s.id).map(|on| on.iter().map(guid_string).collect::<Vec<_>>()) != Some(vec![guid_string(&id)]) {
        let _ = delete_endpoint(&guid_string(&id));
        return Err("the isolated network has another port".into());
    }
    Ok(Endpoint { id: guid_string(&id), mac: mac.to_string() })
}

/// A new slot on `preferred` if no host network is there, else on the first free /24; its adapter filtered.
fn new_slot(n: u16, preferred: Option<[u8; 3]>, host: &[(Ipv4Addr, u8)], taken: &[[u8; 3]]) -> Result<(Slot, [u8; 3]), String> {
    let subnet = slot_subnet(preferred, host, taken).ok_or("every subnet GpuVM can use for isolated machines is already taken on this PC")?;
    let s = Slot { n, id: slot_id(n), subnet: Some(subnet) };
    let doc = wide(&internal_network_document(&slot_name(n), subnet).to_string());
    let mut net: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnCreateNetwork(&s.id, doc.as_ptr(), &mut net, &mut record) };
    if !net.is_null() {
        unsafe { HcnCloseNetwork(net) };
    }
    check(hr, record, "create an isolated network")?;
    let host_ip = host_part(subnet, 1);
    let alias = s.adapter();
    let deadline = Instant::now() + std::time::Duration::from_secs(15);
    let locked = loop {
        let found = wfp::interface_by_alias(&alias).and_then(|(luid, index)| match wfp::interfaces_with(&host_ip).as_slice() {
            [only] if *only == luid => wfp::filter_interface(luid, index, wfp::Kind::Isolated),
            [] => Err(format!("{alias} has no address yet")),
            _ => Err(format!("{host_ip} is on more than one host adapter")),
        });
        match found {
            Ok(()) => break Ok(()),
            Err(e) if Instant::now() > deadline => break Err(e),
            Err(_) => sleep(std::time::Duration::from_millis(250)),
        }
    };
    if let Err(e) = locked {
        let _ = delete_isolated_by_id(&s.id, &alias);
        return Err(e);
    }
    Ok((s, subnet))
}

/// A new slot's /24: `preferred` when neither a host network or route nor another slot (even one whose adapter lost
/// its address) is there, else the first such candidate.
fn slot_subnet(preferred: Option<[u8; 3]>, host: &[(Ipv4Addr, u8)], taken: &[[u8; 3]]) -> Option<[u8; 3]> {
    let mut busy = host.to_vec();
    busy.extend(taken.iter().map(|t| (Ipv4Addr::new(t[0], t[1], t[2], 1), 24)));
    preferred.filter(|p| pick_from(std::iter::once(*p), &busy).is_some()).or_else(|| pick_from(isolated_candidates(), &busy))
}

/// Free slots kept for the next isolated starts; more are removed once no isolated machine runs.
const MAX_FREE_SLOTS: usize = 4;

/// The host's IPv4 routes narrower than default-like ones (on-link networks, host routes, a split-tunnel VPN's
/// networks): destination, prefix length and interface index.
fn routes() -> Vec<(Ipv4Addr, u8, u32)> {
    let mut out = Vec::new();
    let mut table: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIpForwardTable2(AF_INET, &mut table) } == 0 {
        unsafe {
            for r in std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize) {
                let len = r.DestinationPrefix.PrefixLength;
                if !super::relay::default_like(len) {
                    out.push((Ipv4Addr::from(u32::from_be(r.DestinationPrefix.Prefix.Ipv4.sin_addr.S_un.S_addr)), len, r.InterfaceIndex));
                }
            }
            FreeMibTable(table.cast());
        }
    }
    out
}

/// Ranges the host reaches through any interface but `except` (a slot's own adapter).
fn in_use_except(routes: &[(Ipv4Addr, u8, u32)], except: Option<u32>) -> Vec<(Ipv4Addr, u8)> {
    routes.iter().filter(|(_, _, i)| Some(*i) != except).map(|(a, l, _)| (*a, *l)).collect()
}

fn overlaps(subnet: [u8; 3], used: &[(Ipv4Addr, u8)]) -> bool {
    pick_from(std::iter::once(subnet), used).is_none()
}

struct FreeSlot {
    n: u16,
    /// Its /24 overlaps another host network or route, or can't be read.
    overlapping: bool,
}

/// The free slots to remove, with why: every one that overlaps another host network (a VPN or LAN must never route
/// to an empty GpuVM adapter), and, once no isolated machine runs, the highest-numbered beyond `MAX_FREE_SLOTS`.
fn slots_to_remove(free: &[FreeSlot], machine_running: bool) -> Vec<(u16, &'static str)> {
    let mut out: Vec<(u16, &'static str)> = free.iter().filter(|f| f.overlapping).map(|f| (f.n, "its subnet overlaps another host network")).collect();
    if !machine_running {
        let mut kept: Vec<u16> = free.iter().filter(|f| !f.overlapping).map(|f| f.n).collect();
        kept.sort_unstable();
        out.extend(kept.into_iter().skip(MAX_FREE_SLOTS).map(|n| (n, "more free slots than kept")));
    }
    out
}

/// Where the ports a power-off couldn't delete are noted, to be deleted again later (their machine is gone).
fn leftover_ports_file() -> Option<std::path::PathBuf> {
    private_temp().ok().map(|d| d.join("network-ports-left.txt"))
}

fn parse_port_list(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in text.lines().filter_map(|l| parse_guid(l.trim())).map(|g| guid_string(&g)) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

fn write_port_list(path: &std::path::Path, ids: &[String]) {
    let _ = if ids.is_empty() { std::fs::remove_file(path) } else { std::fs::write(path, ids.join("\n") + "\n") };
}

/// Deletes a stopped machine's port, which frees its slot; one that can't be deleted now is tried again by the next
/// isolated start and the service's slot check.
pub fn free_port(id: &str) {
    if let Err(e) = delete_endpoint(id) {
        crate::server::log(&format!("network: port {id} kept for now ({e})"));
        let Ok(_lock) = wfp::HostLock::take() else { return };
        if let Some(path) = leftover_ports_file() {
            let mut ids = parse_port_list(&std::fs::read_to_string(&path).unwrap_or_default());
            ids.extend(parse_port_list(id));
            write_port_list(&path, &parse_port_list(&ids.join("\n")));
        }
    }
}

/// Deletes the ports noted by `free_port`. The caller holds `HostLock`.
fn retry_leftover_ports() {
    let Some(path) = leftover_ports_file() else { return };
    let ids = parse_port_list(&std::fs::read_to_string(&path).unwrap_or_default());
    if ids.is_empty() {
        return;
    }
    let left: Vec<String> = ids.into_iter().filter(|id| delete_endpoint(id).is_err()).collect();
    write_port_list(&path, &left);
}

/// The service's slot check, at its start, when the host's addresses or routes change and every minute: ports left
/// by power-offs are deleted again, then free slots are removed as `slots_to_remove` says (each costs one Ethernet
/// adapter restart on some PCs, lab 088).
pub fn tidy_slots() {
    let Ok(_lock) = wfp::HostLock::take() else { return };
    retry_leftover_ports();
    let all = slots();
    if all.is_empty() {
        return;
    }
    let table = routes();
    let mut free = Vec::new();
    let mut machine_running = false;
    for s in &all {
        match endpoints_on(&s.id) {
            Some(on) if on.is_empty() => {
                let own = wfp::interface_by_alias(&s.adapter()).ok().map(|(_, index)| index);
                let overlapping = s.subnet.is_none_or(|sub| overlaps(sub, &in_use_except(&table, own)));
                free.push(FreeSlot { n: s.n, overlapping });
            }
            _ => machine_running = true,
        }
    }
    for (n, why) in slots_to_remove(&free, machine_running) {
        let Some(s) = all.iter().find(|s| s.n == n) else { continue };
        crate::server::log(&format!("network: {} removed ({why})", slot_name(n)));
        if let Err(e) = delete_isolated_by_id(&s.id, &s.adapter()) {
            crate::server::log(&format!("network: {} couldn't be removed: {e}", slot_name(n)));
        }
    }
}

/// The order slots are tried in: the one on the machine's last subnet first, then by number.
fn take_order(slots: &mut [Slot], preferred: Option<[u8; 3]>) {
    slots.sort_by_key(|s| (preferred.is_none() || s.subnet != preferred, s.n));
}

/// A port for an isolated machine on a free slot (the one on `preferred`, its last subnet, first), reset for it; a
/// new slot when none is free. Returns the port and the slot's subnet: the host is .1, the machine .2.
pub fn take_isolated_port(mac: &str, preferred: Option<[u8; 3]>) -> Result<(Endpoint, [u8; 3]), String> {
    let lock = wfp::HostLock::take()?;
    retry_leftover_ports();
    let table = routes();
    let mut all = slots();
    take_order(&mut all, preferred);
    for s in &all {
        let Some(subnet) = s.subnet else { continue };
        if endpoints_on(&s.id).is_none_or(|on| !on.is_empty()) {
            continue;
        }
        if let Err(e) = reset_slot(s, subnet, &table) {
            // A slot that can't be made like new isn't used again; removing it costs one adapter restart.
            crate::server::log(&format!("network: {} removed ({e})", slot_name(s.n)));
            if endpoints_on(&s.id).is_some_and(|on| on.is_empty()) {
                let _ = delete_isolated_by_id(&s.id, &s.adapter());
            }
            continue;
        }
        match port_on(s, mac, subnet) {
            Ok(ep) => return Ok((ep, subnet)),
            Err(e) => crate::server::log(&format!("network: {} skipped ({e})", slot_name(s.n))),
        }
    }
    let left = slots();
    let n = (0..MAX_SLOTS).find(|n| !left.iter().any(|s| s.n == *n)).ok_or("every isolated network slot is in use")?;
    let taken: Vec<[u8; 3]> = left.iter().filter_map(|s| s.subnet).collect();
    let mut used = host_networks();
    used.extend(in_use_except(&table, None));
    let (s, subnet) = new_slot(n, preferred, &used, &taken)?;
    let ep = forget_viewers_of(subnet).and_then(|_| port_on(&s, mac, subnet)).inspect_err(|_| {
        let _ = delete_isolated_by_id(&s.id, &s.adapter());
    })?;
    drop(lock);
    harden_adapter(&s.adapter());
    Ok((ep, subnet))
}

/// Replaces port `old` of an isolated machine with a new one on the same slot (a machine started again keeps its
/// address); the slot is held throughout, so no other start can take it in between.
pub fn renew_isolated_port(old: &str, mac: &str, subnet: [u8; 3]) -> Result<Endpoint, String> {
    let _lock = wfp::HostLock::take()?;
    let old_id = parse_guid(old).ok_or_else(|| format!("not an endpoint id: {old}"))?;
    let s = slots().into_iter().find(|s| s.subnet == Some(subnet)).ok_or("the machine's isolated network is gone")?;
    if endpoints_on(&s.id).is_none_or(|on| on.iter().any(|e| guid_string(e) != guid_string(&old_id))) {
        return Err("the machine's isolated network has another port, or its ports can't be read".into());
    }
    delete_endpoint(old)?;
    port_on(&s, mac, subnet)
}

/// The host adapter of the isolated network port `endpoint` is on.
pub fn isolated_adapter(endpoint: Option<&str>) -> Option<String> {
    let net = endpoint_network(&parse_guid(endpoint?)?)?;
    let v = network_properties(&parse_guid(&net)?, "network").ok()?;
    Some(format!("vEthernet ({})", v["Name"].as_str()?))
}

/// The host adapter of the slot whose /24 holds `ip`, an isolated machine's address.
pub fn slot_adapter(ip: Option<&str>) -> Option<String> {
    let o = ip?.parse::<Ipv4Addr>().ok()?.octets();
    slots().into_iter().find(|s| s.subnet == Some([o[0], o[1], o[2]])).map(|s| s.adapter())
}

pub fn subnet_text(s: [u8; 3]) -> String {
    format!("{}.{}.{}", s[0], s[1], s[2])
}

pub fn parse_subnet(s: &str) -> Option<[u8; 3]> {
    let p: Vec<u8> = s.split('.').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    (p.len() == 3).then(|| [p[0], p[1], p[2]])
}

/// The address of `n` on a /24.
pub fn host_part(subnet: [u8; 3], n: u8) -> String {
    Ipv4Addr::new(subnet[0], subnet[1], subnet[2], n).to_string()
}

/// Removes the network an earlier version made for machine `name` alone, and the host's filters on it (nothing to do
/// if it is gone, as it is once every machine started since).
pub fn delete_isolated_network(name: &str) -> Result<(), String> {
    delete_isolated_by_id(&isolated_network_id(name), &host_adapter(name))
}

/// Removes the isolated network `id`, whose host adapter is `alias`, and the host's filters on it.
fn delete_isolated_by_id(id: &GUID, alias: &str) -> Result<(), String> {
    let _lock = wfp::HostLock::take()?;
    if open_network(id).map(|n| unsafe { HcnCloseNetwork(n) }).is_none() {
        return Ok(());
    }
    let props = network_properties(id, "the machine's isolated network").unwrap_or_default();
    // The adapter found by name is released only when it holds this network's own host address.
    let host_ip = props["Ipams"][0]["Subnets"][0]["IpAddressPrefix"].as_str().and_then(subnet_of_prefix).map(|s| host_part(s, 1));
    let adapter = wfp::interface_by_alias(alias).ok().filter(|(luid, _)| host_ip.as_deref().is_some_and(|ip| wfp::interfaces_with(ip) == [*luid]));
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnDeleteNetwork(id, &mut record) };
    // The filters go only once the network is gone: if it can't be deleted (a machine still on it), they stay.
    check(hr, record, "delete the machine's isolated network")?;
    if let Some((luid, _)) = adapter {
        let _ = wfp::release_interface(luid);
    }
    drop(_lock);
    // Filters whose adapter was already gone (or not this network's) go now, not at the next service start.
    let _ = wfp::sweep();
    Ok(())
}

/// The /24 of an "a.b.c.0/24" prefix.
fn subnet_of_prefix(prefix: &str) -> Option<[u8; 3]> {
    let (addr, len) = prefix.split_once('/')?;
    let ip: Ipv4Addr = addr.parse().ok()?;
    let o = ip.octets();
    (len == "24" && o[3] == 0).then_some([o[0], o[1], o[2]])
}

/// Adapter names GpuVM puts in a script: only its own, which hold nothing a script could read as code.
fn plain_adapter_name(alias: &str) -> bool {
    alias.strip_prefix("vEthernet (").and_then(|s| s.strip_suffix(')')).is_some_and(|n| {
        n.starts_with(NETWORK_NAME) && n.len() <= 15 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    })
}

const HARDEN_ADAPTER: &str = r#"$ErrorActionPreference = 'Stop'
$left = @()
try {
    $a = Get-NetAdapter -Name '@ALIAS@'
    foreach ($c in 'ms_tcpip6', 'ms_server', 'ms_msclient', 'ms_lltdio', 'ms_rspndr') {
        try { Disable-NetAdapterBinding -Name $a.Name -ComponentID $c } catch { $left += $c }
    }
    try {
        $cfg = Get-CimInstance -ClassName Win32_NetworkAdapterConfiguration -Filter "InterfaceIndex=$($a.ifIndex)"
        $r = Invoke-CimMethod -InputObject $cfg -MethodName SetTcpipNetbios -Arguments @{ TcpipNetbiosOptions = [uint32]2 }
        if ($r.ReturnValue -ne 0) { $left += "netbios($($r.ReturnValue))" }
    } catch { $left += 'netbios' }
    $on = @(Get-NetAdapterBinding -Name $a.Name | Where-Object { $_.Enabled -and $_.ComponentID -in 'ms_tcpip6', 'ms_server', 'ms_msclient', 'ms_lltdio', 'ms_rspndr' } | ForEach-Object ComponentID)
    if ($on.Count) { "error:still bound: $($on -join ', '); failed: $($left -join ', ')" } elseif ($left.Count) { "error:failed: $($left -join ', ')" } else { 'ok' }
}
catch { "error:$($_.Exception.Message)" }
"#;

/// Takes off the host adapter `alias` what a guest could talk to or poison: IPv6 (GpuVM's networks are IPv4 only),
/// file and printer sharing, the SMB client, link-layer discovery and NetBIOS over TCP/IP. Per adapter and kept by
/// Windows until the adapter goes with its network. The filters already block all of it; failures are only logged.
fn harden_adapter(alias: &str) {
    if !plain_adapter_name(alias) {
        crate::server::log(&format!("network: {alias} left as it is (not a GpuVM adapter name)"));
        return;
    }
    match windows_powershell(&HARDEN_ADAPTER.replace("@ALIAS@", alias)) {
        Ok(a) if a == "ok" => {}
        Ok(a) => crate::server::log(&format!("network: {alias} kept some of its services: {}", a.trim_start_matches("error:"))),
        Err(e) => crate::server::log(&format!("network: {alias} kept its services: {e}")),
    }
}

/// The host's adapter on machine `name`'s isolated network.
pub fn host_adapter(name: &str) -> String {
    format!("vEthernet ({})", isolated_network_name(name))
}

/// Every network GpuVM made (its ICS network and the isolated machines' ones), by id.
fn gpuvm_networks() -> Vec<GUID> {
    let query = wide("{}");
    let mut list: PWSTR = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnEnumerateNetworks(query.as_ptr(), &mut list, &mut record) };
    take(record);
    let text = take(list);
    if hr < 0 {
        return Vec::new();
    }
    let ids: Vec<String> = serde_json::from_str(&text).unwrap_or_default();
    ids.iter()
        .filter_map(|i| parse_guid(i))
        .filter(|g| guid_string(g) == guid_string(&NETWORK_ID) || network_properties(g, "network").is_ok_and(|v| {
            v["Name"].as_str().is_some_and(|n| (n.starts_with(&format!("{NETWORK_NAME}-")) || n.starts_with(&format!("{NETWORK_NAME}."))) && v["Type"].as_str() == Some("Internal"))
        }))
        .collect()
}

/// Deletes every network GpuVM made (ICS and isolated ones) with the host's filters; for tests and uninstall.
pub fn delete_all_networks() -> Result<(), String> {
    for id in gpuvm_networks() {
        if guid_string(&id) == guid_string(&NETWORK_ID) {
            delete_network()?;
        } else if let Ok(v) = network_properties(&id, "network") {
            // By id and adapter name: a long machine name's network ("GpuVM.<hash>") can't be traced back to the name.
            let name = v["Name"].as_str().unwrap_or("");
            delete_isolated_by_id(&id, &format!("vEthernet ({name})"))?;
        }
    }
    Ok(())
}

/// One machine's port on the network. The machine's document names it by id with the same MAC.
pub struct Endpoint {
    pub id: String,
    pub mac: String,
}

/// The host's address on GpuVM's network (the subnet's gateway, where its DHCP and DNS answer).
pub fn gateway() -> Result<String, String> {
    let v = network_properties(&NETWORK_ID, "GpuVM's network")?;
    v["Ipams"][0]["Subnets"][0]["Routes"][0]["NextHop"].as_str().map(String::from).ok_or_else(|| "GpuVM's network has no gateway".into())
}

pub fn create_endpoint(mac: &str) -> Result<Endpoint, String> {
    let id = new_guid();
    let settings = json!({ "SchemaVersion": { "Major": 2, "Minor": 0 }, "HostComputeNetwork": guid_string(&NETWORK_ID), "MacAddress": mac });
    let doc = wide(&settings.to_string());
    let mut net: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnOpenNetwork(&NETWORK_ID, &mut net, &mut record) };
    check(hr, record, "open GpuVM's network")?;
    let mut ep: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnCreateEndpoint(net, &id, doc.as_ptr(), &mut ep, &mut record) };
    unsafe {
        if !ep.is_null() {
            HcnCloseEndpoint(ep);
        }
        HcnCloseNetwork(net);
    }
    check(hr, record, "create the machine's network port")?;
    Ok(Endpoint { id: guid_string(&id), mac: mac.to_string() })
}

pub fn endpoint_properties(id: &str) -> Result<Value, String> {
    let g = parse_guid(id).ok_or_else(|| format!("not an endpoint id: {id}"))?;
    let mut ep: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnOpenEndpoint(&g, &mut ep, &mut record) };
    check(hr, record, "open the endpoint")?;
    let query = wide(r#"{"SchemaVersion":{"Major":2,"Minor":0}}"#);
    let mut props: PWSTR = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnQueryEndpointProperties(ep, query.as_ptr(), &mut props, &mut record) };
    unsafe { HcnCloseEndpoint(ep) };
    let text = take(props);
    check(hr, record, "read the endpoint")?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

fn endpoint_network(id: &GUID) -> Option<String> {
    let mut ep: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnOpenEndpoint(id, &mut ep, &mut record) };
    take(record);
    if hr < 0 || ep.is_null() {
        return None;
    }
    let query = wide(r#"{"SchemaVersion":{"Major":2,"Minor":0}}"#);
    let mut props: PWSTR = std::ptr::null_mut();
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnQueryEndpointProperties(ep, query.as_ptr(), &mut props, &mut record) };
    unsafe { HcnCloseEndpoint(ep) };
    take(record);
    let text = take(props);
    if hr < 0 {
        return None;
    }
    serde_json::from_str::<Value>(&text).ok()?["HostComputeNetwork"].as_str().map(|s| s.to_ascii_lowercase())
}

/// Deletes a port of GpuVM's network; a port of any other network (WSL, Docker...) is left alone.
pub fn delete_endpoint(id: &str) -> Result<(), String> {
    let g = parse_guid(id).ok_or_else(|| format!("not an endpoint id: {id}"))?;
    match endpoint_network(&g) {
        None => return Ok(()),
        Some(net) if !gpuvm_networks().iter().any(|g| guid_string(g) == net) => return Err(format!("endpoint {id} is not on GpuVM's network")),
        Some(_) => {}
    }
    let mut record: PWSTR = std::ptr::null_mut();
    let hr = unsafe { HcnDeleteEndpoint(&g, &mut record) };
    check(hr, record, "delete the machine's network port")
}

pub fn parse_guid(s: &str) -> Option<GUID> {
    let hex: String = s.trim_matches(|c| c == '{' || c == '}').chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok().map(GUID::from_u128)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_document_matches_what_got_dhcp_in_lab_065() {
        let d = network_document([192, 168, 165]);
        assert_eq!(d["Type"], json!("ICS"));
        assert_eq!(d["Flags"], json!(11));
        assert_eq!(d["Ipams"][0]["Subnets"][0]["IpAddressPrefix"], json!("192.168.165.0/24"));
        assert_eq!(d["Ipams"][0]["Subnets"][0]["Routes"][0]["NextHop"], json!("192.168.165.1"));
    }

    #[test]
    fn subnet_avoids_networks_the_host_already_has() {
        assert_eq!(pick_subnet(&[]), Some([192, 168, 165]));
        assert_eq!(pick_subnet(&[(Ipv4Addr::new(192, 168, 165, 20), 24)]), Some([192, 168, 185]));
        // A /16 on the host covers every 192.168.x.0/24.
        assert_eq!(pick_subnet(&[(Ipv4Addr::new(192, 168, 1, 10), 16)]), Some([172, 31, 165]));
        // Narrower host networks inside one of our /24s still collide.
        assert_eq!(pick_subnet(&[(Ipv4Addr::new(192, 168, 165, 130), 25)]), Some([192, 168, 185]));
        let all: Vec<_> = CANDIDATES.iter().map(|c| (Ipv4Addr::new(c[0], c[1], c[2], 1), 24)).collect();
        assert_eq!(pick_subnet(&all), None);
    }

    fn valid_name_like(s: &str) -> bool {
        crate::hcs::machine::valid_name(s).is_ok()
    }

    #[test]
    fn each_isolated_machine_has_its_own_internal_network() {
        let d = isolated_network_document("m1", [172, 29, 4]);
        assert_eq!(d["Type"], json!("Internal"));
        assert_eq!(d["Name"], json!("GpuVM-m1"));
        // Windows cuts adapter names at 15 characters: longer machine names get a short stand-in.
        assert_eq!(isolated_network_name("agent-bas"), "GpuVM-agent-bas");
        let long = isolated_network_name("agent-base");
        assert_eq!(long.len(), 14);
        assert!(long.starts_with("GpuVM.") && long != isolated_network_name("agent-basf"));
        // A short machine name spelled like a stand-in can't take a long name's network.
        let hex = long.trim_start_matches("GpuVM.");
        assert!(valid_name_like(hex) && isolated_network_name(hex) != long);
        assert_eq!(host_adapter("agent-base"), format!("vEthernet ({long})"));
        assert!(d["Ipams"][0]["Subnets"][0]["Routes"].is_null(), "no gateway: nothing is routed");
        assert_eq!(guid_string(&isolated_network_id("m1")), guid_string(&isolated_network_id("m1")));
        assert_ne!(guid_string(&isolated_network_id("m1")), guid_string(&isolated_network_id("m2")));
        assert_ne!(guid_string(&isolated_network_id("m1")), guid_string(&NETWORK_ID));
        assert_eq!(parse_subnet(&subnet_text([172, 29, 4])), Some([172, 29, 4]));
        assert_eq!(parse_subnet("172.29"), None);
        assert_eq!(host_part([172, 29, 4], 2), "172.29.4.2");
        let busy: Vec<_> = (0..=255u8).map(|n| (Ipv4Addr::new(172, 29, n, 1), 24)).collect();
        assert_eq!(pick_from(isolated_candidates(), &busy), Some([10, 229, 0]));
    }

    #[test]
    fn slots_are_named_and_found_only_by_their_own_id() {
        for n in [0u16, 7, 42, MAX_SLOTS - 1] {
            let label = slot_name(n);
            assert!(label.len() <= 15, "{label}");
            assert_eq!(slot_of(&label, &slot_id(n)), Some(n));
            let alias = format!("vEthernet ({label})");
            assert!(plain_adapter_name(&alias));
            assert_eq!(super::super::wfp::Kind::of_adapter(&alias), Some(super::super::wfp::Kind::Isolated));
        }
        assert_eq!(slot_of("GpuVM.slot3", &slot_id(4)), None, "a network named like a slot but not its id");
        assert_eq!(slot_of("GpuVM.slot03", &slot_id(3)), None);
        assert_eq!(slot_of("GpuVM.slot", &slot_id(0)), None);
        assert_eq!(slot_of("GpuVM.slot512", &slot_id(512)), None);
        assert_eq!(slot_of("GpuVM.slot1x", &slot_id(1)), None);
        assert_eq!(slot_of("GpuVM-slot1", &slot_id(1)), None);
        let ids: std::collections::HashSet<String> = (0..MAX_SLOTS).map(|n| guid_string(&slot_id(n))).collect();
        assert_eq!(ids.len(), MAX_SLOTS as usize);
        assert!(!ids.contains(&guid_string(&NETWORK_ID)));
        assert!(!ids.contains(&guid_string(&isolated_network_id("slot1"))));
        // A slot's name can't be any machine's own network name: machine names can't hold a dot, and a long name's
        // stand-in has 8 hex digits after it.
        assert!((0..MAX_SLOTS).all(|n| slot_name(n) != isolated_network_name("a-much-longer-machine-name")));
        assert!(valid_name_like("slot1") && isolated_network_name("slot1") == "GpuVM-slot1");
    }

    #[test]
    fn a_new_slot_avoids_host_networks_and_other_slots() {
        assert_eq!(slot_subnet(None, &[], &[]), Some([172, 29, 0]));
        assert_eq!(slot_subnet(Some([172, 29, 9]), &[], &[]), Some([172, 29, 9]));
        assert_eq!(slot_subnet(Some([172, 29, 9]), &[], &[[172, 29, 9]]), Some([172, 29, 0]), "another slot holds it");
        assert_eq!(slot_subnet(None, &[], &[[172, 29, 0], [172, 29, 1]]), Some([172, 29, 2]));
        assert_eq!(slot_subnet(Some([172, 29, 9]), &[(Ipv4Addr::new(172, 29, 0, 7), 16)], &[]), Some([10, 229, 0]), "a VPN's /16");
    }

    #[test]
    fn a_free_slot_goes_when_another_network_overlaps_it() {
        let slot_if = 40;
        let table = vec![
            (Ipv4Addr::new(172, 29, 0, 0), 24, slot_if),
            (Ipv4Addr::new(172, 29, 0, 1), 32, slot_if),
            (Ipv4Addr::new(192, 168, 100, 0), 24, 18),
        ];
        assert!(!overlaps([172, 29, 0], &in_use_except(&table, Some(slot_if))), "its own routes don't count");
        assert!(overlaps([172, 29, 0], &in_use_except(&table, None)));
        let mut vpn = table.clone();
        vpn.push((Ipv4Addr::new(172, 29, 0, 0), 16, 55));
        assert!(overlaps([172, 29, 0], &in_use_except(&vpn, Some(slot_if))), "a split-tunnel VPN's /16");
        let mut host_route = table.clone();
        host_route.push((Ipv4Addr::new(172, 29, 0, 77), 32, 55));
        assert!(overlaps([172, 29, 0], &in_use_except(&host_route, Some(slot_if))), "a route to one address in it");
        assert!(overlaps([172, 29, 1], &in_use_except(&vpn, Some(slot_if))), "the /16 covers the next /24 too");
        assert!(!overlaps([10, 229, 0], &in_use_except(&vpn, Some(slot_if))));
    }

    #[test]
    fn overlapping_free_slots_always_go_and_extra_ones_only_when_no_machine_runs() {
        let free = |n, overlapping| FreeSlot { n, overlapping };
        let v = vec![free(0, false), free(1, true), free(2, false), free(3, false), free(4, false), free(5, false), free(6, false)];
        let running: Vec<u16> = slots_to_remove(&v, true).into_iter().map(|(n, _)| n).collect();
        assert_eq!(running, [1], "a machine runs: only the overlapping slot goes");
        let idle: Vec<u16> = slots_to_remove(&v, false).into_iter().map(|(n, _)| n).collect();
        assert_eq!(idle, [1, 5, 6], "the lowest MAX_FREE_SLOTS free slots stay");
        assert_eq!(MAX_FREE_SLOTS, 4);
        assert!(slots_to_remove(&v[..4], false).iter().all(|(n, _)| *n == 1));
        assert!(slots_to_remove(&[], false).is_empty());
    }

    #[test]
    fn leftover_ports_are_read_as_ids_only() {
        let a = "6e1a3c5f-1d2b-4f0e-9a65-0657b0c0e7a1";
        let text = format!("{a}\n{{{}}}\nnot an id\n\n  {a}  \nC:\\Windows\n", a.to_uppercase());
        assert_eq!(parse_port_list(&text), [a.to_string()]);
        assert!(parse_port_list("").is_empty());
    }

    #[test]
    fn the_last_subnet_is_tried_first() {
        let slot = |n, s: [u8; 3]| Slot { n, id: slot_id(n), subnet: Some(s) };
        let mut v = vec![slot(0, [172, 29, 0]), slot(1, [172, 29, 1]), Slot { n: 2, id: slot_id(2), subnet: None }, slot(3, [172, 29, 3])];
        take_order(&mut v, Some([172, 29, 3]));
        assert_eq!(v.iter().map(|s| s.n).collect::<Vec<_>>(), [3, 0, 1, 2]);
        take_order(&mut v, None);
        assert_eq!(v.iter().map(|s| s.n).collect::<Vec<_>>(), [0, 1, 2, 3]);
    }

    #[test]
    fn an_adapter_is_released_only_for_its_own_subnet() {
        assert_eq!(subnet_of_prefix("172.29.4.0/24"), Some([172, 29, 4]));
        assert_eq!(subnet_of_prefix("172.29.4.0/16"), None);
        assert_eq!(subnet_of_prefix("172.29.4.9/24"), None);
        assert_eq!(subnet_of_prefix("nonsense"), None);
    }

    #[test]
    fn only_gpuvm_adapter_names_reach_the_hardening_script() {
        assert!(plain_adapter_name("vEthernet (GpuVM)"));
        assert!(plain_adapter_name(&host_adapter("m1")));
        assert!(plain_adapter_name(&host_adapter("a-much-longer-machine-name")));
        for bad in ["Ethernet", "vEthernet (Default Switch)", "vEthernet (GpuVM-a'b)", "vEthernet (GpuVM-x); rm)", "vEthernet (GpuVM-0123456789)"] {
            assert!(!plain_adapter_name(bad), "{bad}");
        }
        let script = HARDEN_ADAPTER.replace("@ALIAS@", "vEthernet (GpuVM-m1)");
        assert!(script.contains("Get-NetAdapter -Name 'vEthernet (GpuVM-m1)'") && !script.contains("@ALIAS@"));
        for c in ["ms_tcpip6", "ms_server", "ms_msclient", "ms_lltdio", "ms_rspndr", "SetTcpipNetbios"] {
            assert!(script.contains(c), "{c}");
        }
    }

    #[test]
    fn guid_round_trips_through_text() {
        let s = guid_string(&NETWORK_ID);
        assert_eq!(s, "6e1a3c5f-1d2b-4f0e-9a65-0657b0c0e7a1");
        assert_eq!(parse_guid(&s).map(|g| guid_string(&g)), Some(s.clone()));
        assert_eq!(parse_guid(&format!("{{{s}}}")).map(|g| guid_string(&g)), Some(s));
        assert!(parse_guid("nope").is_none());
    }

    #[test]
    fn macs_are_in_the_hyper_v_range() {
        let m = new_mac();
        assert!(m.starts_with("00-15-5D-") && m.len() == 17, "{m}");
    }
}

#[cfg(test)]
mod live {
    use super::*;

    // Needs an elevated shell; run with `cargo test -- --ignored hcs_net`.
    #[test]
    #[ignore]
    fn hcs_net_network_and_endpoint() {
        let existed = network_exists();
        ensure_network().unwrap();
        assert!(network_exists());
        ensure_network().unwrap();
        let ep = create_endpoint(&new_mac()).unwrap();
        assert_eq!(endpoint_network(&parse_guid(&ep.id).unwrap()), Some(guid_string(&NETWORK_ID)));
        delete_endpoint(&ep.id).unwrap();
        assert_eq!(endpoint_network(&parse_guid(&ep.id).unwrap()), None);
        delete_endpoint(&ep.id).unwrap();
        if !existed {
            delete_network().unwrap();
            assert!(!network_exists());
        }
    }

    // An isolated machine's network as GpuVM made it before slots (one per machine, deleted at every power-off).
    /// A fresh isolated network for machine `name` (one left by a crash is removed first), on `preferred` if the host
    /// has no network there, and the host's filters on its adapter. Returns the subnet: the host is .1, the machine .2.
    fn create_isolated_network(name: &str, preferred: Option<[u8; 3]>) -> Result<[u8; 3], String> {
        let _lock = crate::hcs::wfp::HostLock::take()?;
        let id = isolated_network_id(name);
        if open_network(&id).map(|n| unsafe { HcnCloseNetwork(n) }).is_some() {
            delete_isolated_network(name)?;
        }
        let host = host_networks();
        let subnet = preferred
            .filter(|p| pick_from(std::iter::once(*p), &host).is_some())
            .or_else(|| pick_from(isolated_candidates(), &host))
            .ok_or("every subnet GpuVM can use for isolated machines is already taken on this PC")?;
        let doc = wide(&isolated_network_document(name, subnet).to_string());
        let mut net: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut record: PWSTR = std::ptr::null_mut();
        let hr = unsafe { HcnCreateNetwork(&id, doc.as_ptr(), &mut net, &mut record) };
        if !net.is_null() {
            unsafe { HcnCloseNetwork(net) };
        }
        check(hr, record, "create the machine's isolated network")?;
        // The filters go on this network's own adapter, found by name. The lock is held until it has its address, so
        // the next start sees the subnet taken; the address must be on no other adapter.
        let host_ip = host_part(subnet, 1);
        let alias = host_adapter(name);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let locked = loop {
            let found = crate::hcs::wfp::interface_by_alias(&alias).and_then(|(luid, index)| {
                match crate::hcs::wfp::interfaces_with(&host_ip).as_slice() {
                    [only] if *only == luid => crate::hcs::wfp::filter_interface(luid, index, crate::hcs::wfp::Kind::Isolated),
                    [] => Err(format!("{alias} has no address yet")),
                    _ => Err(format!("{host_ip} is on more than one host adapter")),
                }
            });
            match found {
                Ok(()) => break Ok(()),
                Err(e) if std::time::Instant::now() > deadline => break Err(e),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(250)),
            }
        };
        if let Err(e) = locked {
            drop(_lock);
            let _ = delete_isolated_network(name);
            return Err(e);
        }
        drop(_lock);
        harden_adapter(&alias);
        Ok(subnet)
    }

    /// A port on machine `name`'s isolated network, with the machine's fixed address (.2).
    fn create_isolated_endpoint(mac: &str, name: &str, subnet: [u8; 3]) -> Result<Endpoint, String> {
        let id = new_guid();
        let settings = json!({
            "SchemaVersion": { "Major": 2, "Minor": 0 },
            "HostComputeNetwork": guid_string(&isolated_network_id(name)),
            "MacAddress": mac,
            "IpConfigurations": [{ "IpAddress": host_part(subnet, 2), "PrefixLength": 24 }]
        });
        let doc = wide(&settings.to_string());
        let net = open_network(&isolated_network_id(name)).ok_or("the machine's isolated network doesn't exist")?;
        let mut ep: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut record: PWSTR = std::ptr::null_mut();
        let hr = unsafe { HcnCreateEndpoint(net, &id, doc.as_ptr(), &mut ep, &mut record) };
        unsafe {
            if !ep.is_null() {
                HcnCloseEndpoint(ep);
            }
            HcnCloseNetwork(net);
        }
        check(hr, record, "create the machine's isolated network port")?;
        Ok(Endpoint { id: guid_string(&id), mac: mac.to_string() })
    }

    fn unix_ms() -> u128 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis()
    }

    fn mark(round: u32, what: &str) {
        let line = format!("{},{round},{what}", unix_ms());
        println!("{line}");
        if let Some(path) = std::env::var_os("LAB088_MARKS") {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
            writeln!(f, "{line}").unwrap();
        }
    }

    fn env_u64(name: &str, default: u64) -> u64 {
        std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
    }

    fn wait_address(alias: &str, ip: &str) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            if adapter_networks(Some(alias)).iter().any(|(a, _)| a.to_string() == ip) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        false
    }

    fn create_raw(id: &GUID, doc: &Value) -> Result<(), String> {
        let doc = wide(&doc.to_string());
        let mut net: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut record: PWSTR = std::ptr::null_mut();
        let hr = unsafe { HcnCreateNetwork(id, doc.as_ptr(), &mut net, &mut record) };
        if !net.is_null() {
            unsafe { HcnCloseNetwork(net) };
        }
        check(hr, record, "create")
    }

    fn delete_raw(id: &GUID) -> Result<(), String> {
        let mut record: PWSTR = std::ptr::null_mut();
        let hr = unsafe { HcnDeleteNetwork(id, &mut record) };
        check(hr, record, "delete")
    }

    /// Lab 088: creates and deletes a network `LAB088_ROUNDS` times, `LAB088_GAP` s apart, and marks each step
    /// (unix ms) in `LAB088_MARKS`; labs/088-network-delete-link-drop/run.ps1 drives it with the link watcher.
    /// `LAB088_VARIANT`: `gpuvm` (an isolated machine's network as GpuVM makes and deletes it: filters, hardening,
    /// a port, before slots), `bare` (the same Internal network, nothing else), `private` (no host adapter), `keep`
    /// (GpuVM's slots: a port taken and given back, the slot kept).
    #[test]
    #[ignore]
    fn lab_network_delete_link() {
        let variant = std::env::var("LAB088_VARIANT").unwrap_or_else(|_| "bare".into());
        let rounds = env_u64("LAB088_ROUNDS", 5) as u32;
        let gap = std::time::Duration::from_secs(env_u64("LAB088_GAP", 45));
        let hold = std::time::Duration::from_secs(env_u64("LAB088_HOLD", 5));
        let name = "lab088";
        mark(0, &format!("start {variant}"));
        for round in 1..=rounds {
            match variant.as_str() {
                "gpuvm" => {
                    mark(round, "create");
                    let subnet = create_isolated_network(name, None).unwrap();
                    let ep = create_isolated_endpoint(&new_mac(), name, subnet).unwrap();
                    mark(round, "ready");
                    std::thread::sleep(hold);
                    delete_endpoint(&ep.id).unwrap();
                    mark(round, "delete");
                    delete_isolated_network(name).unwrap();
                    mark(round, "deleted");
                }
                "bare" | "private" => {
                    let id = GUID::from_u128(0x088d_0000_0000_4000_8000_0000_0000_0000 | round as u128);
                    let subnet = pick_from(isolated_candidates(), &host_networks()).unwrap();
                    let label = format!("Lab088-{round}");
                    let mut doc = isolated_network_document(name, subnet);
                    doc["Name"] = json!(label);
                    if variant == "private" {
                        doc["Type"] = json!("Private");
                    }
                    mark(round, "create");
                    create_raw(&id, &doc).unwrap();
                    if variant == "bare" && !wait_address(&format!("vEthernet ({label})"), &host_part(subnet, 1)) {
                        mark(round, "no-address");
                    }
                    mark(round, "ready");
                    std::thread::sleep(hold);
                    mark(round, "delete");
                    delete_raw(&id).unwrap();
                    mark(round, "deleted");
                }
                "keep" => {
                    mark(round, "create");
                    let (ep, _) = take_isolated_port(&new_mac(), None).unwrap();
                    mark(round, "ready");
                    std::thread::sleep(hold);
                    mark(round, "delete");
                    delete_endpoint(&ep.id).unwrap();
                    mark(round, "deleted");
                }
                other => panic!("unknown variant {other}"),
            }
            std::thread::sleep(gap);
        }
        mark(rounds + 1, "end");
    }
}

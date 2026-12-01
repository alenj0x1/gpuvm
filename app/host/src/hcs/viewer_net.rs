//! The viewers' network (lowbox.rs runs each machine's viewer in that machine's own AppContainer): Windows Filtering
//! Platform filters matched on each AppContainer let it open connections only to Sunshine's ports on its own machine,
//! and block everything else: the host itself (loopback and every address the host holds, the GpuVM adapters' own
//! included), the other machines, the rest of GpuVM's networks, the LAN, the internet, IPv6, and any connection that
//! arrives for it.
//!
//! They live in their own sublayer, just below the isolation filters of wfp.rs. WFP asks every sublayer, highest weight
//! first, and a block whose action right is cleared can't be overridden by a lower one: wfp.rs's hard blocks (0xFFFF)
//! always win, then this sublayer's (0xFFFE) hard decisions win over everything below it (Windows' own AppContainer
//! and firewall rules). Inside it the highest weight that matches decides: the blocks of the host's addresses and of
//! loopback above the permits, the permits above the block of everything. Every filter names its AppContainer, so a
//! sandbox's permit never opens anything to another sandbox.
//!
//! Each sandbox's block of everything is persistent, so its viewer started after the filtering engine restarted (which
//! drops the rest) reaches nothing until `ensure` runs again; the rest is made again before every viewer starts.

use std::net::Ipv4Addr;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{LocalFree, HANDLE};
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;

use super::wfp::{is_gpuvm_adapter, SUNSHINE_TCP, SUNSHINE_UDP};
use crate::win::wide;

const SUBLAYER: GUID = GUID::from_u128(0x6e1a3c5f_1d2b_4f0e_9a65_0657b0c0f1e1);
/// Earlier versions' sublayer (not persistent, weight 0xF000): its filters and itself go at the next `ensure`.
const OLD_SUBLAYER: GUID = GUID::from_u128(0x6e1a3c5f_1d2b_4f0e_9a65_0657b0c0f1e0);
const SUBLAYER_WEIGHT: u16 = 0xFFFE;
const BLOCK_ALL_WEIGHT: u8 = 1;
const PERMIT_WEIGHT: u8 = 8;
const HARD_BLOCK_WEIGHT: u8 = 15;
const RPC_C_AUTHN_DEFAULT: u32 = 0xFFFF_FFFF;
const FWP_E_ALREADY_EXISTS: u32 = 0x8032_0009;
const TCP: u8 = 6;
const UDP: u8 = 17;

const CONNECT_V4: usize = 0;
const CONNECT_V6: usize = 1;
const LAYERS: [GUID; 4] = [FWPM_LAYER_ALE_AUTH_CONNECT_V4, FWPM_LAYER_ALE_AUTH_CONNECT_V6, FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4, FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6];

struct Engine(HANDLE);

impl Engine {
    fn open() -> Result<Self, String> {
        let mut h: HANDLE = std::ptr::null_mut();
        let rc = unsafe { FwpmEngineOpen0(std::ptr::null(), RPC_C_AUTHN_DEFAULT, std::ptr::null(), std::ptr::null(), &mut h) };
        if rc != 0 {
            return Err(format!("open the filtering engine failed (0x{rc:08x})"));
        }
        Ok(Self(h))
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { FwpmEngineClose0(self.0) };
    }
}

fn network_of(ip: Ipv4Addr, prefix: u8) -> Option<(u32, u32)> {
    if !(8..=30).contains(&prefix) || ip.octets()[..2] == [169, 254] || ip.is_loopback() {
        return None;
    }
    let mask = u32::MAX << (32 - prefix as u32);
    Some((u32::from(ip) & mask, mask))
}

/// GpuVM's machine networks on this host (network address and mask, host order).
fn machine_networks() -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut size = 16 * 1024u32;
    for _ in 0..3 {
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let first = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        let code = unsafe { GetAdaptersAddresses(AF_INET as u32, GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER, std::ptr::null(), first, &mut size) };
        if code == windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if code != 0 {
            return out;
        }
        unsafe {
            let mut a = first;
            while !a.is_null() {
                let name = (*a).FriendlyName;
                let len = (0..).take_while(|&i| *name.add(i) != 0).count();
                if is_gpuvm_adapter(&String::from_utf16_lossy(std::slice::from_raw_parts(name, len))) {
                    let mut u = (*a).FirstUnicastAddress;
                    while !u.is_null() {
                        let sa = (*u).Address.lpSockaddr as *const SOCKADDR_IN;
                        if !sa.is_null() && (*sa).sin_family == AF_INET {
                            let ip = Ipv4Addr::from(u32::from_be((*sa).sin_addr.S_un.S_addr));
                            if let Some(n) = network_of(ip, (*u).OnLinkPrefixLength) {
                                if !out.contains(&n) {
                                    out.push(n);
                                }
                            }
                        }
                        u = (*u).Next;
                    }
                }
                a = (*a).Next;
            }
        }
        return out;
    }
    out
}

/// Every IPv4 address the host holds, on any adapter.
fn host_addresses() -> Vec<Ipv4Addr> {
    let mut table: *mut MIB_UNICASTIPADDRESS_TABLE = std::ptr::null_mut();
    if unsafe { GetUnicastIpAddressTable(AF_INET, &mut table) } != 0 {
        return Vec::new();
    }
    let mut v: Vec<Ipv4Addr> = unsafe {
        std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
            .iter()
            .map(|r| Ipv4Addr::from(u32::from_be(r.Address.Ipv4.sin_addr.S_un.S_addr)))
            .collect()
    };
    unsafe { FreeMibTable(table.cast()) };
    v.sort();
    v.dedup();
    v
}

fn guest_on(networks: &[(u32, u32)], hosts: &[Ipv4Addr], ip: Ipv4Addr) -> bool {
    let v = u32::from(ip);
    !hosts.contains(&ip) && networks.iter().any(|&(net, mask)| v & mask == net && v != net && v != net | !mask)
}

/// What each sandbox (by its AppContainer SID) may reach after `sandbox` is pointed at `target`: `sandbox` reaches only
/// `target`; every other sandbox found in the filters (`existing`: its SID and, for a permit, the machine it opens)
/// keeps its machines while they are still a guest's address on one of GpuVM's machine networks (not the host's, nor a
/// network's own or broadcast address), except `target`, which is now `sandbox`'s machine. Sandboxes not in `live`
/// (when every machine's sandbox is known) and the shared AppContainer of earlier versions lose everything.
fn permitted(existing: &[(String, Option<Ipv4Addr>)], sandbox: &str, target: Ipv4Addr, networks: &[(u32, u32)], hosts: &[Ipv4Addr], live: Option<&[String]>, legacy: Option<&str>) -> Vec<(String, Vec<Ipv4Addr>)> {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let mut out: Vec<(String, Vec<Ipv4Addr>)> = Vec::new();
    for (sid, ip) in existing {
        if same(sid, sandbox) || legacy.is_some_and(|l| same(sid, l)) || live.is_some_and(|l| !l.iter().any(|s| same(s, sid))) {
            continue;
        }
        let i = match out.iter().position(|(s, _)| same(s, sid)) {
            Some(i) => i,
            None => {
                out.push((sid.clone(), Vec::new()));
                out.len() - 1
            }
        };
        if let Some(ip) = ip.filter(|ip| *ip != target && guest_on(networks, hosts, *ip)) {
            if !out[i].1.contains(&ip) {
                out[i].1.push(ip);
            }
        }
    }
    out.push((sandbox.to_string(), if guest_on(networks, hosts, target) { vec![target] } else { Vec::new() }));
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cond {
    Loopback,
    Remote(Ipv4Addr),
    Proto(u8),
    Port(u16),
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Rule {
    package: String,
    layer: usize,
    permit: bool,
    weight: u8,
    persistent: bool,
    conds: Vec<Cond>,
}

/// Every filter of the sublayer, for each sandbox and the machines it may reach, and the host's addresses `hosts`.
fn plan(sandboxes: &[(String, Vec<Ipv4Addr>)], hosts: &[Ipv4Addr]) -> Vec<Rule> {
    let mut r: Vec<Rule> = Vec::new();
    for (package, permits) in sandboxes {
        let block = |layer, weight, persistent, conds| Rule { package: package.clone(), layer, permit: false, weight, persistent, conds };
        r.extend((0..LAYERS.len()).map(|l| block(l, BLOCK_ALL_WEIGHT, true, Vec::new())));
        for layer in [CONNECT_V4, CONNECT_V6] {
            r.push(block(layer, HARD_BLOCK_WEIGHT, false, vec![Cond::Loopback]));
        }
        for h in hosts {
            r.push(block(CONNECT_V4, HARD_BLOCK_WEIGHT, false, vec![Cond::Remote(*h)]));
        }
        for ip in permits {
            for (proto, ports) in [(TCP, &SUNSHINE_TCP[..]), (UDP, &SUNSHINE_UDP[..])] {
                let conds = [Cond::Remote(*ip), Cond::Proto(proto)].into_iter().chain(ports.iter().map(|p| Cond::Port(*p))).collect();
                r.push(Rule { package: package.clone(), layer: CONNECT_V4, permit: true, weight: PERMIT_WEIGHT, persistent: false, conds });
            }
        }
    }
    r
}

fn in_transaction<T>(f: impl FnOnce(&Engine) -> Result<T, String>) -> Result<T, String> {
    let e = Engine::open().map_err(|err| format!("The viewer's network filters couldn't be set: {err}"))?;
    if unsafe { FwpmTransactionBegin0(e.0, 0) } != 0 {
        return Err("The viewer's network filters couldn't be set (transaction).".to_string());
    }
    let r = f(&e);
    unsafe {
        if r.is_ok() {
            if FwpmTransactionCommit0(e.0) != 0 {
                return Err("The viewer's network filters couldn't be set (commit).".to_string());
            }
        } else {
            FwpmTransactionAbort0(e.0);
        }
    }
    r
}

/// Makes the filters of `sandbox` (a machine's viewer sandbox) for its machine at `machine` (its IPv4 address), and
/// keeps those of the other sandboxes. `live`: the SIDs of every machine's sandbox, when every machine could be named;
/// the filters of any other sandbox (a deleted machine's) go then. Called before every viewer starts; a viewer is never
/// started without them.
pub fn ensure(sandbox: &str, machine: &str, live: Option<&[String]>) -> Result<(), String> {
    let target = machine.parse::<Ipv4Addr>().map_err(|_| format!("The viewer's network filters need the VM's IPv4 address, not '{machine}'."))?;
    let sid = crate::lowbox::package_sid(sandbox)?;
    let legacy = crate::lowbox::legacy_package_sid();
    let networks = machine_networks();
    let hosts = host_addresses();
    let permits = in_transaction(|e| replace_all(e, &sid, target, &networks, &hosts, live, legacy.as_deref()))?;
    if !permits.contains(&target) {
        crate::server::log(&format!("viewer: {target} is not a machine's address on GpuVM's networks; the viewer can't reach it"));
    }
    Ok(())
}

/// Removes every filter of a deleted machine's sandbox.
pub fn forget(sandbox: &str) -> Result<(), String> {
    let sid = crate::lowbox::package_sid(sandbox)?;
    in_transaction(|e| {
        for f in own_filters(e, &SUBLAYER)?.into_iter().filter(|f| f.package.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(&sid))) {
            unsafe { FwpmFilterDeleteById0(e.0, f.id) };
        }
        Ok(())
    })
}

/// The permits (of any sandbox) that open `ip`.
fn permits_to(filters: &[Found], ip: Ipv4Addr) -> Vec<u64> {
    filters.iter().filter(|f| f.permit_to == Some(ip)).map(|f| f.id).collect()
}

/// Takes from every sandbox its permit to `ip`, a machine address that is being freed for another machine: a stopped
/// machine's viewer must not reach whichever machine gets that address next. Blocks stay.
pub fn revoke_address(ip: Ipv4Addr) -> Result<(), String> {
    in_transaction(|e| {
        for id in permits_to(&own_filters(e, &SUBLAYER)?, ip) {
            unsafe { FwpmFilterDeleteById0(e.0, id) };
        }
        Ok(())
    })
}

/// Replaces every filter of the sublayer (and drops the earlier one); returns the machines `sid` may reach.
fn replace_all(e: &Engine, sid: &str, target: Ipv4Addr, networks: &[(u32, u32)], hosts: &[Ipv4Addr], live: Option<&[String]>, legacy: Option<&str>) -> Result<Vec<Ipv4Addr>, String> {
    let name = wide("GpuVM viewer");
    let mut sub: FWPM_SUBLAYER0 = unsafe { std::mem::zeroed() };
    sub.subLayerKey = SUBLAYER;
    sub.displayData.name = name.as_ptr() as *mut u16;
    sub.flags = FWPM_SUBLAYER_FLAG_PERSISTENT;
    sub.weight = SUBLAYER_WEIGHT;
    let rc = unsafe { FwpmSubLayerAdd0(e.0, &sub, std::ptr::null_mut()) };
    if rc != 0 && rc != FWP_E_ALREADY_EXISTS {
        return Err(format!("The viewer's network filters couldn't be set (sublayer 0x{rc:08x})."));
    }
    for f in own_filters(e, &OLD_SUBLAYER)? {
        unsafe { FwpmFilterDeleteById0(e.0, f.id) };
    }
    unsafe { FwpmSubLayerDeleteByKey0(e.0, &OLD_SUBLAYER) };
    let current = own_filters(e, &SUBLAYER)?;
    let existing: Vec<(String, Option<Ipv4Addr>)> = current.iter().filter_map(|f| Some((f.package.clone()?, f.permit_to))).collect();
    for f in &current {
        unsafe { FwpmFilterDeleteById0(e.0, f.id) };
    }
    let sandboxes = permitted(&existing, sid, target, networks, hosts, live, legacy);
    for rule in plan(&sandboxes, hosts) {
        add(e, &name, &rule)?;
    }
    Ok(sandboxes.into_iter().find(|(s, _)| s.eq_ignore_ascii_case(sid)).map(|(_, p)| p).unwrap_or_default())
}

// Every filter is a hard decision (the action right cleared): Windows' own AppContainer rules can't widen a block,
// and a permit holds whatever profile Windows gave GpuVM's adapters.
fn add(e: &Engine, name: &[u16], rule: &Rule) -> Result<(), String> {
    let mut sid = std::ptr::null_mut();
    if unsafe { ConvertStringSidToSidW(wide(&rule.package).as_ptr(), &mut sid) } == 0 {
        return Err("Couldn't read the viewer's sandbox.".into());
    }
    let mut conditions: Vec<FWPM_FILTER_CONDITION0> = Vec::with_capacity(rule.conds.len() + 1);
    let mut package: FWPM_FILTER_CONDITION0 = unsafe { std::mem::zeroed() };
    package.fieldKey = FWPM_CONDITION_ALE_PACKAGE_ID;
    package.matchType = FWP_MATCH_EQUAL;
    package.conditionValue.r#type = FWP_SID;
    package.conditionValue.Anonymous.sid = sid.cast();
    conditions.push(package);
    for cond in &rule.conds {
        let mut c: FWPM_FILTER_CONDITION0 = unsafe { std::mem::zeroed() };
        c.matchType = FWP_MATCH_EQUAL;
        match *cond {
            Cond::Loopback => {
                c.fieldKey = FWPM_CONDITION_FLAGS;
                c.matchType = FWP_MATCH_FLAGS_ALL_SET;
                c.conditionValue.r#type = FWP_UINT32;
                c.conditionValue.Anonymous.uint32 = FWP_CONDITION_FLAG_IS_LOOPBACK;
            }
            Cond::Remote(ip) => {
                c.fieldKey = FWPM_CONDITION_IP_REMOTE_ADDRESS;
                c.conditionValue.r#type = FWP_UINT32;
                c.conditionValue.Anonymous.uint32 = u32::from(ip);
            }
            Cond::Proto(p) => {
                c.fieldKey = FWPM_CONDITION_IP_PROTOCOL;
                c.conditionValue.r#type = FWP_UINT8;
                c.conditionValue.Anonymous.uint8 = p;
            }
            Cond::Port(p) => {
                c.fieldKey = FWPM_CONDITION_IP_REMOTE_PORT;
                c.conditionValue.r#type = FWP_UINT16;
                c.conditionValue.Anonymous.uint16 = p;
            }
        }
        conditions.push(c);
    }
    let mut f: FWPM_FILTER0 = unsafe { std::mem::zeroed() };
    f.displayData.name = name.as_ptr() as *mut u16;
    f.flags = FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT | if rule.persistent { FWPM_FILTER_FLAG_PERSISTENT } else { 0 };
    f.layerKey = LAYERS[rule.layer];
    f.subLayerKey = SUBLAYER;
    f.weight.r#type = FWP_UINT8;
    f.weight.Anonymous.uint8 = rule.weight;
    f.numFilterConditions = conditions.len() as u32;
    f.filterCondition = conditions.as_mut_ptr();
    f.action.r#type = if rule.permit { FWP_ACTION_PERMIT } else { FWP_ACTION_BLOCK };
    let mut id = 0u64;
    let rc = unsafe { FwpmFilterAdd0(e.0, &f, std::ptr::null_mut(), &mut id) };
    unsafe { LocalFree(sid) };
    if rc != 0 {
        return Err(format!("The viewer's network filters couldn't be set (filter 0x{rc:08x})."));
    }
    Ok(())
}

/// A filter of the sublayer: its id, the AppContainer it is for, and for a permit the machine it opens.
struct Found {
    id: u64,
    package: Option<String>,
    permit_to: Option<Ipv4Addr>,
}

fn sid_text(sid: *const core::ffi::c_void) -> Option<String> {
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    if sid.is_null() {
        return None;
    }
    let mut text: *mut u16 = std::ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid as _, &mut text) } == 0 {
        return None;
    }
    let s = unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    };
    unsafe { LocalFree(text.cast()) };
    Some(s)
}

fn found(f: &FWPM_FILTER0) -> Found {
    let conds = if f.filterCondition.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(f.filterCondition, f.numFilterConditions as usize) } };
    let mut package = None;
    let mut remote = None;
    for c in conds {
        if guid_u128(&c.fieldKey) == guid_u128(&FWPM_CONDITION_ALE_PACKAGE_ID) && c.conditionValue.r#type == FWP_SID {
            package = sid_text(unsafe { c.conditionValue.Anonymous.sid } as *const _);
        } else if guid_u128(&c.fieldKey) == guid_u128(&FWPM_CONDITION_IP_REMOTE_ADDRESS) && c.conditionValue.r#type == FWP_UINT32 {
            remote = Some(Ipv4Addr::from(unsafe { c.conditionValue.Anonymous.uint32 }));
        }
    }
    let permit = f.action.r#type == FWP_ACTION_PERMIT;
    Found { id: f.filterId, package, permit_to: remote.filter(|_| permit) }
}

/// The filters of `sublayer` on the viewers' layers.
fn own_filters(e: &Engine, sublayer: &GUID) -> Result<Vec<Found>, String> {
    let mut out = Vec::new();
    for layer in LAYERS {
        let mut template: FWPM_FILTER_ENUM_TEMPLATE0 = unsafe { std::mem::zeroed() };
        template.layerKey = layer;
        template.enumType = FWP_FILTER_ENUM_OVERLAPPING;
        template.actionMask = 0xFFFF_FFFF;
        let mut handle: HANDLE = std::ptr::null_mut();
        if unsafe { FwpmFilterCreateEnumHandle0(e.0, &template, &mut handle) } != 0 {
            return Err("The viewer's network filters couldn't be listed.".into());
        }
        loop {
            let mut entries: *mut *mut FWPM_FILTER0 = std::ptr::null_mut();
            let mut n = 0u32;
            if unsafe { FwpmFilterEnum0(e.0, handle, 256, &mut entries, &mut n) } != 0 {
                break;
            }
            for i in 0..n as usize {
                let f = unsafe { &**entries.add(i) };
                if guid_u128(&f.subLayerKey) == guid_u128(sublayer) {
                    out.push(found(f));
                }
            }
            if !entries.is_null() {
                unsafe { FwpmFreeMemory0(&mut (entries as *mut core::ffi::c_void)) };
            }
            if n < 256 {
                break;
            }
        }
        unsafe { FwpmFilterDestroyEnumHandle0(e.0, handle) };
    }
    Ok(out)
}

fn guid_u128(g: &GUID) -> u128 {
    ((g.data1 as u128) << 96) | ((g.data2 as u128) << 80) | ((g.data3 as u128) << 64) | u64::from_be_bytes(g.data4) as u128
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_freed_address_loses_every_sandboxs_permit_and_nothing_else() {
        let ip = Ipv4Addr::new(172, 29, 0, 2);
        let other = Ipv4Addr::new(172, 29, 1, 2);
        let f = |id, package: &str, permit_to| Found { id, package: Some(package.into()), permit_to };
        let filters = [f(1, "S-1-15-2-1", None), f(2, "S-1-15-2-1", Some(ip)), f(3, "S-1-15-2-1", Some(ip)), f(4, "S-1-15-2-2", Some(ip)), f(5, "S-1-15-2-2", Some(other)), f(6, "S-1-15-2-2", None)];
        assert_eq!(permits_to(&filters, ip), [2, 3, 4], "every sandbox's permits to it, TCP and UDP");
        assert_eq!(permits_to(&filters, Ipv4Addr::new(172, 29, 2, 2)), Vec::<u64>::new());
    }

    /// What the sublayer decides for a connection of the viewer in `package`, as WFP arbitrates inside it (the highest
    /// weight that matches); true when nothing in it matches.
    fn allows(rules: &[Rule], package: &str, layer: usize, remote: Ipv4Addr, proto: u8, port: u16, loopback: bool) -> bool {
        let fits = |r: &Rule| {
            let group = |pick: &dyn Fn(&Cond) -> Option<bool>| {
                let v: Vec<bool> = r.conds.iter().filter_map(pick).collect();
                v.is_empty() || v.contains(&true)
            };
            r.package == package
                && r.layer == layer
                && group(&|c| matches!(c, Cond::Loopback).then_some(loopback))
                && group(&|c| if let Cond::Remote(a) = c { Some(*a == remote) } else { None })
                && group(&|c| if let Cond::Proto(p) = c { Some(*p == proto) } else { None })
                && group(&|c| if let Cond::Port(p) = c { Some(*p == port) } else { None })
        };
        let on: Vec<&Rule> = rules.iter().filter(|r| fits(r)).collect();
        let Some(top) = on.iter().map(|r| r.weight).max() else { return true };
        on.iter().filter(|r| r.weight == top).all(|r| r.permit)
    }

    const NETS: [(u32, u32); 2] = [(0xC0A8_A500, 0xFFFF_FF00), (0xAC1D_0400, 0xFFFF_FF00)];
    const A: &str = "S-1-15-2-1-1-1-1-1-1-1";
    const B: &str = "S-1-15-2-2-2-2-2-2-2-2";
    const C: &str = "S-1-15-2-3-3-3-3-3-3-3";

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    fn one(sid: &str, ips: &[&str]) -> (String, Vec<Ipv4Addr>) {
        (sid.to_string(), ips.iter().map(|s| ip(s)).collect())
    }

    #[test]
    fn only_real_networks_count() {
        assert_eq!(network_of(Ipv4Addr::new(192, 168, 185, 1), 24), Some((0xC0A8_B900, 0xFFFF_FF00)));
        assert_eq!(network_of(Ipv4Addr::new(169, 254, 1, 1), 16), None);
        assert_eq!(network_of(Ipv4Addr::new(127, 0, 0, 1), 8), None);
        assert_eq!(network_of(Ipv4Addr::new(10, 0, 0, 1), 0), None, "a prefix that covers everything is never allowed");
    }

    #[test]
    fn the_viewer_reaches_only_sunshine_on_its_machine() {
        let hosts = [ip("192.168.165.1"), ip("172.29.4.1"), ip("192.168.1.20")];
        let rules = plan(&[one(A, &["172.29.4.2"])], &hosts);
        for p in SUNSHINE_TCP {
            assert!(allows(&rules, A, CONNECT_V4, ip("172.29.4.2"), TCP, p, false), "tcp {p}");
        }
        for p in SUNSHINE_UDP {
            assert!(allows(&rules, A, CONNECT_V4, ip("172.29.4.2"), UDP, p, false), "udp {p}");
        }
        for (proto, p) in [(TCP, 445), (TCP, 3389), (TCP, 47998), (UDP, 47984), (UDP, 53), (TCP, 48090), (1, 0)] {
            assert!(!allows(&rules, A, CONNECT_V4, ip("172.29.4.2"), proto, p, false), "{proto} {p}");
        }
        // Another machine on a GpuVM network, the LAN, the internet.
        for other in ["192.168.165.7", "172.29.4.3", "192.168.1.1", "8.8.8.8"] {
            assert!(!allows(&rules, A, CONNECT_V4, ip(other), TCP, 47989, false), "{other}");
        }
        assert!(!allows(&rules, A, CONNECT_V6, ip("0.0.0.0"), TCP, 47989, false), "no IPv6");
        assert!(!allows(&rules, A, 2, ip("172.29.4.2"), TCP, 47989, false), "nothing comes in");
        assert!(!allows(&rules, A, 3, ip("0.0.0.0"), TCP, 47989, false));
    }

    #[test]
    fn a_machines_viewer_never_reaches_another_machine() {
        let hosts = [ip("172.29.4.1")];
        let rules = plan(&[one(A, &["172.29.4.2"]), one(B, &["192.168.165.9"])], &hosts);
        assert!(allows(&rules, A, CONNECT_V4, ip("172.29.4.2"), TCP, 47989, false));
        assert!(allows(&rules, B, CONNECT_V4, ip("192.168.165.9"), TCP, 47989, false));
        assert!(!allows(&rules, A, CONNECT_V4, ip("192.168.165.9"), TCP, 47989, false), "A reaches B's machine");
        assert!(!allows(&rules, B, CONNECT_V4, ip("172.29.4.2"), TCP, 47989, false), "B reaches A's machine");
        assert!(rules.iter().all(|r| r.package == A || r.package == B), "a filter for every AppContainer");
    }

    #[test]
    fn the_host_is_never_reachable() {
        let hosts = [ip("172.29.4.1"), ip("192.168.1.20")];
        // Even a permit for the host's own address (never made) loses to the blocks above it.
        let rules = plan(&[one(A, &["172.29.4.2", "172.29.4.1"])], &hosts);
        for h in hosts {
            assert!(!allows(&rules, A, CONNECT_V4, h, TCP, 47989, false), "{h}");
        }
        assert!(!allows(&rules, A, CONNECT_V4, ip("172.29.4.2"), TCP, 47989, true), "anything on the loopback path");
        assert!(!allows(&rules, A, CONNECT_V4, ip("127.0.0.1"), TCP, 47989, true));
        assert!(!allows(&rules, A, CONNECT_V6, ip("0.0.0.0"), TCP, 47989, true));
        assert!(rules.iter().filter(|r| r.permit).all(|r| r.weight < HARD_BLOCK_WEIGHT && r.weight > BLOCK_ALL_WEIGHT));
    }

    #[test]
    fn only_the_block_of_everything_outlives_the_filtering_engine() {
        let rules = plan(&[one(A, &["172.29.4.2"]), one(B, &[])], &[ip("172.29.4.1")]);
        let lasting: Vec<&Rule> = rules.iter().filter(|r| r.persistent).collect();
        assert_eq!(lasting.len(), 2 * LAYERS.len(), "one for each layer of each sandbox");
        assert!(lasting.iter().all(|r| !r.permit && r.conds.is_empty()));
        // What remains then: nothing at all.
        let after: Vec<Rule> = lasting.into_iter().cloned().collect();
        for layer in 0..LAYERS.len() {
            assert!(!allows(&after, A, layer, ip("172.29.4.2"), TCP, 47989, false));
            assert!(!allows(&after, B, layer, ip("172.29.4.2"), TCP, 47989, false));
        }
    }

    #[test]
    fn each_sandbox_keeps_only_its_own_machine() {
        let hosts = [ip("192.168.165.1"), ip("172.29.4.1")];
        let found = |list: &[(&str, Option<&str>)]| -> Vec<(String, Option<Ipv4Addr>)> { list.iter().map(|(s, i)| (s.to_string(), i.map(ip))).collect() };
        // A sandbox seen for the first time reaches its machine.
        assert_eq!(permitted(&[], A, ip("172.29.4.2"), &NETS, &hosts, None, None), vec![one(A, &["172.29.4.2"])]);
        // Pointed again, it reaches only its machine's address now; the others keep theirs (one whose network is gone
        // doesn't), and a sandbox left with no machine keeps its blocks.
        let existing = found(&[(A, Some("192.168.165.20")), (A, None), (B, Some("192.168.165.30")), (B, Some("10.229.0.2")), (C, None)]);
        assert_eq!(permitted(&existing, A, ip("172.29.4.2"), &NETS, &hosts, None, None),
            vec![one(B, &["192.168.165.30"]), one(C, &[]), one(A, &["172.29.4.2"])]);
        // An address that is now this machine's is taken away from the sandbox that had it.
        assert_eq!(permitted(&found(&[(B, Some("172.29.4.2"))]), A, ip("172.29.4.2"), &NETS, &hosts, None, None), vec![one(B, &[]), one(A, &["172.29.4.2"])]);
        // Deleted machines' sandboxes (once every machine is known) and the shared one of earlier versions go.
        let live = [A.to_string(), B.to_string()];
        let legacy = "S-1-15-2-9-9-9-9-9-9-9";
        let existing = found(&[(B, Some("192.168.165.30")), (C, Some("192.168.165.40")), (legacy, Some("192.168.165.50"))]);
        assert_eq!(permitted(&existing, A, ip("172.29.4.2"), &NETS, &hosts, Some(&live), Some(legacy)), vec![one(B, &["192.168.165.30"]), one(A, &["172.29.4.2"])]);
        for bad in ["172.29.4.1", "172.29.4.0", "172.29.4.255", "192.168.1.5", "127.0.0.1"] {
            assert_eq!(permitted(&[], A, ip(bad), &NETS, &hosts, None, None), vec![one(A, &[])], "{bad}");
        }
    }

    #[test]
    fn the_isolation_filters_outrank_the_viewers() {
        const { assert!(SUBLAYER_WEIGHT < 0xFFFF && SUBLAYER_WEIGHT > 0xF000) };
    }

    // Needs an elevated shell: `cargo test -- --ignored viewer_filters`. Adds a test sandbox's filters, reads them back
    // and removes them. Like any ensure, it drops the filters of the AppContainer earlier versions shared.
    #[test]
    #[ignore]
    fn viewer_filters_are_made_read_back_and_forgotten() {
        let sandbox = crate::lowbox::sandbox_name("gpuvm-viewer-net-test").unwrap();
        let sid = crate::lowbox::package_sid(&sandbox).unwrap();
        let ours = || { let e = Engine::open().unwrap(); own_filters(&e, &SUBLAYER).unwrap().into_iter().filter(|f| f.package.as_deref() == Some(sid.as_str())).collect::<Vec<_>>() };
        ensure(&sandbox, "10.250.85.2", None).unwrap();
        ensure(&sandbox, "10.250.85.2", None).unwrap();
        let mine = ours();
        assert!(mine.len() >= plan(&[(sid.clone(), Vec::new())], &host_addresses()).len(), "{}", mine.len());
        forget(&sandbox).unwrap();
        assert!(ours().is_empty());
    }
}

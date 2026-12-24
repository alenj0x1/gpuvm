//! The host's lock on GpuVM's networks (net.rs), with Windows Filtering Platform filters on the host's interface
//! there. On an isolated machine's network the host accepts no connection that arrives from it, forwards nothing
//! that comes from it, and opens connections to it only on Sunshine's ports (so a UNC or WebDAV path never sends the
//! user's credentials to the guest). On the shared "GpuVM" network the host also accepts only the guests' DHCP and DNS
//! (ICS forwards their traffic to the LAN and the internet below these layers). The filters match the interface, not
//! an address, so a guest cannot step around them by changing its own address. They are persistent. ICS translates
//! a shared guest's connections to the host's other addresses before these layers see them; `refresh_hairpin` refuses
//! those by address.

use std::marker::PhantomData;

use windows_sys::core::GUID;
use windows_sys::Win32::NetworkManagement::IpHelper::{ConvertInterfaceAliasToLuid, ConvertInterfaceLuidToIndex};
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;

use super::engine::{guid_u128, Engine};
use super::tables;
use crate::win::{code_of, create_file_for, failed, wide, zeroed, Handle, SecurityDescriptor};

/// GpuVM's sublayer: the highest weight a sublayer can have, and hard blocks (the action right cleared), so a permit
/// another provider adds (a VPN client, for example) does not override them; the viewer's sublayer (viewer_net.rs)
/// sits just below, so its hard permits never override these blocks. Other GpuVM filter modules may add
/// their filters here with keys outside `key`'s pattern; `sweep` leaves those alone.
pub const SUBLAYER: GUID = GUID::from_u128(0x6e1a3c5f_1d2b_4f0e_9a65_0657b0c0f001);
/// The sublayer of earlier versions (weight 0x8000): `sweep` moves its interfaces to `SUBLAYER` and removes it.
const LEGACY_SUBLAYER: GUID = GUID::from_u128(0x6e1a3c5f_1d2b_4f0e_9a65_0657b0c0f000);
const SUBLAYER_WEIGHT: u16 = 0xFFFF;
/// Weights inside GpuVM's sublayer: the permitted exceptions above the blocks.
const PERMIT_WEIGHT: u8 = 15;
const BLOCK_WEIGHT: u8 = 14;
/// Keys cleared on an interface before its filters are put again: more than any rule set uses.
const MAX_RULES: u16 = 16;

/// One process at a time makes, filters or removes isolated networks (each `gpuvm-host hcs start` is its own
/// process): two starts could otherwise pick the same subnet, or the startup sweep remove a new network's filters.
/// It is a file of GpuVM's protected folder, open by one process at a time: a mutex's name can be taken first by any
/// program of this PC, which then keeps every isolated machine from starting. Windows closes it when its process ends.
/// The thread that holds it can take it again.
pub struct HostLock(PhantomData<*const ()>);

/// SYSTEM and Administrators only.
const LOCK_SDDL: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";

thread_local! {
    /// How many `HostLock`s this thread has, and the open file while there is any.
    static HELD: std::cell::RefCell<(usize, Option<Handle>)> = const { std::cell::RefCell::new((0, None)) };
}

impl HostLock {
    pub fn take() -> Result<HostLock, String> {
        HostLock::take_at(&crate::core::paths::data_root().join("isolated-networks.lock"), LOCK_SDDL, std::time::Duration::from_secs(120))
    }

    fn take_at(file: &std::path::Path, sddl: &str, wait: std::time::Duration) -> Result<HostLock, String> {
        HELD.with_borrow_mut(|(count, held)| {
            if held.is_none() {
                *held = Some(open_lock(file, sddl, wait)?);
            }
            *count += 1;
            Ok(HostLock(PhantomData))
        })
    }
}

impl Drop for HostLock {
    fn drop(&mut self) {
        HELD.with_borrow_mut(|(count, held)| {
            *count -= 1;
            if *count == 0 {
                *held = None;
            }
        });
    }
}

fn open_lock(file: &std::path::Path, sddl: &str, wait: std::time::Duration) -> Result<Handle, String> {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, GENERIC_WRITE};
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_DELETE_ON_CLOSE, OPEN_ALWAYS};
    let what = "couldn't create the isolated networks' lock";
    let sd = SecurityDescriptor::from_sddl(sddl).map_err(|e| failed(what, &e))?;
    let deadline = std::time::Instant::now() + wait;
    loop {
        match create_file_for(&sd, file, GENERIC_WRITE | DELETE, 0, OPEN_ALWAYS, FILE_FLAG_DELETE_ON_CLOSE) {
            Ok(h) => return Ok(h),
            // Another process has it, or just let go of it and Windows is still deleting it.
            Err(e) if matches!(code_of(&e), ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED) => {
                if std::time::Instant::now() >= deadline {
                    return Err("another start kept the isolated networks busy for two minutes".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => return Err(failed(what, &e)),
        }
    }
}

/// The host adapter named `alias` ("vEthernet (GpuVM-<machine>)"): its LUID and index.
pub fn interface_by_alias(alias: &str) -> Result<(u64, u32), String> {
    use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;
    let a = wide(alias);
    let mut luid = NET_LUID_LH { Value: 0 };
    // SAFETY: a NUL-terminated name and a LUID of ours to fill.
    if unsafe { ConvertInterfaceAliasToLuid(a.as_ptr(), &mut luid) } != 0 {
        return Err(format!("no host adapter {alias}"));
    }
    let mut index = 0u32;
    // SAFETY: a LUID and a number, both of ours.
    if unsafe { ConvertInterfaceLuidToIndex(&luid, &mut index) } != 0 {
        return Err(format!("no index for host adapter {alias}"));
    }
    // SAFETY: both members of the union are the same 64 bits.
    Ok((unsafe { luid.Value }, index))
}

/// The LUIDs of every host interface holding the IPv4 address `ip`.
pub fn interfaces_with(ip: &str) -> Vec<u64> {
    let Ok(want) = ip.parse::<std::net::Ipv4Addr>() else { return Vec::new() };
    tables::addresses().unwrap_or_default().into_iter().filter(|a| a.ip == want).map(|a| a.luid).collect()
}

/// The host interface whose IPv4 address is `host_ip`: its LUID and index.
pub fn interface_of(host_ip: &str) -> Result<(u64, u32), String> {
    let want: std::net::Ipv4Addr = host_ip.parse().map_err(|_| format!("not an IPv4 address: {host_ip}"))?;
    match tables::addresses() {
        Ok(all) => all.into_iter().find(|a| a.ip == want).map(|a| (a.luid, a.index)).ok_or_else(|| format!("no host interface has {host_ip}")),
        Err(rc) => Err(format!("GetUnicastIpAddressTable failed ({rc})")),
    }
}


/// Sunshine's ports in the guest (its defaults), the only ones the host may open there; then the second screen's
/// Sunshine, 100 above (`SECOND_SCREEN_PORT`), without its web page.
pub const SUNSHINE_TCP: [u16; 7] = [47984, 47989, 47990, 48010, 48084, 48089, 48110];
pub const SUNSHINE_UDP: [u16; 10] = [47998, 47999, 48000, 48002, 48010, 48098, 48099, 48100, 48102, 48110];
/// The second screen's Sunshine base port (its `port` setting).
pub const SECOND_SCREEN_PORT: u16 = 48089;
const TCP: u8 = 6;
const UDP: u8 = 17;
const DHCP_SERVER: u16 = 67;
const DNS: u16 = 53;

/// The host's adapter on the shared "GpuVM" network.
pub const SHARED_ADAPTER: &str = "vEthernet (GpuVM)";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// An isolated machine's own network: nothing in, nothing forwarded, out only to Sunshine.
    Isolated,
    /// The shared ICS network: in only DHCP and DNS on the gateway, out only to Sunshine and those replies.
    Shared,
}

/// Whether `alias` names one of GpuVM's host adapters: the shared network's, or an isolated machine's
/// (a slot "vEthernet (GpuVM.slot<n>)", or an earlier version's "vEthernet (GpuVM-<machine>)" / "vEthernet (GpuVM.<hash>)").
pub fn is_gpuvm_adapter(alias: &str) -> bool {
    alias.eq_ignore_ascii_case(SHARED_ADAPTER) || ((alias.starts_with("vEthernet (GpuVM-") || alias.starts_with("vEthernet (GpuVM.")) && alias.ends_with(')'))
}

impl Kind {
    /// The rules of a GpuVM adapter; any other adapter gets none.
    pub fn of_adapter(alias: &str) -> Option<Kind> {
        if alias.eq_ignore_ascii_case(SHARED_ADAPTER) {
            Some(Kind::Shared)
        } else if is_gpuvm_adapter(alias) {
            Some(Kind::Isolated)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Layer {
    /// Forwarded by the host, matched on the interface it came in on.
    ForwardV4,
    ForwardV6,
    /// Forwarded by the host, matched on the interface it leaves by.
    ForwardIntoV4,
    ForwardIntoV6,
    AcceptV4,
    AcceptV6,
    ConnectV4,
    ConnectV6,
}

impl Layer {
    fn guid(self) -> GUID {
        match self {
            Layer::ForwardV4 | Layer::ForwardIntoV4 => FWPM_LAYER_IPFORWARD_V4,
            Layer::ForwardV6 | Layer::ForwardIntoV6 => FWPM_LAYER_IPFORWARD_V6,
            Layer::AcceptV4 => FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4,
            Layer::AcceptV6 => FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6,
            Layer::ConnectV4 => FWPM_LAYER_ALE_AUTH_CONNECT_V4,
            Layer::ConnectV6 => FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        }
    }
}

/// Conditions of one kind are alternatives (WFP ORs conditions on the same field); different kinds must all hold.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Match {
    Proto(u8),
    LocalPort(u16),
    RemotePort(u16),
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Rule {
    layer: Layer,
    permit: bool,
    matches: Vec<Match>,
}

fn permit(layer: Layer, matches: Vec<Match>) -> Rule {
    Rule { layer, permit: true, matches }
}

fn block(layer: Layer) -> Rule {
    Rule { layer, permit: false, matches: Vec::new() }
}

/// The filters of an interface, in key order (a rule's place is its key, so the order only ever grows at the end of
/// each kind's own list).
fn rules(kind: Kind) -> Vec<Rule> {
    let to_sunshine = |proto: u8, ports: &[u16]| permit(Layer::ConnectV4, std::iter::once(Match::Proto(proto)).chain(ports.iter().map(|p| Match::RemotePort(*p))).collect());
    let mut r = vec![to_sunshine(TCP, &SUNSHINE_TCP), to_sunshine(UDP, &SUNSHINE_UDP)];
    match kind {
        Kind::Isolated => r.extend([block(Layer::ForwardV4), block(Layer::ForwardV6)]),
        Kind::Shared => r.extend([
            permit(Layer::AcceptV4, vec![Match::Proto(UDP), Match::LocalPort(DHCP_SERVER), Match::LocalPort(DNS)]),
            permit(Layer::AcceptV4, vec![Match::Proto(TCP), Match::LocalPort(DNS)]),
            // DHCP offers go to the broadcast address or the new lease, a peer the host hasn't heard from yet.
            permit(Layer::ConnectV4, vec![Match::Proto(UDP), Match::LocalPort(DHCP_SERVER), Match::LocalPort(DNS)]),
        ]),
    }
    r.extend([block(Layer::AcceptV4), block(Layer::AcceptV6), block(Layer::ConnectV4), block(Layer::ConnectV6)]);
    // Nothing the host forwards goes into an isolated network either, whichever interface it came from (the shared
    // network's guests route through the host; another isolated network). Last, so earlier rules keep their keys.
    if kind == Kind::Isolated {
        r.extend([block(Layer::ForwardIntoV4), block(Layer::ForwardIntoV6)]);
    }
    r
}

fn matches(rule: &Rule, proto: u8, local: u16, remote: u16) -> bool {
    let group = |pick: fn(&Match) -> Option<u16>, value: u16| {
        let wanted: Vec<u16> = rule.matches.iter().filter_map(pick).collect();
        wanted.is_empty() || wanted.contains(&value)
    };
    group(|m| if let Match::Proto(p) = m { Some(*p as u16) } else { None }, proto as u16)
        && group(|m| if let Match::LocalPort(p) = m { Some(*p) } else { None }, local)
        && group(|m| if let Match::RemotePort(p) = m { Some(*p) } else { None }, remote)
}

/// What GpuVM's sublayer decides for a flow on the interface, as WFP arbitrates it (the permits weigh more than the
/// blocks); true when nothing in it matches.
#[cfg(test)]
fn allows(kind: Kind, layer: Layer, proto: u8, local: u16, remote: u16) -> bool {
    let all = rules(kind);
    let on: Vec<&Rule> = all.iter().filter(|r| r.layer == layer && matches(r, proto, local, remote)).collect();
    on.iter().any(|r| r.permit) || on.is_empty()
}

/// Runs `f` in one transaction: every change it makes lands, or none.
fn transaction(e: &Engine, f: impl FnOnce(&Engine) -> Result<(), String>) -> Result<(), String> {
    let Ok(t) = e.transaction() else {
        return Err("start a filtering transaction failed".into());
    };
    f(e)?;
    match t.commit() {
        Ok(()) => Ok(()),
        Err(rc) => Err(format!("commit the network filters failed (0x{rc:08x})")),
    }
}

const KEY_BASE: u128 = 0x6e1a3c5f_0000_5000_8000_000000000000;
/// Earlier versions' keys held only the LUID's low 48 bits (not its interface type), so two interfaces could share them.
const LEGACY_KEY_BASE: u128 = 0x6e1a3c5f_0000_4000_8000_000000000000;
const LOW48: u128 = 0xFFFF_FFFF_FFFF;
const N_BITS: u128 = 0xFFF << 64;

/// Filter keys come from the interface's whole LUID and the filter's place in the list, so removing them needs
/// nothing stored: the LUID's interface type (bits 48-63) goes in the key's second field, the rest in its last.
fn key(luid: u64, n: u16) -> u128 {
    KEY_BASE | (((luid >> 48) as u128) << 80) | ((n as u128) << 64) | (luid as u128 & LOW48)
}

fn legacy_key(luid: u64, n: u16) -> u128 {
    LEGACY_KEY_BASE | ((n as u128) << 64) | (luid as u128 & LOW48)
}

/// Whether `k` is one of `key`'s.
fn is_ours(k: u128) -> bool {
    k & !(0xFFFFu128 << 80) & !N_BITS & !LOW48 == KEY_BASE
}

fn is_legacy(k: u128) -> bool {
    k & !N_BITS & !LOW48 == LEGACY_KEY_BASE
}

/// The interface a key of `key`'s belongs to.
fn luid_of(k: u128) -> u64 {
    ((((k >> 80) & 0xFFFF) as u64) << 48) | (k & LOW48) as u64
}

/// Puts `kind`'s filters on the host interface `luid`/`index`, in one transaction. Filters already there for the
/// same LUID are replaced: the forward layers match the interface index, which can change.
pub fn filter_interface(luid: u64, index: u32, kind: Kind) -> Result<(), String> {
    let e = Engine::open()?;
    transaction(&e, |e| {
        add_sublayer(e)?;
        put(e, luid, index, kind)
    })
}

/// Whether the interface already has every filter of `kind` in GpuVM's sublayer.
pub fn has_filters(luid: u64, kind: Kind) -> bool {
    let Ok(e) = Engine::open() else { return false };
    let last = rules(kind).len() as u16 - 1;
    e.sublayer_of(&GUID::from_u128(key(luid, last))).is_some_and(|s| guid_u128(&s) == guid_u128(&SUBLAYER))
}

fn add_sublayer(e: &Engine) -> Result<(), String> {
    match e.add_sublayer(SUBLAYER, "GpuVM networks", SUBLAYER_WEIGHT) {
        Ok(()) => Ok(()),
        Err(rc) => Err(format!("add GpuVM's filter sublayer failed (0x{rc:08x})")),
    }
}

fn clear(e: &Engine, luid: u64) -> Result<(), String> {
    for n in 0..MAX_RULES {
        for k in [key(luid, n), legacy_key(luid, n)] {
            if let Err(rc) = e.delete_filter(&GUID::from_u128(k)) {
                return Err(format!("remove a network filter failed (0x{rc:08x})"));
            }
        }
    }
    Ok(())
}

fn put(e: &Engine, luid: u64, index: u32, kind: Kind) -> Result<(), String> {
    clear(e, luid)?;
    let name = wide(match kind {
        Kind::Isolated => "GpuVM isolated network",
        Kind::Shared => "GpuVM shared network",
    });
    for (n, rule) in rules(kind).iter().enumerate() {
        let mut luid_value = luid;
        let mut conds: Vec<FWPM_FILTER_CONDITION0> = Vec::with_capacity(rule.matches.len() + 1);
        let mut c: FWPM_FILTER_CONDITION0 = zeroed();
        c.matchType = FWP_MATCH_EQUAL;
        match rule.layer {
            // IP forward layers: the interface the packet came in on.
            Layer::ForwardV4 | Layer::ForwardV6 => {
                c.fieldKey = FWPM_CONDITION_SOURCE_INTERFACE_INDEX;
                c.conditionValue.r#type = FWP_UINT32;
                c.conditionValue.Anonymous.uint32 = index;
            }
            Layer::ForwardIntoV4 | Layer::ForwardIntoV6 => {
                c.fieldKey = FWPM_CONDITION_DESTINATION_INTERFACE_INDEX;
                c.conditionValue.r#type = FWP_UINT32;
                c.conditionValue.Anonymous.uint32 = index;
            }
            Layer::AcceptV4 | Layer::AcceptV6 => {
                c.fieldKey = FWPM_CONDITION_IP_ARRIVAL_INTERFACE;
                c.conditionValue.r#type = FWP_UINT64;
                c.conditionValue.Anonymous.uint64 = &mut luid_value;
            }
            Layer::ConnectV4 | Layer::ConnectV6 => {
                c.fieldKey = FWPM_CONDITION_IP_LOCAL_INTERFACE;
                c.conditionValue.r#type = FWP_UINT64;
                c.conditionValue.Anonymous.uint64 = &mut luid_value;
            }
        }
        conds.push(c);
        for m in &rule.matches {
            let mut c: FWPM_FILTER_CONDITION0 = zeroed();
            c.matchType = FWP_MATCH_EQUAL;
            match *m {
                Match::Proto(p) => {
                    c.fieldKey = FWPM_CONDITION_IP_PROTOCOL;
                    c.conditionValue.r#type = FWP_UINT8;
                    c.conditionValue.Anonymous.uint8 = p;
                }
                Match::LocalPort(p) | Match::RemotePort(p) => {
                    c.fieldKey = if matches!(m, Match::LocalPort(_)) { FWPM_CONDITION_IP_LOCAL_PORT } else { FWPM_CONDITION_IP_REMOTE_PORT };
                    c.conditionValue.r#type = FWP_UINT16;
                    c.conditionValue.Anonymous.uint16 = p;
                }
            }
            conds.push(c);
        }
        let mut f: FWPM_FILTER0 = zeroed();
        f.filterKey = GUID::from_u128(key(luid, n as u16));
        f.displayData.name = name.as_ptr() as *mut u16;
        f.layerKey = rule.layer.guid();
        f.subLayerKey = SUBLAYER;
        f.weight.r#type = FWP_UINT8;
        f.numFilterConditions = conds.len() as u32;
        f.filterCondition = conds.as_mut_ptr();
        if rule.permit {
            f.flags = FWPM_FILTER_FLAG_PERSISTENT;
            f.weight.Anonymous.uint8 = PERMIT_WEIGHT;
            f.action.r#type = FWP_ACTION_PERMIT;
        } else {
            f.flags = FWPM_FILTER_FLAG_PERSISTENT | FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT;
            f.weight.Anonymous.uint8 = BLOCK_WEIGHT;
            f.action.r#type = FWP_ACTION_BLOCK;
        }
        // SAFETY: its name, its conditions and what they point at are all alive here.
        if let Err(rc) = unsafe { e.add_filter(&f) } {
            return Err(format!("add a network filter failed (0x{rc:08x})"));
        }
    }
    Ok(())
}

/// A guest on the shared network that connects to one of the host's other addresses (its LAN address, say) never
/// arrives on the shared adapter: ICS translates it first and it reaches the host from the host's own address, on the
/// LAN adapter, past the shared adapter's filters (lab 085). The host's own connections to itself are loopback, so a
/// connection from one of its own addresses that isn't loopback can only be such a guest: refused while the shared
/// network has its filters, with the host's addresses of the moment.
const HAIRPIN_KEY: GUID = GUID::from_u128(0x6e1a3c5f_1d2b_4f0e_9a65_0657b0c0f002);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HairpinCond {
    RemoteAddress(u32),
    NotLoopback,
}

/// The block's conditions: any of the host's own non-loopback addresses, and not loopback. None without an address.
fn hairpin_conditions(addresses: &[u32]) -> Option<Vec<HairpinCond>> {
    (!addresses.is_empty()).then(|| addresses.iter().map(|a| HairpinCond::RemoteAddress(*a)).chain([HairpinCond::NotLoopback]).collect())
}

/// Whether the block refuses a connection accepted by the host (conditions on one field are alternatives, different
/// fields must all hold).
#[cfg(test)]
fn hairpin_blocks(conds: &[HairpinCond], remote: u32, loopback: bool) -> bool {
    conds.iter().any(|c| *c == HairpinCond::RemoteAddress(remote)) && (!conds.contains(&HairpinCond::NotLoopback) || !loopback)
}

/// Every IPv4 address of the host but loopback's.
fn host_addresses() -> Result<Vec<u32>, String> {
    let all = match tables::addresses() {
        Ok(all) => all,
        Err(rc) => return Err(format!("the host's addresses couldn't be read ({rc})")),
    };
    let mut v: Vec<u32> = all.into_iter().filter(|a| !a.ip.is_loopback()).map(|a| a.ip.into()).collect();
    v.sort_unstable();
    v.dedup();
    Ok(v)
}

#[derive(Debug, PartialEq)]
enum HairpinPlan {
    Put(Vec<HairpinCond>),
    Remove,
    /// The addresses couldn't be read (or there are none): the filter in place stays as it is.
    Keep,
}

fn hairpin_plan(shared: bool, addresses: &Result<Vec<u32>, String>) -> HairpinPlan {
    match (shared, addresses) {
        (false, _) => HairpinPlan::Remove,
        (true, Ok(a)) => hairpin_conditions(a).map_or(HairpinPlan::Keep, HairpinPlan::Put),
        (true, Err(_)) => HairpinPlan::Keep,
    }
}

fn remove_hairpin(e: &Engine, key: &GUID) -> Result<(), String> {
    if let Err(rc) = e.delete_filter(key) {
        return Err(format!("remove the shared network's address filter failed (0x{rc:08x})"));
    }
    Ok(())
}

fn put_hairpin(e: &Engine, key: &GUID, conditions: &[HairpinCond]) -> Result<(), String> {
    let name = wide("GpuVM shared network (host addresses)");
    let mut conds: Vec<FWPM_FILTER_CONDITION0> = conditions
        .iter()
        .map(|cond| {
            let mut c: FWPM_FILTER_CONDITION0 = zeroed();
            c.conditionValue.r#type = FWP_UINT32;
            match *cond {
                HairpinCond::RemoteAddress(a) => {
                    c.fieldKey = FWPM_CONDITION_IP_REMOTE_ADDRESS;
                    c.matchType = FWP_MATCH_EQUAL;
                    c.conditionValue.Anonymous.uint32 = a;
                }
                HairpinCond::NotLoopback => {
                    c.fieldKey = FWPM_CONDITION_FLAGS;
                    c.matchType = FWP_MATCH_FLAGS_NONE_SET;
                    c.conditionValue.Anonymous.uint32 = FWP_CONDITION_FLAG_IS_LOOPBACK;
                }
            }
            c
        })
        .collect();
    let mut f: FWPM_FILTER0 = zeroed();
    f.filterKey = *key;
    f.displayData.name = name.as_ptr() as *mut u16;
    f.layerKey = FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4;
    f.subLayerKey = SUBLAYER;
    // Not persistent: the addresses are only right until the next boot, when the service puts them again.
    f.flags = FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT;
    f.weight.r#type = FWP_UINT8;
    f.weight.Anonymous.uint8 = BLOCK_WEIGHT;
    f.action.r#type = FWP_ACTION_BLOCK;
    f.numFilterConditions = conds.len() as u32;
    f.filterCondition = conds.as_mut_ptr();
    // SAFETY: its name and its conditions, which point at nothing, are alive here.
    if let Err(rc) = unsafe { e.add_filter(&f) } {
        return Err(format!("add the shared network's address filter failed (0x{rc:08x})"));
    }
    Ok(())
}

/// Puts the host-address filter with the host's current addresses while the shared adapter has its filters, and
/// removes it otherwise. The caller holds `HostLock`.
pub fn refresh_hairpin() -> Result<(), String> {
    let shared = interface_by_alias(SHARED_ADAPTER).ok().filter(|(luid, _)| has_filters(*luid, Kind::Shared)).is_some();
    let addresses = if shared { host_addresses() } else { Ok(Vec::new()) };
    let conditions = match hairpin_plan(shared, &addresses) {
        HairpinPlan::Keep => return addresses.map(|_| ()).map_err(|e| format!("{e}; the filter in place stays")),
        HairpinPlan::Remove => None,
        HairpinPlan::Put(c) => Some(c),
    };
    let e = Engine::open()?;
    transaction(&e, |e| {
        add_sublayer(e)?;
        remove_hairpin(e, &HAIRPIN_KEY)?;
        match &conditions {
            Some(c) => put_hairpin(e, &HAIRPIN_KEY, c),
            None => Ok(()),
        }
    })
}

/// For as long as the service runs: the host-address filter follows the host's addresses (a new DHCP lease, a VPN, an
/// adapter plugged in), and the isolated networks' slots are checked (`net::tidy_slots`), at once, on every address
/// or route change and every minute.
pub fn follow_host_addresses() {
    use std::sync::mpsc;
    use std::sync::OnceLock;
    static CHANGED: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();
    let (tx, rx) = mpsc::sync_channel::<()>(1);
    if CHANGED.set(tx).is_err() {
        return;
    }
    let Some(wake) = CHANGED.get() else { return };
    for (what, followed) in [("addresses", tables::follow_addresses(wake)), ("routes", tables::follow_routes(wake))] {
        if let Err(rc) = followed {
            crate::server::log(&format!("network: couldn't follow the host's {what} ({rc}); they are checked every minute"));
        }
    }
    std::thread::spawn(move || {
        let mut last: Option<Vec<u32>> = None;
        let mut said = None;
        super::net::tidy_slots();
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(60)) {
                // Changes come in bursts (an address goes, another comes): settle first.
                Ok(()) => {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    while rx.try_recv().is_ok() {}
                }
                // The addresses are read again also without a change: Windows may not tell of it, and a filter that
                // couldn't be put is tried again.
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            super::net::tidy_slots();
            let now = host_addresses().ok();
            if now.is_some() && now == last {
                continue;
            }
            match HostLock::take().and_then(|_lock| refresh_hairpin()) {
                Ok(()) => (last, said) = (now, None),
                Err(e) => {
                    last = None;
                    if said.as_ref() != Some(&e) {
                        crate::server::log(&format!("network: the shared network's address filter: {e}"));
                    }
                    said = Some(e);
                }
            }
        }
    });
}

/// Removes the filters of the host interface `luid`.
pub fn release_interface(luid: u64) -> Result<(), String> {
    let e = Engine::open()?;
    transaction(&e, |e| clear(e, luid))
}

/// Run when the service starts: removes GpuVM's filters whose interface is no longer a GpuVM adapter (a network that
/// vanished with a crash or a reboot), so an index Windows hands to another adapter later is never matched, and puts
/// the current rules on every GpuVM adapter that has GpuVM's filters (an update's new rules, the earlier sublayer's
/// and the earlier key format's interfaces moved over). The stale filters go first, on their own: an interface whose
/// rules can't be put back doesn't keep them. Returns how many stale filters went.
pub fn sweep() -> Result<usize, String> {
    let _lock = HostLock::take()?;
    let filters = gpuvm_filters()?;
    let present = interfaces()?;
    let (stale, live) = split_stale(&filters, &present);
    let e = Engine::open()?;
    let mut failed = Vec::new();
    // Each on its own: one that can't be removed doesn't keep the others.
    for k in &stale {
        if let Err(rc) = e.delete_filter(k) {
            failed.push(format!("a stale filter stays (0x{rc:08x})"));
        }
    }
    for (luid, index, alias, kind) in &live {
        if let Err(err) = transaction(&e, |e| {
            add_sublayer(e)?;
            put(e, *luid, *index, *kind)
        }) {
            failed.push(format!("{alias}: {err}"));
        }
    }
    if let Err(err) = refresh_hairpin() {
        failed.push(err);
    }
    // Only empty: anything another module left there keeps it.
    let _ = e.delete_sublayer(&LEGACY_SUBLAYER);
    if failed.is_empty() { Ok(stale.len()) } else { Err(failed.join("; ")) }
}

/// A present GpuVM adapter: LUID, index, alias and its rules.
type LiveAdapter = (u64, u32, String, Kind);

/// Splits GpuVM's filters into those to remove, and the present GpuVM adapters to put the current rules on. A filter
/// is live only when its interface's whole LUID is present and that interface is a GpuVM adapter. An earlier key
/// (the LUID's low 48 bits) can't name its interface for sure: it goes with the GpuVM adapters it could belong to,
/// whose new rules replace it (`put` clears both formats), and is stale when there are none. The filters are listed
/// before the interfaces: a filter always comes after its interface, so one made in between is never taken for stale.
fn split_stale(filters: &[GUID], present: &[(u64, u32, String)]) -> (Vec<GUID>, Vec<LiveAdapter>) {
    let mut stale = Vec::new();
    let mut live: Vec<LiveAdapter> = Vec::new();
    let gpuvm = || present.iter().filter_map(|(luid, index, alias)| Kind::of_adapter(alias).map(|kind| (*luid, *index, alias.clone(), kind)));
    for k in filters {
        let k128 = guid_u128(k);
        let owners: Vec<_> = if is_legacy(k128) {
            gpuvm().filter(|i| i.0 as u128 & LOW48 == k128 & LOW48).collect()
        } else {
            gpuvm().filter(|i| i.0 == luid_of(k128)).collect()
        };
        if owners.is_empty() {
            stale.push(*k);
        }
        for o in owners {
            if !live.iter().any(|l| l.0 == o.0) {
                live.push(o);
            }
        }
    }
    (stale, live)
}

/// Every host interface: LUID, index and alias.
fn interfaces() -> Result<Vec<(u64, u32, String)>, String> {
    match tables::interfaces() {
        Ok(all) => Ok(all.into_iter().map(|i| (i.luid, i.index, i.alias)).collect()),
        Err(_) => Err("GetIfTable2 failed".into()),
    }
}

/// The keys of GpuVM's per-interface filters, in this sublayer or the earlier one.
fn gpuvm_filters() -> Result<Vec<GUID>, String> {
    let e = Engine::open()?;
    let ours = [guid_u128(&SUBLAYER), guid_u128(&LEGACY_SUBLAYER)];
    let mut keys = Vec::new();
    let listed = e.each_filter(None, |f| {
        let k = guid_u128(&f.filterKey);
        if ours.contains(&guid_u128(&f.subLayerKey)) && (is_ours(k) || is_legacy(k)) {
            keys.push(f.filterKey);
        }
    });
    if listed.is_err() {
        return Err("list filters failed".into());
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_differ_per_interface_and_filter() {
        assert_ne!(key(1, 0), key(1, 1));
        assert_ne!(key(1, 0), key(2, 0));
        assert_eq!(guid_u128(&GUID::from_u128(key(7, 2))), key(7, 2));
        assert!(is_ours(key(0x0006_0000_1234_5678, MAX_RULES - 1)));
        assert!(!is_ours(guid_u128(&SUBLAYER)) && !is_ours(0x6e1a3c5f_0000_5000_9000_000000000001));
        assert!(is_legacy(legacy_key(0x0006_0000_1234_5678, 3)) && !is_ours(legacy_key(0x0006_0000_1234_5678, 3)));
        assert!(!is_legacy(key(0x0006_0000_1234_5678, 3)) && !is_legacy(guid_u128(&SUBLAYER)));
        // The sweep leaves the host-address filter alone: refresh_hairpin owns it.
        assert!(!is_ours(guid_u128(&HAIRPIN_KEY)) && !is_legacy(guid_u128(&HAIRPIN_KEY)));
    }

    #[test]
    fn keys_hold_the_whole_luid() {
        // The same NetLuidIndex under two interface types: Ethernet (6) and Wi-Fi (71).
        let ethernet = 0x0006_0000_0500_0000u64;
        let wifi = 0x0047_0000_0500_0000u64;
        assert_ne!(key(ethernet, 0), key(wifi, 0));
        for luid in [ethernet, wifi, u64::MAX, 0] {
            for n in [0, MAX_RULES - 1] {
                assert_eq!(luid_of(key(luid, n)), luid, "{luid:x}");
                assert!(is_ours(key(luid, n)));
            }
        }
        for kind in [Kind::Isolated, Kind::Shared] {
            assert!(rules(kind).len() as u16 <= MAX_RULES);
        }
    }

    #[test]
    fn the_host_opens_only_sunshine_on_a_machine_network() {
        for kind in [Kind::Isolated, Kind::Shared] {
            for p in SUNSHINE_TCP {
                assert!(allows(kind, Layer::ConnectV4, TCP, 50000, p), "{kind:?} tcp {p}");
            }
            for p in SUNSHINE_UDP {
                assert!(allows(kind, Layer::ConnectV4, UDP, 50000, p), "{kind:?} udp {p}");
            }
            // SMB, NetBIOS, WebDAV, WinRM, RDP, RPC, LLMNR, mDNS, NBNS.
            for p in [445, 139, 80, 443, 5985, 5986, 3389, 135] {
                assert!(!allows(kind, Layer::ConnectV4, TCP, 50000, p), "{kind:?} tcp {p}");
            }
            for p in [5355, 5353, 137, 138, 47989, 47984, 48090] {
                assert!(!allows(kind, Layer::ConnectV4, UDP, 50000, p), "{kind:?} udp {p}");
            }
            assert!(!allows(kind, Layer::ConnectV4, 1, 0, 0), "ICMP");
            assert!(!allows(kind, Layer::ConnectV6, TCP, 50000, 47989), "no IPv6 at all");
            assert!(!allows(kind, Layer::AcceptV6, UDP, 5355, 50000));
        }
    }

    #[test]
    fn an_isolated_network_reaches_nothing_on_the_host() {
        for (proto, port) in [(TCP, 445), (TCP, 135), (UDP, 67), (UDP, 53), (TCP, 53), (UDP, 5355), (UDP, 137)] {
            assert!(!allows(Kind::Isolated, Layer::AcceptV4, proto, port, 50000), "{proto} {port}");
        }
        assert!(!allows(Kind::Isolated, Layer::ForwardV4, TCP, 0, 443));
        for proto in [TCP, UDP] {
            assert!(!allows(Kind::Isolated, Layer::ForwardIntoV4, proto, 0, 5000), "nothing forwarded into it");
            assert!(!allows(Kind::Isolated, Layer::ForwardIntoV6, proto, 0, 5000));
        }
        let r = rules(Kind::Isolated);
        assert_eq!(&r[r.len() - 2..].iter().map(|x| x.layer).collect::<Vec<_>>()[..], [Layer::ForwardIntoV4, Layer::ForwardIntoV6], "added last: the other rules keep their keys");
        assert!(!allows(Kind::Isolated, Layer::ForwardV6, TCP, 0, 443));
        assert!(!allows(Kind::Isolated, Layer::ConnectV4, UDP, DHCP_SERVER, 68), "no DHCP server there");
    }

    #[test]
    fn the_shared_network_reaches_only_dhcp_and_dns_on_the_host() {
        assert!(allows(Kind::Shared, Layer::AcceptV4, UDP, DHCP_SERVER, 68));
        assert!(allows(Kind::Shared, Layer::AcceptV4, UDP, DNS, 50000));
        assert!(allows(Kind::Shared, Layer::AcceptV4, TCP, DNS, 50000));
        assert!(allows(Kind::Shared, Layer::ConnectV4, UDP, DHCP_SERVER, 68));
        for (proto, port) in [(TCP, 445), (TCP, 139), (TCP, 135), (TCP, 5985), (TCP, 2179), (TCP, 3389), (UDP, 5355), (UDP, 5353), (UDP, 137), (UDP, 1900), (TCP, 67)] {
            assert!(!allows(Kind::Shared, Layer::AcceptV4, proto, port, 50000), "{proto} {port}");
        }
        assert!(!rules(Kind::Shared).iter().any(|r| matches!(r.layer, Layer::ForwardV4 | Layer::ForwardV6 | Layer::ForwardIntoV4 | Layer::ForwardIntoV6)), "ICS forwards the guests' traffic");
    }

    #[test]
    fn blocks_are_hard_and_below_the_exceptions() {
        const { assert!(PERMIT_WEIGHT > BLOCK_WEIGHT && PERMIT_WEIGHT <= 15) };
        assert_eq!(SUBLAYER_WEIGHT, u16::MAX);
    }

    #[test]
    fn only_gpuvm_adapters_get_rules() {
        assert_eq!(Kind::of_adapter("vEthernet (GpuVM)"), Some(Kind::Shared));
        assert_eq!(Kind::of_adapter("vEthernet (gpuvm)"), Some(Kind::Shared));
        assert_eq!(Kind::of_adapter("vEthernet (GpuVM-m1)"), Some(Kind::Isolated));
        assert_eq!(Kind::of_adapter("vEthernet (GpuVM.0a1b2c3d)"), Some(Kind::Isolated));
        for other in ["Ethernet", "Wi-Fi", "vEthernet (WSL)", "vEthernet (Default Switch)", "vEthernet (GpuVMx)", "vEthernet (GpuVM-m1", ""] {
            assert_eq!(Kind::of_adapter(other), None, "{other}");
            assert!(!is_gpuvm_adapter(other), "{other}");
        }
    }

    #[test]
    fn the_hairpin_block_refuses_only_translated_connections_to_the_host() {
        let (host_lan, host_ds) = (0xC0A8_010A_u32, 0xAC11_0001_u32);
        let conds = hairpin_conditions(&[host_lan, host_ds]).unwrap();
        for remote in [host_lan, host_ds] {
            assert!(hairpin_blocks(&conds, remote, false), "a guest translated to the host's own address");
            assert!(!hairpin_blocks(&conds, remote, true), "the host's own connections to itself are loopback");
        }
        assert!(!hairpin_blocks(&conds, 0x0808_0808, false), "only the host's own addresses");
        assert!(hairpin_conditions(&[]).is_none(), "no address: no filter");
        assert!(!is_ours(guid_u128(&HAIRPIN_KEY)) && !is_legacy(guid_u128(&HAIRPIN_KEY)), "the sweep leaves it to refresh_hairpin");
    }

    #[test]
    fn the_host_address_filter_stays_when_the_addresses_can_t_be_read() {
        let addrs = Ok(vec![0xC0A8_010A_u32]);
        assert_eq!(hairpin_plan(true, &addrs), HairpinPlan::Put(hairpin_conditions(&[0xC0A8_010A]).unwrap()));
        assert_eq!(hairpin_plan(true, &Err("x".into())), HairpinPlan::Keep);
        assert_eq!(hairpin_plan(true, &Ok(Vec::new())), HairpinPlan::Keep);
        assert_eq!(hairpin_plan(false, &addrs), HairpinPlan::Remove, "no shared network: no filter");
        assert_eq!(hairpin_plan(false, &Err("x".into())), HairpinPlan::Remove);
    }

    /// Windows accepts the host-address filter as `put_hairpin` builds it, with this PC's addresses: added under a lab
    /// key in a dynamic session, in a transaction that is aborted, so nothing stays
    /// (`cargo test lab_hairpin_filter_is_accepted -- --ignored --nocapture`, elevated).
    #[test]
    #[ignore]
    fn lab_hairpin_filter_is_accepted() {
        let e = Engine::open_dynamic().unwrap();
        let conds = hairpin_conditions(&host_addresses().unwrap()).expect("an address");
        println!("{} conditions", conds.len());
        let undone = e.transaction().unwrap();
        let result = add_sublayer(&e).and_then(|_| put_hairpin(&e, &GUID::from_u128(0x6e1a3c5f_1d2b_4f0e_9a65_0657b0c08701), &conds));
        drop(undone);
        assert_eq!(result, Ok(()));
    }

    /// Windows accepts every rule of both kinds as `put` builds them (the forward-into blocks included), on an interface
    /// no adapter has, in a dynamic session and an aborted transaction
    /// (`cargo test lab_interface_filters_are_accepted -- --ignored`, elevated).
    #[test]
    #[ignore]
    fn lab_interface_filters_are_accepted() {
        let e = Engine::open_dynamic().unwrap();
        for kind in [Kind::Isolated, Kind::Shared] {
            let undone = e.transaction().unwrap();
            let result = add_sublayer(&e).and_then(|_| put(&e, 0x0006_0000_7777_7777, 0x7777_7777, kind));
            drop(undone);
            assert_eq!(result, Ok(()), "{kind:?}");
        }
    }

    #[test]
    fn the_lock_is_one_thread_s_at_a_time_and_that_thread_can_take_it_again() {
        use std::time::Duration;
        let dir = std::env::temp_dir().join(format!("gpuvm-host-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("lock");
        // One left behind by a power cut holds nothing.
        std::fs::write(&file, b"").unwrap();
        let sddl = format!("D:P(A;;FA;;;{})", crate::win::own_sid().unwrap());
        let take = |wait| HostLock::take_at(&file, &sddl, Duration::from_millis(wait));
        let others = |wait| std::thread::scope(|s| s.spawn(|| take(wait).map(drop)).join().unwrap());

        let first = take(0).unwrap();
        let again = take(0).unwrap();
        assert!(others(50).unwrap_err().contains("busy"));
        drop(again);
        assert!(others(50).is_err(), "still held by the first");
        std::thread::scope(|s| {
            let waiting = s.spawn(|| take(5000).map(drop));
            std::thread::sleep(Duration::from_millis(100));
            drop(first);
            waiting.join().unwrap().unwrap();
        });
        assert!(!file.exists());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(take(0).err().unwrap().contains("lock failed"), "without its folder it says why");
    }

    fn gpuvm(luid: u64, index: u32) -> (u64, u32, String, Kind) {
        (luid, index, "vEthernet (GpuVM-m1)".into(), Kind::Isolated)
    }

    #[test]
    fn the_sweep_keeps_present_interfaces_once_and_drops_the_rest() {
        let a = 0x0006_0000_0100_0000u64;
        let b = 0x0006_0000_0200_0000u64;
        let filters = [GUID::from_u128(key(a, 0)), GUID::from_u128(key(a, 1)), GUID::from_u128(key(b, 0))];
        let (stale, live) = split_stale(&filters, &[(a, 7, "vEthernet (GpuVM-m1)".into())]);
        assert_eq!(stale.len(), 1);
        assert_eq!(guid_u128(&stale[0]), key(b, 0));
        assert_eq!(live, vec![gpuvm(a, 7)]);
    }

    #[test]
    fn the_sweep_never_takes_another_interface_type_for_a_gpuvm_adapter() {
        let adapter = 0x0006_0000_0500_0000u64;
        let wifi = 0x0047_0000_0500_0000u64;
        let present = [(wifi, 3, "Wi-Fi".to_string()), (adapter, 9, "vEthernet (GpuVM-m1)".to_string())];
        // A GpuVM adapter's filters while Wi-Fi shares its low bits and is listed first.
        let (stale, live) = split_stale(&[GUID::from_u128(key(adapter, 0))], &present);
        assert!(stale.is_empty());
        assert_eq!(live, vec![gpuvm(adapter, 9)]);
        // Filters keyed to Wi-Fi (or to an adapter that is gone and shares its low bits) are stale, and nothing is
        // put on Wi-Fi.
        let (stale, live) = split_stale(&[GUID::from_u128(key(wifi, 0))], &present);
        assert_eq!(stale.len(), 1);
        assert!(live.is_empty());
        let gone = 0x0006_0000_0700_0000u64;
        let (stale, live) = split_stale(&[GUID::from_u128(key(gone, 0))], &[(0x0047_0000_0700_0000, 3, "Wi-Fi".into())]);
        assert_eq!(stale.len(), 1);
        assert!(live.is_empty());
    }

    #[test]
    fn a_present_non_gpuvm_interface_keeps_no_filters() {
        let ethernet = 0x0006_0000_0100_0000u64;
        let (stale, live) = split_stale(&[GUID::from_u128(key(ethernet, 0))], &[(ethernet, 4, "Ethernet".into())]);
        assert_eq!(stale.len(), 1);
        assert!(live.is_empty());
    }

    #[test]
    fn earlier_keys_move_to_gpuvm_adapters_or_go() {
        let adapter = 0x0006_0000_0500_0000u64;
        let wifi = 0x0047_0000_0500_0000u64;
        let present = [(wifi, 3, "Wi-Fi".to_string()), (adapter, 9, "vEthernet (GpuVM-m1)".to_string())];
        let old = [GUID::from_u128(legacy_key(adapter, 0)), GUID::from_u128(legacy_key(adapter, 1))];
        let (stale, live) = split_stale(&old, &present);
        assert!(stale.is_empty(), "put replaces them in the same transaction");
        assert_eq!(live, vec![gpuvm(adapter, 9)]);
        let (stale, live) = split_stale(&old, &present[..1]);
        assert_eq!(stale.len(), 2);
        assert!(live.is_empty());
    }
}

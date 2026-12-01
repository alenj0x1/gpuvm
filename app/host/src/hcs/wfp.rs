//! The host's lock on GpuVM's networks (net.rs), with Windows Filtering Platform filters on the host's interface
//! there. On an isolated machine's network the host accepts no connection that arrives from it, forwards nothing
//! that comes from it, and opens connections to it only on Sunshine's ports (so a UNC or WebDAV path never sends the
//! user's credentials to the guest). On the shared "GpuVM" network the host also accepts only the guests' DHCP and DNS
//! (ICS forwards their traffic to the LAN and the internet below these layers). The filters match the interface, not
//! an address, so a guest cannot step around them by changing its own address. They are persistent. ICS translates
//! a shared guest's connections to the host's other addresses before these layers see them; `refresh_hairpin` refuses
//! those by address.

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows_sys::Win32::Networking::WinSock::AF_INET;

use crate::win::wide;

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
const RPC_C_AUTHN_DEFAULT: u32 = 0xFFFF_FFFF;
const FWP_E_ALREADY_EXISTS: u32 = 0x8032_0009;
const FWP_E_FILTER_NOT_FOUND: u32 = 0x8032_0003;

/// One process at a time makes, filters or removes isolated networks (each `gpuvm-host hcs start` is its own
/// process): two starts could otherwise pick the same subnet, or the startup sweep remove a new network's filters.
pub struct HostLock(HANDLE);

/// SYSTEM and Administrators only.
const LOCK_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)";
/// SYNCHRONIZE | MUTEX_MODIFY_STATE: what waiting on the lock and releasing it need.
const LOCK_ACCESS: u32 = 0x0010_0001;

impl HostLock {
    pub fn take() -> Result<HostLock, String> {
        use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
        use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
        use windows_sys::Win32::System::Threading::{CreateMutexExW, WaitForSingleObject};
        let name = wide(r"Global\GpuVMIsolatedNetworks");
        // Made by the service (SYSTEM) or an administrator's worker, whichever comes first: SYSTEM's default DACL gave
        // the worker only read access, and asking for every right failed. Both get full access, and only the rights
        // waiting and releasing need are asked for.
        let mut sd = std::ptr::null_mut();
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(LOCK_SDDL).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
            return Err(crate::win::last_error("the isolated networks' lock"));
        }
        let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
        let h = unsafe { CreateMutexExW(&sa, name.as_ptr(), 0, LOCK_ACCESS) };
        let made = if h.is_null() { Err(crate::win::last_error("couldn't create the isolated networks' lock")) } else { Ok(()) };
        unsafe { windows_sys::Win32::Foundation::LocalFree(sd) };
        made?;
        // WAIT_OBJECT_0 or WAIT_ABANDONED (a holder that died): either way this process holds it now.
        match unsafe { WaitForSingleObject(h, 120_000) } {
            0 | 0x80 => Ok(HostLock(h)),
            _ => {
                unsafe { windows_sys::Win32::Foundation::CloseHandle(h) };
                Err("another start kept the isolated networks busy for two minutes".into())
            }
        }
    }
}

impl Drop for HostLock {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// The host adapter named `alias` ("vEthernet (GpuVM-<machine>)"): its LUID and index.
pub fn interface_by_alias(alias: &str) -> Result<(u64, u32), String> {
    use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;
    let a = wide(alias);
    let mut luid: NET_LUID_LH = unsafe { std::mem::zeroed() };
    if unsafe { ConvertInterfaceAliasToLuid(a.as_ptr(), &mut luid) } != 0 {
        return Err(format!("no host adapter {alias}"));
    }
    let mut index = 0u32;
    if unsafe { ConvertInterfaceLuidToIndex(&luid, &mut index) } != 0 {
        return Err(format!("no index for host adapter {alias}"));
    }
    Ok((unsafe { luid.Value }, index))
}

/// The LUIDs of every host interface holding the IPv4 address `ip`.
pub fn interfaces_with(ip: &str) -> Vec<u64> {
    let Ok(want) = ip.parse::<std::net::Ipv4Addr>() else { return Vec::new() };
    let mut table: *mut MIB_UNICASTIPADDRESS_TABLE = std::ptr::null_mut();
    if unsafe { GetUnicastIpAddressTable(AF_INET, &mut table) } != 0 {
        return Vec::new();
    }
    let v = unsafe {
        std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
            .iter()
            .filter(|r| std::net::Ipv4Addr::from(u32::from_be(r.Address.Ipv4.sin_addr.S_un.S_addr)) == want)
            .map(|r| r.InterfaceLuid.Value)
            .collect()
    };
    unsafe { FreeMibTable(table.cast()) };
    v
}

/// The host interface whose IPv4 address is `host_ip`: its LUID and index.
pub fn interface_of(host_ip: &str) -> Result<(u64, u32), String> {
    let want: std::net::Ipv4Addr = host_ip.parse().map_err(|_| format!("not an IPv4 address: {host_ip}"))?;
    let mut table: *mut MIB_UNICASTIPADDRESS_TABLE = std::ptr::null_mut();
    let rc = unsafe { GetUnicastIpAddressTable(AF_INET, &mut table) };
    if rc != 0 {
        return Err(format!("GetUnicastIpAddressTable failed ({rc})"));
    }
    let found = unsafe {
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        rows.iter()
            .find(|r| std::net::Ipv4Addr::from(u32::from_be(r.Address.Ipv4.sin_addr.S_un.S_addr)) == want)
            .map(|r| (r.InterfaceLuid.Value, r.InterfaceIndex))
    };
    unsafe { FreeMibTable(table.cast()) };
    found.ok_or_else(|| format!("no host interface has {host_ip}"))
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

    /// Runs `f` in one transaction: every change it makes lands, or none.
    fn transaction(&self, f: impl FnOnce(&Engine) -> Result<(), String>) -> Result<(), String> {
        if unsafe { FwpmTransactionBegin0(self.0, 0) } != 0 {
            return Err("start a filtering transaction failed".into());
        }
        match f(self) {
            Ok(()) => match unsafe { FwpmTransactionCommit0(self.0) } {
                0 => Ok(()),
                rc => Err(format!("commit the network filters failed (0x{rc:08x})")),
            },
            Err(e) => {
                unsafe { FwpmTransactionAbort0(self.0) };
                Err(e)
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { FwpmEngineClose0(self.0) };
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
    e.transaction(|e| {
        add_sublayer(e)?;
        put(e, luid, index, kind)
    })
}

/// Whether the interface already has every filter of `kind` in GpuVM's sublayer.
pub fn has_filters(luid: u64, kind: Kind) -> bool {
    let Ok(e) = Engine::open() else { return false };
    let last = rules(kind).len() as u16 - 1;
    let mut f: *mut FWPM_FILTER0 = std::ptr::null_mut();
    if unsafe { FwpmFilterGetByKey0(e.0, &GUID::from_u128(key(luid, last)), &mut f) } != 0 || f.is_null() {
        return false;
    }
    let ok = guid_u128(unsafe { &(*f).subLayerKey }) == guid_u128(&SUBLAYER);
    unsafe { FwpmFreeMemory0(&mut (f as *mut core::ffi::c_void)) };
    ok
}

fn add_sublayer(e: &Engine) -> Result<(), String> {
    let name = wide("GpuVM networks");
    let mut sub: FWPM_SUBLAYER0 = unsafe { std::mem::zeroed() };
    sub.subLayerKey = SUBLAYER;
    sub.displayData.name = name.as_ptr() as *mut u16;
    sub.flags = FWPM_SUBLAYER_FLAG_PERSISTENT;
    sub.weight = SUBLAYER_WEIGHT;
    let rc = unsafe { FwpmSubLayerAdd0(e.0, &sub, std::ptr::null_mut()) };
    if rc != 0 && rc != FWP_E_ALREADY_EXISTS {
        return Err(format!("add GpuVM's filter sublayer failed (0x{rc:08x})"));
    }
    Ok(())
}

fn clear(e: &Engine, luid: u64) -> Result<(), String> {
    for n in 0..MAX_RULES {
        for k in [key(luid, n), legacy_key(luid, n)] {
            let rc = unsafe { FwpmFilterDeleteByKey0(e.0, &GUID::from_u128(k)) };
            if rc != 0 && rc != FWP_E_FILTER_NOT_FOUND {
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
        let mut c: FWPM_FILTER_CONDITION0 = unsafe { std::mem::zeroed() };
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
            let mut c: FWPM_FILTER_CONDITION0 = unsafe { std::mem::zeroed() };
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
        let mut f: FWPM_FILTER0 = unsafe { std::mem::zeroed() };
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
        let mut id = 0u64;
        let rc = unsafe { FwpmFilterAdd0(e.0, &f, std::ptr::null_mut(), &mut id) };
        if rc != 0 {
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
    let mut table: *mut MIB_UNICASTIPADDRESS_TABLE = std::ptr::null_mut();
    let rc = unsafe { GetUnicastIpAddressTable(AF_INET, &mut table) };
    if rc != 0 {
        return Err(format!("the host's addresses couldn't be read ({rc})"));
    }
    let mut v: Vec<u32> = unsafe {
        std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
            .iter()
            .map(|r| u32::from_be(r.Address.Ipv4.sin_addr.S_un.S_addr))
            .filter(|a| a >> 24 != 127)
            .collect()
    };
    unsafe { FreeMibTable(table.cast()) };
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
    let rc = unsafe { FwpmFilterDeleteByKey0(e.0, key) };
    if rc != 0 && rc != FWP_E_FILTER_NOT_FOUND {
        return Err(format!("remove the shared network's address filter failed (0x{rc:08x})"));
    }
    Ok(())
}

fn put_hairpin(e: &Engine, key: &GUID, conditions: &[HairpinCond]) -> Result<(), String> {
    let name = wide("GpuVM shared network (host addresses)");
    let mut conds: Vec<FWPM_FILTER_CONDITION0> = conditions
        .iter()
        .map(|cond| {
            let mut c: FWPM_FILTER_CONDITION0 = unsafe { std::mem::zeroed() };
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
    let mut f: FWPM_FILTER0 = unsafe { std::mem::zeroed() };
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
    let mut id = 0u64;
    let rc = unsafe { FwpmFilterAdd0(e.0, &f, std::ptr::null_mut(), &mut id) };
    if rc != 0 {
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
    e.transaction(|e| {
        add_sublayer(e)?;
        remove_hairpin(e, &HAIRPIN_KEY)?;
        match &conditions {
            Some(c) => put_hairpin(e, &HAIRPIN_KEY, c),
            None => Ok(()),
        }
    })
}

/// For as long as the service runs: the host-address filter follows the host's addresses (a new DHCP lease, a VPN, an
/// adapter plugged in), and the isolated networks' slots are checked at once, on every address or route change and
/// every minute (`net::tidy_slots`).
pub fn follow_host_addresses() {
    use std::sync::mpsc;
    use std::sync::OnceLock;
    static CHANGED: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();
    unsafe extern "system" fn changed(_: *const core::ffi::c_void, _: *const MIB_UNICASTIPADDRESS_ROW, _: MIB_NOTIFICATION_TYPE) {
        if let Some(tx) = CHANGED.get() {
            let _ = tx.try_send(());
        }
    }
    unsafe extern "system" fn route(_: *const core::ffi::c_void, _: *const MIB_IPFORWARD_ROW2, _: MIB_NOTIFICATION_TYPE) {
        if let Some(tx) = CHANGED.get() {
            let _ = tx.try_send(());
        }
    }
    let (tx, rx) = mpsc::sync_channel::<()>(1);
    if CHANGED.set(tx).is_err() {
        return;
    }
    let mut handle: HANDLE = std::ptr::null_mut();
    let rc = unsafe { NotifyUnicastIpAddressChange(AF_INET, Some(changed), std::ptr::null(), 0, &mut handle) };
    if rc != 0 {
        crate::server::log(&format!("network: couldn't follow the host's addresses ({rc})"));
        return;
    }
    let mut routes: HANDLE = std::ptr::null_mut();
    let rc = unsafe { NotifyRouteChange2(AF_INET, Some(route), std::ptr::null(), 0, &mut routes) };
    if rc != 0 {
        crate::server::log(&format!("network: couldn't follow the host's routes ({rc}); slots are checked every minute"));
    }
    std::thread::spawn(move || {
        let mut last: Option<Vec<u32>> = None;
        super::net::tidy_slots();
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(60)) {
                Ok(()) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    super::net::tidy_slots();
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            // Changes come in bursts (an address goes, another comes): settle first.
            std::thread::sleep(std::time::Duration::from_millis(500));
            while rx.try_recv().is_ok() {}
            super::net::tidy_slots();
            let now = host_addresses().ok();
            if now.is_some() && now == last {
                continue;
            }
            last = now;
            let result = HostLock::take().and_then(|_lock| refresh_hairpin());
            if let Err(e) = result {
                last = None;
                crate::server::log(&format!("network: the shared network's address filter: {e}"));
            }
        }
    });
}

/// Removes the filters of the host interface `luid`.
pub fn release_interface(luid: u64) -> Result<(), String> {
    let e = Engine::open()?;
    e.transaction(|e| clear(e, luid))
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
    if let Err(err) = e.transaction(|e| {
        for k in &stale {
            unsafe { FwpmFilterDeleteByKey0(e.0, k) };
        }
        Ok(())
    }) {
        failed.push(format!("stale filters: {err}"));
    }
    for (luid, index, alias, kind) in &live {
        if let Err(err) = e.transaction(|e| {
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
    unsafe { FwpmSubLayerDeleteByKey0(e.0, &LEGACY_SUBLAYER) };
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
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) } != 0 {
        return Err("GetIfTable2 failed".into());
    }
    let v = unsafe {
        std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
            .iter()
            .map(|r| {
                let len = r.Alias.iter().position(|c| *c == 0).unwrap_or(r.Alias.len());
                (r.InterfaceLuid.Value, r.InterfaceIndex, String::from_utf16_lossy(&r.Alias[..len]))
            })
            .collect()
    };
    unsafe { FreeMibTable(table.cast()) };
    Ok(v)
}

/// The keys of GpuVM's per-interface filters, in this sublayer or the earlier one.
fn gpuvm_filters() -> Result<Vec<GUID>, String> {
    let e = Engine::open()?;
    let mut handle: HANDLE = std::ptr::null_mut();
    if unsafe { FwpmFilterCreateEnumHandle0(e.0, std::ptr::null(), &mut handle) } != 0 {
        return Err("list filters failed".into());
    }
    let ours = [guid_u128(&SUBLAYER), guid_u128(&LEGACY_SUBLAYER)];
    let mut keys = Vec::new();
    loop {
        let mut entries: *mut *mut FWPM_FILTER0 = std::ptr::null_mut();
        let mut n = 0u32;
        if unsafe { FwpmFilterEnum0(e.0, handle, 256, &mut entries, &mut n) } != 0 {
            break;
        }
        for i in 0..n as usize {
            let f = unsafe { &**entries.add(i) };
            let k = guid_u128(&f.filterKey);
            if ours.contains(&guid_u128(&f.subLayerKey)) && (is_ours(k) || is_legacy(k)) {
                keys.push(f.filterKey);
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
    Ok(keys)
}

fn guid_u128(g: &GUID) -> u128 {
    ((g.data1 as u128) << 96) | ((g.data2 as u128) << 80) | ((g.data3 as u128) << 64) | u64::from_be_bytes(g.data4) as u128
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
        let mut h: HANDLE = std::ptr::null_mut();
        let mut session: FWPM_SESSION0 = unsafe { std::mem::zeroed() };
        session.flags = FWPM_SESSION_FLAG_DYNAMIC;
        assert_eq!(unsafe { FwpmEngineOpen0(std::ptr::null(), RPC_C_AUTHN_DEFAULT, std::ptr::null(), &session, &mut h) }, 0);
        let e = Engine(h);
        let conds = hairpin_conditions(&host_addresses().unwrap()).expect("an address");
        println!("{} conditions", conds.len());
        assert_eq!(unsafe { FwpmTransactionBegin0(e.0, 0) }, 0);
        let result = add_sublayer(&e).and_then(|_| put_hairpin(&e, &GUID::from_u128(0x6e1a3c5f_1d2b_4f0e_9a65_0657b0c08701), &conds));
        unsafe { FwpmTransactionAbort0(e.0) };
        assert_eq!(result, Ok(()));
    }

    /// Windows accepts every rule of both kinds as `put` builds them (the forward-into blocks included), on an interface
    /// no adapter has, in a dynamic session and an aborted transaction
    /// (`cargo test lab_interface_filters_are_accepted -- --ignored`, elevated).
    #[test]
    #[ignore]
    fn lab_interface_filters_are_accepted() {
        let mut h: HANDLE = std::ptr::null_mut();
        let mut session: FWPM_SESSION0 = unsafe { std::mem::zeroed() };
        session.flags = FWPM_SESSION_FLAG_DYNAMIC;
        assert_eq!(unsafe { FwpmEngineOpen0(std::ptr::null(), RPC_C_AUTHN_DEFAULT, std::ptr::null(), &session, &mut h) }, 0);
        let e = Engine(h);
        for kind in [Kind::Isolated, Kind::Shared] {
            assert_eq!(unsafe { FwpmTransactionBegin0(e.0, 0) }, 0);
            let result = add_sublayer(&e).and_then(|_| put(&e, 0x0006_0000_7777_7777, 0x7777_7777, kind));
            unsafe { FwpmTransactionAbort0(e.0) };
            assert_eq!(result, Ok(()), "{kind:?}");
        }
    }

    /// A lock made with SYSTEM's default DACL (administrators: read and execute) can't be opened by an administrator
    /// asking for every right, as the earlier code did, but can with the rights `HostLock` asks for now
    /// (`cargo test lab_lock_opens_under_a_system_dacl -- --ignored`, elevated).
    #[test]
    #[ignore]
    fn lab_lock_opens_under_a_system_dacl() {
        use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
        use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
        use windows_sys::Win32::System::Threading::{CreateMutexExW, CreateMutexW, ReleaseMutex, WaitForSingleObject};
        let name = wide(&format!(r"Global\GpuVMLab088Lock{}", std::process::id()));
        let mut sd = std::ptr::null_mut();
        assert_ne!(unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide("D:P(A;;GA;;;SY)(A;;GRGX;;;BA)").as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) }, 0);
        let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
        let first = unsafe { CreateMutexExW(&sa, name.as_ptr(), 0, LOCK_ACCESS) };
        assert!(!first.is_null(), "{}", crate::win::last_error("create"));
        let old = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        println!("old way: {}", if old.is_null() { crate::win::last_error("open") } else { "opened".into() });
        let new = unsafe { CreateMutexExW(std::ptr::null(), name.as_ptr(), 0, LOCK_ACCESS) };
        assert!(!new.is_null(), "{}", crate::win::last_error("open with the lock's rights"));
        assert_eq!(unsafe { WaitForSingleObject(new, 1000) }, 0);
        assert_ne!(unsafe { ReleaseMutex(new) }, 0);
        assert!(old.is_null(), "the earlier way is refused");
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(new);
            windows_sys::Win32::Foundation::CloseHandle(first);
            windows_sys::Win32::Foundation::LocalFree(sd);
        }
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

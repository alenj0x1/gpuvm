//! Lab 087 probe. Changes nothing that stays: every filter it adds is inside a transaction it aborts.
//!   wfpfields fields           the conditions each layer of interest accepts (FwpmLayerGetByKey0)
//!   wfpfields try              adds GpuVM's host-address filters as wfp.rs builds them, each candidate on its own,
//!                              and prints Windows' answer; then aborts

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;

const SUBLAYER: GUID = GUID::from_u128(0x6e1a3c5f_1d2b_4f0e_9a65_0657b0c08700);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn g(x: &GUID) -> u128 {
    ((x.data1 as u128) << 96) | ((x.data2 as u128) << 80) | ((x.data3 as u128) << 64) | u64::from_be_bytes(x.data4) as u128
}

macro_rules! names {
    ($($c:ident),* $(,)?) => { vec![$((stringify!($c), $c)),*] };
}

fn condition_names() -> Vec<(&'static str, GUID)> {
    names![
        FWPM_CONDITION_IP_ARRIVAL_INTERFACE, FWPM_CONDITION_IP_PHYSICAL_ARRIVAL_INTERFACE, FWPM_CONDITION_IP_LOCAL_INTERFACE,
        FWPM_CONDITION_IP_NEXTHOP_INTERFACE, FWPM_CONDITION_IP_PHYSICAL_NEXTHOP_INTERFACE, FWPM_CONDITION_ARRIVAL_INTERFACE_INDEX,
        FWPM_CONDITION_ARRIVAL_INTERFACE_TYPE, FWPM_CONDITION_ARRIVAL_TUNNEL_TYPE, FWPM_CONDITION_NEXTHOP_INTERFACE_INDEX,
        FWPM_CONDITION_NEXTHOP_INTERFACE_TYPE, FWPM_CONDITION_NEXTHOP_SUB_INTERFACE_INDEX, FWPM_CONDITION_INTERFACE_INDEX,
        FWPM_CONDITION_INTERFACE_TYPE, FWPM_CONDITION_SUB_INTERFACE_INDEX, FWPM_CONDITION_SOURCE_INTERFACE_INDEX,
        FWPM_CONDITION_DESTINATION_INTERFACE_INDEX, FWPM_CONDITION_IP_REMOTE_ADDRESS, FWPM_CONDITION_IP_LOCAL_ADDRESS,
        FWPM_CONDITION_IP_LOCAL_ADDRESS_TYPE, FWPM_CONDITION_IP_PROTOCOL, FWPM_CONDITION_IP_LOCAL_PORT, FWPM_CONDITION_IP_REMOTE_PORT,
        FWPM_CONDITION_FLAGS, FWPM_CONDITION_COMPARTMENT_ID, FWPM_CONDITION_ALE_APP_ID, FWPM_CONDITION_ORIGINAL_PROFILE_ID,
        FWPM_CONDITION_CURRENT_PROFILE_ID, FWPM_CONDITION_IP_SOURCE_ADDRESS, FWPM_CONDITION_IP_DESTINATION_ADDRESS,
        FWPM_CONDITION_IP_FORWARD_INTERFACE, FWPM_CONDITION_ALE_ORIGINAL_APP_ID, FWPM_CONDITION_ALE_USER_ID,
    ]
}

fn layer_names() -> Vec<(&'static str, GUID)> {
    names![
        FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4, FWPM_LAYER_ALE_FLOW_ESTABLISHED_V4, FWPM_LAYER_INBOUND_TRANSPORT_V4,
        FWPM_LAYER_INBOUND_IPPACKET_V4, FWPM_LAYER_IPFORWARD_V4, FWPM_LAYER_ALE_AUTH_CONNECT_V4,
    ]
}

fn open() -> HANDLE {
    let mut engine: HANDLE = std::ptr::null_mut();
    let mut session: FWPM_SESSION0 = unsafe { std::mem::zeroed() };
    session.flags = FWPM_SESSION_FLAG_DYNAMIC;
    let rc = unsafe { FwpmEngineOpen0(std::ptr::null(), 0xFFFF_FFFF, std::ptr::null(), &session, &mut engine) };
    assert_eq!(rc, 0, "engine open {rc:#x}");
    engine
}

fn fields() {
    let e = open();
    let known = condition_names();
    for (lname, lkey) in layer_names() {
        let mut layer: *mut FWPM_LAYER0 = std::ptr::null_mut();
        let rc = unsafe { FwpmLayerGetByKey0(e, &lkey, &mut layer) };
        if rc != 0 {
            println!("{lname}: get failed {rc:#x}");
            continue;
        }
        let l = unsafe { &*layer };
        let fs = unsafe { std::slice::from_raw_parts(l.field, l.numFields as usize) };
        let mut out: Vec<String> = fs
            .iter()
            .map(|f| {
                let k = unsafe { &*f.fieldKey };
                known.iter().find(|(_, c)| g(c) == g(k)).map(|(n, _)| n.trim_start_matches("FWPM_CONDITION_").to_string()).unwrap_or_else(|| format!("{:032x}", g(k)))
            })
            .collect();
        out.sort();
        println!("{lname} ({} fields):\n  {}", fs.len(), out.join("\n  "));
        let phys = fs.iter().any(|f| g(unsafe { &*f.fieldKey }) == g(&FWPM_CONDITION_IP_PHYSICAL_ARRIVAL_INTERFACE));
        println!("  -> IP_PHYSICAL_ARRIVAL_INTERFACE accepted here: {phys}");
        unsafe { FwpmFreeMemory0(&mut (layer as *mut core::ffi::c_void)) };
    }
    unsafe { FwpmEngineClose0(e) };
}

#[derive(Clone, Copy)]
enum C {
    Remote(u32),
    NotLoopback,
    Iface(GUID, u64),
}

fn add(e: HANDLE, name: &[u16], permit: bool, conds: &[C]) -> u32 {
    let mut luids: Vec<u64> = conds.iter().filter_map(|c| if let C::Iface(_, l) = c { Some(*l) } else { None }).collect();
    let mut at = 0;
    let mut v: Vec<FWPM_FILTER_CONDITION0> = Vec::new();
    for c in conds {
        let mut x: FWPM_FILTER_CONDITION0 = unsafe { std::mem::zeroed() };
        x.matchType = FWP_MATCH_EQUAL;
        match *c {
            C::Remote(a) => {
                x.fieldKey = FWPM_CONDITION_IP_REMOTE_ADDRESS;
                x.conditionValue.r#type = FWP_UINT32;
                x.conditionValue.Anonymous.uint32 = a;
            }
            C::NotLoopback => {
                x.fieldKey = FWPM_CONDITION_FLAGS;
                x.matchType = FWP_MATCH_FLAGS_NONE_SET;
                x.conditionValue.r#type = FWP_UINT32;
                x.conditionValue.Anonymous.uint32 = FWP_CONDITION_FLAG_IS_LOOPBACK;
            }
            C::Iface(key, _) => {
                x.fieldKey = key;
                x.conditionValue.r#type = FWP_UINT64;
                x.conditionValue.Anonymous.uint64 = &mut luids[at];
                at += 1;
            }
        }
        v.push(x);
    }
    let mut f: FWPM_FILTER0 = unsafe { std::mem::zeroed() };
    f.displayData.name = name.as_ptr() as *mut u16;
    f.layerKey = FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4;
    f.subLayerKey = SUBLAYER;
    f.weight.r#type = FWP_UINT8;
    f.weight.Anonymous.uint8 = if permit { 15 } else { 14 };
    f.action.r#type = if permit { FWP_ACTION_PERMIT } else { FWP_ACTION_BLOCK };
    if !permit {
        f.flags = FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT;
    }
    f.numFilterConditions = v.len() as u32;
    f.filterCondition = v.as_mut_ptr();
    let mut id = 0u64;
    unsafe { FwpmFilterAdd0(e, &f, std::ptr::null_mut(), &mut id) }
}

fn try_all() {
    let e = open();
    let name = wide("lab087 probe (aborted)");
    assert_eq!(unsafe { FwpmTransactionBegin0(e, 0) }, 0);
    let mut sub: FWPM_SUBLAYER0 = unsafe { std::mem::zeroed() };
    sub.subLayerKey = SUBLAYER;
    sub.displayData.name = name.as_ptr() as *mut u16;
    sub.weight = 0x1000;
    let rc = unsafe { FwpmSubLayerAdd0(e, &sub, std::ptr::null_mut()) };
    println!("sublayer: {rc:#010x}");
    // TEST-NET addresses and a LUID no interface has: nothing real can match, and it is aborted anyway.
    let addrs = [C::Remote(0xC000_0201), C::Remote(0xC000_0202), C::NotLoopback];
    let luid = 0x0006_0000_7fff_0000u64;
    println!("block (remote x2, not loopback): {:#010x}", add(e, &name, false, &addrs));
    let candidates = [
        ("IP_PHYSICAL_ARRIVAL_INTERFACE", FWPM_CONDITION_IP_PHYSICAL_ARRIVAL_INTERFACE),
        ("IP_ARRIVAL_INTERFACE", FWPM_CONDITION_IP_ARRIVAL_INTERFACE),
        ("IP_NEXTHOP_INTERFACE", FWPM_CONDITION_IP_NEXTHOP_INTERFACE),
        ("IP_LOCAL_INTERFACE", FWPM_CONDITION_IP_LOCAL_INTERFACE),
    ];
    for (n, key) in candidates {
        let conds: Vec<C> = addrs.iter().copied().chain([C::Iface(key, luid), C::Iface(key, luid + 1)]).collect();
        println!("permit (remote x2, not loopback, {n} x2): {:#010x}", add(e, &name, true, &conds));
    }
    unsafe { FwpmTransactionAbort0(e) };
    println!("aborted");
    unsafe { FwpmEngineClose0(e) };
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("fields") => fields(),
        Some("try") => try_all(),
        _ => eprintln!("usage: wfpfields fields | try"),
    }
}

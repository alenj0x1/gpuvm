//! Lab 085 probe: puts test filters in a dynamic WFP session (they vanish when the probe exits) and holds them for a
//! number of seconds, so a guest's connection can be tried against each candidate rule.
//!   wfpprobe list
//!   wfpprobe <seconds> <filter> [<filter>...]
//! A filter is comma-separated: layer=accept4|inpkt4|fwd4|connect4, proto=N, lport=N, rport=N, raddr=IP, laddr=IP,
//! arrival=LUID, local=LUID, noloop, loop, permit (default block). Its id is printed for `netsh wfp show netevents`.

use std::net::Ipv4Addr;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows_sys::Win32::Networking::WinSock::AF_INET;

const SUBLAYER: GUID = GUID::from_u128(0x6e1a3c5f_1d2b_4f0e_9a65_0657b0c08500);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn list() {
    let mut table: *mut MIB_UNICASTIPADDRESS_TABLE = std::ptr::null_mut();
    unsafe {
        GetUnicastIpAddressTable(AF_INET, &mut table);
        for r in std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize) {
            let ip = Ipv4Addr::from(u32::from_be(r.Address.Ipv4.sin_addr.S_un.S_addr));
            let mut alias = [0u16; 257];
            ConvertInterfaceLuidToAlias(&r.InterfaceLuid, alias.as_mut_ptr(), alias.len());
            let n = alias.iter().position(|c| *c == 0).unwrap_or(0);
            println!("{ip:15} luid={:#x} index={} {}", r.InterfaceLuid.Value, r.InterfaceIndex, String::from_utf16_lossy(&alias[..n]));
        }
        FreeMibTable(table.cast());
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("list") {
        return list();
    }
    let seconds: u64 = args.first().and_then(|s| s.parse().ok()).expect("seconds");
    let mut engine: HANDLE = std::ptr::null_mut();
    let mut session: FWPM_SESSION0 = unsafe { std::mem::zeroed() };
    session.flags = FWPM_SESSION_FLAG_DYNAMIC;
    let rc = unsafe { FwpmEngineOpen0(std::ptr::null(), 0xFFFF_FFFF, std::ptr::null(), &session, &mut engine) };
    assert_eq!(rc, 0, "engine open {rc:#x}");
    let name = wide("lab085 probe");
    let mut sub: FWPM_SUBLAYER0 = unsafe { std::mem::zeroed() };
    sub.subLayerKey = SUBLAYER;
    sub.displayData.name = name.as_ptr() as *mut u16;
    sub.weight = 0xFFFE;
    let rc = unsafe { FwpmSubLayerAdd0(engine, &sub, std::ptr::null_mut()) };
    assert!(rc == 0 || rc == 0x8032_0009, "sublayer {rc:#x}");
    for spec in &args[1..] {
        let mut layer = FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4;
        let mut fwd = false;
        let mut permit = false;
        let mut luids: Vec<Box<u64>> = Vec::new();
        let mut conds: Vec<FWPM_FILTER_CONDITION0> = Vec::new();
        for tok in spec.split(',') {
            let (k, v) = tok.split_once('=').unwrap_or((tok, ""));
            let mut c: FWPM_FILTER_CONDITION0 = unsafe { std::mem::zeroed() };
            c.matchType = FWP_MATCH_EQUAL;
            match k {
                "layer" => {
                    layer = match v {
                        "accept4" => FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4,
                        "inpkt4" => FWPM_LAYER_INBOUND_IPPACKET_V4,
                        "fwd4" => FWPM_LAYER_IPFORWARD_V4,
                        "connect4" => FWPM_LAYER_ALE_AUTH_CONNECT_V4,
                        "intrans4" => FWPM_LAYER_INBOUND_TRANSPORT_V4,
                        _ => panic!("layer {v}"),
                    };
                    fwd = v == "fwd4";
                    continue;
                }
                "permit" => {
                    permit = true;
                    continue;
                }
                "proto" => {
                    c.fieldKey = FWPM_CONDITION_IP_PROTOCOL;
                    c.conditionValue.r#type = FWP_UINT8;
                    c.conditionValue.Anonymous.uint8 = v.parse().unwrap();
                }
                "lport" | "rport" => {
                    c.fieldKey = if k == "lport" { FWPM_CONDITION_IP_LOCAL_PORT } else { FWPM_CONDITION_IP_REMOTE_PORT };
                    c.conditionValue.r#type = FWP_UINT16;
                    c.conditionValue.Anonymous.uint16 = v.parse().unwrap();
                }
                "raddr" | "laddr" => {
                    c.fieldKey = match (k, fwd) {
                        ("raddr", false) => FWPM_CONDITION_IP_REMOTE_ADDRESS,
                        ("laddr", false) => FWPM_CONDITION_IP_LOCAL_ADDRESS,
                        ("raddr", true) => FWPM_CONDITION_IP_SOURCE_ADDRESS,
                        _ => FWPM_CONDITION_IP_DESTINATION_ADDRESS,
                    };
                    c.conditionValue.r#type = FWP_UINT32;
                    c.conditionValue.Anonymous.uint32 = u32::from(v.parse::<Ipv4Addr>().unwrap());
                }
                "arrival" | "local" => {
                    c.fieldKey = if k == "arrival" { FWPM_CONDITION_IP_ARRIVAL_INTERFACE } else { FWPM_CONDITION_IP_LOCAL_INTERFACE };
                    let n = u64::from_str_radix(v.trim_start_matches("0x"), 16).unwrap();
                    luids.push(Box::new(n));
                    c.conditionValue.r#type = FWP_UINT64;
                    c.conditionValue.Anonymous.uint64 = &mut **luids.last_mut().unwrap();
                }
                "noloop" | "loop" => {
                    c.fieldKey = FWPM_CONDITION_FLAGS;
                    c.matchType = if k == "loop" { FWP_MATCH_FLAGS_ALL_SET } else { FWP_MATCH_FLAGS_NONE_SET };
                    c.conditionValue.r#type = FWP_UINT32;
                    c.conditionValue.Anonymous.uint32 = FWP_CONDITION_FLAG_IS_LOOPBACK;
                }
                _ => panic!("token {tok}"),
            }
            conds.push(c);
        }
        let mut f: FWPM_FILTER0 = unsafe { std::mem::zeroed() };
        f.displayData.name = name.as_ptr() as *mut u16;
        f.layerKey = layer;
        f.subLayerKey = SUBLAYER;
        f.weight.r#type = FWP_UINT8;
        f.weight.Anonymous.uint8 = 10;
        f.numFilterConditions = conds.len() as u32;
        f.filterCondition = conds.as_mut_ptr();
        if permit {
            f.action.r#type = FWP_ACTION_PERMIT;
        } else {
            f.flags = FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT;
            f.action.r#type = FWP_ACTION_BLOCK;
        }
        let mut id = 0u64;
        let rc = unsafe { FwpmFilterAdd0(engine, &f, std::ptr::null_mut(), &mut id) };
        assert_eq!(rc, 0, "filter {spec}: {rc:#x}");
        println!("filter {id}: {spec}");
    }
    println!("holding {seconds} s");
    std::thread::sleep(std::time::Duration::from_secs(seconds));
    unsafe { FwpmEngineClose0(engine) };
    println!("released");
}

//! An in-memory Windows for the machines' lifecycle tests (feature `fake-platform`): compute systems, networks and
//! their ports, the host's adapters and routes, the host's firewall, virtual disks' parents and a virtual clock, under
//! the names and signatures platform.rs re-exports. It answers at once and behaves like HCS and HCN where GpuVM depends
//! on them: an ended system keeps its id for a moment, a duplicate id is refused, a start needs every file granted and
//! its port present, results are LocalAlloc'd JSON. Each thread has its own platform; `install` starts it fresh.

#[cfg(not(debug_assertions))]
compile_error!("fake-platform is for tests: it never goes into a release build");

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use windows_sys::core::{GUID, HRESULT, PCWSTR, PWSTR};
use windows_sys::Win32::Foundation::{
    E_ACCESSDENIED, E_HANDLE, HCN_E_ENDPOINT_ALREADY_ATTACHED, HCN_E_ENDPOINT_NOT_FOUND, HCN_E_ENTITY_HAS_REFERENCES, HCN_E_INVALID_JSON,
    HCN_E_INVALID_NETWORK, HCN_E_NETWORK_ALREADY_EXISTS, HCN_E_NETWORK_NOT_FOUND, HCN_E_PORT_ALREADY_EXISTS, HCS_E_INVALID_JSON, HCS_E_INVALID_STATE,
    HCS_E_OPERATION_NOT_STARTED, HCS_E_OPERATION_TIMEOUT, HCS_E_SYSTEM_ALREADY_EXISTS, HCS_E_SYSTEM_ALREADY_STOPPED, HCS_E_SYSTEM_NOT_FOUND,
};

use super::wfp::Kind;
use crate::win::{file_info, text_of, wide};

/// The calls a test can make fail, and that the call log names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Api {
    CreateSystem,
    OpenSystem,
    StartSystem,
    ShutDownSystem,
    TerminateSystem,
    PauseSystem,
    ResumeSystem,
    ModifySystem,
    SystemProperties,
    EnumerateSystems,
    GrantVmAccess,
    RevokeVmAccess,
    CreateGuestStateFile,
    CreateRuntimeStateFile,
    CreateNetwork,
    OpenNetwork,
    DeleteNetwork,
    QueryNetwork,
    EnumerateNetworks,
    CreateEndpoint,
    OpenEndpoint,
    DeleteEndpoint,
    QueryEndpoint,
    EnumerateEndpoints,
    HostLock,
    FilterInterface,
    ReleaseInterface,
    Sweep,
    RefreshHairpin,
    RevokeViewerAddress,
    HardenAdapter,
    ReadAdapters,
    ReadRoutes,
    FlushNeighbours,
    OpenDisk,
}

/// How an injected failure behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The call fails with this HRESULT (a Win32 code for the disk API) and changes nothing.
    Fail(HRESULT),
    /// No answer in the caller's time; nothing changed.
    Timeout,
    /// No answer in the caller's time, but the change happened.
    TimeoutAfterApplying,
    /// The change happened and the call still reports this failure (a create that hands back a half-made system).
    FailAfterApplying(HRESULT),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub api: Api,
    pub target: String,
    pub result: HRESULT,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SysState {
    Created,
    Running,
    Paused,
    Stopped,
}

impl SysState {
    fn text(self) -> &'static str {
        match self {
            SysState::Created => "Created",
            SysState::Running => "Running",
            SysState::Paused => "Paused",
            SysState::Stopped => "Stopped",
        }
    }
}

#[derive(Clone, Debug)]
pub struct SystemView {
    pub id: String,
    pub state: SysState,
    pub doc: Value,
    /// The GPU settings of the last GPU request, if any.
    pub gpu: Option<Value>,
    pub runtime_id: String,
    /// Terminated: it keeps its id until the linger time passes.
    pub ending: bool,
    pub stuck: bool,
}

impl SystemView {
    /// The port its document names.
    pub fn endpoint(&self) -> Option<String> {
        self.doc["VirtualMachine"]["Devices"]["NetworkAdapters"]["Default"]["EndpointId"].as_str().map(str::to_ascii_lowercase)
    }
    pub fn alive(&self) -> bool {
        matches!(self.state, SysState::Running | SysState::Paused)
    }
}

#[derive(Clone, Debug)]
pub struct EndpointView {
    pub id: String,
    pub network: String,
    pub mac: String,
    pub ip: Option<String>,
}

#[derive(Clone, Debug)]
pub struct NetworkView {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub subnet: Option<[u8; 3]>,
    pub adapter: String,
    pub luid: u64,
}

struct Sys {
    serial: u64,
    id: String,
    doc: Value,
    state: SysState,
    started_at: Option<Duration>,
    ended_at: Option<Duration>,
    stuck: bool,
    gpu: Option<Value>,
}

struct Net {
    id: String,
    name: String,
    kind: String,
    doc: Value,
    subnet: Option<[u8; 3]>,
    host_ip: Option<Ipv4Addr>,
    luid: u64,
    index: u32,
}

struct Ep {
    id: String,
    network: String,
    mac: String,
    ip: Option<String>,
    doc: Value,
}

struct Lan {
    alias: String,
    ip: Ipv4Addr,
    prefix: u8,
    luid: u64,
    index: u32,
}

struct OpResult {
    hr: HRESULT,
    doc: Option<String>,
    timed_out: bool,
}

enum Obj {
    System(u64),
    Operation(Option<OpResult>),
    Network(String),
    Endpoint(String),
    Disk(PathBuf),
}

struct State {
    now: Duration,
    linger: Duration,
    host_block: Option<String>,
    stuck_starts: u32,
    stuck_loses_guest_state: bool,
    serial: u64,
    systems: Vec<Sys>,
    handles: BTreeMap<usize, Obj>,
    next_handle: usize,
    /// Access is given to a file, not a path: it moves with the file, as an ACE in its ACL does.
    grants: Vec<(String, FileId)>,
    networks: Vec<Net>,
    endpoints: Vec<Ep>,
    lans: Vec<Lan>,
    routes: Vec<(Ipv4Addr, u8, u32)>,
    next_if: u32,
    filters: BTreeMap<u64, Kind>,
    locks: u32,
    revoked: Vec<Ipv4Addr>,
    hardened: Vec<String>,
    flushed: Vec<u32>,
    /// A differencing disk records its parent inside the file: it moves with it.
    parents: BTreeMap<FileId, PathBuf>,
    faults: Vec<(Api, u32, u32, Fault)>,
    calls: Vec<Call>,
    temp: Option<PathBuf>,
    tables: BTreeMap<usize, std::alloc::Layout>,
}

impl State {
    fn new() -> Self {
        State {
            now: Duration::from_secs(1_000),
            linger: Duration::from_secs(1),
            host_block: None,
            stuck_starts: 0,
            stuck_loses_guest_state: false,
            serial: 0,
            systems: Vec::new(),
            handles: BTreeMap::new(),
            next_handle: 1,
            grants: Vec::new(),
            networks: Vec::new(),
            endpoints: Vec::new(),
            lans: Vec::new(),
            routes: Vec::new(),
            next_if: 40,
            filters: BTreeMap::new(),
            locks: 0,
            revoked: Vec::new(),
            hardened: Vec::new(),
            flushed: Vec::new(),
            parents: BTreeMap::new(),
            faults: Vec::new(),
            calls: Vec::new(),
            temp: None,
            tables: BTreeMap::new(),
        }
    }

    fn fault(&mut self, api: Api) -> Option<Fault> {
        let i = self.faults.iter().position(|(a, _, n, _)| *a == api && *n > 0)?;
        if self.faults[i].1 > 0 {
            self.faults[i].1 -= 1;
            return None;
        }
        self.faults[i].2 -= 1;
        let f = self.faults[i].3;
        if self.faults[i].2 == 0 {
            self.faults.remove(i);
        }
        Some(f)
    }

    fn log(&mut self, api: Api, target: impl Into<String>, result: HRESULT) {
        self.calls.push(Call { api, target: target.into(), result });
    }

    fn handle(&mut self, tag: usize, obj: Obj) -> *mut c_void {
        let n = self.next_handle;
        self.next_handle += 1;
        let key = HANDLE_BASE + (n << 4) + tag;
        self.handles.insert(key, obj);
        key as *mut c_void
    }

    /// Systems whose linger time has passed are gone.
    fn purge(&mut self) {
        let (now, linger) = (self.now, self.linger);
        self.systems.retain(|s| s.ended_at.is_none_or(|t| now < t + linger));
    }

    fn system_index(&mut self, h: *const c_void) -> Result<usize, HRESULT> {
        self.purge();
        let Some(Obj::System(serial)) = self.handles.get(&(h as usize)) else { return Err(E_HANDLE) };
        let serial = *serial;
        self.systems.iter().position(|s| s.serial == serial).ok_or(HCS_E_SYSTEM_NOT_FOUND)
    }

    fn present(&mut self, id: &str) -> Option<usize> {
        self.purge();
        self.systems.iter().position(|s| s.id.eq_ignore_ascii_case(id))
    }

    fn end(&mut self, i: usize) {
        let now = self.now;
        let s = &mut self.systems[i];
        s.state = SysState::Stopped;
        s.ended_at = Some(now);
        if s.stuck && self.stuck_loses_guest_state {
            if let Some(p) = s.doc["VirtualMachine"]["GuestState"]["GuestStateFilePath"].as_str() {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    fn granted(&self, vm: &str, file: &Path) -> bool {
        let vm = vm.to_ascii_lowercase();
        file_id(file).is_some_and(|f| self.grants.iter().any(|(v, g)| *v == vm && *g == f))
    }

    fn new_interface(&mut self) -> (u64, u32) {
        self.next_if += 1;
        (0x0006_0000_0000_0000 + self.next_if as u64, self.next_if)
    }

    /// Every host adapter: alias, LUID, index, address and prefix.
    fn adapters(&self) -> Vec<(String, u64, u32, Option<Ipv4Addr>, u8)> {
        let mut out: Vec<_> = self.lans.iter().map(|l| (l.alias.clone(), l.luid, l.index, Some(l.ip), l.prefix)).collect();
        out.extend(self.networks.iter().map(|n| (format!("vEthernet ({})", n.name), n.luid, n.index, n.host_ip, 24)));
        out
    }
}

const HANDLE_BASE: usize = 0x7f5a_0000_0000;
const TAG_SYSTEM: usize = 1;
const TAG_OPERATION: usize = 3;
const TAG_NETWORK: usize = 5;
const TAG_ENDPOINT: usize = 7;
const TAG_DISK: usize = 9;

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::new());
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub type FileId = (u32, u64);

/// The volume and file index of an existing file: what stays the same when it is moved or its folder renamed.
fn file_id(p: &Path) -> Option<FileId> {
    let info = file_info(&std::fs::File::open(p).ok()?).ok()?;
    Some((info.dwVolumeSerialNumber, ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64))
}

/// Every file under the fake's folder by its id, where it is now.
fn files_now(s: &State) -> BTreeMap<FileId, PathBuf> {
    let mut out = BTreeMap::new();
    let mut todo: Vec<PathBuf> = s.temp.iter().cloned().collect();
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if let Some(id) = file_id(&p) {
                out.insert(id, p);
            }
        }
    }
    out
}

fn norm(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_ascii_lowercase()
}

fn hresult_from_win32(code: u32) -> HRESULT {
    (0x8007_0000 | (code & 0xFFFF)) as HRESULT
}

/// A text given to one of the fake's functions: null or NUL-terminated, as Windows' own ask.
fn read_wide(p: PCWSTR) -> String {
    // SAFETY: what whoever calls the fake promises.
    unsafe { text_of(p) }
}

/// A string the caller frees with LocalFree, as HCS and HCN hand them out.
fn local_wide(s: &str) -> PWSTR {
    use windows_sys::Win32::System::Memory::{LocalAlloc, LMEM_FIXED};
    let w = wide(s);
    // SAFETY: plain values.
    let p = unsafe { LocalAlloc(LMEM_FIXED, w.len() * 2) } as *mut u16;
    assert!(!p.is_null(), "LocalAlloc");
    // SAFETY: a new block with room for the text.
    unsafe { p.copy_from_nonoverlapping(w.as_ptr(), w.len()) };
    p
}

fn guid_text(g: *const GUID) -> String {
    // SAFETY: null or an id that outlives the call, as whoever calls the fake promises.
    unsafe { g.as_ref() }.map(super::net::guid_string).unwrap_or_default()
}

fn runtime_id(id: &str) -> String {
    let h = crate::wire::sha256(format!("fake-runtime-id/{}", id.to_ascii_lowercase()).as_bytes());
    super::net::guid_string(&GUID::from_u128(u128::from_be_bytes(h[..16].try_into().unwrap())))
}

fn subnet_of(prefix: &str) -> Option<[u8; 3]> {
    let (addr, _) = prefix.split_once('/')?;
    let o = addr.parse::<Ipv4Addr>().ok()?.octets();
    Some([o[0], o[1], o[2]])
}

/// The files a system's document makes it open: its disks with their parents, and its guest state files.
fn files_of(s: &State, doc: &Value) -> Vec<PathBuf> {
    let vm = &doc["VirtualMachine"];
    let mut out = Vec::new();
    if let Some(att) = vm["Devices"]["Scsi"]["Primary"]["Attachments"].as_object() {
        for a in att.values() {
            if let Some(p) = a["Path"].as_str() {
                out.extend(chain_of(s, Path::new(p)));
            }
        }
    }
    for k in ["GuestStateFilePath", "RuntimeStateFilePath"] {
        if let Some(p) = vm["GuestState"][k].as_str() {
            out.push(PathBuf::from(p));
        }
    }
    out
}

fn chain_of(s: &State, disk: &Path) -> Vec<PathBuf> {
    let mut chain = vec![disk.to_path_buf()];
    while let Some(p) = file_id(chain.last().unwrap()).and_then(|id| s.parents.get(&id)) {
        if chain.len() > 64 {
            break;
        }
        chain.push(p.clone());
    }
    chain
}

fn error_doc(hr: HRESULT, what: &str) -> String {
    json!({ "Error": hr, "ErrorMessage": format!("{what} (fake 0x{:08X})", hr as u32) }).to_string()
}

fn op_ok(doc: Option<String>) -> OpResult {
    OpResult { hr: 0, doc, timed_out: false }
}

fn op_err(hr: HRESULT, what: &str) -> OpResult {
    OpResult { hr, doc: Some(error_doc(hr, what)), timed_out: false }
}

/// One asynchronous HCS call: its result goes into the operation, and the call itself is accepted.
fn hcs_call(op: *mut c_void, api: Api, target: &str, apply: impl FnOnce(&mut State) -> OpResult) -> HRESULT {
    with(|s| {
        if !matches!(s.handles.get(&(op as usize)), Some(Obj::Operation(None))) {
            s.log(api, target, E_HANDLE);
            return E_HANDLE;
        }
        let result = match s.fault(api) {
            None => apply(s),
            Some(Fault::Fail(hr)) => op_err(hr, &format!("{api:?} failed")),
            Some(Fault::Timeout) => OpResult { hr: HCS_E_OPERATION_TIMEOUT, doc: None, timed_out: true },
            Some(Fault::TimeoutAfterApplying) => {
                let _ = apply(s);
                OpResult { hr: HCS_E_OPERATION_TIMEOUT, doc: None, timed_out: true }
            }
            Some(Fault::FailAfterApplying(hr)) => {
                let _ = apply(s);
                op_err(hr, &format!("{api:?} failed"))
            }
        };
        s.log(api, target, result.hr);
        s.handles.insert(op as usize, Obj::Operation(Some(result)));
        0
    })
}

/// A synchronous call that can be made to fail.
fn sync_call(api: Api, target: &str, apply: impl FnOnce(&mut State) -> HRESULT) -> HRESULT {
    with(|s| {
        let hr = match s.fault(api) {
            None => apply(s),
            Some(Fault::Fail(hr)) | Some(Fault::FailAfterApplying(hr)) => hr,
            Some(Fault::Timeout) | Some(Fault::TimeoutAfterApplying) => HCS_E_OPERATION_TIMEOUT,
        };
        s.log(api, target, hr);
        hr
    })
}

fn properties(s: &Sys, stats: bool, now: Duration) -> Value {
    let mut v = json!({ "Id": s.id, "SystemType": "VirtualMachine", "Name": s.id, "Owner": s.doc["Owner"], "RuntimeId": runtime_id(&s.id), "State": s.state.text() });
    if stats {
        let runtime = match (s.state, s.started_at) {
            (SysState::Running | SysState::Paused, Some(_)) if s.stuck => 200_000u64,
            (SysState::Running | SysState::Paused, Some(t)) => (now.saturating_sub(t).as_nanos() / 100) as u64,
            _ => 0,
        };
        v["Statistics"] = json!({ "Processor": { "TotalRuntime100ns": runtime } });
    }
    v
}

fn set_record(record: *mut PWSTR, hr: HRESULT, what: &str) {
    if record.is_null() {
        return;
    }
    // SAFETY: a pointer for the text, as whoever calls the fake promises; not null (checked above).
    unsafe { *record = if hr < 0 { local_wide(&json!({ "Error": format!("{what} (fake)"), "ErrorCode": hr }).to_string()) } else { std::ptr::null_mut() } };
}

/// The fake's functions under the names platform.rs re-exports.
pub mod ffi {
    #![allow(non_snake_case, clippy::missing_safety_doc)]

    use super::*;
    use windows_sys::Win32::Foundation::{BOOL, ERROR_BUFFER_OVERFLOW, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_NOT_SUPPORTED, ERROR_SUCCESS, ERROR_VHD_INVALID_TYPE, HANDLE, WIN32_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{GET_ADAPTERS_ADDRESSES_FLAGS, IP_ADAPTER_ADDRESSES_LH, IP_ADAPTER_UNICAST_ADDRESS_LH, MIB_IPFORWARD_ROW2, MIB_IPFORWARD_TABLE2};
    use windows_sys::Win32::Networking::WinSock::{ADDRESS_FAMILY, AF_INET, SOCKADDR, SOCKADDR_IN};
    use windows_sys::Win32::Storage::Vhd::{GET_VIRTUAL_DISK_INFO, GET_VIRTUAL_DISK_INFO_PARENT_LOCATION, OPEN_VIRTUAL_DISK_FLAG, OPEN_VIRTUAL_DISK_PARAMETERS, VIRTUAL_DISK_ACCESS_MASK, VIRTUAL_STORAGE_TYPE};
    use windows_sys::Win32::System::HostComputeSystem::{HCS_OPERATION, HCS_OPERATION_COMPLETION, HCS_SYSTEM};

    pub use super::clock::{sleep, Instant};

    // --- Host Compute Service ---

    pub unsafe fn HcsCreateOperation(_context: *const c_void, _callback: HCS_OPERATION_COMPLETION) -> HCS_OPERATION {
        with(|s| s.handle(TAG_OPERATION, Obj::Operation(None)))
    }

    pub unsafe fn HcsCloseOperation(operation: HCS_OPERATION) {
        with(|s| {
            s.handles.remove(&(operation as usize));
        })
    }

    pub unsafe fn HcsWaitForOperationResult(operation: HCS_OPERATION, timeoutms: u32, resultdocument: *mut PWSTR) -> HRESULT {
        with(|s| {
            if !resultdocument.is_null() {
                *resultdocument = std::ptr::null_mut();
            }
            let Some(Obj::Operation(result)) = s.handles.get(&(operation as usize)) else { return E_HANDLE };
            let Some(r) = result else { return HCS_E_OPERATION_NOT_STARTED };
            let (hr, doc, timed_out) = (r.hr, r.doc.clone(), r.timed_out);
            if timed_out {
                s.now += Duration::from_millis(timeoutms as u64);
            }
            if let (Some(d), false) = (doc, resultdocument.is_null()) {
                *resultdocument = local_wide(&d);
            }
            hr
        })
    }

    pub unsafe fn HcsCreateComputeSystem(id: PCWSTR, configuration: PCWSTR, operation: HCS_OPERATION, _sd: *const windows_sys::Win32::Security::SECURITY_DESCRIPTOR, computesystem: *mut HCS_SYSTEM) -> HRESULT {
        let (id, config) = (read_wide(id), read_wide(configuration));
        *computesystem = std::ptr::null_mut();
        hcs_call(operation, Api::CreateSystem, &id.clone(), |s| {
            if s.present(&id).is_some() {
                return op_err(HCS_E_SYSTEM_ALREADY_EXISTS, &format!("{id} already exists"));
            }
            let Ok(doc) = serde_json::from_str::<Value>(&config) else { return op_err(HCS_E_INVALID_JSON, "the document is not JSON") };
            if !doc["VirtualMachine"].is_object() {
                return op_err(HCS_E_INVALID_JSON, "no VirtualMachine");
            }
            s.serial += 1;
            let serial = s.serial;
            s.systems.push(Sys { serial, id: id.clone(), doc, state: SysState::Created, started_at: None, ended_at: None, stuck: false, gpu: None });
            *computesystem = s.handle(TAG_SYSTEM, Obj::System(serial));
            op_ok(None)
        })
    }

    pub unsafe fn HcsOpenComputeSystem(id: PCWSTR, _requestedaccess: u32, computesystem: *mut HCS_SYSTEM) -> HRESULT {
        let id = read_wide(id);
        *computesystem = std::ptr::null_mut();
        sync_call(Api::OpenSystem, &id.clone(), |s| match s.present(&id) {
            Some(i) => {
                let serial = s.systems[i].serial;
                *computesystem = s.handle(TAG_SYSTEM, Obj::System(serial));
                0
            }
            None => HCS_E_SYSTEM_NOT_FOUND,
        })
    }

    pub unsafe fn HcsCloseComputeSystem(computesystem: HCS_SYSTEM) {
        with(|s| {
            let Some(Obj::System(serial)) = s.handles.remove(&(computesystem as usize)) else { return };
            let still_open = s.handles.values().any(|o| matches!(o, Obj::System(x) if *x == serial));
            if still_open {
                return;
            }
            s.purge();
            if let Some(i) = s.systems.iter().position(|x| x.serial == serial) {
                if s.systems[i].doc["ShouldTerminateOnLastHandleClosed"] == json!(true) && s.systems[i].ended_at.is_none() {
                    s.end(i);
                }
            }
        })
    }

    fn system_call(sys: HCS_SYSTEM, op: HCS_OPERATION, api: Api, apply: impl FnOnce(&mut State, usize) -> OpResult) -> HRESULT {
        let target = with(|s| s.system_index(sys).map(|i| s.systems[i].id.clone()).unwrap_or_default());
        hcs_call(op, api, &target, |s| match s.system_index(sys) {
            Ok(i) => apply(s, i),
            Err(hr) => op_err(hr, "no such system"),
        })
    }

    pub unsafe fn HcsStartComputeSystem(computesystem: HCS_SYSTEM, operation: HCS_OPERATION, _options: PCWSTR) -> HRESULT {
        system_call(computesystem, operation, Api::StartSystem, |s, i| {
            if s.systems[i].state != SysState::Created {
                return op_err(HCS_E_INVALID_STATE, "the system is not Created");
            }
            let id = s.systems[i].id.clone();
            for f in files_of(s, &s.systems[i].doc) {
                if !f.exists() {
                    return op_err(hresult_from_win32(ERROR_FILE_NOT_FOUND), &format!("'{}' is missing", f.display()));
                }
                if !s.granted(&id, &f) {
                    return op_err(E_ACCESSDENIED, &format!("'{}': the machine has no access", f.display()));
                }
            }
            if let Some(ep) = s.systems[i].doc["VirtualMachine"]["Devices"]["NetworkAdapters"]["Default"]["EndpointId"].as_str().map(str::to_ascii_lowercase) {
                if !s.endpoints.iter().any(|e| e.id == ep) {
                    return op_err(HCN_E_ENDPOINT_NOT_FOUND, &format!("port {ep} doesn't exist"));
                }
                let serial = s.systems[i].serial;
                let taken = s.systems.iter().any(|o| {
                    o.serial != serial && o.ended_at.is_none() && matches!(o.state, SysState::Running | SysState::Paused)
                        && o.doc["VirtualMachine"]["Devices"]["NetworkAdapters"]["Default"]["EndpointId"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(&ep))
                });
                if taken {
                    return op_err(HCN_E_ENDPOINT_ALREADY_ATTACHED, &format!("port {ep} is another machine's"));
                }
            }
            let stuck = s.stuck_starts > 0;
            if stuck {
                s.stuck_starts -= 1;
            }
            let now = s.now;
            let sys = &mut s.systems[i];
            sys.state = SysState::Running;
            sys.started_at = Some(now);
            sys.stuck = stuck;
            op_ok(None)
        })
    }

    pub unsafe fn HcsShutDownComputeSystem(computesystem: HCS_SYSTEM, operation: HCS_OPERATION, _options: PCWSTR) -> HRESULT {
        system_call(computesystem, operation, Api::ShutDownSystem, |s, i| match s.systems[i].state {
            SysState::Running | SysState::Paused => {
                s.systems[i].state = SysState::Stopped;
                op_ok(None)
            }
            SysState::Stopped => op_err(HCS_E_SYSTEM_ALREADY_STOPPED, "already stopped"),
            SysState::Created => op_err(HCS_E_INVALID_STATE, "never started"),
        })
    }

    pub unsafe fn HcsTerminateComputeSystem(computesystem: HCS_SYSTEM, operation: HCS_OPERATION, _options: PCWSTR) -> HRESULT {
        system_call(computesystem, operation, Api::TerminateSystem, |s, i| {
            if s.systems[i].ended_at.is_some() {
                return op_err(HCS_E_SYSTEM_ALREADY_STOPPED, "already terminated");
            }
            s.end(i);
            op_ok(None)
        })
    }

    pub unsafe fn HcsPauseComputeSystem(computesystem: HCS_SYSTEM, operation: HCS_OPERATION, _options: PCWSTR) -> HRESULT {
        system_call(computesystem, operation, Api::PauseSystem, |s, i| match s.systems[i].state {
            SysState::Running => {
                s.systems[i].state = SysState::Paused;
                op_ok(None)
            }
            _ => op_err(HCS_E_INVALID_STATE, "not running"),
        })
    }

    pub unsafe fn HcsResumeComputeSystem(computesystem: HCS_SYSTEM, operation: HCS_OPERATION, _options: PCWSTR) -> HRESULT {
        system_call(computesystem, operation, Api::ResumeSystem, |s, i| match s.systems[i].state {
            SysState::Paused => {
                s.systems[i].state = SysState::Running;
                op_ok(None)
            }
            _ => op_err(HCS_E_INVALID_STATE, "not paused"),
        })
    }

    pub unsafe fn HcsModifyComputeSystem(computesystem: HCS_SYSTEM, operation: HCS_OPERATION, configuration: PCWSTR, _identity: HANDLE) -> HRESULT {
        let config = read_wide(configuration);
        system_call(computesystem, operation, Api::ModifySystem, |s, i| {
            if !matches!(s.systems[i].state, SysState::Running | SysState::Paused) {
                return op_err(HCS_E_INVALID_STATE, "not running");
            }
            let Ok(req) = serde_json::from_str::<Value>(&config) else { return op_err(HCS_E_INVALID_JSON, "the request is not JSON") };
            let path = req["ResourcePath"].as_str().unwrap_or_default().to_string();
            if path == "VirtualMachine/ComputeTopology/Gpu" {
                s.systems[i].gpu = Some(req["Settings"].clone());
                return op_ok(None);
            }
            if let Some(slot) = path.strip_prefix("VirtualMachine/Devices/Scsi/Primary/Attachments/") {
                let id = s.systems[i].id.clone();
                match req["RequestType"].as_str() {
                    Some("Add") => {
                        let disk = PathBuf::from(req["Settings"]["Path"].as_str().unwrap_or_default());
                        for f in chain_of(s, &disk) {
                            if !s.granted(&id, &f) {
                                return op_err(E_ACCESSDENIED, &format!("'{}': the machine has no access", f.display()));
                            }
                        }
                        s.systems[i].doc["VirtualMachine"]["Devices"]["Scsi"]["Primary"]["Attachments"][slot] = req["Settings"].clone();
                    }
                    Some("Remove") => {
                        if let Some(a) = s.systems[i].doc["VirtualMachine"]["Devices"]["Scsi"]["Primary"]["Attachments"].as_object_mut() {
                            a.remove(slot);
                        }
                    }
                    _ => return op_err(HCS_E_INVALID_JSON, "unknown request type"),
                }
                return op_ok(None);
            }
            op_err(HCS_E_INVALID_JSON, &format!("unknown resource {path}"))
        })
    }

    pub unsafe fn HcsGetComputeSystemProperties(computesystem: HCS_SYSTEM, operation: HCS_OPERATION, propertyquery: PCWSTR) -> HRESULT {
        let query = read_wide(propertyquery);
        system_call(computesystem, operation, Api::SystemProperties, |s, i| {
            let stats = serde_json::from_str::<Value>(&query).ok().and_then(|q| q["PropertyTypes"].as_array().cloned()).is_some_and(|t| t.iter().any(|x| x == "Statistics"));
            op_ok(Some(properties(&s.systems[i], stats, s.now).to_string()))
        })
    }

    pub unsafe fn HcsEnumerateComputeSystems(_query: PCWSTR, operation: HCS_OPERATION) -> HRESULT {
        hcs_call(operation, Api::EnumerateSystems, "", |s| {
            s.purge();
            let now = s.now;
            let all: Vec<Value> = s.systems.iter().map(|x| properties(x, false, now)).collect();
            op_ok(Some(Value::Array(all).to_string()))
        })
    }

    pub unsafe fn HcsGrantVmAccess(vmid: PCWSTR, filepath: PCWSTR) -> HRESULT {
        let (vm, file) = (read_wide(vmid), PathBuf::from(read_wide(filepath)));
        sync_call(Api::GrantVmAccess, &file.display().to_string(), |s| {
            let Some(id) = file_id(&file) else { return hresult_from_win32(ERROR_FILE_NOT_FOUND) };
            if !s.granted(&vm, &file) {
                s.grants.push((vm.to_ascii_lowercase(), id));
            }
            0
        })
    }

    pub unsafe fn HcsRevokeVmAccess(vmid: PCWSTR, filepath: PCWSTR) -> HRESULT {
        let (vm, file) = (read_wide(vmid), PathBuf::from(read_wide(filepath)));
        sync_call(Api::RevokeVmAccess, &file.display().to_string(), |s| {
            let Some(id) = file_id(&file) else { return hresult_from_win32(ERROR_FILE_NOT_FOUND) };
            let v = vm.to_ascii_lowercase();
            s.grants.retain(|(a, b)| !(*a == v && *b == id));
            0
        })
    }

    fn create_state_file(api: Api, path: PCWSTR) -> HRESULT {
        let file = PathBuf::from(read_wide(path));
        sync_call(api, &file.display().to_string(), |_| {
            if file.exists() {
                return hresult_from_win32(80);
            }
            match std::fs::write(&file, b"fake guest state") {
                Ok(()) => 0,
                Err(e) => hresult_from_win32(e.raw_os_error().unwrap_or(5) as u32),
            }
        })
    }

    pub unsafe fn HcsCreateEmptyGuestStateFile(gueststatefilepath: PCWSTR) -> HRESULT {
        create_state_file(Api::CreateGuestStateFile, gueststatefilepath)
    }

    pub unsafe fn HcsCreateEmptyRuntimeStateFile(runtimestatefilepath: PCWSTR) -> HRESULT {
        create_state_file(Api::CreateRuntimeStateFile, runtimestatefilepath)
    }

    // --- Host Compute Network ---

    pub unsafe fn HcnCreateNetwork(id: *const GUID, settings: PCWSTR, network: *mut *mut c_void, errorrecord: *mut PWSTR) -> HRESULT {
        let (id, settings) = (guid_text(id), read_wide(settings));
        *network = std::ptr::null_mut();
        let hr = sync_call(Api::CreateNetwork, &id.clone(), |s| {
            if s.networks.iter().any(|n| n.id == id) {
                return HCN_E_NETWORK_ALREADY_EXISTS;
            }
            let Ok(doc) = serde_json::from_str::<Value>(&settings) else { return HCN_E_INVALID_JSON };
            let kind = doc["Type"].as_str().unwrap_or_default().to_string();
            let name = doc["Name"].as_str().unwrap_or_default().to_string();
            let subnet = doc["Ipams"][0]["Subnets"][0]["IpAddressPrefix"].as_str().and_then(subnet_of);
            let host_ip = match kind.as_str() {
                "ICS" => doc["Ipams"][0]["Subnets"][0]["Routes"][0]["NextHop"].as_str().and_then(|a| a.parse().ok()),
                _ => subnet.map(|n| Ipv4Addr::new(n[0], n[1], n[2], 1)),
            };
            let (luid, index) = s.new_interface();
            s.networks.push(Net { id: id.clone(), name, kind, doc, subnet, host_ip, luid, index });
            *network = s.handle(TAG_NETWORK, Obj::Network(id.clone()));
            0
        });
        set_record(errorrecord, hr, "create network");
        hr
    }

    pub unsafe fn HcnOpenNetwork(id: *const GUID, network: *mut *mut c_void, errorrecord: *mut PWSTR) -> HRESULT {
        let id = guid_text(id);
        *network = std::ptr::null_mut();
        let hr = sync_call(Api::OpenNetwork, &id.clone(), |s| {
            if !s.networks.iter().any(|n| n.id == id) {
                return HCN_E_NETWORK_NOT_FOUND;
            }
            *network = s.handle(TAG_NETWORK, Obj::Network(id.clone()));
            0
        });
        set_record(errorrecord, hr, "open network");
        hr
    }

    pub unsafe fn HcnCloseNetwork(network: *const c_void) -> HRESULT {
        with(|s| match s.handles.remove(&(network as usize)) {
            Some(Obj::Network(_)) => 0,
            _ => E_HANDLE,
        })
    }

    pub unsafe fn HcnQueryNetworkProperties(network: *const c_void, _query: PCWSTR, properties: *mut PWSTR, errorrecord: *mut PWSTR) -> HRESULT {
        *properties = std::ptr::null_mut();
        let hr = sync_call(Api::QueryNetwork, "", |s| {
            let Some(Obj::Network(id)) = s.handles.get(&(network as usize)) else { return E_HANDLE };
            let Some(n) = s.networks.iter().find(|n| n.id == *id) else { return HCN_E_NETWORK_NOT_FOUND };
            let mut doc = n.doc.clone();
            doc["ID"] = json!(n.id.to_ascii_uppercase());
            *properties = local_wide(&doc.to_string());
            0
        });
        set_record(errorrecord, hr, "query network");
        hr
    }

    pub unsafe fn HcnDeleteNetwork(id: *const GUID, errorrecord: *mut PWSTR) -> HRESULT {
        let id = guid_text(id);
        let hr = sync_call(Api::DeleteNetwork, &id.clone(), |s| {
            let Some(i) = s.networks.iter().position(|n| n.id == id) else { return HCN_E_NETWORK_NOT_FOUND };
            if s.endpoints.iter().any(|e| e.network == id) {
                return HCN_E_ENTITY_HAS_REFERENCES;
            }
            s.networks.remove(i);
            0
        });
        set_record(errorrecord, hr, "delete network");
        hr
    }

    pub unsafe fn HcnEnumerateNetworks(_query: PCWSTR, networks: *mut PWSTR, errorrecord: *mut PWSTR) -> HRESULT {
        *networks = std::ptr::null_mut();
        let hr = sync_call(Api::EnumerateNetworks, "", |s| {
            let ids: Vec<String> = s.networks.iter().map(|n| n.id.to_ascii_uppercase()).collect();
            *networks = local_wide(&json!(ids).to_string());
            0
        });
        set_record(errorrecord, hr, "enumerate networks");
        hr
    }

    pub unsafe fn HcnCreateEndpoint(network: *const c_void, id: *const GUID, settings: PCWSTR, endpoint: *mut *mut c_void, errorrecord: *mut PWSTR) -> HRESULT {
        let (id, settings) = (guid_text(id), read_wide(settings));
        *endpoint = std::ptr::null_mut();
        let hr = sync_call(Api::CreateEndpoint, &id.clone(), |s| {
            let Some(Obj::Network(net)) = s.handles.get(&(network as usize)) else { return E_HANDLE };
            let net = net.clone();
            if !s.networks.iter().any(|n| n.id == net) {
                return HCN_E_NETWORK_NOT_FOUND;
            }
            if s.endpoints.iter().any(|e| e.id == id) {
                return HCN_E_PORT_ALREADY_EXISTS;
            }
            let Ok(doc) = serde_json::from_str::<Value>(&settings) else { return HCN_E_INVALID_JSON };
            if !doc["HostComputeNetwork"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&net)) {
                return HCN_E_INVALID_NETWORK;
            }
            let ip = doc["IpConfigurations"][0]["IpAddress"].as_str().map(String::from);
            let mac = doc["MacAddress"].as_str().unwrap_or_default().to_string();
            let mut stored = doc.clone();
            stored["ID"] = json!(id.to_ascii_uppercase());
            stored["HostComputeNetwork"] = json!(net.to_ascii_uppercase());
            s.endpoints.push(Ep { id: id.clone(), network: net, mac, ip, doc: stored });
            *endpoint = s.handle(TAG_ENDPOINT, Obj::Endpoint(id.clone()));
            0
        });
        set_record(errorrecord, hr, "create endpoint");
        hr
    }

    pub unsafe fn HcnOpenEndpoint(id: *const GUID, endpoint: *mut *mut c_void, errorrecord: *mut PWSTR) -> HRESULT {
        let id = guid_text(id);
        *endpoint = std::ptr::null_mut();
        let hr = sync_call(Api::OpenEndpoint, &id.clone(), |s| {
            if !s.endpoints.iter().any(|e| e.id == id) {
                return HCN_E_ENDPOINT_NOT_FOUND;
            }
            *endpoint = s.handle(TAG_ENDPOINT, Obj::Endpoint(id.clone()));
            0
        });
        set_record(errorrecord, hr, "open endpoint");
        hr
    }

    pub unsafe fn HcnCloseEndpoint(endpoint: *const c_void) -> HRESULT {
        with(|s| match s.handles.remove(&(endpoint as usize)) {
            Some(Obj::Endpoint(_)) => 0,
            _ => E_HANDLE,
        })
    }

    pub unsafe fn HcnQueryEndpointProperties(endpoint: *const c_void, _query: PCWSTR, properties: *mut PWSTR, errorrecord: *mut PWSTR) -> HRESULT {
        *properties = std::ptr::null_mut();
        let hr = sync_call(Api::QueryEndpoint, "", |s| {
            let Some(Obj::Endpoint(id)) = s.handles.get(&(endpoint as usize)) else { return E_HANDLE };
            let Some(e) = s.endpoints.iter().find(|e| e.id == *id) else { return HCN_E_ENDPOINT_NOT_FOUND };
            *properties = local_wide(&e.doc.to_string());
            0
        });
        set_record(errorrecord, hr, "query endpoint");
        hr
    }

    pub unsafe fn HcnDeleteEndpoint(id: *const GUID, errorrecord: *mut PWSTR) -> HRESULT {
        let id = guid_text(id);
        let hr = sync_call(Api::DeleteEndpoint, &id.clone(), |s| {
            let Some(i) = s.endpoints.iter().position(|e| e.id == id) else { return HCN_E_ENDPOINT_NOT_FOUND };
            s.endpoints.remove(i);
            0
        });
        set_record(errorrecord, hr, "delete endpoint");
        hr
    }

    pub unsafe fn HcnEnumerateEndpoints(_query: PCWSTR, endpoints: *mut PWSTR, errorrecord: *mut PWSTR) -> HRESULT {
        *endpoints = std::ptr::null_mut();
        let hr = sync_call(Api::EnumerateEndpoints, "", |s| {
            let ids: Vec<String> = s.endpoints.iter().map(|e| e.id.to_ascii_uppercase()).collect();
            *endpoints = local_wide(&json!(ids).to_string());
            0
        });
        set_record(errorrecord, hr, "enumerate endpoints");
        hr
    }

    // --- The host's adapters, routes and neighbours ---

    fn align(n: usize) -> usize {
        (n + 15) & !15
    }

    pub unsafe fn GetAdaptersAddresses(family: u32, _flags: GET_ADAPTERS_ADDRESSES_FLAGS, _reserved: *const c_void, adapteraddresses: *mut IP_ADAPTER_ADDRESSES_LH, sizepointer: *mut u32) -> u32 {
        let rc = sync_call(Api::ReadAdapters, "", |_| 0);
        if rc != 0 {
            return rc as u32;
        }
        let adapters: Vec<_> = with(|s| s.adapters()).into_iter().filter(|a| a.3.is_some()).collect();
        if family != AF_INET as u32 || adapters.is_empty() {
            return 232;
        }
        let one = align(std::mem::size_of::<IP_ADAPTER_ADDRESSES_LH>()) + align(std::mem::size_of::<IP_ADAPTER_UNICAST_ADDRESS_LH>()) + align(std::mem::size_of::<SOCKADDR_IN>()) + align(2 * 64);
        let need = one * adapters.len() + 16;
        if (*sizepointer as usize) < need {
            *sizepointer = need as u32;
            return ERROR_BUFFER_OVERFLOW;
        }
        std::ptr::write_bytes(adapteraddresses as *mut u8, 0, need);
        let base = adapteraddresses as *mut u8;
        let mut prev: *mut IP_ADAPTER_ADDRESSES_LH = std::ptr::null_mut();
        for (k, (alias, _luid, index, ip, prefix)) in adapters.iter().enumerate() {
            let at = base.add(k * one);
            let a = at as *mut IP_ADAPTER_ADDRESSES_LH;
            let u = at.add(align(std::mem::size_of::<IP_ADAPTER_ADDRESSES_LH>())) as *mut IP_ADAPTER_UNICAST_ADDRESS_LH;
            let sa = (u as *mut u8).add(align(std::mem::size_of::<IP_ADAPTER_UNICAST_ADDRESS_LH>())) as *mut SOCKADDR_IN;
            let name = (sa as *mut u8).add(align(std::mem::size_of::<SOCKADDR_IN>())) as *mut u16;
            let w: Vec<u16> = alias.encode_utf16().take(63).chain(Some(0)).collect();
            std::ptr::copy_nonoverlapping(w.as_ptr(), name, w.len());
            (*sa).sin_family = AF_INET;
            (*sa).sin_addr.S_un.S_addr = u32::from(ip.unwrap()).to_be();
            (*u).Address.lpSockaddr = sa as *mut SOCKADDR;
            (*u).Address.iSockaddrLength = std::mem::size_of::<SOCKADDR_IN>() as i32;
            (*u).OnLinkPrefixLength = *prefix;
            (*a).Anonymous1.Anonymous.IfIndex = *index;
            (*a).FriendlyName = name;
            (*a).FirstUnicastAddress = u;
            if !prev.is_null() {
                (*prev).Next = a;
            }
            prev = a;
        }
        ERROR_SUCCESS
    }

    pub unsafe fn GetIpForwardTable2(family: ADDRESS_FAMILY, table: *mut *mut MIB_IPFORWARD_TABLE2) -> WIN32_ERROR {
        if family != AF_INET {
            return ERROR_NOT_SUPPORTED;
        }
        let rc = sync_call(Api::ReadRoutes, "", |_| 0);
        if rc != 0 {
            return rc as u32;
        }
        with(|s| {
            let mut rows: Vec<(Ipv4Addr, u8, u32, u64)> = Vec::new();
            for (_, luid, index, ip, prefix) in s.adapters() {
                if let Some(ip) = ip {
                    let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix as u32) };
                    rows.push((Ipv4Addr::from(u32::from(ip) & mask), prefix, index, luid));
                    rows.push((ip, 32, index, luid));
                }
            }
            rows.extend(s.routes.iter().map(|(d, l, i)| (*d, *l, *i, 0)));
            rows.push((Ipv4Addr::UNSPECIFIED, 0, 1, 0));
            let header = std::mem::offset_of!(MIB_IPFORWARD_TABLE2, Table);
            let size = header + std::mem::size_of::<MIB_IPFORWARD_ROW2>() * rows.len().max(1);
            let layout = std::alloc::Layout::from_size_align(size, std::mem::align_of::<MIB_IPFORWARD_TABLE2>()).unwrap();
            let p = std::alloc::alloc_zeroed(layout) as *mut MIB_IPFORWARD_TABLE2;
            (*p).NumEntries = rows.len() as u32;
            let first = (p as *mut u8).add(header) as *mut MIB_IPFORWARD_ROW2;
            for (k, (dest, len, index, luid)) in rows.iter().enumerate() {
                let r = &mut *first.add(k);
                r.InterfaceIndex = *index;
                r.InterfaceLuid.Value = *luid;
                r.DestinationPrefix.PrefixLength = *len;
                r.DestinationPrefix.Prefix.si_family = AF_INET;
                r.DestinationPrefix.Prefix.Ipv4.sin_addr.S_un.S_addr = u32::from(*dest).to_be();
            }
            s.tables.insert(p as usize, layout);
            *table = p;
            ERROR_SUCCESS
        })
    }

    pub unsafe fn FreeMibTable(memory: *const c_void) {
        if let Some(layout) = with(|s| s.tables.remove(&(memory as usize))) {
            std::alloc::dealloc(memory as *mut u8, layout);
        }
    }

    pub unsafe fn FlushIpNetTable2(_family: ADDRESS_FAMILY, interfaceindex: u32) -> WIN32_ERROR {
        let hr = sync_call(Api::FlushNeighbours, &interfaceindex.to_string(), |s| {
            s.flushed.push(interfaceindex);
            0
        });
        if hr < 0 { (hr as u32) & 0xFFFF } else { ERROR_SUCCESS }
    }

    // --- Virtual disks: a file is a disk; its parent is what the test set ---

    pub unsafe fn OpenVirtualDisk(_t: *const VIRTUAL_STORAGE_TYPE, path: PCWSTR, _mask: VIRTUAL_DISK_ACCESS_MASK, _flags: OPEN_VIRTUAL_DISK_FLAG, _params: *const OPEN_VIRTUAL_DISK_PARAMETERS, handle: *mut HANDLE) -> WIN32_ERROR {
        let file = PathBuf::from(read_wide(path));
        *handle = std::ptr::null_mut();
        let hr = sync_call(Api::OpenDisk, &file.display().to_string(), |s| {
            if !file.is_file() {
                return ERROR_FILE_NOT_FOUND as HRESULT;
            }
            *handle = s.handle(TAG_DISK, Obj::Disk(file.clone()));
            0
        });
        hr as u32
    }

    pub unsafe fn GetVirtualDiskInformation(virtualdiskhandle: HANDLE, virtualdiskinfosize: *mut u32, virtualdiskinfo: *mut GET_VIRTUAL_DISK_INFO, _sizeused: *mut u32) -> WIN32_ERROR {
        let Some(file) = with(|s| match s.handles.get(&(virtualdiskhandle as usize)) {
            Some(Obj::Disk(p)) => Some(p.clone()),
            _ => None,
        }) else {
            return 6;
        };
        if (*virtualdiskinfo).Version != GET_VIRTUAL_DISK_INFO_PARENT_LOCATION {
            return ERROR_NOT_SUPPORTED;
        }
        let Some(parent) = file_id(&file).and_then(|id| with(|s| s.parents.get(&id).cloned())) else { return ERROR_VHD_INVALID_TYPE };
        let list: Vec<u16> = format!(r"..\{}", parent.file_name().unwrap_or_default().to_string_lossy()).encode_utf16().chain(Some(0)).chain(parent.as_os_str().to_string_lossy().encode_utf16()).chain([0, 0]).collect();
        let start = std::ptr::addr_of_mut!((*virtualdiskinfo).Anonymous.ParentLocation.ParentLocationBuffer) as *mut u16;
        let need = (start as usize - virtualdiskinfo as usize) + list.len() * 2;
        if (*virtualdiskinfosize as usize) < need {
            *virtualdiskinfosize = need as u32;
            return ERROR_INSUFFICIENT_BUFFER;
        }
        (*virtualdiskinfo).Anonymous.ParentLocation.ParentResolved = 1 as BOOL;
        std::ptr::copy_nonoverlapping(list.as_ptr(), start, list.len());
        *virtualdiskinfosize = need as u32;
        ERROR_SUCCESS
    }

    pub unsafe fn CloseHandle(hobject: HANDLE) -> BOOL {
        let fake = with(|s| matches!(s.handles.get(&(hobject as usize)), Some(Obj::Disk(_))).then(|| s.handles.remove(&(hobject as usize))).is_some());
        if fake {
            return 1;
        }
        windows_sys::Win32::Foundation::CloseHandle(hobject)
    }

    // --- The host's firewall (wfp.rs) as far as the networks use it ---

    pub mod wfp {
        pub use crate::hcs::wfp::{Kind, SHARED_ADAPTER};

        use super::super::{with, Api, Fault};

        fn fails(api: Api, what: &str) -> Result<(), String> {
            with(|s| {
                let r = match s.fault(api) {
                    None => Ok(()),
                    Some(Fault::Fail(hr)) | Some(Fault::FailAfterApplying(hr)) => Err(format!("{what} failed (fake 0x{:08X})", hr as u32)),
                    Some(_) => Err(format!("{what}: no answer (fake)")),
                };
                s.log(api, what, if r.is_ok() { 0 } else { -1 });
                r
            })
        }

        pub struct HostLock(());

        impl HostLock {
            pub fn take() -> Result<HostLock, String> {
                fails(Api::HostLock, "the isolated networks' lock")?;
                with(|s| s.locks += 1);
                Ok(HostLock(()))
            }
        }

        impl Drop for HostLock {
            fn drop(&mut self) {
                with(|s| s.locks -= 1);
            }
        }

        pub fn interface_by_alias(alias: &str) -> Result<(u64, u32), String> {
            with(|s| s.adapters().into_iter().find(|a| a.0.eq_ignore_ascii_case(alias)).map(|a| (a.1, a.2))).ok_or_else(|| format!("no host adapter {alias}"))
        }

        pub fn interfaces_with(ip: &str) -> Vec<u64> {
            let Ok(want) = ip.parse::<std::net::Ipv4Addr>() else { return Vec::new() };
            with(|s| s.adapters().into_iter().filter(|a| a.3 == Some(want)).map(|a| a.1).collect())
        }

        pub fn filter_interface(luid: u64, _index: u32, kind: Kind) -> Result<(), String> {
            fails(Api::FilterInterface, &format!("filter {luid:x}"))?;
            with(|s| s.filters.insert(luid, kind));
            Ok(())
        }

        pub fn has_filters(luid: u64, kind: Kind) -> bool {
            with(|s| s.filters.get(&luid) == Some(&kind))
        }

        pub fn refresh_hairpin() -> Result<(), String> {
            fails(Api::RefreshHairpin, "hairpin")
        }

        pub fn release_interface(luid: u64) -> Result<(), String> {
            fails(Api::ReleaseInterface, &format!("release {luid:x}"))?;
            with(|s| s.filters.remove(&luid));
            Ok(())
        }

        pub fn sweep() -> Result<usize, String> {
            fails(Api::Sweep, "sweep")?;
            Ok(with(|s| {
                let live: Vec<u64> = s.adapters().into_iter().map(|a| a.1).collect();
                let before = s.filters.len();
                s.filters.retain(|l, _| live.contains(l));
                before - s.filters.len()
            }))
        }
    }

    pub fn revoke_address(ip: Ipv4Addr) -> Result<(), String> {
        with(|s| {
            let r = match s.fault(Api::RevokeViewerAddress) {
                None => Ok(()),
                Some(_) => Err("the viewer's filters couldn't be changed (fake)".to_string()),
            };
            s.log(Api::RevokeViewerAddress, ip.to_string(), if r.is_ok() { 0 } else { -1 });
            if r.is_ok() {
                s.revoked.push(ip);
            }
            r
        })
    }

    /// The adapters' hardening script: what it would change is noted; nothing runs.
    pub fn windows_powershell(script: &str) -> Result<String, String> {
        let alias = script.split("Get-NetAdapter -Name '").nth(1).and_then(|r| r.split('\'').next()).unwrap_or_default().to_string();
        with(|s| {
            let r = match s.fault(Api::HardenAdapter) {
                None => Ok("ok".to_string()),
                Some(_) => Err("powershell failed (fake)".to_string()),
            };
            s.log(Api::HardenAdapter, alias.clone(), if r.is_ok() { 0 } else { -1 });
            if r.is_ok() {
                s.hardened.push(alias);
            }
            r
        })
    }

    pub fn host_block() -> Option<String> {
        with(|s| s.host_block.clone())
    }

    pub fn private_temp() -> Result<PathBuf, String> {
        let dir = with(|s| s.temp.clone()).ok_or("the fake platform isn't installed on this thread")?.join("private-temp");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(dir)
    }
}

/// The virtual clock: `sleep` moves it, nothing waits.
pub mod clock {
    use super::with;
    use std::time::Duration;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub struct Instant(Duration);

    impl Instant {
        pub fn now() -> Instant {
            Instant(with(|s| s.now))
        }
        pub fn elapsed(&self) -> Duration {
            with(|s| s.now).saturating_sub(self.0)
        }
        pub fn duration_since(&self, earlier: Instant) -> Duration {
            self.0.saturating_sub(earlier.0)
        }
    }

    impl std::ops::Add<Duration> for Instant {
        type Output = Instant;
        fn add(self, d: Duration) -> Instant {
            Instant(self.0 + d)
        }
    }

    pub fn sleep(d: Duration) {
        with(|s| s.now += d);
    }
}

// --- What tests set and read ---

/// The platform of this thread, fresh; its temporary folder (machines' root and the service's private temp) goes when
/// it is dropped.
pub struct Fake {
    pub dir: PathBuf,
}

pub fn install() -> Fake {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("gpuvm-fake-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    with(|s| {
        *s = State::new();
        s.temp = Some(dir.clone());
    });
    Fake { dir }
}

impl Drop for Fake {
    fn drop(&mut self) {
        with(|s| *s = State::new());
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn now() -> Duration {
    with(|s| s.now)
}

pub fn advance(d: Duration) {
    with(|s| s.now += d);
}

/// How long a terminated system keeps its id.
pub fn set_linger(d: Duration) {
    with(|s| s.linger = d);
}

/// Why this host can't share its GPU (gpu_share::host_block), or None.
pub fn set_host_block(why: Option<&str>) {
    with(|s| s.host_block = why.map(String::from));
}

/// The next `n` starts stay at 0.02 s of processor time: Windows holds their GPU.
pub fn stick_next_starts(n: u32) {
    with(|s| s.stuck_starts = n);
}

/// Terminating a start that never ran takes its guest state file with it (seen on real machines).
pub fn stuck_start_loses_guest_state(on: bool) {
    with(|s| s.stuck_loses_guest_state = on);
}

/// The next `times` calls of `api` fail as `fault` says.
pub fn fail(api: Api, times: u32, fault: Fault) {
    fail_after(api, 0, times, fault);
}

/// The `times` calls of `api` after the next `skip` ones fail as `fault` says.
pub fn fail_after(api: Api, skip: u32, times: u32, fault: Fault) {
    with(|s| s.faults.push((api, skip, times, fault)));
}

pub fn clear_faults() {
    with(|s| s.faults.clear());
}

/// A system that stopped by itself (the guest shut down or crashed): it stays Stopped, holding its id.
pub fn crash(id: &str) {
    with(|s| {
        if let Some(i) = s.present(id) {
            s.systems[i].state = SysState::Stopped;
        }
    })
}

/// Another host adapter (a LAN, a VPN) with this address.
pub fn add_host_adapter(alias: &str, ip: Ipv4Addr, prefix: u8) {
    with(|s| {
        let (luid, index) = s.new_interface();
        s.lans.push(Lan { alias: alias.into(), ip, prefix, luid, index });
    })
}

/// A route the host has through some other interface (a split-tunnel VPN's network).
pub fn add_route(dest: Ipv4Addr, prefix: u8) {
    with(|s| s.routes.push((dest, prefix, 9_999)));
}

pub fn set_disk_parent(child: &Path, parent: &Path) {
    let id = file_id(child).expect("the child disk exists");
    with(|s| s.parents.insert(id, parent.to_path_buf()));
}

pub fn systems() -> Vec<SystemView> {
    with(|s| {
        s.purge();
        s.systems.iter().map(|x| SystemView { id: x.id.clone(), state: x.state, doc: x.doc.clone(), gpu: x.gpu.clone(), runtime_id: runtime_id(&x.id), ending: x.ended_at.is_some(), stuck: x.stuck }).collect()
    })
}

pub fn system(id: &str) -> Option<SystemView> {
    systems().into_iter().find(|s| s.id.eq_ignore_ascii_case(id))
}

pub fn endpoints() -> Vec<EndpointView> {
    with(|s| s.endpoints.iter().map(|e| EndpointView { id: e.id.clone(), network: e.network.clone(), mac: e.mac.clone(), ip: e.ip.clone() }).collect())
}

pub fn networks() -> Vec<NetworkView> {
    with(|s| s.networks.iter().map(|n| NetworkView { id: n.id.clone(), name: n.name.clone(), kind: n.kind.clone(), subnet: n.subnet, adapter: format!("vEthernet ({})", n.name), luid: n.luid }).collect())
}

/// The files `vm` (a system id) was given access to.
/// The files `vm` (a system id) has access to, where they are now (access to a file that is gone went with it).
pub fn grants_of(vm: &str) -> Vec<String> {
    let vm = vm.to_ascii_lowercase();
    with(|s| {
        let now = files_now(s);
        s.grants.iter().filter(|(v, _)| *v == vm).filter_map(|(_, id)| now.get(id)).map(|p| norm(p)).collect()
    })
}

/// The host's filters: by adapter name when the adapter still exists.
pub fn filters() -> Vec<(Option<String>, Kind)> {
    with(|s| {
        let adapters = s.adapters();
        s.filters.iter().map(|(luid, k)| (adapters.iter().find(|a| a.1 == *luid).map(|a| a.0.clone()), *k)).collect()
    })
}

pub fn revoked() -> Vec<Ipv4Addr> {
    with(|s| s.revoked.clone())
}

pub fn hardened() -> Vec<String> {
    with(|s| s.hardened.clone())
}

pub fn flushed() -> Vec<u32> {
    with(|s| s.flushed.clone())
}

pub fn calls() -> Vec<Call> {
    with(|s| s.calls.clone())
}

pub fn count(api: Api) -> usize {
    with(|s| s.calls.iter().filter(|c| c.api == api).count())
}

pub fn clear_calls() {
    with(|s| s.calls.clear());
}

/// Handles still open: (systems, operations, networks, endpoints, disks), and whether the networks' lock is held.
pub fn open_handles() -> ([usize; 5], bool) {
    with(|s| {
        let mut n = [0; 5];
        for o in s.handles.values() {
            n[match o {
                Obj::System(_) => 0,
                Obj::Operation(_) => 1,
                Obj::Network(_) => 2,
                Obj::Endpoint(_) => 3,
                Obj::Disk(_) => 4,
            }] += 1;
        }
        (n, s.locks > 0)
    })
}

/// The pending injected failures (a test that set one expects it used).
pub fn pending_faults() -> Vec<(Api, u32, u32, Fault)> {
    with(|s| s.faults.clone())
}

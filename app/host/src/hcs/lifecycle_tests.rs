//! The machines' lifecycle (machine.rs, net.rs, ops.rs) against the fake platform: no Hyper-V, no administrator, no
//! waiting. Run with `cargo nextest run --features fake-platform` (one process per test).

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use super::fake_platform::{self as fake, Api, Fault, SysState};
use super::machine::{self, Machine};
use super::wfp::Kind;
use super::{net, ops};

pub(super) struct Env {
    pub fake: fake::Fake,
    pub root: PathBuf,
}

pub(super) fn env() -> Env {
    let fake = fake::install();
    let root = fake.dir.join("machines");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(fake.dir.join("template.vhdx"), b"layer").unwrap();
    Env { fake, root }
}

impl Env {
    pub fn template(&self) -> PathBuf {
        self.fake.dir.join("template.vhdx")
    }

    /// A machine as `machine::create` leaves it: a disk on the template's layer, empty guest state files, its record.
    pub fn machine(&self, name: &str, isolated: bool) -> Machine {
        let dir = self.root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("disk.vhdx"), b"disk").unwrap();
        fake::set_disk_parent(&dir.join("disk.vhdx"), &self.template());
        let m = Machine {
            name: name.into(),
            dir: dir.clone(),
            memory_mb: 4096,
            cpus: 1,
            mac: net::new_mac(),
            gpu: None,
            services: Vec::new(),
            isolated,
            ip: None,
            endpoint: None,
            vm_id: None,
            system: Some(machine::new_system_id()),
            disks: Vec::new(),
            repair_off: false,
        };
        ops::create_guest_state_file(&dir.join("vm.vmgs")).unwrap();
        ops::create_runtime_state_file(&dir.join("vm.vmrs")).unwrap();
        m.save().unwrap();
        m
    }

    pub fn load(&self, name: &str) -> Machine {
        machine::load(&self.root, name).unwrap()
    }

    /// An agent registration for `m` in a folder of this test (agent.rs reads it from there).
    fn register_agent(&self, m: &mut Machine) -> PathBuf {
        let agents = crate::agent::tests::TEST_AGENTS.get_or_init(|| self.fake.dir.join("agents")).clone();
        let vm = fake_vm_id(&m.name);
        std::fs::create_dir_all(agents.join(&vm)).unwrap();
        std::fs::write(agents.join(&vm).join("agent.json"), json!({ "vmId": vm, "name": m.name, "folder": m.dir.display().to_string(), "backend": "hcs" }).to_string()).unwrap();
        m.vm_id = Some(vm.clone());
        m.save().unwrap();
        agents.join(vm)
    }
}

fn fake_vm_id(name: &str) -> String {
    let h = crate::wire::sha256(name.as_bytes());
    net::guid_string(&windows_sys::core::GUID::from_u128(u128::from_be_bytes(h[..16].try_into().unwrap())))
}

fn start(m: &mut Machine) -> machine::Started {
    machine::start(m).unwrap_or_else(|e| panic!("start {}: {e}", m.name))
}

fn system(m: &Machine) -> fake::SystemView {
    fake::system(&m.system_id()).unwrap_or_else(|| panic!("{} has no compute system", m.name))
}

fn state(m: &Machine) -> Option<SysState> {
    fake::system(&m.system_id()).filter(|s| !s.ending).map(|s| s.state)
}

fn slot_of(e: &fake::EndpointView) -> fake::NetworkView {
    fake::networks().into_iter().find(|n| n.id == e.network).expect("the port's network exists")
}

fn port(m: &Machine) -> fake::EndpointView {
    let id = m.endpoint.clone().expect("the record names a port").to_ascii_lowercase();
    fake::endpoints().into_iter().find(|e| e.id == id).expect("the port exists")
}

fn slots() -> Vec<fake::NetworkView> {
    fake::networks().into_iter().filter(|n| n.name.starts_with("GpuVM.slot")).collect()
}

fn has_filters(adapter: &str, kind: Kind) -> bool {
    fake::filters().iter().any(|(a, k)| a.as_deref() == Some(adapter) && *k == kind)
}

fn norm(p: &Path) -> String {
    p.to_string_lossy().to_ascii_lowercase()
}

/// What must hold between any two steps, whatever happened before.
pub(super) fn invariants(root: &Path) {
    let (handles, locked) = fake::open_handles();
    assert_eq!(handles, [0; 5], "handles left open: systems, operations, networks, ports, disks");
    assert!(!locked, "the isolated networks' lock is still held");
    let machines = machine::list(root);
    let systems = fake::systems();
    let endpoints = fake::endpoints();
    let networks = fake::networks();
    for (i, s) in systems.iter().enumerate() {
        assert!(!systems[i + 1..].iter().any(|o| o.id.eq_ignore_ascii_case(&s.id)), "two systems with id {}", s.id);
    }
    for m in &machines {
        let sys = systems.iter().find(|s| s.id.eq_ignore_ascii_case(&m.system_id()) && !s.ending);
        match sys {
            Some(s) if s.alive() => {
                let ep = s.endpoint().unwrap_or_else(|| panic!("{} runs without a port", m.name));
                assert_eq!(m.endpoint.as_deref().map(str::to_ascii_lowercase), Some(ep.clone()), "{}'s record names the port it runs on", m.name);
                let e = endpoints.iter().find(|e| e.id == ep).unwrap_or_else(|| panic!("{} runs on a port that doesn't exist", m.name));
                assert_eq!(e.mac, m.mac);
                let n = networks.iter().find(|n| n.id == e.network).unwrap();
                if m.isolated {
                    assert!(n.name.starts_with("GpuVM.slot"), "{} is isolated but runs on {}", m.name, n.name);
                    assert_eq!(e.ip, m.ip, "{}'s record keeps the address of its port", m.name);
                    assert_eq!(endpoints.iter().filter(|x| x.network == n.id).count(), 1, "{} shares its isolated network", m.name);
                } else {
                    assert_eq!(n.name, "GpuVM", "{} is not isolated but runs on {}", m.name, n.name);
                }
            }
            Some(_) => {}
            None => {
                assert_eq!(m.endpoint, None, "{} is off and its record still names a port", m.name);
                assert!(!endpoints.iter().any(|e| e.mac == m.mac), "{} is off and keeps a port", m.name);
            }
        }
    }
    for e in &endpoints {
        let owner = machines.iter().find(|m| m.mac == e.mac);
        assert!(owner.is_some_and(|m| systems.iter().any(|s| s.id.eq_ignore_ascii_case(&m.system_id()) && !s.ending)), "port {} belongs to no machine that holds it", e.id);
    }
    let filters = fake::filters();
    // A network with a port on it is filtered (one left by a failed start gets its filters before any port).
    for n in networks.iter().filter(|n| endpoints.iter().any(|e| e.network == n.id)) {
        let kind = if n.kind == "ICS" { Kind::Shared } else { Kind::Isolated };
        assert!(filters.iter().any(|(a, k)| a.as_deref() == Some(n.adapter.as_str()) && *k == kind), "{} has no host filters", n.adapter);
    }
    assert!(filters.iter().all(|(a, _)| a.is_some()), "filters left for an adapter that is gone");
}

// --- Start and power-off ---

#[test]
fn an_isolated_machine_starts_on_a_slot_of_its_own_and_powering_off_frees_it() {
    let env = env();
    let mut m = env.machine("m1", true);
    let started = start(&mut m);
    assert_eq!(started.gpu, Ok(()));
    drop(started);
    let s = system(&m);
    assert_eq!(s.state, SysState::Running);
    assert_eq!(s.gpu.as_ref().map(|g| g["AssignmentMode"].clone()), Some(json!("Default")), "Windows' pick of GPU");
    let saved = env.load("m1");
    assert_eq!(saved.ip.as_deref(), Some("172.29.0.2"));
    let e = port(&saved);
    let slot = slot_of(&e);
    assert_eq!((slot.name.as_str(), e.ip.as_deref()), ("GpuVM.slot0", Some("172.29.0.2")));
    assert!(has_filters(&slot.adapter, Kind::Isolated));
    assert_eq!(fake::hardened(), vec![slot.adapter.clone()], "the new slot's adapter loses what a guest could reach");
    assert_eq!(fake::revoked(), vec![Ipv4Addr::new(172, 29, 0, 2)], "a new slot's machine address had no viewer permit left");
    let doc = &s.doc["VirtualMachine"];
    assert!(doc["Devices"]["HvSocket"]["HvSocketConfig"]["ServiceTable"].get(super::relay::SERVICE).is_some(), "the relay's service for an isolated machine");
    assert_eq!(fake::grants_of(&m.system_id()).len(), 4, "disk, its template layer and both guest state files");
    invariants(&env.root);

    let mut m = env.load("m1");
    machine::power_off(&mut m).unwrap();
    assert_eq!(state(&m), None);
    assert!(fake::system(&m.system_id()).is_none(), "the system let go of its id before power_off returned");
    let saved = env.load("m1");
    assert_eq!((saved.endpoint.as_deref(), saved.ip.as_deref()), (None, Some("172.29.0.2")), "the address stays for the next start");
    assert!(fake::endpoints().is_empty());
    assert_eq!(slots().len(), 1, "the slot stays for the next isolated start");
    assert!(has_filters(&slot.adapter, Kind::Isolated), "a free slot keeps its filters");
    assert_eq!(fake::revoked().len(), 2, "no viewer keeps a way to the slot's machine address once it is off");
    assert_eq!(fake::revoked()[1], Ipv4Addr::new(172, 29, 0, 2));
    invariants(&env.root);
}

#[test]
fn a_machine_without_isolation_starts_on_the_shared_network() {
    let env = env();
    let mut m = env.machine("m1", false);
    drop(start(&mut m));
    let saved = env.load("m1");
    let e = port(&saved);
    let n = slot_of(&e);
    assert_eq!((n.name.as_str(), n.kind.as_str(), n.id.as_str()), ("GpuVM", "ICS", net::guid_string(&net::NETWORK_ID).as_str()));
    assert_eq!(saved.ip, None, "DHCP on the shared network");
    assert!(has_filters("vEthernet (GpuVM)", Kind::Shared));
    assert!(fake::hardened().contains(&"vEthernet (GpuVM)".to_string()));
    let s = system(&m);
    assert!(s.doc["VirtualMachine"]["Devices"]["HvSocket"]["HvSocketConfig"]["ServiceTable"].get(super::relay::SERVICE).is_none(), "no relay without isolation");
    invariants(&env.root);

    // A second machine finds the network and its filters as they are.
    let mut m2 = env.machine("m2", false);
    drop(start(&mut m2));
    assert_eq!(fake::networks().len(), 1);
    assert_eq!(fake::count(Api::CreateNetwork), 1);
    invariants(&env.root);
    for name in ["m1", "m2"] {
        machine::power_off(&mut env.load(name)).unwrap();
    }
    assert!(fake::endpoints().is_empty());
    assert_eq!(fake::revoked(), Vec::<Ipv4Addr>::new(), "no isolated address to take back");
    invariants(&env.root);
}

#[test]
fn a_running_machine_is_not_started_twice() {
    let env = env();
    let mut m = env.machine("m1", true);
    drop(start(&mut m));
    let creates = fake::count(Api::CreateSystem);
    let e = machine::start(&mut env.load("m1")).err().expect("a second start is refused");
    assert!(e.contains("already running"), "{e}");
    assert_eq!(fake::count(Api::CreateSystem), creates);
    assert_eq!(fake::endpoints().len(), 1);
    machine::pause(&env.load("m1"), true).unwrap();
    assert!(machine::start(&mut env.load("m1")).err().is_some_and(|e| e.contains("already running")), "nor while paused");
    invariants(&env.root);
}

#[test]
fn a_failed_start_leaves_no_port_and_no_access_behind() {
    let cases = [
        (Api::GrantVmAccess, Fault::Fail(0x80070005u32 as i32)),
        (Api::OpenDisk, Fault::Fail(2)),
        (Api::HostLock, Fault::Fail(-1)),
        // A new slot's filters are tried again for 15 s: they fail all that time.
        (Api::FilterInterface, Fault::Fail(-1)),
        (Api::CreateEndpoint, Fault::Fail(0x803B0013u32 as i32)),
        (Api::CreateSystem, Fault::Fail(0x8037010Du32 as i32)),
        (Api::CreateSystem, Fault::Timeout),
        (Api::CreateSystem, Fault::FailAfterApplying(0x80370100u32 as i32)),
        (Api::StartSystem, Fault::Fail(0x80370100u32 as i32)),
        (Api::StartSystem, Fault::Timeout),
    ];
    for isolated in [true, false] {
        for (api, fault) in cases {
            let env = env();
            let mut m = env.machine("m1", isolated);
            // HostLock: the first take is the old per-machine network's delete, whose failure the start ignores.
            let (skip, times) = match api {
                Api::HostLock => (1, 1),
                Api::FilterInterface => (0, 1_000),
                _ => (0, 1),
            };
            fake::fail_after(api, skip, times, fault);
            let r = machine::start(&mut m);
            let what = format!("isolated {isolated}, {api:?} {fault:?}");
            assert!(r.is_err(), "{what}: the start succeeded");
            drop(r);
            assert!(fake::calls().iter().any(|c| c.api == api && c.result != 0), "{what}: the failure was never reached");
            fake::clear_faults();
            assert!(fake::endpoints().is_empty(), "{what}: a port stayed");
            assert!(fake::grants_of(&m.system_id()).is_empty(), "{what}: access stayed: {:?}", fake::grants_of(&m.system_id()));
            assert_eq!(env.load("m1").endpoint, None, "{what}: the record names a port");
            assert!(state(&m).is_none_or(|s| s == SysState::Stopped) && !fake::systems().iter().any(|s| s.alive()), "{what}: a system runs");
            invariants(&env.root);
            // Nothing of it stops the next start.
            let mut m = env.load("m1");
            drop(machine::start(&mut m).unwrap_or_else(|e| panic!("{what}: the next start: {e}")));
            assert_eq!(state(&m), Some(SysState::Running), "{what}");
            invariants(&env.root);
        }
    }
}

// machine.rs:367-369 takes the port a stopped system left (`m.endpoint.take()`) and deletes it, but the record is saved
// only after the access and the new port are made: when either fails, the record keeps naming the deleted port.
#[test]
fn a_failed_start_after_the_machine_stopped_by_itself_forgets_its_deleted_port() {
    for api in [Api::GrantVmAccess, Api::CreateEndpoint] {
        let env = env();
        let mut m = env.machine("m1", true);
        drop(start(&mut m));
        fake::crash(&m.system_id());
        fake::fail(api, 1_000, Fault::Fail(0x80004005u32 as i32));
        assert!(machine::start(&mut env.load("m1")).is_err());
        fake::clear_faults();
        assert!(fake::endpoints().is_empty(), "{api:?}: the old port was deleted");
        assert_eq!(env.load("m1").endpoint, None, "{api:?}: the record still names the deleted port");
    }
}

#[test]
fn a_half_made_system_is_ended_so_its_id_is_free_again() {
    let env = env();
    let mut m = env.machine("m1", true);
    fake::fail(Api::CreateSystem, 1, Fault::FailAfterApplying(0x8037010Du32 as i32));
    assert!(machine::start(&mut m).is_err());
    let s = fake::system(&m.system_id()).expect("HCS still holds the half-made system a moment");
    assert!(s.ending, "it was terminated");
    drop(start(&mut env.load("m1")));
    invariants(&env.root);
}

#[test]
fn a_start_after_the_machine_stopped_by_itself_ends_the_stopped_system_and_replaces_its_port() {
    let env = env();
    let mut m = env.machine("m1", true);
    drop(start(&mut m));
    let old = env.load("m1").endpoint.unwrap();
    fake::crash(&m.system_id());
    let mut m = env.load("m1");
    assert!(machine::running(&m).is_none(), "a Stopped system isn't running");
    invariants(&env.root);
    drop(start(&mut m));
    let new = env.load("m1").endpoint.unwrap();
    assert_ne!(old, new);
    assert_eq!(fake::endpoints().len(), 1, "the old port went");
    assert_eq!(state(&m), Some(SysState::Running));
    assert_eq!(env.load("m1").ip.as_deref(), Some("172.29.0.2"), "same slot");
    invariants(&env.root);
}

// --- The GPU ---

#[test]
fn a_start_whose_gpu_is_held_is_ended_and_started_again_on_the_same_slot() {
    let env = env();
    let mut m = env.machine("m1", true);
    fake::stick_next_starts(1);
    let started = start(&mut m);
    assert_eq!(started.gpu, Ok(()));
    drop(started);
    assert_eq!(fake::count(Api::CreateSystem), 2, "started again once");
    assert_eq!(fake::count(Api::ModifySystem), 2, "the GPU asked for by each start");
    let s = system(&m);
    assert!(!s.stuck && s.state == SysState::Running);
    let saved = env.load("m1");
    assert_eq!(saved.ip.as_deref(), Some("172.29.0.2"), "the same address");
    assert_eq!(fake::endpoints().len(), 1, "the first start's port went");
    assert_eq!(slots().len(), 1);
    assert_eq!(fake::count(Api::CreateEndpoint), 2);
    invariants(&env.root);
}

#[test]
fn a_start_held_every_time_gives_up_after_three_attempts_and_keeps_the_last() {
    let env = env();
    let mut m = env.machine("m1", true);
    fake::stick_next_starts(10);
    let t = fake::now();
    let started = start(&mut m);
    assert_eq!(started.gpu, Ok(()), "the GPU request itself was taken");
    drop(started);
    assert_eq!(fake::count(Api::CreateSystem), 3);
    assert!(system(&m).stuck, "the third start is kept as it is");
    assert!(fake::now() - t >= Duration::from_secs(10), "each held start is watched for 5 s before it is ended");
    invariants(&env.root);
}

#[test]
fn a_retried_start_makes_a_lost_guest_state_file_again() {
    let env = env();
    let mut m = env.machine("m1", true);
    fake::stick_next_starts(1);
    fake::stuck_start_loses_guest_state(true);
    drop(start(&mut m));
    assert!(m.dir.join("vm.vmgs").exists());
    assert_eq!(fake::count(Api::CreateGuestStateFile), 2, "made with the machine and again after the held start");
    assert_eq!(state(&m), Some(SysState::Running), "its new file was granted to it");
    invariants(&env.root);
}

#[test]
fn a_retried_start_on_the_shared_network_gets_a_new_port() {
    let env = env();
    let mut m = env.machine("m1", false);
    fake::stick_next_starts(1);
    drop(start(&mut m));
    assert_eq!(fake::count(Api::CreateEndpoint), 2);
    assert_eq!(fake::endpoints().len(), 1);
    invariants(&env.root);
}

#[test]
fn a_retried_start_whose_new_port_fails_leaves_nothing_behind() {
    let env = env();
    let mut m = env.machine("m1", true);
    fake::stick_next_starts(1);
    // The first port is made; the one for the start again fails.
    fake::fail_after(Api::CreateEndpoint, 1, 1, Fault::Fail(0x803B0013u32 as i32));
    assert!(machine::start(&mut m).is_err());
    assert!(fake::pending_faults().is_empty());
    assert!(fake::endpoints().is_empty());
    assert!(fake::grants_of(&m.system_id()).is_empty());
    assert_eq!(env.load("m1").endpoint, None);
    invariants(&env.root);
}

#[test]
fn the_gpu_request_follows_the_machine_and_the_host() {
    let env = env();
    let mut m = env.machine("nogpu", true);
    machine::set(&mut m, None, None, Some(Some(super::cli::NO_GPU.into())), None).unwrap();
    let started = start(&mut m);
    assert_eq!(started.gpu, Err("no GPU (set so)".into()));
    drop(started);
    assert_eq!(system(&m).gpu, None, "no GPU request");

    let mut m = env.machine("listed", true);
    machine::set(&mut m, None, None, Some(Some(r"\\?\PCI#VEN_10DE#GPUPARAV".into())), None).unwrap();
    drop(start(&mut m));
    let gpu = system(&m).gpu.unwrap();
    assert_eq!(gpu["AssignmentMode"], json!("List"));
    assert!(gpu["AssignmentRequest"].get(r"\\?\PCI#VEN_10DE#GPUPARAV").is_some());

    let why = crate::core::gpu_share::missing_fix(Some(crate::core::gpu_share::Build { number: 19045, revision: Some(1), server: false })).unwrap();
    fake::set_host_block(Some(&why));
    let mut m = env.machine("blocked", true);
    let started = start(&mut m);
    assert!(started.gpu.as_ref().unwrap_err().contains("CVE-2026-50382"), "the reason is named: {:?}", started.gpu);
    drop(started);
    assert_eq!(system(&m).gpu, None);
    assert_eq!(state(&m), Some(SysState::Running), "the machine still starts, without the GPU");
    fake::set_host_block(None);

    let mut m = env.machine("refused", true);
    fake::fail(Api::ModifySystem, 1, Fault::Fail(0x80070005u32 as i32));
    let started = start(&mut m);
    assert!(started.gpu.is_err());
    drop(started);
    assert_eq!(fake::count(Api::CreateSystem), 4, "a refused GPU is not a reason to start again");
    assert_eq!(state(&m), Some(SysState::Running));
    invariants(&env.root);
}

// --- Power-off ---

#[test]
fn a_power_off_that_fails_on_a_running_machine_keeps_its_port_and_filters() {
    let env = env();
    let mut m = env.machine("m1", true);
    drop(start(&mut m));
    let mut m = env.load("m1");
    let revoked = fake::revoked().len();
    fake::fail(Api::TerminateSystem, 1, Fault::Fail(0x80370105u32 as i32));
    assert!(machine::power_off(&mut m).is_err());
    assert_eq!(state(&m), Some(SysState::Running));
    let saved = env.load("m1");
    assert!(saved.endpoint.is_some(), "the record keeps its port");
    let e = port(&saved);
    assert!(has_filters(&slot_of(&e).adapter, Kind::Isolated), "still isolated");
    assert_eq!(fake::revoked().len(), revoked, "its viewer keeps its way to it");
    invariants(&env.root);
    machine::power_off(&mut env.load("m1")).unwrap();
    invariants(&env.root);
}

#[test]
fn a_power_off_of_a_machine_that_stopped_by_itself_frees_its_port() {
    let env = env();
    let mut m = env.machine("m1", true);
    drop(start(&mut m));
    fake::crash(&m.system_id());
    machine::power_off(&mut env.load("m1")).unwrap();
    assert!(fake::system(&m.system_id()).is_none());
    assert!(fake::endpoints().is_empty());
    invariants(&env.root);
}

#[test]
fn a_power_off_whose_terminate_fails_after_the_machine_stopped_still_frees_its_port() {
    let env = env();
    let mut m = env.machine("m1", true);
    drop(start(&mut m));
    fake::crash(&m.system_id());
    fake::fail(Api::TerminateSystem, 1, Fault::Fail(0x80370110u32 as i32));
    machine::power_off(&mut env.load("m1")).unwrap();
    assert!(fake::endpoints().is_empty(), "a machine that stopped is off");
    // The Stopped system still holds the id: the next start ends it first.
    assert_eq!(fake::system(&m.system_id()).map(|s| s.state), Some(SysState::Stopped));
    drop(start(&mut env.load("m1")));
    assert_eq!(state(&m), Some(SysState::Running));
    invariants(&env.root);
}

#[test]
fn a_power_off_that_times_out_but_ends_the_machine_still_frees_its_port() {
    let env = env();
    let mut m = env.machine("m1", true);
    drop(start(&mut m));
    fake::fail(Api::TerminateSystem, 1, Fault::TimeoutAfterApplying);
    machine::power_off(&mut env.load("m1")).unwrap();
    assert!(fake::endpoints().is_empty());
    assert!(fake::system(&m.system_id()).is_none());
    invariants(&env.root);
}

#[test]
fn a_power_off_of_a_machine_that_is_off_changes_nothing() {
    let env = env();
    let mut m = env.machine("m1", true);
    machine::power_off(&mut m).unwrap();
    assert_eq!(fake::count(Api::TerminateSystem), 0);
    assert!(fake::revoked().is_empty());
    invariants(&env.root);
}

#[test]
fn power_off_waits_until_the_system_lets_go_of_its_id_and_no_longer() {
    let env = env();
    fake::set_linger(Duration::from_secs(5));
    let mut m = env.machine("m1", true);
    drop(start(&mut m));
    let t = fake::now();
    machine::power_off(&mut env.load("m1")).unwrap();
    let waited = fake::now() - t;
    assert!(waited >= Duration::from_secs(5) && waited < Duration::from_secs(6), "waited {waited:?}");
    drop(start(&mut env.load("m1")));
    invariants(&env.root);

    // A system that keeps its id longer than 30 s: the wait ends at 30 s.
    fake::set_linger(Duration::from_secs(120));
    let t = fake::now();
    machine::power_off(&mut env.load("m1")).unwrap();
    let waited = fake::now() - t;
    assert!(waited >= Duration::from_secs(30) && waited < Duration::from_secs(31), "waited {waited:?}");
    assert!(fake::endpoints().is_empty(), "its port is freed anyway");
}

// --- Pause, delete, rename, set ---

#[test]
fn pause_and_resume_follow_the_machine() {
    let env = env();
    let mut m = env.machine("m1", true);
    assert!(machine::pause(&m, true).unwrap_err().contains("is off"));
    drop(start(&mut m));
    machine::pause(&m, true).unwrap();
    assert_eq!(state(&m), Some(SysState::Paused));
    assert!(machine::running(&m).is_some(), "a paused machine still counts as running");
    assert!(machine::pause(&m, true).is_err(), "already paused");
    invariants(&env.root);
    machine::pause(&m, false).unwrap();
    assert_eq!(state(&m), Some(SysState::Running));
    assert!(machine::pause(&m, false).is_err(), "not paused");
    machine::pause(&m, true).unwrap();
    machine::power_off(&mut env.load("m1")).unwrap();
    assert_eq!(state(&m), None, "a paused machine powers off");
    invariants(&env.root);
}

#[test]
fn a_running_machine_is_not_deleted_and_an_off_one_leaves_nothing() {
    let env = env();
    let shared = env.fake.dir.join("shared.vhdx");
    std::fs::write(&shared, b"data").unwrap();
    let mut m = env.machine("m1", true);
    let registration = env.register_agent(&mut m);
    machine::attach_disk(&mut m, &shared).unwrap();
    drop(start(&mut m));
    let m = env.load("m1");
    assert!(machine::delete(&m).unwrap_err().contains("is running"));
    assert!(m.dir.exists() && registration.exists());
    let mut m = env.load("m1");
    machine::power_off_to_delete(&mut m).unwrap();
    machine::delete(&m).unwrap();
    assert!(!m.dir.exists(), "its folder went");
    assert!(machine::list(&env.root).is_empty());
    assert!(fake::grants_of(&m.system_id()).is_empty(), "its access went, the shared disk's too: {:?}", fake::grants_of(&m.system_id()));
    assert!(!registration.exists(), "its agent's registration went");
    assert!(shared.exists(), "a shared disk stays");
    invariants(&env.root);
}

#[test]
fn a_deleted_machine_that_stopped_by_itself_ends_its_system_and_frees_its_port() {
    let env = env();
    let mut m = env.machine("m1", true);
    drop(start(&mut m));
    fake::crash(&m.system_id());
    machine::delete(&env.load("m1")).unwrap();
    assert!(fake::system(&m.system_id()).is_none());
    assert!(fake::endpoints().is_empty());
    assert!(fake::grants_of(&m.system_id()).is_empty());
    invariants(&env.root);
}

#[test]
fn a_renamed_machine_keeps_its_system_and_agent_and_a_running_one_is_not_renamed() {
    let env = env();
    let mut m = env.machine("m1", true);
    let registration = env.register_agent(&mut m);
    let id = m.system_id();
    drop(start(&mut m));
    assert!(machine::rename(&env.root, "m1", "m2").unwrap_err().contains("running"));
    machine::power_off(&mut env.load("m1")).unwrap();
    env.machine("taken", true);
    assert!(machine::rename(&env.root, "m1", "taken").unwrap_err().contains("already exists"));
    let renamed = machine::rename(&env.root, "m1", "m2").unwrap();
    assert_eq!((renamed.name.as_str(), renamed.system_id()), ("m2", id.clone()));
    let reg: Value = serde_json::from_str(&std::fs::read_to_string(registration.join("agent.json")).unwrap()).unwrap();
    assert_eq!(reg["name"], json!("m2"));
    assert_eq!(reg["folder"], json!(env.root.join("m2").display().to_string()));
    let mut m2 = env.load("m2");
    drop(start(&mut m2));
    assert_eq!(system(&m2).id, id, "the same compute system id, so the same agent id");
    invariants(&env.root);
}

// rename (machine.rs:738) refuses any machine whose compute system can still be opened, while the overview
// (power_state, via machine::running) shows it Off: a machine that stopped by itself, or one whose start just failed
// (its ended system lets go of the id a moment later; start's failure paths don't wait for that, machine.rs:409).
#[test]
fn a_machine_shown_off_can_be_renamed() {
    let env = env();
    let mut m = env.machine("m1", true);
    fake::fail(Api::StartSystem, 1, Fault::Fail(0x80370100u32 as i32));
    assert!(machine::start(&mut m).is_err());
    assert!(machine::running(&env.load("m1")).is_none(), "shown Off");
    machine::rename(&env.root, "m1", "m2").expect("rename right after a failed start");

    let mut m = env.load("m2");
    drop(start(&mut m));
    fake::crash(&m.system_id());
    assert!(machine::running(&env.load("m2")).is_none(), "shown Off");
    machine::rename(&env.root, "m2", "m3").expect("rename after the machine stopped by itself");
}

// A start under way holds a created system that isn't Running yet (another request can come in meanwhile).
#[test]
fn a_machine_whose_start_is_under_way_is_not_renamed() {
    let env = env();
    let m = env.machine("m1", true);
    let starting = ops::System::create(&m.system_id(), &m.spec(None).document()).unwrap();
    assert!(machine::rename(&env.root, "m1", "m2").unwrap_err().contains("starting"));
    let sys = fake::system(&m.system_id()).expect("the start's system is still there");
    assert!(sys.state == SysState::Created && !sys.ending, "the start's system is left alone");
    assert!(env.root.join("m1").exists());
    drop(starting);
}

// The app deletes a disposable machine once it is off, in another worker than the one turning it off: each read the
// machine's record before the other was done.
#[test]
fn a_power_off_that_finds_the_machine_deleted_leaves_it_deleted() {
    let env = env();
    drop(start(&mut env.machine("d1", true)));
    let mut turning_off = env.load("d1");
    let mut deleting = env.load("d1");
    machine::power_off_to_delete(&mut deleting).unwrap();
    machine::delete(&deleting).unwrap();
    let revoked = fake::revoked().len();
    fake::clear_calls();
    machine::power_off(&mut turning_off).unwrap();
    assert!(!env.root.join("d1").exists(), "nothing of the machine is written again");
    assert_eq!((fake::revoked().len(), fake::count(Api::DeleteEndpoint)), (revoked, 0), "what it held was let go once");
    invariants(&env.root);
}

#[test]
fn a_deletion_after_a_power_off_lets_go_of_nothing_twice() {
    let env = env();
    drop(start(&mut env.machine("d1", true)));
    let mut deleting = env.load("d1");
    machine::power_off(&mut env.load("d1")).unwrap();
    let revoked = fake::revoked().len();
    fake::clear_calls();
    machine::power_off_to_delete(&mut deleting).unwrap();
    assert_eq!((fake::revoked().len(), fake::count(Api::DeleteEndpoint)), (revoked, 0), "the port and address were let go by the power-off");
    machine::delete(&deleting).unwrap();
    assert!(!env.root.join("d1").exists());
    invariants(&env.root);
}

#[test]
fn set_changes_what_the_next_start_gets() {
    let env = env();
    let mut m = env.machine("m1", true);
    assert!(machine::set(&mut m, Some(512), None, None, None).is_err(), "less than 1 GB");
    assert!(machine::set(&mut m, None, Some(0), None, None).is_err());
    let cpus = 3.min(machine::max_cpus(machine::host_processors()));
    assert_eq!(machine::set(&mut m, Some(5120), Some(cpus), None, Some(false)).unwrap(), None);
    let mut m = env.load("m1");
    drop(start(&mut m));
    let doc = &system(&m).doc["VirtualMachine"]["ComputeTopology"];
    assert_eq!((doc["Memory"]["SizeInMB"].clone(), doc["Processor"]["Count"].clone()), (json!(5120), json!(cpus)));
    assert_eq!(slot_of(&port(&env.load("m1"))).name, "GpuVM", "isolation off: the shared network");
    machine::power_off(&mut env.load("m1")).unwrap();
    let mut m = env.load("m1");
    machine::set(&mut m, None, None, None, Some(true)).unwrap();
    drop(start(&mut env.load("m1")));
    assert!(slot_of(&port(&env.load("m1"))).name.starts_with("GpuVM.slot"), "isolated again at its next start");
    invariants(&env.root);
}

// --- Isolated network slots ---

#[test]
fn isolated_slots_are_reused_and_a_machine_gets_its_last_subnet_back() {
    let env = env();
    let (mut a, mut b, mut c) = (env.machine("a", true), env.machine("b", true), env.machine("c", true));
    drop(start(&mut a));
    drop(start(&mut b));
    assert_eq!((a.ip.as_deref(), b.ip.as_deref()), (Some("172.29.0.2"), Some("172.29.1.2")));
    invariants(&env.root);
    for n in ["a", "b"] {
        machine::power_off(&mut env.load(n)).unwrap();
    }
    let mut b = env.load("b");
    drop(start(&mut b));
    assert_eq!(b.ip.as_deref(), Some("172.29.1.2"), "b's last subnet first, though slot 0 is free");
    let flushed = fake::flushed().len();
    let revoked = fake::revoked().len();
    drop(start(&mut c));
    assert_eq!(c.ip.as_deref(), Some("172.29.0.2"), "c takes the free slot");
    assert_eq!(fake::flushed().len(), flushed + 1, "the slot forgot the last machine's MAC");
    assert_eq!(fake::revoked()[revoked..], [Ipv4Addr::new(172, 29, 0, 2)], "and its viewer permits");
    let mut a = env.load("a");
    drop(start(&mut a));
    assert_eq!(a.ip.as_deref(), Some("172.29.2.2"), "a's subnet is c's now: a new slot");
    assert_eq!(slots().len(), 3);
    assert_eq!(fake::count(Api::CreateNetwork), 3);
    invariants(&env.root);
}

#[test]
fn a_free_slot_that_a_host_route_now_overlaps_is_removed_and_another_is_made() {
    let env = env();
    let mut a = env.machine("a", true);
    drop(start(&mut a));
    machine::power_off(&mut env.load("a")).unwrap();
    fake::add_route(Ipv4Addr::new(172, 29, 0, 0), 16);
    let mut a = env.load("a");
    drop(start(&mut a));
    assert_eq!(a.ip.as_deref(), Some("10.229.0.2"), "a VPN's /16 covers every 172.29.x");
    assert_eq!(slots().len(), 1, "the overlapped slot went");
    assert_eq!(slots()[0].subnet, Some([10, 229, 0]));
    invariants(&env.root);
}

#[test]
fn a_host_network_keeps_new_slots_off_its_subnet() {
    let env = env();
    fake::add_host_adapter("Ethernet", Ipv4Addr::new(172, 29, 0, 20), 24);
    let mut a = env.machine("a", true);
    drop(start(&mut a));
    assert_eq!(a.ip.as_deref(), Some("172.29.1.2"));
    invariants(&env.root);
}

#[test]
fn no_subnet_is_chosen_while_the_hosts_networks_cannot_be_read() {
    for (api, isolated, what) in [(Api::ReadRoutes, true, "routes"), (Api::ReadAdapters, true, "addresses"), (Api::ReadAdapters, false, "addresses")] {
        let env = env();
        fake::add_host_adapter("Ethernet", Ipv4Addr::new(172, 29, 0, 20), 24);
        let mut m = env.machine("a", isolated);
        fake::fail(api, 1, Fault::Fail(8));
        let e = machine::start(&mut m).err().expect("it doesn't start on a guess");
        assert!(e.contains(&format!("the host's {what} couldn't be read (8)")), "{e}");
        assert_eq!(fake::networks().len(), 0, "{what}");
        drop(start(&mut env.load("a")));
        invariants(&env.root);
    }
}

#[test]
fn free_slots_stay_while_the_hosts_routes_cannot_be_read() {
    let env = env();
    let mut a = env.machine("a", true);
    drop(start(&mut a));
    machine::power_off(&mut env.load("a")).unwrap();
    fake::add_route(Ipv4Addr::new(172, 29, 0, 0), 16);
    fake::fail(Api::ReadRoutes, 1, Fault::Fail(8));
    net::tidy_slots();
    assert_eq!(slots().len(), 1);
    net::tidy_slots();
    assert_eq!(slots().len(), 0, "read again, the overlapped slot goes");
}

#[test]
fn a_port_that_could_not_be_deleted_is_deleted_by_the_next_isolated_start() {
    let env = env();
    let mut a = env.machine("a", true);
    drop(start(&mut a));
    fake::fail(Api::DeleteEndpoint, 1, Fault::Fail(0x803B002Cu32 as i32));
    machine::power_off(&mut env.load("a")).unwrap();
    assert_eq!(fake::endpoints().len(), 1, "the port stayed");
    assert_eq!(env.load("a").endpoint, None, "the record no longer names it: it is noted for later");
    let mut b = env.machine("b", true);
    drop(start(&mut b));
    assert_eq!(b.ip.as_deref(), Some("172.29.0.2"), "the noted port was deleted first, so its slot was free");
    assert_eq!(fake::endpoints().len(), 1);
    invariants(&env.root);
}

#[test]
fn free_slots_beyond_four_go_once_no_isolated_machine_runs() {
    let env = env();
    let names = ["a", "b", "c", "d", "e", "f"];
    for n in names {
        let mut m = env.machine(n, true);
        drop(start(&mut m));
    }
    assert_eq!(slots().len(), 6);
    for n in &names[1..] {
        machine::power_off(&mut env.load(n)).unwrap();
    }
    net::tidy_slots();
    assert_eq!(slots().len(), 6, "a machine runs: free slots stay");
    machine::power_off(&mut env.load("a")).unwrap();
    net::tidy_slots();
    let kept: Vec<String> = slots().into_iter().map(|s| s.name).collect();
    assert_eq!(kept, ["GpuVM.slot0", "GpuVM.slot1", "GpuVM.slot2", "GpuVM.slot3"]);
    invariants(&env.root);
}

// --- Disks and the agent's id ---

#[test]
fn a_disk_attached_to_a_running_machine_gets_access_and_loses_it_when_detached() {
    let env = env();
    let base = env.fake.dir.join("base.vhdx");
    let data = env.fake.dir.join("data.vhdx");
    std::fs::write(&base, b"base").unwrap();
    std::fs::write(&data, b"data").unwrap();
    fake::set_disk_parent(&data, &base);
    let mut m = env.machine("m1", true);
    drop(start(&mut m));
    let slot = machine::attach_disk(&mut m, &data).unwrap();
    assert_eq!(slot, 1);
    let doc = system(&m).doc;
    assert_eq!(doc["VirtualMachine"]["Devices"]["Scsi"]["Primary"]["Attachments"]["1"]["Path"].as_str().map(|p| norm(Path::new(p))), Some(norm(&data)));
    let granted = fake::grants_of(&m.system_id());
    assert!(granted.contains(&norm(&data)) && granted.contains(&norm(&base)), "the disk and its parent");
    assert!(machine::attach_disk(&mut m, &data).is_err(), "already on it");
    machine::detach_disk(&mut m, &data).unwrap();
    assert!(system(&m).doc["VirtualMachine"]["Devices"]["Scsi"]["Primary"]["Attachments"].get("1").is_none());
    let granted = fake::grants_of(&m.system_id());
    assert!(!granted.contains(&norm(&data)) && !granted.contains(&norm(&base)));
    invariants(&env.root);
}

#[test]
fn a_disk_whose_parent_is_refused_is_not_attached() {
    let env = env();
    let data = env.fake.dir.join("data.vhdx");
    std::fs::write(&data, b"data").unwrap();
    let mut m = env.machine("m1", true);
    drop(start(&mut m));
    fake::fail(Api::ModifySystem, 1, Fault::Fail(0x80070005u32 as i32));
    assert!(machine::attach_disk(&mut m, &data).is_err());
    assert!(env.load("m1").disks.is_empty());
    assert!(!fake::grants_of(&m.system_id()).contains(&norm(&data)), "its access was taken back");
    invariants(&env.root);
}

#[test]
fn learning_the_agent_id_leaves_no_system_behind() {
    let env = env();
    let m = env.machine("m1", true);
    let id = machine::learn_vm_id(&m).unwrap();
    assert!(net::parse_guid(&id).is_some());
    assert_eq!(id, machine::learn_vm_id(&m).unwrap(), "it depends only on the system id");
    fake::advance(Duration::from_secs(2));
    assert!(fake::system(&m.system_id()).is_none());
    invariants(&env.root);
}

#[test]
fn a_running_machine_s_disk_is_never_written() {
    let env = env();
    let mut m = env.machine("m1", true);
    drop(start(&mut m));
    let files = crate::core::games::Files { nvapi: None, gl: None };
    for r in [
        machine::place_games_files(&m, &files),
        machine::write_agent_file(&m, r"ProgramData\GpuVM\Agent\games.json", b"{}"),
        machine::set_gpu_paired(&m, false).map(drop),
        machine::refresh_agent(&m, Path::new(r"C:\nothing.exe")),
        machine::clear_agent(&m),
        machine::install_agent(&mut env.load("m1"), Path::new(r"C:\nothing.exe")).map(drop),
    ] {
        assert!(r.as_ref().is_err_and(|e| e.contains("is running")), "{r:?}");
    }
    assert_eq!(fake::count(Api::OpenDisk), 2, "only the start read its disk chain");
    invariants(&env.root);
}

// --- Rows of the old end-to-end suite this layer covers ---

#[test]
fn e2e_15_393_a_restart_by_turning_off_and_on_comes_back_running() {
    let env = env();
    let mut m = env.machine("m1", true);
    drop(start(&mut m));
    machine::power_off(&mut env.load("m1")).unwrap();
    drop(start(&mut env.load("m1")));
    assert_eq!(state(&m), Some(SysState::Running));
    assert_eq!(env.load("m1").ip.as_deref(), Some("172.29.0.2"));
    invariants(&env.root);
}

#[test]
fn e2e_15_404_60_104_90_10_a_destroyed_disposable_is_gone() {
    let env = env();
    let mut m = env.machine("tpl-1a2b3c", true);
    drop(start(&mut m));
    let mut m = env.load("tpl-1a2b3c");
    machine::power_off_to_delete(&mut m).unwrap();
    machine::delete(&m).unwrap();
    assert!(machine::list(&env.root).is_empty(), "the overview no longer lists it");
    assert!(fake::systems().is_empty(), "its compute system is gone");
    assert!(ops::enumerate().unwrap().is_empty());
    invariants(&env.root);
}

#[test]
fn e2e_15_412_45_142_a_machine_with_3_processors_and_5_gb_gets_them_and_the_gpu() {
    let env = env();
    let mut m = env.machine("m1", true);
    let cpus = 3.min(machine::max_cpus(machine::host_processors()));
    machine::set(&mut m, Some(5 * 1024), Some(cpus), Some(None), None).unwrap();
    drop(start(&mut m));
    let s = system(&m);
    assert_eq!(s.doc["VirtualMachine"]["ComputeTopology"]["Memory"]["SizeInMB"], json!(5120));
    assert_eq!(s.doc["VirtualMachine"]["ComputeTopology"]["Processor"]["Count"], json!(cpus));
    assert!(s.gpu.is_some(), "a GPU partition was asked for");
    invariants(&env.root);
}

#[test]
fn e2e_60_97_a_gpu_refused_by_the_host_says_why() {
    let env = env();
    let why = crate::core::gpu_share::missing_fix(Some(crate::core::gpu_share::Build { number: 19045, revision: Some(100), server: false })).unwrap();
    fake::set_host_block(Some(&why));
    let mut m = env.machine("m1", true);
    let started = start(&mut m);
    let e = started.gpu.as_ref().unwrap_err();
    assert!(e.contains("July 2026 security update") && e.contains("CVE-2026-50382") && e.contains("Windows"), "{e}");
    drop(started);
    invariants(&env.root);
}

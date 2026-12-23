//! One GpuVM machine on HCS: made from a template, started with the GPU and GpuVM's network, stopped, deleted.
//! A compute system only exists while the machine runs, so what defines the machine is its record on disk
//! (`<root>\<name>\hcs-machine.json`) and the system is created from it at every start.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::spec::{gpu_request_for, HvService, MachineSpec, Nic};
use super::{disk, net, ops, platform};

const RECORD: &str = "hcs-machine.json";

#[derive(Debug, Clone, PartialEq)]
pub struct Machine {
    pub name: String,
    pub dir: PathBuf,
    pub memory_mb: u64,
    pub cpus: u32,
    pub mac: String,
    /// Interface path of the GPU to share, or None for Windows' pick.
    pub gpu: Option<String>,
    pub services: Vec<String>,
    /// Network isolation like GpuVM's Hyper-V machines (on unless turned off): its own isolated network and the
    /// relay instead of the ICS network.
    pub isolated: bool,
    /// The machine's address on its isolated network (.2; no DHCP there, the agent sets it). Kept so the next start
    /// tries the same subnet.
    pub ip: Option<String>,
    /// The network port while the machine runs (kept so a later power-off frees it).
    pub endpoint: Option<String>,
    /// The id the host sees for the machine (its compute system's RuntimeId), once GpuVM's agent is installed.
    pub vm_id: Option<String>,
    /// The compute system's id. HCS derives the RuntimeId (the agent's machine id) from it, so it stays the same when
    /// the machine is renamed. Records made before it existed use `gpuvm-<name>`.
    pub system: Option<String>,
    /// Other disks on the machine's SCSI controller (shared disks), each at its own slot.
    pub disks: Vec<ExtraDisk>,
    /// Windows' automatic repair is known to be off in the machine's boot configuration (`boot_without_repair`).
    pub repair_off: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtraDisk {
    pub path: PathBuf,
    pub slot: u32,
}

const MAX_SLOT: u32 = 63;

fn valid_extra_disk(path: &Path) -> bool {
    path.is_absolute()
        && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("vhdx"))
        && !path.components().any(|c| matches!(c, std::path::Component::ParentDir))
}

impl Machine {
    pub fn disk(&self) -> PathBuf {
        self.dir.join("disk.vhdx")
    }
    fn guest_state(&self) -> PathBuf {
        self.dir.join("vm.vmgs")
    }
    fn runtime_state(&self) -> PathBuf {
        self.dir.join("vm.vmrs")
    }
    /// The compute system's id: prefixed so GpuVM never touches systems it did not make (WSL, Sandbox...).
    pub fn system_id(&self) -> String {
        self.system.clone().unwrap_or_else(|| system_id(&self.name))
    }

    /// How the service's log names it: never by its name, which a lock taken later hides.
    pub fn log_id(&self) -> &str {
        self.vm_id.as_deref().unwrap_or("without an id yet")
    }

    pub fn to_json(&self) -> Value {
        json!({ "name": self.name, "memoryMB": self.memory_mb, "cpus": self.cpus, "mac": self.mac, "gpu": self.gpu, "services": self.services, "endpoint": self.endpoint, "vmId": self.vm_id, "isolated": self.isolated, "ip": self.ip,
            "systemId": self.system, "disks": self.disks.iter().map(|d| json!({ "path": d.path, "slot": d.slot })).collect::<Vec<_>>(), "repairOff": self.repair_off })
    }

    pub fn from_json(dir: &Path, v: &Value) -> Result<Self, String> {
        let s = |k: &str| v[k].as_str().map(String::from).ok_or_else(|| format!("{RECORD}: missing {k}"));
        let name = s("name")?;
        valid_name(&name)?;
        let services: Vec<String> = v["services"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        // A tampered record must not open other Hyper-V socket services to the guest.
        if let Some(bad) = services.iter().find(|s| net::parse_guid(s).is_none()) {
            return Err(format!("{RECORD}: not a service id: {bad}"));
        }
        Ok(Machine {
            name,
            dir: dir.to_path_buf(),
            memory_mb: v["memoryMB"].as_u64().ok_or(format!("{RECORD}: missing memoryMB"))?,
            cpus: v["cpus"].as_u64().ok_or(format!("{RECORD}: missing cpus"))? as u32,
            mac: s("mac")?,
            gpu: v["gpu"].as_str().map(String::from),
            services,
            isolated: v["isolated"].as_bool().unwrap_or(true),
            ip: v["ip"].as_str().filter(|i| i.parse::<std::net::Ipv4Addr>().is_ok()).map(String::from),
            endpoint: v["endpoint"].as_str().filter(|e| net::parse_guid(e).is_some()).map(String::from),
            vm_id: v["vmId"].as_str().filter(|e| net::parse_guid(e).is_some()).map(String::from),
            system: match v["systemId"].as_str() {
                Some(id) if valid_system_id(id) => Some(id.to_string()),
                Some(bad) => return Err(format!("{RECORD}: not a GpuVM system id: {bad}")),
                None => None,
            },
            disks: {
                let mut disks: Vec<ExtraDisk> = Vec::new();
                for d in v["disks"].as_array().into_iter().flatten() {
                    let path = PathBuf::from(d["path"].as_str().unwrap_or_default());
                    let slot = d["slot"].as_u64().unwrap_or(0) as u32;
                    if !valid_extra_disk(&path) || !(1..=MAX_SLOT).contains(&slot) || disks.iter().any(|x| x.slot == slot) {
                        return Err(format!("{RECORD}: bad extra disk {d}"));
                    }
                    disks.push(ExtraDisk { path, slot });
                }
                disks
            },
            repair_off: v["repairOff"].as_bool().unwrap_or(false),
        })
    }

    pub fn spec(&self, endpoint: Option<&net::Endpoint>) -> MachineSpec {
        MachineSpec {
            name: self.system_id(),
            memory_mb: self.memory_mb,
            // A record from before the cap (or edited by hand) never takes the host's last processors.
            cpus: self.cpus.clamp(1, max_cpus(host_processors())),
            disk: self.disk(),
            extra_disks: self.disks.iter().map(|d| (d.slot, d.path.clone())).collect(),
            guest_state: self.guest_state(),
            runtime_state: self.runtime_state(),
            secure_boot: true,
            tpm: false,
            nic: endpoint.map(|e| Nic { endpoint: e.id.clone(), mac: e.mac.clone() }),
            services: self.services.iter().cloned()
                .chain(self.isolated.then(|| super::relay::SERVICE.to_string()))
                .map(|id| HvService { id })
                .collect(),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let tmp = self.dir.join(format!("{RECORD}.tmp"));
        fs::write(&tmp, serde_json::to_vec_pretty(&self.to_json()).unwrap()).map_err(|e| format!("save {}: {e}", tmp.display()))?;
        fs::rename(&tmp, self.dir.join(RECORD)).map_err(|e| format!("save {RECORD}: {e}"))
    }
}

pub fn system_id(name: &str) -> String {
    format!("gpuvm-{name}")
}

/// A new machine's system id: random, without its name (Windows' event logs record it; a machine that is later
/// locked must not leave its name there), and kept when the machine is renamed.
pub fn new_system_id() -> String {
    format!("gpuvm-{}", &crate::win::random_hex()[..16])
}

/// Ids GpuVM gives compute systems: always prefixed, so it never touches systems it did not make.
fn valid_system_id(id: &str) -> bool {
    id.strip_prefix("gpuvm-").is_some_and(|rest| !rest.is_empty() && rest.len() <= 80 && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
}

pub fn valid_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok { Ok(()) } else { Err(format!("invalid machine name: {name:?}")) }
}

/// The HCS machine in `dir` whose agent has id `vm_id`, if it still exists.
pub fn owner(dir: &Path, vm_id: &str) -> Option<Machine> {
    let m = load(dir.parent()?, dir.file_name()?.to_str()?).ok()?;
    m.vm_id.as_deref().is_some_and(|v| v.eq_ignore_ascii_case(vm_id)).then_some(m)
}

/// What `sys.net` tells the agent of the HCS machine in `dir` whose id is `vm_id`: on the isolated network its fixed
/// address (the relay gives it internet), otherwise DHCP. None when `dir` holds no such machine.
pub fn guest_network(dir: &Path, vm_id: &str) -> Option<Value> {
    let m = owner(dir, vm_id)?;
    Some(match (&m.isolated, &m.ip) {
        (true, Some(ip)) => json!({ "mode": "isolated", "mac": m.mac, "ip": ip, "prefixLength": 24 }),
        // Isolated but no address yet (never started on the isolated network): leave the guest as it is.
        (true, None) => return None,
        (false, _) => json!({ "mode": "dhcp", "mac": m.mac }),
    })
}

pub fn load(root: &Path, name: &str) -> Result<Machine, String> {
    valid_name(name)?;
    let dir = root.join(name);
    let text = fs::read_to_string(dir.join(RECORD)).map_err(|e| format!("no HCS machine {name}: {e}"))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{RECORD} of {name}: {e}"))?;
    Machine::from_json(&dir, &v)
}

/// Every HCS machine under `root` (folders with a machine record).
pub fn list(root: &Path) -> Vec<Machine> {
    let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
    entries.flatten().filter_map(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        valid_name(&name).ok()?;
        load(root, &name).ok()
    }).collect()
}

/// The disk chain a machine needs to read: its own disk and every parent, newest first.
pub fn disk_chain(disk_path: &Path) -> Result<Vec<PathBuf>, String> {
    let mut chain = vec![disk_path.to_path_buf()];
    while let Some(parent) = disk::parent_of(chain.last().unwrap())? {
        if chain.len() > 64 {
            return Err(format!("disk chain of {} is too long", disk_path.display()));
        }
        chain.push(parent);
    }
    Ok(chain)
}

/// Where a new machine's disk comes from: a copy of a template layer, a disk made for it (moved into its folder), or
/// the disk already in its folder (`disk.vhdx`: a machine removed keeping its disk, or one moved from Hyper-V).
pub enum DiskSource<'a> {
    Template(&'a Path),
    Own(&'a Path),
    InPlace,
}

pub fn create(root: &Path, name: &str, template_layer: &Path, memory_mb: u64, cpus: u32, gpu: Option<String>, services: Vec<String>) -> Result<Machine, String> {
    create_from(root, name, DiskSource::Template(template_layer), memory_mb, cpus, gpu, services)
}

pub fn create_from(root: &Path, name: &str, source: DiskSource, memory_mb: u64, cpus: u32, gpu: Option<String>, services: Vec<String>) -> Result<Machine, String> {
    valid_name(name)?;
    let dir = root.join(name);
    let in_place = matches!(source, DiskSource::InPlace);
    if in_place {
        let meta = fs::symlink_metadata(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(format!("{} is not a plain folder", dir.display()));
        }
        if dir.join(RECORD).exists() {
            return Err(format!("{name} is already a machine"));
        }
        if !fs::symlink_metadata(dir.join("disk.vhdx")).is_ok_and(|m| m.is_file()) {
            return Err(format!("{} has no disk.vhdx", dir.display()));
        }
    } else {
        if dir.exists() {
            return Err(format!("{} already exists", dir.display()));
        }
        fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    // The service writes logs here as SYSTEM: nobody but SYSTEM and administrators may plant links in it.
    super::safe::protect_folder(&dir, "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)")?;
    let system = Some(new_system_id());
    let m = Machine { name: name.into(), dir: dir.clone(), memory_mb, cpus: cpus.clamp(1, max_cpus(host_processors())), mac: net::new_mac(), gpu, services, isolated: true, ip: None, endpoint: None, vm_id: None, system, disks: Vec::new(), repair_off: false };
    let made = (|| {
        match source {
            DiskSource::Template(layer) => disk::create_differencing(&m.disk(), layer)?,
            DiskSource::Own(file) => fs::rename(file, m.disk()).map_err(|e| format!("move {} into the machine: {e}", file.display()))?,
            DiskSource::InPlace => {}
        }
        for f in [m.guest_state(), m.runtime_state()] {
            let _ = fs::remove_file(&f);
        }
        ops::create_guest_state_file(&m.guest_state()).map_err(|e| e.to_string())?;
        ops::create_runtime_state_file(&m.runtime_state()).map_err(|e| e.to_string())?;
        m.save()
    })();
    if let Err(e) = made {
        if in_place {
            // The disk and everything else in the folder stay: only what was made here goes.
            for f in [m.guest_state(), m.runtime_state(), dir.join(RECORD)] {
                let _ = fs::remove_file(f);
            }
        } else {
            let _ = fs::remove_dir_all(&dir);
        }
        return Err(e);
    }
    Ok(m)
}

/// Parent layers (a template's newest layer is shared by every copy) get only a read entry for the machine's own
/// account instead of HCS's full grant. Off unless GPUVM_READONLY_LAYERS=1 in the service's environment, until a real
/// machine shows HCS opens a chain granted this way.
fn read_only_layers() -> bool {
    std::env::var_os("GPUVM_READONLY_LAYERS").is_some_and(|v| v == "1")
}

/// The account Hyper-V runs a machine's worker as (`NT VIRTUAL MACHINE\<RuntimeId>`): S-1-5-83-1 and the id's 16
/// bytes as four little-endian numbers.
fn vm_sid(runtime_id: &str) -> Option<String> {
    let g = net::parse_guid(runtime_id)?;
    let mut b = [0u8; 16];
    b[0..4].copy_from_slice(&g.data1.to_le_bytes());
    b[4..6].copy_from_slice(&g.data2.to_le_bytes());
    b[6..8].copy_from_slice(&g.data3.to_le_bytes());
    b[8..16].copy_from_slice(&g.data4);
    let n = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    Some(format!("S-1-5-83-1-{}-{}-{}-{}", n(0), n(4), n(8), n(12)))
}

fn icacls(file: &Path, args: &[&str]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let ok = std::process::Command::new(crate::core::paths::system_exe("icacls.exe")).arg(file).args(args).arg("/Q")
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .creation_flags(0x0800_0000).status().is_ok_and(|s| s.success());
    if ok { Ok(()) } else { Err(format!("icacls {args:?} on {} failed", file.display())) }
}

/// The disks a machine opens: (file, whether it is a parent layer it only reads).
fn machine_files(m: &Machine, strict: bool) -> Result<Vec<(PathBuf, bool)>, String> {
    let mut files = Vec::new();
    let chains = std::iter::once(m.disk()).chain(m.disks.iter().map(|d| d.path.clone()));
    for disk in chains {
        let chain = if strict { disk_chain(&disk)? } else { disk_chain(&disk).unwrap_or_else(|_| vec![disk.clone()]) };
        files.extend(chain.into_iter().enumerate().map(|(i, f)| (f, i > 0)));
    }
    files.push((m.guest_state(), false));
    files.push((m.runtime_state(), false));
    Ok(files)
}

fn grant_all(m: &Machine) -> Result<Vec<PathBuf>, String> {
    let files = machine_files(m, true)?;
    let sid = if read_only_layers() { m.vm_id.as_deref().and_then(vm_sid) } else { None };
    for (f, parent) in &files {
        match (&sid, parent) {
            (Some(sid), true) => icacls(f, &["/grant", &format!("*{sid}:(R)")]),
            _ => ops::grant_access(&m.system_id(), f).map_err(|e| format!("{}: {e}", f.display())),
        }?;
    }
    Ok(files.into_iter().map(|(f, _)| f).collect())
}

fn revoke_all(m: &Machine) {
    let sid = m.vm_id.as_deref().and_then(vm_sid);
    for (f, parent) in machine_files(m, false).unwrap_or_default() {
        if let (Some(sid), true) = (&sid, parent) {
            if read_only_layers() {
                let _ = icacls(&f, &["/remove:g", &format!("*{sid}")]);
            }
        }
        let _ = ops::revoke_access(&m.system_id(), &f);
    }
}

/// The running compute system of a machine, if any (also after GpuVM's service restarted: machines outlive it).
pub fn running(m: &Machine) -> Option<ops::System> {
    let sys = ops::System::open(&m.system_id()).ok()?;
    matches!(sys.state(), Ok(Some(s)) if s == "Running" || s == "Paused").then_some(sys)
}

pub struct Started {
    pub system: ops::System,
    pub endpoint: net::Endpoint,
    pub gpu: Result<(), String>,
}

/// Starts a machine: GpuVM's network and a port for it, the compute system from its record, then the GPU.
pub fn start(m: &mut Machine) -> Result<Started, String> {
    if running(m).is_some() {
        return Err(format!("{} is already running", m.name));
    }
    // A system left Stopped by a crash still holds the id, and its port may still exist.
    if let Ok(stale) = ops::System::open(&m.system_id()) {
        let _ = stale.terminate();
        drop(stale);
        wait_gone(&m.system_id());
    }
    if let Some(old) = m.endpoint.take() {
        net::free_port(&old);
        m.save()?;
    }
    // The guest's disk is never mounted on this PC to start it: automatic repair is turned off when the agent is
    // installed, and the agent keeps it off from inside at every boot.
    grant_all(m).inspect_err(|_| revoke_all(m))?;
    let made = if m.isolated {
        let preferred = m.ip.as_deref().and_then(|i| i.parse::<std::net::Ipv4Addr>().ok()).map(|a| {
            let o = a.octets();
            [o[0], o[1], o[2]]
        });
        // A network an earlier version made for this machine alone goes once; isolated networks are slots now.
        let _ = net::delete_isolated_network(&m.name);
        net::take_isolated_port(&m.mac, preferred).map(|(e, subnet)| (e, Some(net::host_part(subnet, 2))))
    } else {
        let _ = net::delete_isolated_network(&m.name);
        net::ensure_network().and_then(|_| net::create_endpoint(&m.mac)).map(|e| (e, None))
    };
    let mut endpoint = match made {
        Ok((e, ip)) => {
            m.ip = ip;
            e
        }
        Err(e) => {
            revoke_all(m);
            return Err(e);
        }
    };
    m.endpoint = Some(endpoint.id.clone());
    if let Err(e) = m.save() {
        let _ = net::delete_endpoint(&endpoint.id);
        revoke_all(m);
        return Err(e);
    }
    let blocked = if m.gpu.as_deref() != Some(super::cli::NO_GPU) { platform::host_block() } else { None };
    let request = gpu_request_for(m.gpu.as_deref(), blocked.as_deref());
    let mut attempt = 0;
    loop {
        attempt += 1;
        let started = (|| {
            let system = ops::System::create(&m.system_id(), &m.spec(Some(&endpoint)).document()).map_err(|e| e.to_string())?;
            if let Err(e) = system.start() {
                let _ = system.terminate();
                return Err(e.to_string());
            }
            Ok(system)
        })();
        let system = match started {
            Ok(s) => s,
            Err(e) => {
                let _ = net::delete_endpoint(&endpoint.id);
                m.endpoint = None;
                let _ = m.save();
                revoke_all(m);
                return Err(e);
            }
        };
        let request = match &request {
            Ok(r) => r,
            Err(why) => return Ok(Started { system, endpoint, gpu: Err(why.clone()) }),
        };
        let gpu = system.modify(request).map_err(|e| e.to_string());
        // While another GPU machine runs (and sometimes alone), Windows holds a starting machine's GPU device and
        // retries it only after about two minutes; asking for the GPU differently or again doesn't change that (labs
        // 076, 079). Such a machine hasn't run at all yet, so it is ended and started again: a new start usually
        // doesn't wait.
        if gpu.is_err() || attempt >= START_ATTEMPTS || !stuck_waiting_for_gpu(&system) {
            return Ok(Started { system, endpoint, gpu });
        }
        crate::server::log(&format!("hcs: VM {} hasn't run {} s after its start (its GPU is held); starting it again", m.log_id(), STUCK_AFTER.as_secs()));
        let _ = system.terminate();
        drop(system);
        wait_gone(&m.system_id());
        // Ending a start that never ran can take its guest state file with it: made again when missing.
        if !m.guest_state().exists() {
            let _ = ops::create_guest_state_file(&m.guest_state());
        }
        if !m.runtime_state().exists() {
            let _ = ops::create_runtime_state_file(&m.runtime_state());
        }
        for f in [m.guest_state(), m.runtime_state()] {
            let _ = ops::grant_access(&m.system_id(), &f);
        }
        // The ended system's port stays attached a moment: the new start gets a port of its own on the same network.
        let fresh = match (m.isolated, m.ip.as_deref().and_then(|i| i.parse::<std::net::Ipv4Addr>().ok())) {
            (true, Some(ip)) => {
                let o = ip.octets();
                net::renew_isolated_port(&endpoint.id, &m.mac, [o[0], o[1], o[2]])
            }
            (true, None) => Err("the isolated network lost its address".to_string()),
            (false, _) => {
                let _ = net::delete_endpoint(&endpoint.id);
                net::create_endpoint(&m.mac)
            }
        };
        match fresh {
            Ok(e) => endpoint = e,
            Err(e) => {
                let _ = net::delete_endpoint(&endpoint.id);
                m.endpoint = None;
                let _ = m.save();
                revoke_all(m);
                return Err(e);
            }
        }
        m.endpoint = Some(endpoint.id.clone());
        if let Err(e) = m.save() {
            let _ = net::delete_endpoint(&endpoint.id);
            revoke_all(m);
            return Err(e);
        }
    }
}

const START_ATTEMPTS: u32 = 3;
const STUCK_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

/// Processor time the machine has run, in 100 ns units.
fn runtime(system: &ops::System) -> Option<u64> {
    system.query(&json!({ "PropertyTypes": ["Statistics"] })).ok()?["Statistics"]["Processor"]["TotalRuntime100ns"].as_u64()
}

/// Whether a machine just started still hasn't run after a few seconds: its processors stay at ~0.02 s while Windows
/// holds its GPU, and pass 0.1 s within a second when it boots.
fn stuck_waiting_for_gpu(system: &ops::System) -> bool {
    #[cfg(debug_assertions)]
    if std::env::var_os("GPUVM_LAB_NO_UNSTICK").is_some() {
        return false;
    }
    let started = platform::Instant::now();
    while started.elapsed() < STUCK_AFTER {
        match runtime(system) {
            Some(r) if r > 1_000_000 => return false,
            None => return false,
            _ => {}
        }
        platform::sleep(std::time::Duration::from_millis(250));
    }
    runtime(system).is_some_and(|r| r <= 1_000_000)
}

/// Turns off Windows' automatic repair in the boot configuration on the machine's disk (`offline::boot_without_repair`):
/// after two power-offs soon after boot, it started Windows RE, which waits at a screen nobody sees. Whether it changed.
/// Only on request (the CLI): starts and power-offs never mount a guest's disk. Read first with the disk attached
/// read-only; attached for writing only when the store must change.
pub fn boot_without_repair(m: &Machine) -> Result<bool, String> {
    let needed = with_boot_store(m, true, |esp, bcd| super::offline::repair_is_off(esp, bcd).map(|off| !off))?;
    if !needed {
        return Ok(false);
    }
    with_boot_store(m, false, super::offline::boot_without_repair)
}

/// Pairs the machine's virtual GPU with a display adapter or not (`offline::set_gpu_paired`), with the machine off.
/// Read first with the disk attached read-only; attached for writing only when it must change. Whether it changed.
pub fn set_gpu_paired(m: &Machine, paired: bool) -> Result<bool, String> {
    if running(m).is_some() {
        return Err(format!("{} is running; how its GPU presents changes with it off", m.name));
    }
    let hive = Path::new(super::offline::SYSTEM_HIVE);
    let now = {
        let attached = disk::attach(&m.disk(), true)?;
        let volume = attached.windows_volume(std::time::Duration::from_secs(15)).ok_or("no Windows volume on the machine's disk")?;
        super::offline::gpu_paired(Path::new(&volume), hive)?
    };
    if now == paired {
        return Ok(false);
    }
    let attached = disk::attach(&m.disk(), false)?;
    let volume = attached.windows_volume(std::time::Duration::from_secs(15)).ok_or("no Windows volume on the machine's disk")?;
    super::offline::set_gpu_paired(Path::new(&volume), hive, paired)
}

/// GpuVM's files for games mode put in or taken out of a machine that is off: the nvapi proxy and the OpenGL/Vulkan
/// bridge, each where `files` has it (offline::place_nvapi, offline::place_gl_bridge).
pub fn place_games_files(m: &Machine, files: &crate::core::games::Files) -> Result<(), String> {
    if running(m).is_some() {
        return Err(format!("{} is running; its disk is written with it off", m.name));
    }
    let attached = disk::attach(&m.disk(), false)?;
    let volume = attached.windows_volume(std::time::Duration::from_secs(15)).ok_or("no Windows volume on the machine's disk")?;
    super::offline::place_nvapi(Path::new(&volume), files.nvapi.as_deref())?;
    super::offline::place_gl_bridge(Path::new(&volume), files.gl())?;
    Ok(())
}

/// A file in the agent's protected folder of a machine that is off (SYSTEM and administrators only).
pub fn write_agent_file(m: &Machine, relative: &str, bytes: &[u8]) -> Result<(), String> {
    if running(m).is_some() {
        return Err(format!("{} is running; its disk is written with it off", m.name));
    }
    let attached = disk::attach(&m.disk(), false)?;
    let volume = attached.windows_volume(std::time::Duration::from_secs(15)).ok_or("no Windows volume on the machine's disk")?;
    super::safe::write_file_protected(Path::new(&volume), Path::new(relative), bytes, Some(AGENT_DATA_SDDL))
}

fn with_boot_store<T>(m: &Machine, read_only: bool, work: impl FnOnce(&Path, &Path) -> Result<T, String>) -> Result<T, String> {
    use crate::core::volume;
    let attached = disk::attach(&m.disk(), read_only)?;
    let bcd = Path::new(super::offline::BCD);
    // A disk still being installed has no EFI partition, or one without a boot configuration yet: no waiting then.
    let esp = volume::efi_partition(attached.number)?.ok_or("no EFI partition on the machine's disk yet")?;
    let found = volume::volume_at(attached.number, esp, std::time::Duration::from_secs(5)).map_err(|_| "the EFI partition's volume didn't appear".to_string())?;
    if !super::safe::is_file(Path::new(&found), bcd) {
        return Err("no boot configuration on the machine's disk yet".into());
    }
    work(Path::new(&found), bcd)
}

/// Turns the machine off at once (like pulling the plug) and frees its network port.
/// HCS releases a terminated compute system a moment later; until then its id can't be used again (a start right
/// after a power-off failed with "already exists", lab 076).
fn wait_gone(id: &str) {
    let deadline = platform::Instant::now() + std::time::Duration::from_secs(30);
    while ops::System::open(id).is_ok() && platform::Instant::now() < deadline {
        platform::sleep(std::time::Duration::from_millis(200));
    }
}

pub fn power_off(m: &mut Machine) -> Result<(), String> {
    power_off_then(m)
}

/// The machine's disk was replaced (a restore point went back): its boot configuration is checked again at the next
/// start.
pub fn disk_replaced(root: &Path, name: &str) -> Result<(), String> {
    let mut m = load(root, name)?;
    if !m.repair_off {
        return Ok(());
    }
    m.repair_off = false;
    m.save()
}

/// power_off for a machine whose disk is deleted next.
pub fn power_off_to_delete(m: &mut Machine) -> Result<(), String> {
    power_off_then(m)
}

// The disk is never mounted after a power-off: the guest's agent turns automatic repair off again at its next boot.
fn power_off_then(m: &mut Machine) -> Result<(), String> {
    let _turn = crate::core::power::off_turn(&m.system_id(), &m.name);
    let mut result = Ok(());
    if let Ok(sys) = ops::System::open(&m.system_id()) {
        if let Err(e) = sys.terminate() {
            // A system that already stopped by itself is off: only a machine still running is a failure.
            if matches!(sys.state(), Ok(Some(ref s)) if s == "Running" || s == "Paused") {
                result = Err(e.to_string());
            }
        }
        drop(sys);
        if result.is_err() {
            // Still running: its port, network and filters stay; tearing them down would leave it unisolated.
            return result;
        }
        wait_gone(&m.system_id());
    }
    // Another power-off may have run while this one waited for its turn: the record says what is still held.
    match fs::read_to_string(m.dir.join(RECORD)) {
        Ok(text) => {
            if let Some(saved) = serde_json::from_str::<Value>(&text).ok().and_then(|v| Machine::from_json(&m.dir, &v).ok()) {
                m.endpoint = saved.endpoint;
            }
        }
        // Deleted meanwhile: its deletion turned it off and let go of all it held.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return result,
        Err(_) => {}
    }
    if let Some(id) = m.endpoint.take() {
        net::free_port(&id);
        m.save()?;
        // Its address goes to whichever isolated machine takes the slot next: its viewer loses the way to it now
        // (only when it held the port: an address of a machine already off may be another machine's by now).
        if let Some(ip) = m.ip.as_deref().filter(|_| m.isolated).and_then(|i| i.parse().ok()) {
            if let Err(e) = platform::revoke_address(ip) {
                crate::server::log(&format!("viewer: VM {}'s permit to {ip} stays until the slot's next start: {e}", m.log_id()));
            }
        }
    }
    if let Err(e) = net::delete_isolated_network(&m.name) {
        result = result.and(Err(e));
    }
    result
}

/// Deletes a machine that is off: its folder, disk and the access its disks gave it.
pub fn delete(m: &Machine) -> Result<(), String> {
    if running(m).is_some() {
        return Err(format!("{} is running; turn it off first", m.name));
    }
    if let Ok(stale) = ops::System::open(&m.system_id()) {
        let _ = stale.terminate();
        drop(stale);
        wait_gone(&m.system_id());
    }
    if let Some(id) = &m.endpoint {
        net::free_port(id);
    }
    net::delete_isolated_network(&m.name)?;
    if let Some(id) = &m.vm_id {
        let _ = crate::agent::unregister(id);
    }
    revoke_all(m);
    // The record goes first: a machine is never listed without its disk, even if the rest of its folder has to wait.
    let _ = fs::remove_file(m.dir.join(RECORD));
    // A machine just turned off still has its files open for a moment (its worker letting go of them).
    let mut removed = fs::remove_dir_all(&m.dir);
    for _ in 0..120 {
        if removed.is_ok() || !m.dir.exists() {
            return Ok(());
        }
        platform::sleep(std::time::Duration::from_millis(250));
        removed = fs::remove_dir_all(&m.dir);
    }
    removed.map_err(|e| format!("delete {}: {e}", m.dir.display()))
}

/// Writes a file into a Windows volume of a machine that is off. The guest controls its own disk and could point a
/// junction at a host folder, so the path is walked by handle without following links (`safe::write_file`).
pub fn write_offline(volume: &Path, relative: &Path, bytes: &[u8]) -> Result<(), String> {
    super::safe::write_file(volume, relative, bytes)
}

/// Pauses a running machine (its memory stays; nothing runs) or lets it go on.
pub fn pause(m: &Machine, pause: bool) -> Result<(), String> {
    let sys = ops::System::open(&m.system_id()).map_err(|_| format!("{} is off", m.name))?;
    let r = if pause { sys.pause() } else { sys.resume() };
    r.map_err(|e| e.to_string())
}

fn attachment_path(slot: u32) -> String {
    format!("VirtualMachine/Devices/Scsi/Primary/Attachments/{slot}")
}

/// Adds a disk to the machine: at its next start, and right away when it runs.
pub fn attach_disk(m: &mut Machine, path: &Path) -> Result<u32, String> {
    if !valid_extra_disk(path) {
        return Err(format!("{} is not a full path to a .vhdx", path.display()));
    }
    if path == m.disk() || m.disks.iter().any(|d| d.path == path) {
        return Err(format!("{} is already on {}", path.display(), m.name));
    }
    let slot = (1..=MAX_SLOT).find(|s| !m.disks.iter().any(|d| d.slot == *s)).ok_or("no free disk slot")?;
    if let Some(sys) = running(m) {
        let chain = disk_chain(path)?;
        let added = (|| {
            for f in &chain {
                ops::grant_access(&m.system_id(), f).map_err(|e| format!("{}: {e}", f.display()))?;
            }
            sys.modify(&json!({ "ResourcePath": attachment_path(slot), "RequestType": "Add", "Settings": { "Type": "VirtualDisk", "Path": path } }))
                .map_err(|e| e.to_string())
        })();
        if let Err(e) = added {
            for f in &chain {
                let _ = ops::revoke_access(&m.system_id(), f);
            }
            return Err(e);
        }
    }
    m.disks.push(ExtraDisk { path: path.to_path_buf(), slot });
    m.save()?;
    Ok(slot)
}

/// Takes a disk off the machine (right away when it runs) and the machine's access to it.
pub fn detach_disk(m: &mut Machine, path: &Path) -> Result<(), String> {
    let Some(i) = m.disks.iter().position(|d| d.path == path) else { return Err(format!("{} is not on {}", path.display(), m.name)) };
    if let Some(sys) = running(m) {
        sys.modify(&json!({ "ResourcePath": attachment_path(m.disks[i].slot), "RequestType": "Remove" })).map_err(|e| e.to_string())?;
    }
    let gone = m.disks.remove(i);
    m.save()?;
    for f in disk_chain(&gone.path).unwrap_or_else(|_| vec![gone.path.clone()]) {
        let _ = ops::revoke_access(&m.system_id(), &f);
    }
    Ok(())
}

/// Gives a stopped machine another name: its folder moves, its compute system id and agent stay, and the disks in its
/// folder (restore points) are pointed at their new place.
pub fn rename(root: &Path, old: &str, new: &str) -> Result<Machine, String> {
    valid_name(new)?;
    let mut m = load(root, old)?;
    if running(&m).is_some() {
        return Err(format!("{old} is running; it is renamed with it off"));
    }
    // A system that stopped by itself, or a start that failed, still holds the id and may hold the folder's files.
    if let Ok(stale) = ops::System::open(&m.system_id()) {
        // Created and not yet Running is a start under way: that system belongs to the start.
        if matches!(stale.state(), Ok(Some(s)) if s == "Created") {
            return Err(format!("{old} is starting; it is renamed with it off"));
        }
        let _ = stale.terminate();
        drop(stale);
        wait_gone(&m.system_id());
    }
    let to = root.join(new);
    // Only the letters' case changes: the folder is the same one on NTFS and moves through a temporary name.
    let case_only = new != old && new.eq_ignore_ascii_case(old);
    if to.exists() && !case_only {
        return Err(format!("{} already exists", to.display()));
    }
    let from = m.dir.clone();
    // The disks in the folder whose parents are in it too, read before anything moves.
    let mut links = Vec::new();
    for disk in folder_disks(&from) {
        if let Some(parent) = disk::parent_of(&disk)? {
            if let Some(rest) = strip_folder(&parent, &from) {
                links.push((disk.strip_prefix(&from).unwrap().to_path_buf(), rest));
            }
        }
    }
    m.system = Some(m.system_id());
    let original = m.clone();
    let move_folder = |a: &Path, b: &Path| -> Result<(), String> {
        if case_only {
            let temp = root.join(format!(".gpuvm-rename-{}", &crate::win::random_hex()[..8]));
            fs::rename(a, &temp).and_then(|_| fs::rename(&temp, b).inspect_err(|_| {
                let _ = fs::rename(&temp, a);
            }))
        } else {
            fs::rename(a, b)
        }
        .map_err(|e| format!("move {} to {}: {e}", a.display(), b.display()))
    };
    move_folder(&from, &to)?;
    m.dir = to.clone();
    m.name = new.into();
    // The record is written last: every step before it can be undone, and a record never names a folder it isn't in.
    let moved = (|| {
        relink(&to, &links)?;
        if let Some(id) = &m.vm_id {
            crate::agent::rename_registration(id, new, &to)?;
        }
        m.save().inspect_err(|_| {
            if let Some(id) = &m.vm_id {
                let _ = crate::agent::rename_registration(id, old, &from);
            }
        })
    })();
    if let Err(e) = moved {
        // Back as it was: the folder, its links and its record (with its old name).
        let _ = move_folder(&to, &from);
        let _ = relink(&from, &links);
        let _ = original.save();
        return Err(e);
    }
    Ok(m)
}

/// `path` relative to `folder`, comparing without case (the parent a disk records may differ in case or form).
fn strip_folder(path: &Path, folder: &Path) -> Option<PathBuf> {
    let canon = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (p, f) = (canon(path), canon(folder));
    let (ps, fs_) = (p.to_string_lossy().to_lowercase(), f.to_string_lossy().to_lowercase());
    let rest = ps.strip_prefix(&fs_)?.strip_prefix('\\')?;
    if rest.is_empty() {
        return None;
    }
    Some(PathBuf::from(&p.to_string_lossy()[p.to_string_lossy().len() - rest.len()..]))
}

fn relink(dir: &Path, links: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    for (disk, parent) in links {
        let path = dir.join(disk);
        let read_only = fs::metadata(&path).map(|md| md.permissions().readonly()).unwrap_or(false);
        set_read_only(&path, false);
        let r = disk::set_parent(&path, &dir.join(parent));
        set_read_only(&path, read_only);
        r?;
    }
    Ok(())
}

fn set_read_only(path: &Path, value: bool) {
    if let Ok(md) = fs::metadata(path) {
        let mut p = md.permissions();
        p.set_readonly(value);
        let _ = fs::set_permissions(path, p);
    }
}

/// The .vhdx files in a machine's folder and its `points` folder.
fn folder_disks(dir: &Path) -> Vec<PathBuf> {
    [dir.to_path_buf(), dir.join("points")].iter()
        .filter_map(|d| fs::read_dir(d).ok())
        .flat_map(|e| e.flatten().map(|f| f.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("vhdx")) && p.is_file())
        .collect()
}

/// The host's logical processors (as the UI's sliders and the profile checks count them).
pub fn host_processors() -> u32 {
    crate::core::sys::logical_processors().max(1)
}

pub use crate::core::profile::max_cpus;

/// Changes what a stopped machine gets at its next start. More processors than this PC gives a machine are capped;
/// the warning returned says so.
pub fn set(m: &mut Machine, memory_mb: Option<u64>, cpus: Option<u32>, gpu: Option<Option<String>>, isolated: Option<bool>) -> Result<Option<String>, String> {
    let mut warning = None;
    if let Some(i) = isolated {
        m.isolated = i;
    }
    if let Some(v) = memory_mb {
        if !(1024..=1 << 20).contains(&v) {
            return Err(format!("memory {v} MB is out of range"));
        }
        m.memory_mb = v;
    }
    if let Some(v) = cpus {
        if v == 0 {
            return Err("a machine needs at least one processor".into());
        }
        let most = max_cpus(host_processors());
        if v > most {
            warning = Some(format!("{} gets {most} processors, not {v}: that's the most this PC gives a machine (one stays for Windows).", m.name));
        }
        m.cpus = v.min(most);
    }
    if let Some(g) = gpu {
        m.gpu = g;
    }
    m.save().map(|_| warning)
}

/// The Hyper-V socket service GpuVM's agent uses (the same id as under Hyper-V).
pub const AGENT_SERVICE: &str = "94aca5ef-a5b6-45a9-8c15-c7724a63f3da";
const AGENT_EXE: &str = r"Program Files\GpuVM Agent\gpuvm-agent.exe";
const AGENT_IMAGE: &str = r#""C:\Program Files\GpuVM Agent\gpuvm-agent.exe" service"#;
/// The agent refuses its secret unless SYSTEM or Administrators own it and nobody else is in its ACL.
/// Inherited by what the folder holds: a folder ACL that isn't inherited leaves the files already in it (a template's
/// winget stamp, the agent's logs) without access for anyone once Windows propagates it.
const AGENT_DATA_SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

/// The RuntimeId HCS gives this machine's compute system: it depends only on the system's id, so a system created
/// for a moment (never started) tells it.
pub fn learn_vm_id(m: &Machine) -> Result<String, String> {
    if let Ok(existing) = ops::System::open(&m.system_id()) {
        if let Ok(p) = existing.properties() {
            if let Some(id) = p["RuntimeId"].as_str() {
                return Ok(id.to_ascii_lowercase());
            }
        }
    }
    grant_all(m)?;
    let sys = ops::System::create(&m.system_id(), &m.spec(None).document()).map_err(|e| e.to_string())?;
    let id = sys.properties().ok().and_then(|p| p["RuntimeId"].as_str().map(str::to_ascii_lowercase));
    let _ = sys.terminate();
    id.ok_or_else(|| "HCS reported no RuntimeId".into())
}

/// Installs GpuVM's agent into a stopped machine's disk: the program, its secret and machine id (SYSTEM and
/// Administrators only) and its service in the offline SYSTEM hive; then registers it with the host's broker.
const WINTUN_DLL: &str = r"Program Files\GpuVM Agent\wintun.dll";
/// Wintun 0.14.1, amd64 (wintun.net, signed by WireGuard LLC): the adapter isolated machines reach the internet through.
const WINTUN_SHA256: &str = "e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce";

/// The Wintun library that ships next to the agent, only if it is exactly the release GpuVM was tested with.
fn read_wintun(agent_exe: &Path) -> Result<Vec<u8>, String> {
    let path = agent_exe.with_file_name("wintun.dll");
    let bytes = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let hash: String = crate::wire::sha256(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if hash != WINTUN_SHA256 {
        return Err(format!("{} is not the Wintun release GpuVM ships", path.display()));
    }
    Ok(bytes)
}

/// Takes the agent's secret and machine id out of a stopped machine's disk (a copy about to become a template layer:
/// each copy made from it gets its own when its agent is installed).
pub fn clear_agent(m: &Machine) -> Result<(), String> {
    if ops::System::open(&m.system_id()).is_ok() {
        return Err(format!("{} is running; its agent's secret is removed with it off", m.name));
    }
    const FILES: [&str; 2] = [r"ProgramData\GpuVM\Agent\secret", r"ProgramData\GpuVM\Agent\vmid"];
    // Looked at read-only first: attached for writing only when there is something to delete.
    let present = {
        let attached = disk::attach(&m.disk(), true)?;
        let volume = attached.windows_volume(std::time::Duration::from_secs(15)).ok_or("no Windows volume on the machine's disk")?;
        let mut any = false;
        for f in FILES {
            any |= super::safe::kind(Path::new(&volume), Path::new(f))?.is_some();
        }
        any
    };
    if !present {
        return Ok(());
    }
    let attached = disk::attach(&m.disk(), false)?;
    let volume = attached.windows_volume(std::time::Duration::from_secs(15)).ok_or("no Windows volume on the machine's disk")?;
    for f in FILES {
        super::safe::delete_file(Path::new(&volume), Path::new(f))?;
    }
    Ok(())
}

/// The agent's program (and its network adapter's library) replaced with this GpuVM's, with the machine off: its
/// secret, machine id and service stay as they are.
pub fn refresh_agent(m: &Machine, agent_exe: &Path) -> Result<(), String> {
    if running(m).is_some() {
        return Err(format!("{} is running; the agent is updated with it off", m.name));
    }
    let exe = fs::read(agent_exe).map_err(|e| format!("read {}: {e}", agent_exe.display()))?;
    let wintun = read_wintun(agent_exe)?;
    let attached = disk::attach(&m.disk(), false)?;
    let volume = attached.windows_volume(std::time::Duration::from_secs(15)).ok_or("no Windows volume on the machine's disk")?;
    let vol = Path::new(&volume);
    super::safe::write_file(vol, Path::new(AGENT_EXE), &exe)?;
    super::safe::write_file(vol, Path::new(WINTUN_DLL), &wintun)?;
    Ok(())
}

pub fn install_agent(m: &mut Machine, agent_exe: &Path) -> Result<String, String> {
    if running(m).is_some() {
        return Err(format!("{} is running; the agent is installed with it off", m.name));
    }
    let exe = fs::read(agent_exe).map_err(|e| format!("read {}: {e}", agent_exe.display()))?;
    let wintun = read_wintun(agent_exe)?;
    let secret: [u8; 32] = crate::wire::random();
    let vm_id = learn_vm_id(m)?;
    {
        let attached = disk::attach(&m.disk(), false)?;
        let volume = attached.windows_volume(std::time::Duration::from_secs(15)).ok_or("no Windows volume on the machine's disk")?;
        let vol = Path::new(&volume);
        super::safe::write_file(vol, Path::new(AGENT_EXE), &exe)?;
        super::safe::write_file(vol, Path::new(WINTUN_DLL), &wintun)?;
        super::safe::write_file_protected(vol, Path::new(r"ProgramData\GpuVM\Agent\secret"), &secret, Some(AGENT_DATA_SDDL))?;
        super::safe::write_file_protected(vol, Path::new(r"ProgramData\GpuVM\Agent\vmid"), vm_id.as_bytes(), Some(AGENT_DATA_SDDL))?;
        // Made by GpuVM before 1.2 with the host's account as owner: the agent's installer refuses that.
        super::safe::own_folder(vol, Path::new(r"ProgramData\GpuVM"))?;
        super::offline::add_service(vol,Path::new(r"Windows\System32\config\SYSTEM"), "GpuVMAgent", "GpuVM Agent", AGENT_IMAGE)?;
        let bcd = Path::new(super::offline::BCD);
        if let Some(esp) = attached.volume_with(bcd, std::time::Duration::from_secs(5)) {
            m.repair_off = super::offline::boot_without_repair(Path::new(&esp), bcd).is_ok();
        }
    }
    crate::agent::register_installed(&vm_id, &m.name, &m.dir, &secret)?;
    if !m.services.iter().any(|s| s.eq_ignore_ascii_case(AGENT_SERVICE)) {
        m.services.push(AGENT_SERVICE.into());
    }
    m.vm_id = Some(vm_id.clone());
    m.save()?;
    Ok(vm_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(dir: &Path) -> Machine {
        Machine { name: "m1".into(), dir: dir.into(), memory_mb: 4096, cpus: 4, mac: "00-15-5D-01-02-03".into(), gpu: Some(r"\\?\PCI#x".into()),
            services: vec!["0651ab67-7c1e-4b0a-9a65-065065065067".into()], isolated: true, ip: None, endpoint: Some("833a570d-b7d1-42d7-b1bf-516561468fd4".into()), vm_id: Some("c4db4891-b8bd-52a3-8e0f-c1831f1a6050".into()),
            system: Some("gpuvm-m1-0a1b2c3d".into()), disks: vec![ExtraDisk { path: PathBuf::from(r"C:\GpuVM\.shared\data.vhdx"), slot: 1 }], repair_off: false }
    }

    #[test]
    fn guest_network_follows_the_record() {
        let root = std::env::temp_dir().join(format!("gpuvm-guestnet-{}", std::process::id()));
        let dir = root.join("m1");
        fs::create_dir_all(&dir).unwrap();
        let vm = "c4db4891-b8bd-52a3-8e0f-c1831f1a6050";
        let mut m = sample(&dir);
        m.save().unwrap();
        assert!(guest_network(&dir, vm).is_none(), "isolated without an address yet");
        m.ip = Some("192.168.185.10".into());
        m.save().unwrap();
        let v = guest_network(&dir, vm).unwrap();
        assert_eq!((v["mode"].as_str(), v["ip"].as_str(), v["mac"].as_str()), (Some("isolated"), Some("192.168.185.10"), Some("00-15-5D-01-02-03")));
        assert!(guest_network(&dir, "00000000-0000-0000-0000-000000000001").is_none(), "another machine's id");
        m.isolated = false;
        m.save().unwrap();
        assert_eq!(guest_network(&dir, vm).unwrap()["mode"], json!("dhcp"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_renamed_machine_takes_its_folder_and_keeps_its_system_id() {
        let root = std::env::temp_dir().join(format!("gpuvm-rename-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(r"m1\points")).unwrap();
        let mut m = sample(&root.join("m1"));
        (m.vm_id, m.disks, m.endpoint) = (None, Vec::new(), None);
        m.save().unwrap();
        fs::write(root.join(r"m1\gpuvm.json"), b"{}").unwrap();

        assert!(rename(&root, "m1", "a b").is_err(), "names are checked as when creating");
        fs::create_dir_all(root.join("taken")).unwrap();
        assert!(rename(&root, "m1", "taken").unwrap_err().contains("already exists"));
        assert!(load(&root, "m1").is_ok() && root.join(r"m1\gpuvm.json").exists(), "a refused rename leaves everything");

        let renamed = rename(&root, "m1", "m2").unwrap();
        assert_eq!((renamed.name.as_str(), renamed.dir.clone()), ("m2", root.join("m2")));
        assert!(!root.join("m1").exists() && root.join(r"m2\gpuvm.json").exists() && root.join(r"m2\points").is_dir());
        let again = load(&root, "m2").unwrap();
        assert_eq!(again.system_id(), "gpuvm-m1-0a1b2c3d", "the compute system id stays");
        let cased = rename(&root, "m2", "M2").unwrap();
        assert_eq!(cased.name, "M2");
        assert_eq!(load(&root, "M2").unwrap().name, "M2");
        assert!(fs::read_dir(&root).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".gpuvm-rename")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn processors_leave_one_for_the_host_and_are_capped_not_refused() {
        assert_eq!((max_cpus(1), max_cpus(2), max_cpus(3), max_cpus(4), max_cpus(16)), (1, 2, 2, 3, 15));
        let mut m = sample(Path::new("x"));
        m.cpus = 256;
        assert!(m.spec(None).cpus <= max_cpus(host_processors()), "an old record is capped at start");
        let root = std::env::temp_dir().join(format!("gpuvm-cpus-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let mut m = sample(&root);
        let most = max_cpus(host_processors());
        let warned = set(&mut m, None, Some(host_processors() + 1), None, None).unwrap();
        assert!(warned.is_some_and(|w| w.contains(&most.to_string())));
        assert_eq!(m.cpus, most);
        assert_eq!(set(&mut m, Some(8192), Some(most), None, None).unwrap(), None, "a memory change keeps the processors at the cap");
        assert!(set(&mut m, None, Some(0), None, None).is_err());
        assert_eq!(set(&mut m, None, Some(1), None, None).unwrap(), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_machine_account_follows_its_runtime_id() {
        assert_eq!(vm_sid("c4db4891-b8bd-52a3-8e0f-c1831f1a6050").as_deref(), Some("S-1-5-83-1-3302705297-1386461373-2210467726-1348475423"));
        assert_eq!(vm_sid("nope"), None);
    }

    #[test]
    fn repair_flag_is_kept_and_defaults_to_unchecked() {
        let mut m = sample(Path::new("x"));
        assert!(!Machine::from_json(Path::new("x"), &m.to_json()).unwrap().repair_off, "records made before it are checked");
        m.repair_off = true;
        assert!(Machine::from_json(Path::new("x"), &m.to_json()).unwrap().repair_off);
    }

    #[test]
    fn records_with_bad_ids_are_refused_or_dropped() {
        let v = json!({ "name": "m1", "memoryMB": 1, "cpus": 1, "mac": "m", "services": ["not-a-guid"] });
        assert!(Machine::from_json(Path::new("x"), &v).is_err());
        let v = json!({ "name": "m1", "memoryMB": 1, "cpus": 1, "mac": "m", "endpoint": "x" });
        assert_eq!(Machine::from_json(Path::new("x"), &v).unwrap().endpoint, None);
    }

    #[test]
    fn record_round_trips() {
        let dir = PathBuf::from(r"C:\GpuVM\m1");
        let m = sample(&dir);
        assert_eq!(Machine::from_json(&dir, &m.to_json()).unwrap(), m);
    }

    #[test]
    fn names_that_could_escape_the_root_are_refused() {
        for bad in ["", "..", "a/b", r"a\b", "a b", "x".repeat(41).as_str(), "c:"] {
            assert!(valid_name(bad).is_err(), "{bad:?}");
        }
        assert!(valid_name("win-gpu_2").is_ok());
        let v = json!({ "name": "..", "memoryMB": 1, "cpus": 1, "mac": "m" });
        assert!(Machine::from_json(Path::new("x"), &v).is_err());
    }

    #[test]
    fn spec_uses_the_machine_files_and_prefixed_id() {
        let m = sample(Path::new(r"C:\GpuVM\m1"));
        let d = m.spec(None).document();
        assert_eq!(d["VirtualMachine"]["Devices"]["Scsi"]["Primary"]["Attachments"]["0"]["Path"], json!(r"C:\GpuVM\m1\disk.vhdx"));
        assert_eq!(d["VirtualMachine"]["GuestState"]["GuestStateFilePath"], json!(r"C:\GpuVM\m1\vm.vmgs"));
        assert_eq!(m.system_id(), "gpuvm-m1-0a1b2c3d");
        assert_eq!(d["VirtualMachine"]["Devices"]["Scsi"]["Primary"]["Attachments"]["1"]["Path"], json!(r"C:\GpuVM\.shared\data.vhdx"));
        let mut legacy = m.clone();
        legacy.system = None;
        assert_eq!(legacy.system_id(), "gpuvm-m1");
    }

    #[test]
    fn records_refuse_foreign_system_ids_and_bad_disks() {
        let base = json!({ "name": "m1", "memoryMB": 1, "cpus": 1, "mac": "m" });
        let with = |k: &str, v: Value| {
            let mut x = base.clone();
            x[k] = v;
            Machine::from_json(Path::new("x"), &x)
        };
        assert!(with("systemId", json!("wsl-1234")).is_err());
        assert!(with("systemId", json!("gpuvm-m1-abc")).is_ok());
        assert!(with("disks", json!([{ "path": r"C:\GpuVM\..\x.vhdx", "slot": 1 }])).is_err());
        assert!(with("disks", json!([{ "path": r"x.vhdx", "slot": 1 }])).is_err());
        assert!(with("disks", json!([{ "path": r"C:\x.vhdx", "slot": 0 }])).is_err());
        assert!(with("disks", json!([{ "path": r"C:\x.vhdx", "slot": 1 }, { "path": r"C:\y.vhdx", "slot": 1 }])).is_err());
        assert!(with("disks", json!([{ "path": r"C:\x.txt", "slot": 1 }])).is_err());
        assert_eq!(with("disks", json!([{ "path": r"C:\x.vhdx", "slot": 2 }])).unwrap().disks[0].slot, 2);
    }

    #[test]
    fn a_new_system_id_never_carries_the_name() {
        let (a, b) = (new_system_id(), new_system_id());
        assert!(valid_system_id(&a) && a.len() == "gpuvm-".len() + 16);
        assert_ne!(a, b);
        let made = include_str!("machine.rs").split("fn create_from(").nth(1).and_then(|s| s.split("let made").next()).unwrap_or_default().to_string();
        assert!(made.contains("new_system_id()") && !made.contains("gpuvm-{name}"), "new machines get a random system id");
    }

    #[test]
    fn strip_folder_ignores_case() {
        let f = Path::new(r"C:\GpuVM\m1");
        assert_eq!(strip_folder(Path::new(r"c:\gpuvm\M1\points\a.vhdx"), f), Some(PathBuf::from(r"points\a.vhdx")));
        assert_eq!(strip_folder(Path::new(r"C:\GpuVM\m10\disk.vhdx"), f), None);
        assert_eq!(strip_folder(Path::new(r"C:\GpuVM\.templates\t\l.vhdx"), f), None);
    }

    #[test]
    fn offline_writes_refuse_links_and_escapes() {
        let root = std::env::temp_dir().join(format!("gpuvm-offline-{}", std::process::id()));
        let outside = root.join("outside");
        let vol = root.join("vol");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(vol.join("Windows")).unwrap();
        write_offline(&vol, Path::new(r"GpuVM\setup\a.txt"), b"ok").unwrap();
        assert_eq!(fs::read(vol.join(r"GpuVM\setup\a.txt")).unwrap(), b"ok");
        assert!(write_offline(&vol, Path::new(r"..\outside\x.txt"), b"no").is_err());
        assert!(write_offline(&vol, Path::new(r"C:\x.txt"), b"no").is_err());
        // A junction planted by the guest (needs no privilege to create).
        let junction = vol.join("Planted");
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&junction).arg(&outside).output().map(|o| o.status.success()).unwrap_or(false);
        if made {
            assert!(write_offline(&vol, Path::new(r"Planted\x.txt"), b"no").is_err());
            assert!(!outside.join("x.txt").exists());
        }
        let _ = fs::remove_dir_all(&root);
        assert!(made, "the test could not create a junction");
    }
}

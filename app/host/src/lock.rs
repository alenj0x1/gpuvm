//! The machine lock on the service's side: the commands (those carrying a password only from the app's window, never
//! from the console, an agent or MCP), the automatic locks and the wipe of free space offered after a machine moved
//! into its vault. The vault itself is `core::vault`; the check every other command passes is `lockgate`.
//!
//! Automatic locks (each one shuts the machine down first: cleanly within a time limit, then hard off):
//! - the machine stopped (seen running, then off for 10 s while no command holds it);
//! - the service starts or stops, GpuVM quits (`Lock-GpuVM -All` from the app, and the service's own stop);
//! - the person who opened it locks their Windows session or signs out (other people's sessions don't count), the PC
//!   suspends (the service's session and power notifications);
//! - idle: no viewer input reported by the app, no agent action and no command on it for the preference's minutes
//!   (a machine left unlocked and off locks after 15 minutes even with the preference off).
//!
//! Passwords and recovery keys are taken out of the request, kept in `Zeroizing` buffers and never logged.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use windows_sys::Win32::Foundation::HANDLE;
use zeroize::Zeroizing;

use crate::creation::without;
use crate::core::vault::{self, outside, Credential, State, Vault, VaultError};
use crate::hcs::machine;

pub const COMMANDS: &[&str] = &["Lock-GpuVM", "Unlock-GpuVM", "Enable-GpuVMLock", "Disable-GpuVMLock", "Set-GpuVMLockPassword", "Get-GpuVMLockStatus",
    "Set-GpuVMLockSettings", "Set-GpuVMLockActivity", "Start-GpuVMWipeFreeSpace", "Get-GpuVMWipeFreeSpace", "Stop-GpuVMWipeFreeSpace",
    "Save-GpuVMCapture", "Get-GpuVMCapture", "Export-GpuVMCapture"];

const ARGS: &[(&str, &[&str])] = &[
    ("Lock-GpuVM", &["Name", "All", "TimeoutSec"]),
    ("Unlock-GpuVM", &["Name", "Password", "RecoveryKey", "Start"]),
    ("Enable-GpuVMLock", &["Name", "Password", "Icon", "Start", "ShutdownIfRunning"]),
    ("Disable-GpuVMLock", &["Name", "Password", "RecoveryKey"]),
    ("Set-GpuVMLockPassword", &["Name", "Password", "RecoveryKey", "NewPassword"]),
    ("Get-GpuVMLockStatus", &["Name"]),
    ("Set-GpuVMLockSettings", &["IdleMinutes"]),
    ("Set-GpuVMLockActivity", &["Name"]),
    ("Start-GpuVMWipeFreeSpace", &["Drive"]),
    ("Get-GpuVMWipeFreeSpace", &[]),
    ("Stop-GpuVMWipeFreeSpace", &[]),
    ("Save-GpuVMCapture", &["Name", "Source"]),
    ("Get-GpuVMCapture", &["Name"]),
    ("Export-GpuVMCapture", &["Name", "File", "Destination"]),
];

pub const MIN_PASSWORD_CHARS: usize = 8;
const DEFAULT_IDLE_MINUTES: u64 = 30;
const OFF_AND_UNUSED: Duration = Duration::from_secs(15 * 60);
const STOPPED_FOR: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_secs(5);
const CLEAN_SHUTDOWN: Duration = Duration::from_secs(60);
const CAPTURES: &str = "captures";
const ISO_USE: &str = "lock-isos.json";

pub fn is_command(cmd: &str) -> bool {
    COMMANDS.contains(&cmd)
}

#[derive(Debug)]
pub struct Fail {
    pub code: &'static str,
    pub message: String,
    pub wait_ms: Option<u64>,
}

type Reply = Result<Vec<Value>, Fail>;

fn fail(code: &'static str, message: impl Into<String>) -> Fail {
    Fail { code, message: message.into(), wait_ms: None }
}

impl From<VaultError> for Fail {
    fn from(e: VaultError) -> Fail {
        let code = match &e {
            VaultError::NotSupportedEdition { .. } => "not_supported",
            VaultError::NoVault => "no_lock",
            VaultError::AlreadyHasVault => "already_locked",
            VaultError::WrongPassword => "wrong_password",
            VaultError::WrongRecoveryKey => "wrong_recovery_key",
            VaultError::MalformedRecoveryKey => "bad_recovery_key",
            VaultError::InvalidPassword(_) => "bad_password",
            VaultError::Throttled { .. } => "throttled",
            VaultError::Running => "running",
            VaultError::Busy => "busy",
            VaultError::FolderNotEmpty => "folder_not_empty",
            VaultError::NotEnoughSpace { .. } => "no_space",
            VaultError::Damaged(_) => "damaged",
            VaultError::BitLocker(_) | VaultError::Io(_) => "failed",
        };
        let wait_ms = match &e {
            VaultError::Throttled { wait } => Some(wait.as_millis() as u64),
            _ => None,
        };
        Fail { code, message: e.to_string(), wait_ms }
    }
}

impl From<String> for Fail {
    fn from(e: String) -> Fail {
        fail("failed", e)
    }
}

fn root() -> Result<PathBuf, Fail> {
    crate::core::paths::default_root().map_err(|e| fail("failed", e))
}

fn vault_of(root: &Path, name: &str) -> Result<Vault, Fail> {
    Vault::for_machine(root, name).map_err(Fail::from)
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn flag(args: &Value, key: &str) -> bool {
    args.get(key).is_some_and(crate::core::json::truthy)
}

fn name_arg(args: &Value) -> Result<String, Fail> {
    let name = text(args, "Name").ok_or_else(|| fail("bad_request", "Name is required."))?;
    machine::valid_name(name).map_err(|e| fail("bad_request", e))?;
    Ok(name.to_string())
}

/// Moves a secret out of the request into a buffer that is wiped when dropped.
fn take_secret(args: &mut Value, key: &str) -> Option<Zeroizing<String>> {
    match args.as_object_mut()?.remove(key)? {
        Value::String(s) => Some(Zeroizing::new(s)).filter(|s| !s.is_empty()),
        _ => None,
    }
}

enum Secret {
    Password(Zeroizing<String>),
    RecoveryKey(Zeroizing<String>),
}

impl Secret {
    fn credential(&self) -> Credential<'_> {
        match self {
            Secret::Password(p) => Credential::Password(p),
            Secret::RecoveryKey(k) => Credential::RecoveryKey(k),
        }
    }
}

fn credential(args: &mut Value) -> Result<Secret, Fail> {
    match (take_secret(args, "Password"), take_secret(args, "RecoveryKey")) {
        (Some(p), None) => Ok(Secret::Password(p)),
        (None, Some(k)) => Ok(Secret::RecoveryKey(k)),
        (Some(_), Some(_)) => Err(fail("bad_request", "Give the password or the recovery key, not both.")),
        (None, None) => Err(fail("bad_request", "The password (or the recovery key) is required.")),
    }
}

/// The person's new password: at least 8 characters (a strength meter in the app warns, never blocks).
pub fn check_new_password(password: &str) -> Result<(), Fail> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(fail("bad_password", format!("The password needs at least {MIN_PASSWORD_CHARS} characters.")));
    }
    if password.len() > vault::kdf::MAX_PASSWORD_BYTES {
        return Err(fail("bad_password", "The password is too long."));
    }
    Ok(())
}

pub fn edition() -> Value {
    let product = vault::image::product_type();
    let supported = vault::edition_supported(product);
    json!({
        "supported": supported,
        "product": format!("0x{product:X}"),
        "reason": if supported { Value::Null } else { json!("This edition of Windows has no BitLocker, which the lock uses: it needs Windows Pro, Enterprise or Education.") },
    })
}

// A locked machine's folder (the vault's empty mount point) is read-only for everyone: nothing of GpuVM can write a
// file there in the clear (which would also keep the vault from opening on it again). Each vault operation opens it
// first and seals it again when the vault ends locked.
const OPEN_SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
// Read, plus changing the permissions back and deleting the folder itself; never adding anything inside.
const SEALED_SDDL: &str = "O:BAD:P(A;;0x1f00a9;;;SY)(A;;0x1f00a9;;;BA)";

fn plain_folder(folder: &Path) -> bool {
    folder.is_dir() && !vault::image::is_reparse(folder)
}

fn unseal(root: &Path, name: &str) {
    let folder = root.join(name);
    if plain_folder(&folder) {
        if let Err(e) = crate::hcs::safe::protect_folder(&folder, OPEN_SDDL) {
            crate::server::log(&format!("lock: a machine's folder couldn't be opened for its vault ({e})"));
        }
    }
}

/// Opens the folder for a vault operation and seals it again when the operation ends with the vault locked.
struct Sealing<'a>(&'a Path, &'a str);

impl<'a> Sealing<'a> {
    fn begin(root: &'a Path, name: &'a str) -> Sealing<'a> {
        unseal(root, name);
        Sealing(root, name)
    }
}

impl Drop for Sealing<'_> {
    fn drop(&mut self) {
        settle(self.0, self.1);
    }
}

fn settle(root: &Path, name: &str) {
    let folder = root.join(name);
    if outside::has_vault(root, name) && !outside::is_open(root, name) && plain_folder(&folder) {
        if let Err(e) = crate::hcs::safe::protect_folder(&folder, SEALED_SDDL) {
            crate::server::log(&format!("lock: a locked machine's folder couldn't be sealed ({e})"));
        }
    }
}

// One vault operation per machine at a time (the vault's own rule); automatic locks skip a machine that is busy.
fn op_lock(name: &str) -> Arc<Mutex<()>> {
    static OPS: Mutex<Option<HashMap<String, Arc<Mutex<()>>>>> = Mutex::new(None);
    let mut all = OPS.lock().unwrap_or_else(|e| e.into_inner());
    all.get_or_insert_with(HashMap::new).entry(name.to_lowercase()).or_default().clone()
}

// What the watcher knows of each open vault.
struct Watch {
    seen_running: bool,
    off_since: Option<Instant>,
    activity: Instant,
}

static WATCH: Mutex<Option<HashMap<String, Watch>>> = Mutex::new(None);
// Who opened each open vault: the Windows session and the user's SID of the app that unlocked it.
static OWNERS: Mutex<Option<HashMap<String, Caller>>> = Mutex::new(None);
static HOLDS: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

fn watch<R>(f: impl FnOnce(&mut HashMap<String, Watch>) -> R) -> R {
    let mut w = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    f(w.get_or_insert_with(HashMap::new))
}

/// The person who sent a lock command: their Windows session and user SID.
#[derive(Clone, Debug, PartialEq)]
pub struct Caller {
    pub session: u32,
    pub sid: String,
}

fn owners<R>(f: impl FnOnce(&mut HashMap<String, Caller>) -> R) -> R {
    let mut o = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
    f(o.get_or_insert_with(HashMap::new))
}

fn opened(name: &str, by: &Caller) {
    watch(|w| w.insert(name.to_lowercase(), Watch { seen_running: false, off_since: None, activity: Instant::now() }));
    owners(|o| o.insert(name.to_lowercase(), by.clone()));
}

/// Something used the machine now (a command on it, an agent action, the person's input in its viewer).
pub fn touch(name: &str) {
    watch(|w| {
        if let Some(e) = w.get_mut(&name.to_lowercase()) {
            e.activity = Instant::now();
        }
    });
}

/// While a command runs on a machine it is neither idle nor locked for having stopped (an export shuts it down).
pub struct Hold(Vec<String>);

pub fn hold(names: Vec<String>) -> Hold {
    let names: Vec<String> = names.into_iter().map(|n| n.to_lowercase()).collect();
    let mut h = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
    let map = h.get_or_insert_with(HashMap::new);
    for n in &names {
        *map.entry(n.clone()).or_default() += 1;
        touch(n);
    }
    Hold(names)
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut h = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
        let map = h.get_or_insert_with(HashMap::new);
        for n in &self.0 {
            if let Some(c) = map.get_mut(n) {
                *c = c.saturating_sub(1);
                if *c == 0 {
                    map.remove(n);
                }
            }
        }
        drop(h);
        for n in &self.0 {
            touch(n);
        }
    }
}

fn held(name: &str) -> bool {
    HOLDS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|m| m.contains_key(&name.to_lowercase()))
}

fn settings_path() -> PathBuf {
    crate::core::paths::program_data_gpuvm().join("vault").join("settings.json")
}

pub fn idle_minutes() -> u64 {
    crate::core::json::read(&settings_path()).ok().and_then(|v| v["idleMinutes"].as_u64()).unwrap_or(DEFAULT_IDLE_MINUTES).min(24 * 60)
}

fn settings_json() -> Value {
    json!({ "idleMinutes": idle_minutes(), "minPasswordChars": MIN_PASSWORD_CHARS })
}

fn running(root: &Path, name: &str) -> bool {
    machine::load(root, name).ok().is_some_and(|m| machine::running(&m).is_some())
}

/// Shuts the machine down through its agent, waits up to `clean`, then turns it off. Nothing to do when it is off.
fn shut_down(root: &Path, name: &str, clean: Duration) -> Result<(), String> {
    let Ok(mut m) = machine::load(root, name) else { return Ok(()) };
    if machine::running(&m).is_none() {
        return Ok(());
    }
    let gpu = m.gpu.as_deref() != Some(crate::hcs::cli::NO_GPU);
    let _turn = gpu.then(|| crate::core::power::turn_within(name, clean + Duration::from_secs(10), &mut |_| {}));
    if !clean.is_zero() && crate::core::broker::agent(name, "sys.power", json!({ "action": "shutdown" }), 15).is_ok() {
        let deadline = Instant::now() + clean;
        while Instant::now() < deadline && machine::running(&m).is_some() {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    if machine::running(&m).is_some() {
        machine::power_off(&mut m)?;
    }
    Ok(())
}

fn isos_path() -> PathBuf {
    crate::core::paths::data_root().join("isos.json")
}

// The ISO list names the machines that used each ISO: while locked the machine's name leaves it (the list moves into
// the vault) and comes back when it is unlocked.
fn stash_iso_use(list: &Path, folder: &Path, name: &str) -> Result<(), String> {
    let Ok(mut library) = crate::core::json::read(list) else { return Ok(()) };
    let mut used: Vec<Value> = Vec::new();
    for entry in library["isos"].as_array_mut().into_iter().flatten() {
        let Some(users) = entry["usedBy"].as_array_mut() else { continue };
        let before = users.len();
        users.retain(|u| !u.as_str().is_some_and(|u| u.eq_ignore_ascii_case(name)));
        if users.len() != before {
            used.push(entry["path"].clone());
        }
    }
    if used.is_empty() {
        return Ok(());
    }
    crate::core::state::write(&folder.join(ISO_USE), &json!(used))?;
    crate::core::state::write(list, &library)
}

fn restore_iso_use(list: &Path, folder: &Path, name: &str) -> Result<(), String> {
    let file = folder.join(ISO_USE);
    let Ok(used) = crate::core::json::read(&file) else { return Ok(()) };
    let paths: Vec<String> = used.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_lowercase).collect();
    if let Ok(mut library) = crate::core::json::read(list) {
        for entry in library["isos"].as_array_mut().into_iter().flatten() {
            let path = entry["path"].as_str().unwrap_or_default().to_lowercase();
            if !paths.contains(&path) {
                continue;
            }
            if !entry["usedBy"].is_array() {
                entry["usedBy"] = json!([]);
            }
            let users = entry["usedBy"].as_array_mut().unwrap();
            if !users.iter().any(|u| u.as_str().is_some_and(|u| u.eq_ignore_ascii_case(name))) {
                users.push(json!(name));
            }
        }
        crate::core::state::write(list, &library)?;
    }
    let _ = std::fs::remove_file(file);
    Ok(())
}

// What the service keeps about a machine outside its folder goes or moves in before the vault closes.
fn before_lock(root: &Path, name: &str) -> Option<String> {
    let vm_id = machine::load(root, name).ok().and_then(|m| m.vm_id);
    if let Err(e) = stash_iso_use(&isos_path(), &root.join(name), name) {
        crate::server::log(&format!("lock: the ISO list kept a machine's name ({e})"));
    }
    vm_id
}

fn after_lock(name: &str, vm_id: Option<&str>) {
    crate::agent::forget_machine(name, vm_id);
    crate::agent_log::forget_machine(name);
    watch(|w| w.remove(&name.to_lowercase()));
    owners(|o| o.remove(&name.to_lowercase()));
}

fn after_unlock(root: &Path, name: &str, by: &Caller) {
    if let Err(e) = restore_iso_use(&isos_path(), &root.join(name), name) {
        crate::server::log(&format!("lock: the ISO list couldn't take a machine back ({e})"));
    }
    opened(name, by);
}

/// Shuts the machine down (cleanly within `clean`) and locks its vault. A vault that is already locked is detached
/// and its folder's stale mount point removed.
fn lock_machine(root: &Path, name: &str, clean: Duration, guard: &Mutex<()>, wait: bool) -> Result<bool, Fail> {
    let _op = if wait {
        guard.lock().unwrap_or_else(|e| e.into_inner())
    } else {
        match guard.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Ok(false),
        }
    };
    let _sealing = Sealing::begin(root, name);
    let v = vault_of(root, name)?;
    let was_open = outside::is_open(root, name);
    let vm_id = if was_open {
        shut_down(root, name, clean)?;
        before_lock(root, name)
    } else {
        None
    };
    let mut tries = 0;
    loop {
        match v.lock() {
            Ok(()) => break,
            Err(VaultError::Busy | VaultError::Running) if tries < 5 => {
                tries += 1;
                std::thread::sleep(Duration::from_secs(2));
                let _ = shut_down(root, name, Duration::ZERO);
            }
            Err(e) => return Err(e.into()),
        }
    }
    after_lock(name, vm_id.as_deref());
    Ok(was_open)
}

pub fn lock_now(root: &Path, name: &str, clean: Duration) -> Result<bool, Fail> {
    let guard = op_lock(name);
    lock_machine(root, name, clean, &guard, true)
}

/// Every vault locked: at service start and stop, when GpuVM quits, Windows locks, a user signs out or the PC
/// suspends. Errors are logged; the other machines still lock.
pub fn lock_all(reason: &str, clean: Duration) {
    lock_where(reason, clean, |_| true);
}

fn lock_where(reason: &str, clean: Duration, which: impl Fn(&str) -> bool) {
    if let Ok(root) = crate::core::paths::default_root() {
        lock_all_in(&root, reason, clean, which);
    }
}

fn lock_all_in(root: &Path, reason: &str, clean: Duration, which: impl Fn(&str) -> bool) {
    let names = outside::names(root);
    let open: Vec<&String> = names.iter().filter(|n| which(n))
        .filter(|n| outside::is_open(root, n) || vault::image::attached_number(&root.join(".vaults").join(format!("{n}.vhdx"))).is_some()).collect();
    if open.is_empty() {
        return;
    }
    let handles: Vec<_> = open.into_iter().cloned().map(|name| {
        let root = root.to_path_buf();
        std::thread::spawn(move || (lock_now(&root, &name, clean), name))
    }).collect();
    let mut locked = 0;
    for h in handles {
        match h.join() {
            Ok((Ok(_), _)) => locked += 1,
            Ok((Err(e), name)) => crate::server::log(&format!("lock ({reason}): a machine couldn't be locked: {} ({})", without(&e.message, &name), e.code)),
            Err(_) => crate::server::log(&format!("lock ({reason}): a lock failed unexpectedly")),
        }
    }
    crate::server::log(&format!("lock ({reason}): {locked} machine(s) locked"));
}

/// The watcher's decision for one open vault, apart so its rules can be tested.
#[derive(Debug, PartialEq)]
enum Verdict {
    Keep,
    Stopped,
    Idle,
}

fn verdict(running: bool, held: bool, seen_running: bool, off_for: Option<Duration>, idle_for: Duration, idle_minutes: u64) -> Verdict {
    if held || running && idle_minutes == 0 {
        return Verdict::Keep;
    }
    if !running && seen_running && off_for.is_some_and(|d| d >= STOPPED_FOR) {
        return Verdict::Stopped;
    }
    let limit = if idle_minutes > 0 { Duration::from_secs(idle_minutes * 60) } else { OFF_AND_UNUSED };
    let limit = if running { limit } else { limit.min(OFF_AND_UNUSED) };
    if idle_for >= limit { Verdict::Idle } else { Verdict::Keep }
}

fn tick(root: &Path) {
    let idle = idle_minutes();
    let now = Instant::now();
    let open: Vec<String> = outside::names(root).into_iter().filter(|n| outside::is_open(root, n)).collect();
    watch(|w| w.retain(|k, _| open.iter().any(|n| n.to_lowercase() == *k)));
    for name in open {
        let on = running(root, &name);
        let is_held = held(&name);
        let decision = watch(|w| {
            let e = w.entry(name.to_lowercase()).or_insert(Watch { seen_running: on, off_since: None, activity: now });
            if on {
                e.seen_running = true;
                e.off_since = None;
            } else if e.off_since.is_none() {
                e.off_since = Some(now);
            }
            if is_held {
                e.activity = now;
            }
            verdict(on, is_held, e.seen_running, e.off_since.map(|t| now - t), now - e.activity, idle)
        });
        let reason = match decision {
            Verdict::Keep => continue,
            Verdict::Stopped => "the machine shut down",
            Verdict::Idle => "idle",
        };
        let guard = op_lock(&name);
        match lock_machine(root, &name, CLEAN_SHUTDOWN, &guard, false) {
            Ok(true) => crate::server::log(&format!("lock ({reason}): a machine was locked")),
            Ok(false) => {}
            Err(e) => crate::server::log(&format!("lock ({reason}): {} ({})", without(&e.message, &name), e.code)),
        }
    }
}

/// At service start: every vault locked (nothing opens by itself), then the watcher.
pub fn start() {
    std::thread::spawn(|| {
        lock_all("service start", CLEAN_SHUTDOWN);
        if let Ok(root) = crate::core::paths::default_root() {
            for name in outside::names(&root) {
                settle(&root, &name);
            }
        }
        sweep_blobs();
        loop {
            std::thread::sleep(TICK);
            if let Ok(root) = crate::core::paths::default_root() {
                tick(&root);
            }
        }
    });
}

fn sweep_blobs() {
    let dir = crate::agent::agents_dir().join("blobs");
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The service's session notifications: Windows locked or a user signed out. Only the session (or the user) that
/// opened a machine locks it; another person's session, fast user switching included, leaves it open. A machine whose
/// opener isn't known, or an event whose session isn't, locks anyway.
pub fn on_session_change(event: u32, session: Option<u32>) {
    if let Some(reason) = session_reason(event) {
        std::thread::spawn(move || {
            let sid = session.and_then(crate::win::session_sid);
            let owners = owners(|o| o.clone());
            lock_where(reason, CLEAN_SHUTDOWN, |name| locks_for_session(owners.get(&name.to_lowercase()), session, sid.as_deref()));
        });
    }
}

/// Whether a session's lock or sign-out locks a machine opened by `owner`.
fn locks_for_session(owner: Option<&Caller>, session: Option<u32>, sid: Option<&str>) -> bool {
    let (Some(owner), Some(session)) = (owner, session) else { return true };
    owner.session == session || sid.is_some_and(|s| s.eq_ignore_ascii_case(&owner.sid))
}

fn session_reason(event: u32) -> Option<&'static str> {
    const WTS_SESSION_LOGOFF: u32 = 6;
    const WTS_SESSION_LOCK: u32 = 7;
    match event {
        WTS_SESSION_LOCK => Some("Windows locked"),
        WTS_SESSION_LOGOFF => Some("signed out"),
        _ => None,
    }
}

/// The service's power notifications: the PC goes to sleep (Windows gives a few seconds, so the machines are turned
/// off almost at once) and, on waking, anything that stayed open locks.
pub fn on_power_event(event: u32) {
    const PBT_APMSUSPEND: u32 = 4;
    const PBT_APMRESUMESUSPEND: u32 = 7;
    const PBT_APMRESUMEAUTOMATIC: u32 = 18;
    match event {
        PBT_APMSUSPEND => lock_all("suspend", Duration::from_secs(3)),
        PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC => {
            std::thread::spawn(|| lock_all("resume", CLEAN_SHUTDOWN));
        }
        _ => {}
    }
}

fn shared_disk_names(root: &Path, m: &machine::Machine) -> Vec<String> {
    let shared = root.join(".shared");
    m.disks.iter().filter(|d| d.path.parent().is_some_and(|p| p.eq(&shared) || p.to_string_lossy().eq_ignore_ascii_case(&shared.to_string_lossy())))
        .filter_map(|d| d.path.file_stem().map(|s| s.to_string_lossy().into_owned())).collect()
}

fn enable(root: &Path, args: &mut Value, by: &Caller, progress: &mut dyn FnMut(&str)) -> Reply {
    let name = name_arg(args)?;
    let Some(password) = take_secret(args, "Password") else { return Err(fail("bad_request", "Password is required.")) };
    check_new_password(&password)?;
    vault::check_edition()?;
    let m = machine::load(root, &name).map_err(|_| fail("not_found", format!("There's no machine called '{name}'.")))?;
    let saved = crate::core::state::load(root, &name).unwrap_or(Value::Null);
    if saved["disposable"].is_object() {
        return Err(fail("bad_request", format!("'{name}' is disposable: it deletes itself when it is turned off, so it has nothing to lock.")));
    }
    let guard = op_lock(&name);
    let _op = guard.lock().unwrap_or_else(|e| e.into_inner());
    if held(&name) {
        return Err(fail("busy", format!("'{name}' is busy with another task: try again when it ends.")));
    }
    if machine::running(&m).is_some() {
        if !flag(args, "ShutdownIfRunning") {
            return Err(fail("running", format!("'{name}' is running: shut it down first.")));
        }
        progress("Shutting the machine down");
        shut_down(root, &name, CLEAN_SHUTDOWN)?;
    }
    let meta = outside::Meta {
        name: name.clone(),
        icon: text(args, "Icon").map(outside::clean_icon).filter(|i| !i.is_empty()),
        agent: saved["use"].as_str() == Some("agent"),
        shared_disks: shared_disk_names(root, &m),
    };
    outside::write_meta(root, &meta)?;
    let _sealing = Sealing::begin(root, &name);
    let v = vault_of(root, &name)?;
    progress("Moving the machine into its vault");
    let created = match v.create(&password) {
        Ok(c) => c,
        Err(e) => {
            if v.status().map(|s| s.state == State::Plain).unwrap_or(false) {
                outside::remove_meta(root, &name);
            }
            return Err(e.into());
        }
    };
    drop(password);
    let start = flag(args, "Start");
    let state = if start {
        opened(&name, by);
        "unlocked"
    } else {
        progress("Locking it");
        let vm_id = before_lock(root, &name);
        v.lock()?;
        after_lock(&name, vm_id.as_deref());
        "locked"
    };
    crate::server::log("lock: a machine moved into its vault");
    let drive = crate::core::sys::drive_of(root);
    Ok(vec![json!({ "name": name, "state": state, "recoveryKey": created.recovery_key.as_str(), "wipe": { "offered": true, "drive": drive } })])
}

fn unlock(root: &Path, args: &mut Value, by: &Caller) -> Reply {
    let name = name_arg(args)?;
    let secret = credential(args)?;
    if !outside::has_vault(root, &name) {
        return Err(VaultError::NoVault.into());
    }
    let guard = op_lock(&name);
    let _op = guard.lock().unwrap_or_else(|e| e.into_inner());
    let _sealing = Sealing::begin(root, &name);
    let v = vault_of(root, &name)?;
    v.unlock(secret.credential())?;
    drop(secret);
    after_unlock(root, &name, by);
    Ok(vec![json!({ "name": name, "state": "unlocked", "start": flag(args, "Start") })])
}

fn disable(root: &Path, args: &mut Value, progress: &mut dyn FnMut(&str)) -> Reply {
    let name = name_arg(args)?;
    let secret = credential(args)?;
    let guard = op_lock(&name);
    let _op = guard.lock().unwrap_or_else(|e| e.into_inner());
    let _sealing = Sealing::begin(root, &name);
    let v = vault_of(root, &name)?;
    progress("Moving the machine out of its vault");
    v.remove(secret.credential())?;
    drop(secret);
    outside::remove_meta(root, &name);
    if let Err(e) = restore_iso_use(&isos_path(), &root.join(&name), &name) {
        crate::server::log(&format!("lock: the ISO list couldn't take a machine back ({e})"));
    }
    watch(|w| w.remove(&name.to_lowercase()));
    crate::server::log("lock: a machine's lock was taken off");
    Ok(vec![json!({ "name": name, "state": "plain" })])
}

fn set_password(root: &Path, args: &mut Value) -> Reply {
    let name = name_arg(args)?;
    let secret = credential(args)?;
    let Some(new_password) = take_secret(args, "NewPassword") else { return Err(fail("bad_request", "NewPassword is required.")) };
    check_new_password(&new_password)?;
    let guard = op_lock(&name);
    let _op = guard.lock().unwrap_or_else(|e| e.into_inner());
    let _sealing = Sealing::begin(root, &name);
    let v = vault_of(root, &name)?;
    v.change_password(secret.credential(), &new_password)?;
    Ok(vec![json!({ "name": name, "changed": true })])
}

fn lock_cmd(root: &Path, args: &Value) -> Reply {
    let clean = Duration::from_secs(args.get("TimeoutSec").and_then(Value::as_u64).unwrap_or(CLEAN_SHUTDOWN.as_secs()).min(600));
    if flag(args, "All") {
        lock_all("asked", clean);
        return Ok(outside::names(root).into_iter().map(|n| json!({ "name": n, "state": if outside::is_open(root, &n) { "unlocked" } else { "locked" } })).collect());
    }
    let name = name_arg(args)?;
    if !outside::has_vault(root, &name) {
        return Err(VaultError::NoVault.into());
    }
    lock_now(root, &name, clean)?;
    Ok(vec![json!({ "name": name, "state": "locked" })])
}

fn machine_status(root: &Path, name: &str, full: bool) -> Value {
    let meta = outside::read_meta(root, name);
    let open = outside::is_open(root, name);
    let state = if full {
        match Vault::for_machine(root, name).and_then(|v| v.status()) {
            Ok(s) => match s.state {
                State::Plain => "plain".to_string(),
                State::Locked => "locked".into(),
                State::Unlocked if open => "unlocked".into(),
                State::Unlocked => "locked".into(),
                State::Damaged(_) => "damaged".into(),
            },
            Err(_) => "damaged".into(),
        }
    } else if open {
        "unlocked".into()
    } else {
        "locked".into()
    };
    let wait = Vault::for_machine(root, name).ok().and_then(|v| v.throttle.check().err()).map(|w| w.as_millis() as u64);
    json!({
        "name": name, "state": state, "icon": meta.icon, "waitMs": wait,
        // What stays outside the vault, for the app to say so: shared disks and files accepted into Downloads\GpuVM.
        "outside": { "sharedDisks": meta.shared_disks, "downloads": true },
    })
}

fn status(args: &Value) -> Reply {
    let root = crate::core::paths::default_root().ok();
    let machines: Vec<Value> = match (&root, text(args, "Name")) {
        (Some(root), Some(name)) => {
            machine::valid_name(name).map_err(|e| fail("bad_request", e))?;
            if outside::has_vault(root, name) { vec![machine_status(root, name, true)] } else { vec![json!({ "name": name, "state": "plain" })] }
        }
        (Some(root), None) => outside::names(root).iter().map(|n| machine_status(root, n, false)).collect(),
        (None, _) => Vec::new(),
    };
    Ok(vec![json!({ "edition": edition(), "settings": settings_json(), "machines": machines, "wipe": wipe_status() })])
}

fn set_settings(args: &Value) -> Reply {
    let Some(minutes) = args.get("IdleMinutes") else { return Ok(vec![settings_json()]) };
    let minutes = minutes.as_u64().filter(|m| *m <= 24 * 60).ok_or_else(|| fail("bad_request", "IdleMinutes is 0 (off) to 1440."))?;
    let path = settings_path();
    let mut data = crate::core::json::read(&path).unwrap_or_else(|_| json!({}));
    if !data.is_object() {
        data = json!({});
    }
    data["idleMinutes"] = json!(minutes);
    crate::core::state::write(&path, &data)?;
    Ok(vec![settings_json()])
}

fn delete_files(root: &Path, name: &str) -> Result<(), String> {
    unseal(root, name);
    let v = Vault::for_machine(root, name).map_err(|e| e.to_string())?;
    v.lock().map_err(|e| e.to_string())?;
    crate::hcs::disk::remove_retrying(&v.image, Duration::from_secs(10)).or_else(|e| if v.image.exists() { Err(format!("{}: {e}", v.image.display())) } else { Ok(()) })?;
    for f in [v.header.clone(), v.header.with_extension("json.next"), v.header.with_extension("json.tmp")] {
        let _ = std::fs::remove_file(f);
    }
    let _ = std::fs::remove_dir(&v.staging);
    v.throttle.clear();
    outside::remove_meta(root, name);
    if vault::image::is_reparse(&v.folder) {
        let _ = vault::image::unmount(&v.folder);
    }
    match std::fs::remove_dir(&v.folder) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", v.folder.display())),
        _ => {}
    }
    Ok(())
}

/// Remove-GpuVM of a locked machine (confirmed as administrator, with its disk): the vault and everything about the
/// machine outside it go for good. What is inside was unreadable anyway.
pub fn delete_locked(name: &str) -> Result<Vec<Value>, String> {
    let root = crate::core::paths::default_root()?;
    // An unlocked machine shuts down and its vault closes first, so nothing of it is left in use.
    if outside::is_open(&root, name) {
        lock_now(&root, name, CLEAN_SHUTDOWN).map_err(|f| f.message)?;
    }
    let guard = op_lock(name);
    let _op = guard.lock().unwrap_or_else(|e| e.into_inner());
    let folder = root.join(name);
    delete_files(&root, name)?;
    crate::agent::forget_folder(&folder);
    crate::agent::forget_machine(name, None);
    crate::agent_log::forget_machine(name);
    watch(|w| w.remove(&name.to_lowercase()));
    crate::server::log("lock: a locked machine was deleted with its vault");
    Ok(Vec::new())
}

// The wipe of the free space on the machines' drive, after the plaintext originals of a machine were deleted.
// `cipher /w` writes 0x00, 0xFF and random bytes over every free cluster (three passes); stopping it ends the
// program and removes its temporary folder. On an SSD the drive's own remapping can keep old blocks out of reach.
#[derive(Clone)]
struct Wipe {
    drive: String,
    phase: u8,
    pass_start_free: u64,
    percent: f64,
    running: bool,
    stopped: bool,
    error: Option<String>,
    started_ms: u64,
    pid: Option<u32>,
}

static WIPE: Mutex<Option<Wipe>> = Mutex::new(None);
pub(crate) static WIPING: AtomicBool = AtomicBool::new(false);

pub fn wiping() -> bool {
    WIPING.load(Ordering::SeqCst)
}

fn wipe_status() -> Value {
    match WIPE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        None => json!({ "running": false }),
        Some(w) => json!({ "running": w.running, "drive": w.drive, "phase": w.phase, "phases": 3, "percent": (w.percent * 10.0).round() / 10.0,
            "stopped": w.stopped, "error": w.error, "startedAt": w.started_ms }),
    }
}

/// Which pass a line of cipher's output starts (its text is in Windows' language, so the byte values tell).
fn wipe_phase(line: &str, current: u8) -> u8 {
    let l = line.trim();
    if l.is_empty() || l.chars().all(|c| c == '.') {
        return current;
    }
    if l.contains("0x00") {
        1
    } else if l.to_ascii_uppercase().contains("0XFF") {
        2
    } else if current == 2 {
        3
    } else {
        current
    }
}

/// The whole wipe's progress: each pass a third, within a pass how much of the free space it has filled.
fn wipe_percent(phase: u8, pass_start_free: u64, free_now: u64) -> f64 {
    if phase == 0 {
        return 0.0;
    }
    let within = if pass_start_free == 0 { 0.0 } else { pass_start_free.saturating_sub(free_now) as f64 / pass_start_free as f64 };
    ((phase as f64 - 1.0 + within.clamp(0.0, 1.0)) / 3.0 * 100.0).clamp(0.0, 100.0)
}

fn valid_drive(drive: &str) -> Option<String> {
    let d = drive.trim().trim_end_matches('\\').to_ascii_uppercase();
    (d.len() == 2 && d.as_bytes()[0].is_ascii_alphabetic() && d.as_bytes()[1] == b':').then_some(d)
}

fn start_wipe(args: &Value) -> Reply {
    let root = root()?;
    let drive = match text(args, "Drive") {
        Some(d) => valid_drive(d).ok_or_else(|| fail("bad_request", "Drive is a letter and a colon, like C:."))?,
        None => crate::core::sys::drive_of(&root),
    };
    if machine::list(&root).iter().any(|m| machine::running(m).is_some()) {
        return Err(fail("running", "Shut down every machine first: the wipe fills the drive for a while."));
    }
    let mut slot = WIPE.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|w| w.running) {
        return Err(fail("busy", "The free space is already being wiped."));
    }
    let mut child = std::process::Command::new(crate::core::paths::system_exe("cipher.exe"))
        .arg(format!("/w:{drive}\\"))
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
        .spawn().map_err(|e| fail("failed", format!("cipher couldn't start: {e}")))?;
    let started_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    *slot = Some(Wipe { drive: drive.clone(), phase: 0, pass_start_free: 0, percent: 0.0, running: true, stopped: false, error: None, started_ms, pid: Some(child.id()) });
    WIPING.store(true, Ordering::SeqCst);
    drop(slot);
    let stdout = child.stdout.take();
    let busy = crate::server::Busy::for_command("Start-GpuVMWipeFreeSpace");
    std::thread::spawn(move || {
        let _busy = busy;
        let path = PathBuf::from(format!("{drive}\\"));
        let progress = Arc::new(AtomicBool::new(true));
        let ticker = {
            let progress = progress.clone();
            let path = path.clone();
            std::thread::spawn(move || {
                while progress.load(Ordering::SeqCst) {
                    let free = crate::core::sys::drive_free(&path);
                    if let Some(w) = WIPE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                        w.percent = wipe_percent(w.phase, w.pass_start_free, free);
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            })
        };
        if let Some(out) = stdout {
            use std::io::Read;
            let mut out = out;
            let mut buf = [0u8; 512];
            let mut line = Vec::new();
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 {
                    break;
                }
                for &b in &buf[..n] {
                    if b == b'\n' || b == b'\r' {
                        let text = String::from_utf8_lossy(&line).into_owned();
                        line.clear();
                        if let Some(w) = WIPE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                            let next = wipe_phase(&text, w.phase);
                            if next != w.phase {
                                w.phase = next;
                                w.pass_start_free = crate::core::sys::drive_free(&path);
                            }
                        }
                    } else if line.len() < 4096 {
                        line.push(b);
                    }
                }
            }
        }
        let status = child.wait();
        progress.store(false, Ordering::SeqCst);
        let _ = ticker.join();
        let leftover = path.join("EFSTMPWP");
        if leftover.exists() {
            let _ = std::fs::remove_dir_all(&leftover);
        }
        if let Some(w) = WIPE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            w.running = false;
            w.pid = None;
            match status {
                Ok(s) if s.success() => w.percent = 100.0,
                Ok(_) if w.stopped => {}
                Ok(s) => w.error = Some(format!("cipher ended with code {}", s.code().unwrap_or(-1))),
                Err(e) => w.error = Some(e.to_string()),
            }
        }
        WIPING.store(false, Ordering::SeqCst);
    });
    Ok(vec![wipe_status()])
}

fn stop_wipe() -> Reply {
    let pid = {
        let mut slot = WIPE.lock().unwrap_or_else(|e| e.into_inner());
        match slot.as_mut().filter(|w| w.running) {
            Some(w) => {
                w.stopped = true;
                w.pid
            }
            None => None,
        }
    };
    if let Some(pid) = pid {
        use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !h.is_null() {
                TerminateProcess(h, 1);
                windows_sys::Win32::Foundation::CloseHandle(h);
            }
        }
    }
    Ok(vec![wipe_status()])
}

/// Stops a running wipe when the service stops.
pub fn stop_wipe_now() {
    let _ = stop_wipe();
}

// Captures of a machine with a lock live in `<machine>\captures\` inside the vault. The viewer's file is opened as the
// person (it is in their folder), checked like the app checks it, copied in as the service and deleted.
fn capture_name(name: &str) -> Option<(String, &'static str)> {
    let (stem, ext) = name.rsplit_once('.')?;
    let ext = match ext { "png" => "png", "mp4" => "mp4", _ => return None };
    let mut parts = stem.split('-');
    let kind = match (parts.next()?, ext) { ("shot", "png") => "shot", ("clip", "mp4") => "clip", ("replay", "mp4") => "replay", _ => return None };
    let (date, time, n) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || date.len() != 8 || time.len() != 6 || n.is_empty() || n.len() > 4 || !date.bytes().chain(time.bytes()).chain(n.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((format!("{kind} {}-{}-{} {}.{}.{}", &date[..4], &date[4..6], &date[6..], &time[..2], &time[2..4], &time[4..]), ext))
}

fn as_client<T>(pipe: HANDLE, f: impl FnOnce() -> T) -> Result<T, Fail> {
    use windows_sys::Win32::Security::RevertToSelf;
    use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
    if unsafe { ImpersonateNamedPipeClient(pipe) } == 0 {
        return Err(fail("failed", crate::win::last_error("ImpersonateNamedPipeClient")));
    }
    let out = f();
    if unsafe { RevertToSelf() } == 0 {
        crate::server::log("RevertToSelf failed; the service stops");
        std::process::exit(1);
    }
    Ok(out)
}

fn open_file(path: &Path, write: bool) -> Result<std::fs::File, String> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const DELETE: u32 = 0x0001_0000;
    const GENERIC_READ: u32 = 0x8000_0000;
    let mut o = std::fs::OpenOptions::new();
    if write {
        o.write(true).create_new(true);
    } else {
        o.read(true).access_mode(GENERIC_READ | DELETE).share_mode(1);
    }
    o.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn plain_file(file: &std::fs::File, expected: &Path) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, GetFinalPathNameByHandleW, BY_HANDLE_FILE_INFORMATION, FILE_NAME_NORMALIZED};
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
        return false;
    }
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle() as _, buf.as_mut_ptr(), buf.len() as u32, FILE_NAME_NORMALIZED) } as usize;
    if n == 0 || n >= buf.len() {
        return false;
    }
    let real = String::from_utf16_lossy(&buf[..n]).to_lowercase();
    let want = format!("\\\\?\\{}", expected.to_string_lossy()).to_lowercase();
    info.dwFileAttributes & (0x400 | 0x10) == 0 && info.nNumberOfLinks == 1 && real == want
}

fn delete_by_handle(file: &std::fs::File) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO};
    let mut d = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    unsafe { SetFileInformationByHandle(file.as_raw_handle() as _, FileDispositionInfo, &mut d as *mut _ as _, std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32) };
}

fn open_vault_folder(root: &Path, args: &Value) -> Result<(String, PathBuf), Fail> {
    let name = name_arg(args)?;
    if !outside::has_vault(root, &name) {
        return Err(VaultError::NoVault.into());
    }
    if !outside::is_open(root, &name) {
        return Err(fail(outside::LOCKED, outside::locked_message(&name)));
    }
    let dir = root.join(&name).join(CAPTURES);
    Ok((name, dir))
}

fn save_capture(root: &Path, args: &Value, pipe: HANDLE) -> Reply {
    let source = PathBuf::from(text(args, "Source").ok_or_else(|| fail("bad_request", "Source is required."))?);
    let file_name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (shown, ext) = capture_name(&file_name).ok_or_else(|| fail("bad_request", "That isn't a capture of the viewer."))?;
    if !crate::win::is_plain_local_path(&source.to_string_lossy()) {
        return Err(fail("bad_request", "That isn't a path on a disk of this PC."));
    }
    // A locked machine's capture is never kept outside: the viewer's copy goes either way.
    let target = open_vault_folder(root, args);
    let src = as_client(pipe, || open_file(&source, false))?.map_err(|e| fail("failed", e))?;
    let (name, dir) = match target {
        Ok(t) => t,
        Err(e) => {
            delete_by_handle(&src);
            return Err(e);
        }
    };
    if !plain_file(&src, &source) {
        return Err(fail("bad_request", "The capture is a link or has another name; it isn't moved."));
    }
    std::fs::create_dir_all(&dir).map_err(|e| fail("failed", format!("{}: {e}", dir.display())))?;
    let (mut out, path) = (1..100).find_map(|i| {
        let file = if i == 1 { format!("{shown}.{ext}") } else { format!("{shown} ({i}).{ext}") };
        let p = dir.join(&file);
        std::fs::OpenOptions::new().write(true).create_new(true).open(&p).ok().map(|f| (f, p))
    }).ok_or_else(|| fail("failed", "No free name for the capture."))?;
    let mut src_read = &src;
    let mut head = [0u8; 12];
    let copied = (|| -> std::io::Result<u64> {
        use std::io::{Read, Write};
        src_read.read_exact(&mut head)?;
        let ok = if ext == "png" { head[..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] } else { &head[4..8] == b"ftyp" };
        if !ok {
            return Err(std::io::Error::other("format"));
        }
        out.write_all(&head)?;
        let n = std::io::copy(&mut src_read, &mut out)?;
        out.flush()?;
        Ok(n + head.len() as u64)
    })();
    drop(out);
    match copied {
        Ok(bytes) => {
            delete_by_handle(&src);
            touch(&name);
            Ok(vec![json!({ "name": name, "file": path.file_name().map(|n| n.to_string_lossy().into_owned()), "bytes": bytes })])
        }
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(fail("failed", format!("The capture couldn't be kept: {e}")))
        }
    }
}

fn list_captures(root: &Path, args: &Value) -> Reply {
    let (name, dir) = open_vault_folder(root, args)?;
    let Ok(entries) = std::fs::read_dir(&dir) else { return Ok(Vec::new()) };
    let mut out: Vec<Value> = entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| {
        let meta = e.metadata().ok();
        let at = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
        json!({ "name": name, "file": e.file_name().to_string_lossy(), "bytes": meta.map(|m| m.len()), "at": at })
    }).collect();
    out.sort_by_key(|v| std::cmp::Reverse(v["at"].as_u64().unwrap_or(0)));
    Ok(out)
}

fn capture_file_ok(file: &str) -> bool {
    !file.is_empty() && file.len() <= 120 && !file.contains(['\\', '/', ':']) && file != "." && file != ".."
        && (file.ends_with(".png") || file.ends_with(".mp4")) && file.chars().all(|c| !c.is_control())
}

fn export_capture(root: &Path, args: &Value, pipe: HANDLE) -> Reply {
    let (name, dir) = open_vault_folder(root, args)?;
    let file = text(args, "File").filter(|f| capture_file_ok(f)).ok_or_else(|| fail("bad_request", "File is a capture's name from Get-GpuVMCapture."))?;
    let destination = text(args, "Destination").ok_or_else(|| fail("bad_request", "Destination is required."))?;
    if !crate::win::is_plain_local_path(destination) {
        return Err(fail("bad_request", format!("{destination} isn't a folder on a disk of this PC.")));
    }
    let source = dir.join(file);
    let mut src = open_file(&source, false).map_err(|_| fail("not_found", "That capture isn't there."))?;
    if !plain_file(&src, &source) {
        return Err(fail("bad_request", "That capture isn't a plain file."));
    }
    let target = Path::new(destination).join(file);
    if as_client(pipe, || std::fs::symlink_metadata(&target).is_ok())? {
        return Err(fail("exists", format!("There's already a file named {file} there.")));
    }
    // Created as the person, so the file is theirs and only where they may write.
    let mut out = as_client(pipe, || open_file(&target, true))?.map_err(|e| fail("failed", e))?;
    let copied = std::io::copy(&mut src, &mut out).and_then(|n| std::io::Write::flush(&mut out).map(|_| n));
    drop(out);
    let zone = {
        let mut z = target.clone().into_os_string();
        z.push(":Zone.Identifier");
        PathBuf::from(z)
    };
    let marked = as_client(pipe, || std::fs::write(&zone, "[ZoneTransfer]\r\nZoneId=3\r\n").is_ok()).unwrap_or(false);
    match copied {
        Ok(bytes) if marked => {
            touch(&name);
            Ok(vec![json!({ "name": name, "path": target, "bytes": bytes })])
        }
        Ok(_) => {
            let _ = as_client(pipe, || std::fs::remove_file(&target));
            Err(fail("failed", "The exported file couldn't be marked as coming from a machine, so it wasn't kept."))
        }
        Err(e) => {
            let _ = as_client(pipe, || std::fs::remove_file(&target));
            Err(fail("failed", format!("The capture couldn't be exported: {e}")))
        }
    }
}

/// Runs one lock command. `progress` sends a progress event to the client.
pub fn command(cmd: &str, args: &mut Value, pipe: HANDLE, by: &Caller, progress: &mut dyn FnMut(&str)) -> Reply {
    if args.is_null() {
        *args = json!({});
    }
    if !args.is_object() {
        return Err(fail("bad_request", "Arguments must be an object."));
    }
    let allowed = ARGS.iter().find(|(c, _)| *c == cmd).map(|(_, a)| *a).unwrap_or(&[]);
    if let Some(k) = args.as_object().unwrap().keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(fail("bad_request", format!("Argument not allowed: {k}")));
    }
    match cmd {
        "Get-GpuVMLockStatus" => status(args),
        "Set-GpuVMLockSettings" => set_settings(args),
        "Set-GpuVMLockActivity" => {
            touch(&name_arg(args)?);
            Ok(Vec::new())
        }
        "Start-GpuVMWipeFreeSpace" => start_wipe(args),
        "Get-GpuVMWipeFreeSpace" => Ok(vec![wipe_status()]),
        "Stop-GpuVMWipeFreeSpace" => stop_wipe(),
        _ => {
            let root = root()?;
            match cmd {
                "Lock-GpuVM" => lock_cmd(&root, args),
                "Unlock-GpuVM" => unlock(&root, args, by),
                "Enable-GpuVMLock" => enable(&root, args, by, progress),
                "Disable-GpuVMLock" => disable(&root, args, progress),
                "Set-GpuVMLockPassword" => set_password(&root, args),
                "Save-GpuVMCapture" => save_capture(&root, args, pipe),
                "Get-GpuVMCapture" => list_captures(&root, args),
                "Export-GpuVMCapture" => export_capture(&root, args, pipe),
                _ => Err(fail("bad_request", format!("Unknown command {cmd}"))),
            }
        }
    }
}

pub fn result_line(id: &Value, reply: Reply) -> Value {
    match reply {
        Ok(data) => json!({ "id": id, "type": "result", "ok": true, "data": data }),
        Err(f) => {
            let mut v = json!({ "id": id, "type": "result", "ok": false, "error": f.message, "code": f.code });
            if let Some(ms) = f.wait_ms {
                v["waitMs"] = json!(ms);
            }
            v
        }
    }
}

/// Wipes the strings of a result line that carried a secret (the recovery key) once it was sent.
pub fn wipe_line(v: &mut Value) {
    use zeroize::Zeroize;
    for item in v["data"].as_array_mut().into_iter().flatten() {
        if let Some(Value::String(s)) = item.get_mut("recoveryKey") {
            s.zeroize();
        }
    }
}

#[cfg(test)]
mod live;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::vault::outside::tests::{lock_files, scratch};

    #[test]
    fn a_new_password_has_eight_characters_at_least() {
        assert_eq!(check_new_password("short").unwrap_err().code, "bad_password");
        assert_eq!(check_new_password("1234567").unwrap_err().code, "bad_password");
        assert!(check_new_password("12345678").is_ok());
        assert!(check_new_password("ñandú-ok").is_ok(), "characters, not bytes");
        assert!(check_new_password(&"x".repeat(1025)).is_err());
    }

    #[test]
    fn secrets_leave_the_request_and_only_one_kind_is_taken() {
        let mut args = json!({ "Name": "m1", "Password": "hunter2-long", "Start": true });
        let Secret::Password(p) = credential(&mut args).unwrap() else { panic!() };
        assert_eq!(p.as_str(), "hunter2-long");
        assert!(args.get("Password").is_none(), "the password is no longer in the request");
        let mut both = json!({ "Password": "a", "RecoveryKey": "b" });
        assert_eq!(credential(&mut both).err().unwrap().code, "bad_request");
        assert_eq!(credential(&mut json!({})).err().unwrap().code, "bad_request");
        let mut key = json!({ "RecoveryKey": "000011-000022" });
        assert!(matches!(credential(&mut key).unwrap(), Secret::RecoveryKey(_)));
        let mut empty = json!({ "Password": "" });
        assert!(credential(&mut empty).is_err());
    }

    #[test]
    fn vault_errors_become_codes_the_app_can_show() {
        let f: Fail = VaultError::Throttled { wait: Duration::from_millis(4000) }.into();
        assert_eq!((f.code, f.wait_ms), ("throttled", Some(4000)));
        let line = result_line(&json!(7), Err(f));
        assert_eq!(line["waitMs"], 4000);
        assert_eq!(line["code"], "throttled");
        for (e, code) in [(VaultError::WrongPassword, "wrong_password"), (VaultError::WrongRecoveryKey, "wrong_recovery_key"), (VaultError::MalformedRecoveryKey, "bad_recovery_key"),
            (VaultError::NotSupportedEdition { product: 0x65 }, "not_supported"), (VaultError::Running, "running"), (VaultError::NoVault, "no_lock")] {
            assert_eq!(Fail::from(e).code, code);
        }
    }

    #[test]
    fn the_watcher_locks_a_machine_that_stopped_or_sat_unused() {
        use Verdict::*;
        let m = |x: u64| Duration::from_secs(x * 60);
        assert_eq!(verdict(true, false, true, None, m(1), 30), Keep);
        assert_eq!(verdict(true, false, true, None, m(31), 30), Idle, "running but nobody used it for the preference's minutes");
        assert_eq!(verdict(true, false, true, None, m(500), 0), Keep, "idle lock off: a running machine stays open");
        assert_eq!(verdict(false, false, true, Some(Duration::from_secs(5)), m(0), 30), Keep, "a restart has a moment to come back");
        assert_eq!(verdict(false, false, true, Some(Duration::from_secs(11)), m(0), 30), Stopped);
        assert_eq!(verdict(false, true, true, Some(m(5)), m(60), 30), Keep, "a command on it (an export) holds it");
        assert_eq!(verdict(false, false, false, Some(m(3)), m(3), 30), Keep, "unlocked to be started: not yet");
        assert_eq!(verdict(false, false, false, Some(m(16)), m(16), 0), Idle, "left unlocked and off: 15 minutes at most");
        assert_eq!(verdict(false, false, false, Some(m(16)), m(16), 60), Idle);
        assert_eq!(verdict(false, false, false, Some(m(6)), m(6), 5), Idle);
    }

    #[test]
    fn windows_locking_and_signing_out_are_the_session_events() {
        assert_eq!(session_reason(7), Some("Windows locked"));
        assert_eq!(session_reason(6), Some("signed out"));
        for other in [1, 2, 3, 4, 5, 8, 9] {
            assert_eq!(session_reason(other), None, "session event {other}");
        }
    }

    #[test]
    fn only_the_openers_session_locks_its_machine() {
        let owner = Caller { session: 2, sid: "S-1-5-21-1-2-3-1001".into() };
        assert!(locks_for_session(Some(&owner), Some(2), Some("S-1-5-21-1-2-3-1001")), "the owner locked their session");
        assert!(locks_for_session(Some(&owner), Some(2), None), "the owner signed out: the session's user can't be read anymore");
        assert!(locks_for_session(Some(&owner), Some(5), Some("s-1-5-21-1-2-3-1001")), "the same person in another session");
        assert!(!locks_for_session(Some(&owner), Some(3), Some("S-1-5-21-1-2-3-1002")), "another person's session");
        assert!(!locks_for_session(Some(&owner), Some(3), None), "another session whose user can't be read");
        assert!(locks_for_session(None, Some(3), Some("S-1-5-21-1-2-3-1002")), "a machine whose opener isn't known");
        assert!(locks_for_session(Some(&owner), None, None), "an event without its session");
    }

    #[test]
    fn holds_count_and_touch() {
        opened("held-test", &Caller { session: 1, sid: "S-1-5-21-1-2-3-1001".into() });
        assert!(!held("held-test"));
        let a = hold(vec!["Held-Test".into()]);
        let b = hold(vec!["held-test".into()]);
        assert!(held("HELD-TEST"));
        drop(a);
        assert!(held("held-test"));
        drop(b);
        assert!(!held("held-test"));
        watch(|w| w.remove("held-test"));
    }

    #[test]
    fn the_wipe_reads_its_passes_in_any_language() {
        let mut p = 0;
        for (line, want) in [("To remove as much data as possible, please close all other applications while running CIPHER /W.", 0), ("Writing 0x00", 1),
            ("......................................", 1), ("Escribiendo 0xFF", 2), ("...", 2), ("Escribiendo números aleatorios", 3), ("", 3)] {
            p = wipe_phase(line, p);
            assert_eq!(p, want, "{line}");
        }
        assert_eq!(wipe_percent(0, 100, 50), 0.0);
        assert_eq!(wipe_percent(1, 100, 100), 0.0);
        assert!((wipe_percent(1, 100, 40) - 20.0).abs() < 1e-9);
        assert!((wipe_percent(3, 100, 0) - 100.0).abs() < 1e-9);
        assert!((wipe_percent(2, 0, 0) - 33.333).abs() < 0.01);
        assert_eq!(valid_drive("c:\\").as_deref(), Some("C:"));
        assert!(valid_drive("C:\\x").is_none() && valid_drive("1:").is_none());
    }

    #[test]
    fn captures_keep_only_the_viewer_s_names() {
        assert_eq!(capture_name("shot-20261118-210413-1.png"), Some(("shot 2026-11-18 21.04.13".into(), "png")));
        assert_eq!(capture_name("clip-20261118-210413-12.mp4").map(|c| c.1), Some("mp4"));
        for bad in ["shot-20261118-210413-1.mp4", "x.png", "shot-2026111-210413-1.png", "shot-20261118-210413-1.png.part", "..\\shot-20261118-210413-1.png"] {
            assert!(capture_name(bad).is_none(), "{bad}");
        }
        assert!(capture_file_ok("shot 2026-11-18 21.04.13.png") && capture_file_ok("clip 2026-11-18 21.04.13 (2).mp4"));
        for bad in ["..", "a\\b.png", "c:x.png", "x.exe", "", "x.png:Zone.Identifier"] {
            assert!(!capture_file_ok(bad), "{bad}");
        }
    }

    #[test]
    fn the_iso_list_forgets_a_locked_machine_and_takes_it_back() {
        let root = scratch("isos");
        let list = root.join("isos.json");
        let folder = root.join("m1");
        std::fs::create_dir_all(&folder).unwrap();
        crate::core::state::write(&list, &json!({ "isos": [{ "path": "D:\\w11.iso", "usedBy": ["M1", "other"] }, { "path": "D:\\x.iso", "usedBy": ["other"] }] })).unwrap();
        stash_iso_use(&list, &folder, "m1").unwrap();
        let l = crate::core::json::read(&list).unwrap();
        assert_eq!(l["isos"][0]["usedBy"], json!(["other"]));
        assert!(!std::fs::read_to_string(&list).unwrap().to_lowercase().contains("m1"));
        assert!(folder.join(ISO_USE).exists());
        restore_iso_use(&list, &folder, "m1").unwrap();
        let l = crate::core::json::read(&list).unwrap();
        assert_eq!(l["isos"][0]["usedBy"], json!(["other", "m1"]));
        assert_eq!(l["isos"][1]["usedBy"], json!(["other"]));
        assert!(!folder.join(ISO_USE).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deleting_a_locked_machine_leaves_nothing_of_it() {
        let root = scratch("delete");
        lock_files(&root, "m1");
        outside::write_meta(&root, &outside::Meta { name: "m1".into(), ..Default::default() }).unwrap();
        std::fs::write(root.join(".vaults").join("m1.vhdx"), b"not attached").unwrap();
        delete_files(&root, "m1").unwrap();
        assert!(!outside::has_vault(&root, "m1"));
        assert!(!root.join("m1").exists());
        assert_eq!(std::fs::read_dir(root.join(".vaults")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn commands_take_only_their_arguments_and_the_table_is_complete() {
        for cmd in COMMANDS {
            assert!(ARGS.iter().any(|(c, _)| c == cmd), "{cmd}");
        }
        let mut args = json!({ "Name": "m1", "Sneaky": 1 });
        let e = command("Lock-GpuVM", &mut args, std::ptr::null_mut(), &Caller { session: 1, sid: "S-1-5-18".into() }, &mut |_| {}).unwrap_err();
        assert!(e.message.contains("Sneaky"));
        let e = command("Set-GpuVMLockSettings", &mut json!({ "IdleMinutes": 5000 }), std::ptr::null_mut(), &Caller { session: 1, sid: "S-1-5-18".into() }, &mut |_| {}).unwrap_err();
        assert_eq!(e.code, "bad_request");
    }

    #[test]
    fn the_status_names_the_edition_and_why_not() {
        let e = edition();
        assert!(e["supported"].is_boolean());
        assert_eq!(e["reason"].is_null(), e["supported"] == json!(true));
    }

    #[test]
    fn a_locked_machine_s_status_says_only_name_icon_and_what_stays_outside() {
        let root = scratch("status");
        lock_files(&root, "m1");
        outside::write_meta(&root, &outside::Meta { name: "m1".into(), icon: Some("v2".into()), agent: false, shared_disks: vec!["data".into()] }).unwrap();
        let s = machine_status(&root, "m1", false);
        assert_eq!(s["state"], "locked");
        assert_eq!(s["icon"], "v2");
        assert_eq!(s["outside"]["sharedDisks"], json!(["data"]));
        let keys: Vec<String> = s.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["name", "state", "icon", "waitMs", "outside"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}

//! The machine lock: each locked machine's folder lives in a vault, a VHDX with one BitLocker volume
//! (XTS-AES-256, used space only) whose password protector is derived from the person's password with Argon2id.
//!
//! Files, all in `<root>\.vaults\` (Administrators and SYSTEM only; not a valid machine name, so listings skip it):
//! `<name>.vhdx` the vault, `<name>.json` the header (Argon2id costs and salt, nothing that checks a guess) and
//! `<name>.mount\`, a mount point used only while files move in or out. `outside` adds `<name>.meta.json` (name,
//! icon, agent use, attached shared disks): all a locked machine shows.
//!
//! States (`classify`):
//! - Plain: no header, no vault. The machine folder holds its files in the clear.
//! - Locked: the vault is detached (or attached and BitLocker-locked); the machine folder is an empty directory.
//! - Unlocked: attached with `image::DEVICE_SDDL`, BitLocker unlocked, the volume mounted on the machine folder
//!   itself (no drive letter), its root Administrators + SYSTEM only.
//! - Damaged: a header without its vault or the reverse, or an attached vault without a BitLocker volume.
//!
//! Invariants:
//! - The password and the derived passphrase exist only in memory during one call, and are zeroized after it.
//! - Nothing opens a vault by itself: the attach has its own lifetime, so after a restart every vault is Locked
//!   (the folder's leftover mount point is removed on the next unlock or lock).
//! - Lock refuses while the machine runs and never forces BitLocker's lock (a forced lock orphans a running VM).
//! - Files move in only after the volume is fully encrypted, so no plaintext is ever written into the vault.
//! - Moving a machine in deletes the plaintext originals with ordinary deletes: their blocks stay on the host disk
//!   until overwritten (`cipher /w` on that drive wipes free space; a separate, optional step).
//! - Wrong passwords and recovery keys are throttled per machine (`throttle`); the caller runs one operation per
//!   machine at a time.
#![allow(dead_code)]

pub mod fve;
pub mod image;
pub mod kdf;
pub mod outside;
pub mod throttle;

#[cfg(test)]
mod live;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use fve::{Fve, FveError, Volume};
use kdf::Header;
use throttle::Throttle;

const GIB: u64 = 1 << 30;

#[derive(Debug, Clone, PartialEq)]
pub enum VaultError {
    /// This Windows edition has no BitLocker (Home), or enabling it failed in a way that says so.
    NotSupportedEdition { product: u32 },
    NoVault,
    AlreadyHasVault,
    WrongPassword,
    WrongRecoveryKey,
    MalformedRecoveryKey,
    InvalidPassword(String),
    /// Too many wrong answers lately: the next attempt may come after this wait.
    Throttled { wait: Duration },
    /// The machine is running; shut it down first.
    Running,
    /// Something keeps files open on the vault.
    Busy,
    /// The machine folder must be an empty plain directory to mount the vault on it.
    FolderNotEmpty,
    NotEnoughSpace { needed: u64, free: u64 },
    Damaged(String),
    BitLocker(FveError),
    Io(String),
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            VaultError::NotSupportedEdition { product } => write!(f, "This edition of Windows has no BitLocker (product type 0x{product:X}); the lock needs Pro, Enterprise or Education."),
            VaultError::NoVault => write!(f, "This machine has no lock."),
            VaultError::AlreadyHasVault => write!(f, "This machine already has a lock."),
            VaultError::WrongPassword => write!(f, "The password is wrong."),
            VaultError::WrongRecoveryKey => write!(f, "The recovery key is wrong."),
            VaultError::MalformedRecoveryKey => write!(f, "That isn't a recovery key: it has 48 digits in eight groups of six."),
            VaultError::InvalidPassword(why) => write!(f, "{why}"),
            VaultError::Throttled { wait } => write!(f, "Too many wrong attempts; try again in {} s.", wait.as_secs().max(1)),
            VaultError::Running => write!(f, "The machine is running; shut it down first."),
            VaultError::Busy => write!(f, "A program still has files of this machine open."),
            VaultError::FolderNotEmpty => write!(f, "The machine's folder isn't empty, so the lock can't open there."),
            VaultError::NotEnoughSpace { needed, free } => write!(f, "Not enough free space: {:.1} GB needed, {:.1} GB free.", *needed as f64 / GIB as f64, *free as f64 / GIB as f64),
            VaultError::Damaged(why) => write!(f, "The machine's lock is damaged: {why}"),
            VaultError::BitLocker(e) => write!(f, "{e}"),
            VaultError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl From<FveError> for VaultError {
    fn from(e: FveError) -> Self {
        VaultError::BitLocker(e)
    }
}

impl From<String> for VaultError {
    fn from(e: String) -> Self {
        VaultError::Io(e)
    }
}

type Result<T> = std::result::Result<T, VaultError>;

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Plain,
    Locked,
    Unlocked,
    Damaged(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub state: State,
    pub attached: bool,
    /// The vault's volume is mounted on the machine folder.
    pub mounted: bool,
}

pub fn classify(header: bool, image: bool, attached: bool, locked: Option<bool>) -> State {
    match (header, image) {
        (false, false) => State::Plain,
        (true, false) => State::Damaged("the vault file is missing".into()),
        (false, true) => State::Damaged("the vault's header is missing".into()),
        (true, true) => match (attached, locked) {
            (false, _) | (true, Some(true)) => State::Locked,
            (true, Some(false)) => State::Unlocked,
            (true, None) => State::Damaged("the attached vault has no BitLocker volume".into()),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Op {
    Create,
    Unlock,
    Lock,
    ChangePassword,
    Remove,
}

/// Which operations each state takes. Unlock and Lock on a vault already in that state do nothing.
pub fn allowed(op: Op, state: &State) -> Result<()> {
    match (state, op) {
        (State::Damaged(why), _) => Err(VaultError::Damaged(why.clone())),
        (State::Plain, Op::Create) => Ok(()),
        (State::Plain, _) => Err(VaultError::NoVault),
        (_, Op::Create) => Err(VaultError::AlreadyHasVault),
        _ => Ok(()),
    }
}

/// Editions with BitLocker, by GetProductInfo: Pro, Pro for Workstations, Pro Education, Education, Enterprise
/// (with LTSC, evaluation, E, G and IoT), and their N variants. Home has the WMI class too (device encryption), so
/// only the real enable at creation is the final proof.
pub fn edition_supported(product: u32) -> bool {
    matches!(product,
        0x30 | 0x31 // Professional, N
        | 0xA1 | 0xA2 // Pro for Workstations, N
        | 0xA4 | 0xA5 // Pro Education, N
        | 0x79 | 0x7A // Education, N
        | 0x04 | 0x1B | 0x46 | 0x48 | 0x54 // Enterprise, N, E, evaluation, N evaluation
        | 0x7D | 0x7E | 0x81 | 0x82 // Enterprise LTSC, N, evaluation, N evaluation
        | 0xAB | 0xAC // Enterprise G, GN
        | 0xBC | 0xBF // IoT Enterprise, IoT Enterprise LTSC
    )
}

pub fn check_edition() -> Result<()> {
    let product = image::product_type();
    if edition_supported(product) { Ok(()) } else { Err(VaultError::NotSupportedEdition { product }) }
}

/// The vault's maximum size: dynamic, so generous costs nothing. Room for every disk in the folder to fill up to its
/// virtual size, plus 16 GB, at least 256 GB, at most VHDX's 64 TB.
pub fn vault_size(content_max: u64) -> u64 {
    let gib = content_max.saturating_add(16 * GIB).div_ceil(GIB);
    gib.clamp(256, 64 * 1024) * GIB
}

pub enum Credential<'a> {
    Password(&'a str),
    RecoveryKey(&'a str),
}

enum Secret {
    /// The passphrase from the header and, while a password change is half done, the one from the next header.
    Passphrase(Zeroizing<String>, Option<Zeroizing<String>>),
    Recovery(Zeroizing<String>),
}

impl Secret {
    fn wrong(&self) -> VaultError {
        match self {
            Secret::Passphrase(..) => VaultError::WrongPassword,
            Secret::Recovery(_) => VaultError::WrongRecoveryKey,
        }
    }
}

pub struct Created {
    /// BitLocker's 48-digit recovery password, to show the person once.
    pub recovery_key: Zeroizing<String>,
}

fn check_password(password: &str) -> Result<()> {
    if password.is_empty() || password.len() > kdf::MAX_PASSWORD_BYTES {
        return Err(VaultError::InvalidPassword("The password must have between 1 and 1024 bytes.".into()));
    }
    Ok(())
}

pub struct Vault {
    pub root: PathBuf,
    pub name: String,
    pub folder: PathBuf,
    pub image: PathBuf,
    pub header: PathBuf,
    pub staging: PathBuf,
    /// Where the plain originals wait to be deleted once the vault has them all: never in the way of the folder.
    pub aside: PathBuf,
    pub throttle: Throttle,
}

impl Vault {
    /// The vault of a machine under GpuVM's root, its attempts kept in ProgramData\GpuVM\vault.
    pub fn for_machine(root: &Path, name: &str) -> Result<Vault> {
        Vault::at(root, name, &crate::core::paths::program_data_gpuvm().join("vault"))
    }

    pub fn at(root: &Path, name: &str, throttle_dir: &Path) -> Result<Vault> {
        crate::hcs::machine::valid_name(name)?;
        let vaults = root.join(".vaults");
        Ok(Vault {
            root: root.to_path_buf(),
            name: name.to_string(),
            folder: root.join(name),
            image: vaults.join(format!("{name}.vhdx")),
            header: vaults.join(format!("{name}.json")),
            staging: vaults.join(format!("{name}.mount")),
            aside: vaults.join(format!("{name}.plain")),
            throttle: Throttle::new(throttle_dir, name),
        })
    }

    pub fn status(&self) -> Result<Status> {
        let (header, image) = (self.header.exists(), self.image.exists());
        let number = if image { image::attached_number(&self.image) } else { None };
        let (mut locked, mut mounted) = (None, false);
        if let Some(n) = number {
            if let Some(volume) = volume_of(n, Duration::from_secs(5)) {
                let fve = Fve::connect()?;
                if let Some(v) = fve.volume(&volume)? {
                    locked = Some(v.locked()?);
                }
                mounted = image::mounted_volume(&self.folder).is_some_and(|m| m.eq_ignore_ascii_case(&volume));
            }
        }
        Ok(Status { state: classify(header, image, number.is_some(), locked), attached: number.is_some(), mounted })
    }

    pub fn is_locked(&self) -> Result<bool> {
        Ok(self.status()?.state == State::Locked)
    }

    fn running(&self) -> bool {
        crate::hcs::machine::load(&self.root, &self.name).ok().is_some_and(|m| crate::hcs::machine::running(&m).is_some())
    }

    fn read_header(&self) -> Result<Header> {
        let bytes = std::fs::read(&self.header).map_err(|e| VaultError::Damaged(format!("{}: {e}", self.header.display())))?;
        Header::parse(&bytes).map_err(VaultError::Damaged)
    }

    // A password change writes the new header here first: BitLocker keeps one passphrase protector per volume, so the
    // old one is deleted before the new one is added, and an interrupted change leaves the new password in this file.
    fn next_header(&self) -> PathBuf {
        self.header.with_extension("json.next")
    }

    fn write_header(&self, header: &Header) -> Result<()> {
        let tmp = self.header.with_extension("json.tmp");
        std::fs::write(&tmp, header.to_bytes()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.header).map_err(|e| VaultError::Io(format!("{}: {e}", self.header.display())))
    }

    fn secret(&self, credential: &Credential) -> Result<Secret> {
        match credential {
            Credential::Password(p) => {
                check_password(p)?;
                let main = kdf::passphrase(p, &self.read_header()?)?;
                let next = match std::fs::read(self.next_header()).ok().and_then(|b| Header::parse(&b).ok()) {
                    Some(h) => Some(kdf::passphrase(p, &h)?),
                    None => None,
                };
                Ok(Secret::Passphrase(main, next))
            }
            Credential::RecoveryKey(k) => kdf::normalize_recovery_key(k).map(Secret::Recovery).ok_or(VaultError::MalformedRecoveryKey),
        }
    }

    fn throttle_check(&self) -> Result<()> {
        self.throttle.check().map_err(|wait| VaultError::Throttled { wait })
    }

    /// Unlocks a locked volume with the secret. Wrong answers count toward the throttle.
    fn unlock_volume(&self, v: &Volume, secret: &Secret) -> Result<()> {
        let r = match secret {
            Secret::Passphrase(p, next) => match (v.unlock_with_passphrase(p), next) {
                (Err(e), Some(n)) if e.code == fve::FVE_E_FAILED_AUTHENTICATION => {
                    let r = v.unlock_with_passphrase(n);
                    if r.is_ok() {
                        let _ = std::fs::rename(self.next_header(), &self.header);
                    }
                    r
                }
                (Ok(()), Some(_)) => {
                    let _ = std::fs::remove_file(self.next_header());
                    Ok(())
                }
                (r, _) => r,
            },
            Secret::Recovery(k) => v.unlock_with_recovery_password(k),
        };
        match r {
            Ok(()) => {
                self.throttle.clear();
                Ok(())
            }
            Err(e) if e.code == fve::FVE_E_FAILED_AUTHENTICATION => {
                self.throttle.record_failure()?;
                Err(secret.wrong())
            }
            Err(e) => Err(e.into()),
        }
    }

    /// The machine folder as a mount point needs it: a plain, empty directory. A mount point left by a restart (its
    /// volume gone) is removed; one of this vault's live volume is fine.
    fn ready_folder(&self, volume: Option<&str>) -> Result<()> {
        // A mount point to a volume that is gone still names it, so only a live other volume is refused.
        if let Some(m) = image::mounted_volume(&self.folder) {
            if volume.is_some_and(|v| v.eq_ignore_ascii_case(&m)) {
                return Ok(());
            }
            if image::volume_exists(&m) {
                return Err(VaultError::Damaged(format!("{} has another volume mounted", self.folder.display())));
            }
        }
        if image::is_reparse(&self.folder) {
            image::unmount(&self.folder).map_err(|e| VaultError::Damaged(format!("{} is a link or a stale mount point GpuVM couldn't remove ({e})", self.folder.display())))?;
        }
        match std::fs::read_dir(&self.folder) {
            Ok(mut entries) => if entries.next().is_some() { Err(VaultError::FolderNotEmpty) } else { Ok(()) },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir(&self.folder).map_err(|e| VaultError::Io(format!("{}: {e}", self.folder.display()))),
            Err(e) => Err(VaultError::Io(format!("{}: {e}", self.folder.display()))),
        }
    }

    fn prepare_vaults_dir(&self) -> Result<()> {
        let dir = self.image.parent().unwrap();
        if !dir.exists() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        crate::core::acl::protect_shared(dir)?;
        Ok(())
    }

    /// Puts the machine folder's files into a new vault and leaves it unlocked, mounted on the folder. Returns the
    /// recovery key to show once. On any failure before the originals are deleted, nothing is left behind.
    pub fn create(&self, password: &str) -> Result<Created> {
        check_edition()?;
        check_password(password)?;
        allowed(Op::Create, &self.status()?.state)?;
        let meta = std::fs::symlink_metadata(&self.folder).map_err(|e| format!("{}: {e}", self.folder.display()))?;
        if !meta.is_dir() || image::is_reparse(&self.folder) {
            return Err(VaultError::Damaged(format!("{} isn't a plain folder", self.folder.display())));
        }
        if self.running() {
            return Err(VaultError::Running);
        }
        let content = measure(&self.folder)?;
        let free = crate::core::sys::drive_free(&self.root);
        let needed = content.bytes + 2 * GIB;
        if free < needed {
            return Err(VaultError::NotEnoughSpace { needed, free });
        }
        self.prepare_vaults_dir()?;
        let header = Header::new();
        let passphrase = kdf::passphrase(password, &header)?;
        let mut undo = Undo { vault: self, armed: true };
        crate::hcs::disk::create_dynamic(&self.image, vault_size(content.max))?;
        let number = image::attach(&self.image)?;
        let starts = crate::core::volume::partition_gpt(number, [crate::core::volume::Part { kind: crate::core::volume::GPT_BASIC, bytes: None }])?;
        let volume = crate::core::volume::volume_at(number, starts[0], Duration::from_secs(30))?;
        crate::core::volume::format(&volume, "NTFS", "GpuVMVault")?;
        let fve = Fve::connect()?;
        let v = wait_fve_volume(&fve, &volume)?;
        let recovery = enable(&v, &passphrase).map_err(|e| match e.code {
            0x8004_100E | 0x8004_0154 | 0x8031_0006 => VaultError::NotSupportedEdition { product: image::product_type() },
            _ => e.into(),
        })?;
        crate::core::acl::protect_shared(Path::new(&volume))?;
        self.write_header(&header)?;
        std::fs::create_dir(&self.staging).map_err(|e| format!("{}: {e}", self.staging.display()))?;
        image::mount(&self.staging, &volume)?;
        copy_tree(&self.folder, &self.staging, &self.folder)?;
        let copied = measure_vault(&self.staging)?;
        if copied.bytes != content.bytes || copied.files != content.files {
            return Err(VaultError::Io(format!("the copy in the vault differs ({} files, {} bytes; expected {} and {})", copied.files, copied.bytes, content.files, content.bytes)));
        }
        image::unmount(&self.staging)?;
        let _ = std::fs::remove_dir(&self.staging);
        self.sweep_aside();
        if let Err(e) = set_aside(&self.folder, &self.aside) {
            // Put back as it was, the vault goes; if anything stayed aside, the vault (a full copy) is kept.
            undo.armed = !self.aside.exists();
            return Err(e);
        }
        undo.armed = false;
        image::mount(&self.folder, &volume)?;
        self.sweep_aside();
        Ok(Created { recovery_key: recovery })
    }

    /// Deletes the originals set aside by a creation, if any are left (a file that couldn't be deleted then). Returns
    /// whether none are left.
    pub fn sweep_aside(&self) -> bool {
        if !self.aside.exists() {
            return true;
        }
        if image::is_reparse(&self.aside) {
            let _ = std::fs::remove_dir(&self.aside);
        } else {
            let _ = std::fs::remove_dir_all(&self.aside);
        }
        !self.aside.exists()
    }

    /// Opens a locked vault with the password or the recovery key and mounts it on the machine folder. A vault found
    /// already open (left so by a failed lock or a crash) is locked and opened again with the secret, as
    /// `authenticate` does: no answer is taken without BitLocker checking it.
    pub fn unlock(&self, credential: Credential) -> Result<()> {
        let status = self.status()?;
        allowed(Op::Unlock, &status.state)?;
        self.throttle_check()?;
        let secret = self.secret(&credential)?;
        self.sweep_aside();
        if !status.attached {
            self.ready_folder(None)?;
        }
        let (number, volume) = self.authenticate(&status, &secret)?;
        let mounted = self.mount_folder(&volume);
        if mounted.is_err() {
            self.back_to(&status.state, number);
        }
        mounted
    }

    fn mount_folder(&self, volume: &str) -> Result<()> {
        self.ready_folder(Some(volume))?;
        if image::mounted_volume(&self.folder).is_none() {
            image::mount(&self.folder, volume)?;
        }
        Ok(())
    }

    // After a failed operation: an unlocked vault that is still unlocked goes back on its folder; anything else is
    // locked and detached.
    fn back_to(&self, state: &State, number: u32) {
        let Some(volume) = volume_of(number, Duration::from_secs(5)) else {
            let _ = image::detach(&self.image);
            return;
        };
        let unlocked = Fve::connect().ok().and_then(|f| f.volume(&volume).ok().flatten().and_then(|v| v.locked().ok())) == Some(false);
        if *state == State::Unlocked && unlocked {
            let _ = self.mount_folder(&volume);
        } else {
            let _ = self.close(number);
        }
    }

    /// Locks BitLocker and detaches the vault: the machine folder is left an empty directory. Refused while the
    /// machine runs.
    pub fn lock(&self) -> Result<()> {
        let status = self.status()?;
        allowed(Op::Lock, &status.state)?;
        self.sweep_aside();
        if status.state == State::Locked {
            image::detach(&self.image)?;
            if image::is_reparse(&self.folder) && !image::mounted_volume(&self.folder).is_some_and(|m| image::volume_exists(&m)) {
                let _ = image::unmount(&self.folder);
            }
            return Ok(());
        }
        if self.running() {
            return Err(VaultError::Running);
        }
        let number = image::attached_number(&self.image).ok_or(VaultError::NoVault)?;
        self.close(number)
    }

    // Unmounts, locks (retrying: a machine that just stopped can hold the volume a moment) and detaches. If the lock
    // keeps being refused, the folder mount is put back and Busy returned.
    fn close(&self, number: u32) -> Result<()> {
        let volume = volume_of(number, Duration::from_secs(5));
        let was_mounted = image::mounted_volume(&self.folder).is_some();
        if was_mounted {
            image::unmount(&self.folder)?;
        }
        if image::mounted_volume(&self.staging).is_some() {
            let _ = image::unmount(&self.staging);
        }
        if let Some(volume) = &volume {
            let fve = Fve::connect()?;
            if let Some(v) = fve.volume(volume)? {
                let until = Instant::now() + Duration::from_secs(10);
                loop {
                    match v.locked().and_then(|l| if l { Ok(()) } else { v.lock() }) {
                        Ok(()) => break,
                        Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(300)),
                        Err(e) => {
                            if was_mounted {
                                let _ = image::mount(&self.folder, volume);
                            }
                            return Err(if e.code == fve::E_ACCESSDENIED { VaultError::Busy } else { e.into() });
                        }
                    }
                }
            }
        }
        image::detach(&self.image)?;
        Ok(())
    }

    /// Opens the volume for a protector change or removal: a locked vault is unlocked with the secret; an unlocked
    /// one is locked and unlocked again with it, the only check BitLocker offers (so the machine must be off).
    fn authenticate(&self, status: &Status, secret: &Secret) -> Result<(u32, String)> {
        if status.state == State::Unlocked && self.running() {
            return Err(VaultError::Running);
        }
        let number = image::attach(&self.image)?;
        let result = (|| -> Result<String> {
            let volume = volume_of(number, Duration::from_secs(30)).ok_or_else(|| VaultError::Damaged("the vault's volume didn't appear".into()))?;
            let fve = Fve::connect()?;
            let v = wait_fve_volume(&fve, &volume)?;
            if !v.locked()? {
                if image::mounted_volume(&self.folder).is_some() {
                    image::unmount(&self.folder)?;
                }
                lock_retrying(&v)?;
            }
            self.unlock_volume(&v, secret)?;
            Ok(volume)
        })();
        match result {
            Ok(volume) => Ok((number, volume)),
            Err(e) => {
                self.back_to(&status.state, number);
                Err(e)
            }
        }
    }

    /// Replaces the password protector (and the salt) after checking the current password or the recovery key. The
    /// vault ends in the state it was in.
    pub fn change_password(&self, current: Credential, new_password: &str) -> Result<()> {
        check_password(new_password)?;
        let status = self.status()?;
        allowed(Op::ChangePassword, &status.state)?;
        self.throttle_check()?;
        let secret = self.secret(&current)?;
        let header = Header::new();
        let passphrase = kdf::passphrase(new_password, &header)?;
        let (number, volume) = self.authenticate(&status, &secret)?;
        let result = (|| -> Result<()> {
            let fve = Fve::connect()?;
            let v = wait_fve_volume(&fve, &volume)?;
            let next = self.next_header();
            std::fs::write(&next, header.to_bytes()).map_err(|e| format!("{}: {e}", next.display()))?;
            for id in v.protectors(fve::PROTECTOR_PASSPHRASE)? {
                v.delete_protector(&id)?;
            }
            if let Err(e) = v.add_passphrase(&passphrase) {
                if let Secret::Passphrase(old, _) = &secret {
                    let _ = v.add_passphrase(old);
                }
                let _ = std::fs::remove_file(&next);
                return Err(e.into());
            }
            std::fs::rename(&next, &self.header).map_err(|e| VaultError::Io(format!("{}: {e}", self.header.display())))
        })();
        let restored = match status.state {
            State::Locked => self.close(number),
            _ => self.mount_folder(&volume),
        };
        result.and(restored)
    }

    /// The recovery key in place of the forgotten password: sets a new password; the vault ends as it was.
    pub fn recover_with_key(&self, recovery_key: &str, new_password: &str) -> Result<()> {
        self.change_password(Credential::RecoveryKey(recovery_key), new_password)
    }

    /// Takes the lock off: the files move back into the plain machine folder (no decryption needed) and the vault
    /// and its header are deleted.
    pub fn remove(&self, credential: Credential) -> Result<()> {
        let status = self.status()?;
        allowed(Op::Remove, &status.state)?;
        if self.running() {
            return Err(VaultError::Running);
        }
        self.throttle_check()?;
        let secret = self.secret(&credential)?;
        let (number, volume) = self.authenticate(&status, &secret)?;
        let moved = (|| -> Result<()> {
            self.ready_folder(None)?;
            if !self.staging.exists() {
                std::fs::create_dir(&self.staging).map_err(|e| format!("{}: {e}", self.staging.display()))?;
            }
            image::mount(&self.staging, &volume)?;
            let content = measure_vault(&self.staging)?;
            let free = crate::core::sys::drive_free(&self.root);
            if free < content.bytes + GIB {
                return Err(VaultError::NotEnoughSpace { needed: content.bytes + GIB, free });
            }
            if let Err(e) = copy_tree(&self.staging, &self.folder, &self.staging) {
                let _ = remove_contents(&self.folder);
                return Err(e);
            }
            let copied = measure(&self.folder)?;
            if copied.bytes != content.bytes || copied.files != content.files {
                let _ = remove_contents(&self.folder);
                return Err(VaultError::Io("the files copied out of the vault differ".into()));
            }
            Ok(())
        })();
        if let Err(e) = moved {
            let _ = image::unmount(&self.staging);
            let _ = std::fs::remove_dir(&self.staging);
            self.back_to(&status.state, number);
            return Err(e);
        }
        image::unmount(&self.staging)?;
        let _ = std::fs::remove_dir(&self.staging);
        self.close(number)?;
        crate::hcs::disk::remove_retrying(&self.image, Duration::from_secs(10)).map_err(|e| format!("{}: {e}", self.image.display()))?;
        std::fs::remove_file(&self.header).map_err(|e| format!("{}: {e}", self.header.display()))?;
        let _ = std::fs::remove_file(self.next_header());
        self.throttle.clear();
        Ok(())
    }
}

// Undoes a creation that failed before the originals were deleted.
struct Undo<'a> {
    vault: &'a Vault,
    armed: bool,
}

impl Drop for Undo<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let v = self.vault;
        if image::mounted_volume(&v.staging).is_some() {
            let _ = image::unmount(&v.staging);
        }
        let _ = std::fs::remove_dir(&v.staging);
        let _ = image::detach(&v.image);
        let _ = crate::hcs::disk::remove_retrying(&v.image, Duration::from_secs(10));
        let _ = std::fs::remove_file(&v.header);
    }
}

fn enable(v: &Volume, passphrase: &str) -> std::result::Result<Zeroizing<String>, FveError> {
    v.prepare()?;
    v.add_passphrase(passphrase)?;
    let (_, recovery) = v.add_recovery_password()?;
    v.encrypt()?;
    let until = Instant::now() + Duration::from_secs(120);
    loop {
        let (status, _) = v.conversion()?;
        if status == 1 {
            break;
        }
        if Instant::now() >= until {
            return Err(FveError { what: "encryption (still converting after 2 min)".into(), code: 0x8000_4005 });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if v.encryption_method()? != fve::ENCRYPTION_XTS_AES_256 {
        return Err(FveError { what: "encryption (not XTS-AES-256)".into(), code: 0x8000_4005 });
    }
    Ok(recovery)
}

fn lock_retrying(v: &Volume) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match v.lock() {
            Ok(()) => return Ok(()),
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(300)),
            Err(e) => return Err(if e.code == fve::E_ACCESSDENIED { VaultError::Busy } else { e.into() }),
        }
    }
}

fn volume_of(number: u32, wait: Duration) -> Option<String> {
    let until = Instant::now() + wait;
    loop {
        if let Some((v, _, _)) = crate::core::volume::volumes(number).into_iter().next() {
            return Some(v);
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn wait_fve_volume<'a>(fve: &'a Fve, volume: &str) -> Result<Volume<'a>> {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(v) = fve.volume(volume)? {
            return Ok(v);
        }
        if Instant::now() >= until {
            return Err(VaultError::Damaged("BitLocker doesn't list the vault's volume".into()));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Content {
    files: u64,
    bytes: u64,
    /// Bytes the files could grow to: each VHDX at its virtual size.
    max: u64,
}

fn entries(dir: &Path) -> Result<Vec<(PathBuf, std::fs::Metadata)>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = e.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if image::is_reparse(&path) || meta.file_type().is_symlink() {
            return Err(VaultError::Damaged(format!("{} is a link; GpuVM doesn't move links into or out of a vault", path.display())));
        }
        out.push((path, meta));
    }
    Ok(out)
}

fn measure(dir: &Path) -> Result<Content> {
    let mut c = Content::default();
    for (path, meta) in entries(dir)? {
        if meta.is_dir() {
            let sub = measure(&path)?;
            c.files += sub.files;
            c.bytes += sub.bytes;
            c.max += sub.max;
        } else {
            c.files += 1;
            c.bytes += meta.len();
            let is_disk = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("vhdx") || e.eq_ignore_ascii_case("avhdx"));
            let virtual_size = if is_disk { crate::hcs::disk::size_of(&path).map(|s| s.0).unwrap_or(0) } else { 0 };
            c.max += meta.len().max(virtual_size);
        }
    }
    Ok(c)
}

// The vault's own root holds NTFS's hidden folders, which never move out.
fn measure_vault(root: &Path) -> Result<Content> {
    let mut c = Content::default();
    for (path, meta) in entries(root)? {
        if skip_in_vault_root(&path) {
            continue;
        }
        let sub = if meta.is_dir() { measure(&path)? } else { Content { files: 1, bytes: meta.len(), max: meta.len() } };
        c.files += sub.files;
        c.bytes += sub.bytes;
    }
    Ok(c)
}

fn skip_in_vault_root(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("System Volume Information") || n.eq_ignore_ascii_case("$RECYCLE.BIN"))
}

// Copies every file and folder of `from` into `to` (which exists). Links are refused; NTFS's own folders at a volume
// root are skipped. Copies get the destination's inherited permissions.
fn copy_tree(from: &Path, to: &Path, top: &Path) -> Result<()> {
    for (path, meta) in entries(from)? {
        if from == top && skip_in_vault_root(&path) {
            continue;
        }
        let dest = to.join(path.file_name().unwrap());
        if meta.is_dir() {
            std::fs::create_dir(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            copy_tree(&path, &dest, top)?;
        } else {
            let n = std::fs::copy(&path, &dest).map_err(|e| format!("copy {} to the vault: {e}", path.display()))?;
            if n != meta.len() {
                return Err(VaultError::Io(format!("{}: copied {n} of {} bytes", path.display(), meta.len())));
            }
        }
    }
    Ok(())
}

/// Moves every entry of `folder` into `aside` (created here, on the same volume): renames only, so nothing is
/// deleted. If one can't move, those already moved go back and `aside` is removed.
fn set_aside(folder: &Path, aside: &Path) -> Result<()> {
    std::fs::create_dir(aside).map_err(|e| format!("{}: {e}", aside.display()))?;
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let fail = |moved: &[(PathBuf, PathBuf)], e: VaultError| {
        for (from, to) in moved.iter().rev() {
            let _ = std::fs::rename(to, from);
        }
        let _ = std::fs::remove_dir(aside);
        Err(e)
    };
    let list = match entries(folder) {
        Ok(l) => l,
        Err(e) => return fail(&moved, e),
    };
    for (path, _) in list {
        let dest = aside.join(path.file_name().unwrap());
        if let Err(e) = std::fs::rename(&path, &dest) {
            return fail(&moved, VaultError::Io(format!("{}: {e}", path.display())));
        }
        moved.push((path, dest));
    }
    Ok(())
}

fn remove_contents(dir: &Path) -> Result<()> {
    for (path, meta) in entries(dir)? {
        let r = if meta.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        r.map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_follow_the_files_and_the_volume() {
        assert_eq!(classify(false, false, false, None), State::Plain);
        assert_eq!(classify(true, true, false, None), State::Locked);
        assert_eq!(classify(true, true, true, Some(true)), State::Locked);
        assert_eq!(classify(true, true, true, Some(false)), State::Unlocked);
        assert!(matches!(classify(true, true, true, None), State::Damaged(_)));
        assert!(matches!(classify(true, false, false, None), State::Damaged(_)));
        assert!(matches!(classify(false, true, true, Some(false)), State::Damaged(_)));
    }

    #[test]
    fn operations_allowed_per_state() {
        use Op::*;
        for op in [Unlock, Lock, ChangePassword, Remove] {
            assert_eq!(allowed(op, &State::Plain), Err(VaultError::NoVault));
            assert!(allowed(op, &State::Locked).is_ok());
            assert!(allowed(op, &State::Unlocked).is_ok());
        }
        assert!(allowed(Create, &State::Plain).is_ok());
        assert_eq!(allowed(Create, &State::Locked), Err(VaultError::AlreadyHasVault));
        assert_eq!(allowed(Create, &State::Unlocked), Err(VaultError::AlreadyHasVault));
        for op in [Create, Unlock, Lock, ChangePassword, Remove] {
            assert!(matches!(allowed(op, &State::Damaged("x".into())), Err(VaultError::Damaged(_))));
        }
    }

    #[test]
    fn edition_allowlist() {
        for pro in [0x30, 0x31, 0xA1, 0xA2, 0xA4, 0xA5, 0x79, 0x7A, 0x04, 0x1B, 0x7D, 0xBC] {
            assert!(edition_supported(pro), "{pro:#x}");
        }
        // Home, Home N, Home single language, Home China, unknown and unlicensed.
        for home in [0x65, 0x62, 0x64, 0x63, 0x00, 0xABCD_ABCD] {
            assert!(!edition_supported(home), "{home:#x}");
        }
    }

    #[test]
    fn vault_size_is_generous_and_bounded() {
        assert_eq!(vault_size(0), 256 * GIB);
        assert_eq!(vault_size(200 * GIB), 256 * GIB);
        assert_eq!(vault_size(300 * GIB), 316 * GIB);
        assert_eq!(vault_size(300 * GIB + 1), 317 * GIB);
        assert_eq!(vault_size(u64::MAX), 64 * 1024 * GIB);
    }

    #[test]
    fn vault_files_sit_in_the_hidden_vaults_folder() {
        let v = Vault::at(Path::new(r"C:\GpuVM"), "m1", Path::new(r"C:\data\vault")).unwrap();
        assert_eq!(v.folder, Path::new(r"C:\GpuVM\m1"));
        assert_eq!(v.image, Path::new(r"C:\GpuVM\.vaults\m1.vhdx"));
        assert_eq!(v.header, Path::new(r"C:\GpuVM\.vaults\m1.json"));
        assert_eq!(v.staging, Path::new(r"C:\GpuVM\.vaults\m1.mount"));
        assert_eq!(v.aside, Path::new(r"C:\GpuVM\.vaults\m1.plain"));
        assert_eq!(v.throttle.file, Path::new(r"C:\data\vault\m1.json"));
        assert!(Vault::at(Path::new(r"C:\GpuVM"), "..", Path::new(r"C:\x")).is_err());
        assert!(Vault::at(Path::new(r"C:\GpuVM"), ".vaults", Path::new(r"C:\x")).is_err());
    }

    #[test]
    fn originals_are_set_aside_whole_or_not_at_all() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = std::env::temp_dir().join(format!("gpuvm-aside-{}", crate::win::random_hex()));
        let (folder, aside) = (base.join("m1"), base.join("m1.plain"));
        std::fs::create_dir_all(folder.join("points")).unwrap();
        for f in ["a.txt", "b.txt", r"points\p1.bin"] {
            std::fs::write(folder.join(f), f).unwrap();
        }

        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(folder.join("b.txt")).unwrap();
        assert!(set_aside(&folder, &aside).is_err());
        assert!(!aside.exists(), "nothing stays aside");
        drop(held);
        for f in ["a.txt", "b.txt", r"points\p1.bin"] {
            assert_eq!(std::fs::read_to_string(folder.join(f)).unwrap(), f, "{f} is back");
        }

        set_aside(&folder, &aside).unwrap();
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "the folder is empty for the mount");
        assert_eq!(std::fs::read_to_string(aside.join(r"points\p1.bin")).unwrap(), r"points\p1.bin");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn errors_read_as_sentences() {
        assert_eq!(VaultError::Throttled { wait: Duration::from_millis(10) }.to_string(), "Too many wrong attempts; try again in 1 s.");
        assert!(VaultError::NotSupportedEdition { product: 0x65 }.to_string().contains("0x65"));
        assert!(VaultError::NotEnoughSpace { needed: 3 * GIB, free: GIB }.to_string().contains("3.0 GB"));
    }
}

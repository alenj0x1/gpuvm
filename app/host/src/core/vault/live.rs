// A real vault in a scratch folder: needs an elevated shell on an edition with BitLocker, and takes the lab lock
// (C:\GpuVM\.lab-lock). Starts no machine. Run with:
//   cargo test --release -- --ignored vault_live --nocapture --test-threads=1

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::*;

const SCRATCH: &str = r"C:\GpuVM\.lab-vault-test";
const LAB_LOCK: &str = r"C:\GpuVM\.lab-lock";

struct Scratch {
    root: PathBuf,
    vault: Vault,
    lock: PathBuf,
}

impl Scratch {
    fn new() -> Scratch {
        let lock = PathBuf::from(LAB_LOCK);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&lock).unwrap_or_else(|e| panic!("the lab lock is held ({e}): {}", std::fs::read_to_string(LAB_LOCK).unwrap_or_default()));
        use std::io::Write;
        let _ = write!(f, "vault live tests, pid {}", std::process::id());
        let root = Path::new(SCRATCH).join(crate::win::random_hex());
        std::fs::create_dir_all(root.join("m1")).unwrap();
        let vault = Vault::at(&root, "m1", &root.join("throttle")).unwrap();
        Scratch { root, vault, lock }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let v = &self.vault;
        for folder in [&v.folder, &v.staging] {
            if image::mounted_volume(folder).is_some() || image::is_reparse(folder) {
                let _ = image::unmount(folder);
            }
        }
        if let Some(n) = image::attached_number(&v.image) {
            if let Some(volume) = volume_of(n, Duration::from_secs(2)) {
                if let Ok(fve) = Fve::connect() {
                    if let Ok(Some(vol)) = fve.volume(&volume) {
                        let _ = vol.lock();
                    }
                }
            }
        }
        let _ = image::detach(&v.image);
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir(SCRATCH);
        let _ = std::fs::remove_file(&self.lock);
    }
}

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let r = f();
    println!("{what}: {} ms", t.elapsed().as_millis());
    r
}

fn contains(haystack_file: &Path, needle: &[u8]) -> bool {
    let bytes = std::fs::read(haystack_file).unwrap();
    bytes.windows(needle.len()).any(|w| w == needle)
}

fn folder_is_empty_plain(dir: &Path) -> bool {
    !image::is_reparse(dir) && std::fs::read_dir(dir).unwrap().next().is_none()
}

#[test]
#[ignore]
fn vault_live_lifecycle() {
    let s = Scratch::new();
    let v = &s.vault;
    let marker = format!("gpuvm-vault-marker-{}", crate::win::random_hex());
    std::fs::write(v.folder.join("marker.txt"), &marker).unwrap();
    std::fs::create_dir(v.folder.join("points")).unwrap();
    std::fs::write(v.folder.join("points").join("p1.bin"), vec![7u8; 3 << 20]).unwrap();
    crate::hcs::disk::create_dynamic(&v.folder.join("disk.vhdx"), 1 << 30).unwrap();
    assert_eq!(v.status().unwrap().state, State::Plain);
    println!("product type 0x{:X}, supported {}", image::product_type(), edition_supported(image::product_type()));

    // A file held open makes the copy fail: nothing may be left behind.
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _held = std::fs::OpenOptions::new().read(true).share_mode(0).open(v.folder.join("marker.txt")).unwrap();
        let e = timed("create (fails while a file is held open)", || v.create("first password")).err().unwrap();
        println!("  -> {e}");
        assert!(!v.image.exists() && !v.header.exists() && !v.staging.exists());
        assert_eq!(v.status().unwrap().state, State::Plain);
        assert!(v.folder.join("marker.txt").exists());
    }

    let created = timed("create (format, encrypt, move 3 files in, mount)", || v.create("first password")).unwrap();
    let key = created.recovery_key.clone();
    assert!(kdf::normalize_recovery_key(&key).is_some(), "BitLocker's recovery key {} doesn't parse", key.len());
    let st = v.status().unwrap();
    assert_eq!((st.state.clone(), st.attached, st.mounted), (State::Unlocked, true, true));
    assert_eq!(std::fs::read_to_string(v.folder.join("marker.txt")).unwrap(), marker);
    assert_eq!(std::fs::metadata(v.folder.join("points").join("p1.bin")).unwrap().len(), 3 << 20);
    let header = std::fs::read_to_string(&v.header).unwrap();
    assert!(!header.contains("first password"));
    println!("header: {}", header.replace('\n', " "));

    // BitLocker accepts any passphrase for a volume that is already unlocked, which is why checking the current
    // password of an unlocked vault locks it and unlocks it again.
    {
        let volume = image::mounted_volume(&v.folder).unwrap();
        let fve = Fve::connect().unwrap();
        let vol = fve.volume(&volume).unwrap().unwrap();
        assert_eq!(vol.encryption_method().unwrap(), fve::ENCRYPTION_XTS_AES_256);
        assert_eq!(vol.conversion().unwrap(), (1, 100));
        assert_eq!(vol.protectors(fve::PROTECTOR_PASSPHRASE).unwrap().len(), 1);
        assert!(vol.unlock_with_passphrase("Gv1-00").is_ok());
    }

    timed("lock", || v.lock()).unwrap();
    let st = v.status().unwrap();
    assert_eq!((st.state.clone(), st.attached, st.mounted), (State::Locked, false, false));
    assert!(folder_is_empty_plain(&v.folder));
    assert!(!contains(&v.image, marker.as_bytes()), "the marker is readable in the vault file");
    assert!(!v.folder.join("marker.txt").exists());

    // An administrator attaching the vault without the password sees a locked volume and no files.
    {
        let n = image::attach(&v.image).unwrap();
        let volume = volume_of(n, Duration::from_secs(30)).unwrap();
        let fve = Fve::connect().unwrap();
        assert!(fve.volume(&volume).unwrap().unwrap().locked().unwrap());
        assert!(std::fs::read_dir(&volume).is_err(), "a locked volume's root can be listed");
        assert_eq!(v.status().unwrap().state, State::Locked);
        drop(fve);
        image::detach(&v.image).unwrap();
    }

    let e = timed("unlock with a wrong password", || v.unlock(Credential::Password("not it"))).unwrap_err();
    assert_eq!(e, VaultError::WrongPassword);
    assert_eq!(v.throttle.load().failures, 1);
    assert!(matches!(v.unlock(Credential::Password("first password")), Err(VaultError::Throttled { .. })));
    assert_eq!(v.status().unwrap().state, State::Locked);
    std::thread::sleep(Duration::from_millis(1100));

    timed("unlock with the password", || v.unlock(Credential::Password("first password"))).unwrap();
    assert_eq!(v.throttle.load().failures, 0);
    assert_eq!(std::fs::read_to_string(v.folder.join("marker.txt")).unwrap(), marker);
    timed("unlock again (already unlocked: checked again)", || v.unlock(Credential::Password("first password"))).unwrap();
    assert_eq!(std::fs::read_to_string(v.folder.join("marker.txt")).unwrap(), marker);
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(v.unlock(Credential::Password("not it")), Err(VaultError::WrongPassword), "an open vault takes a wrong password");
    assert_eq!(v.status().unwrap().state, State::Locked, "a wrong answer on an open vault leaves it locked");
    std::thread::sleep(Duration::from_millis(1100));
    {
        v.unlock(Credential::Password("first password")).unwrap();
        image::unmount(&v.folder).unwrap();
        assert!(!v.status().unwrap().mounted);
        assert_eq!(v.unlock(Credential::Password("not it")), Err(VaultError::WrongPassword), "attached, unlocked and unmounted");
        assert_ne!(v.throttle.load().failures, 0);
        std::thread::sleep(Duration::from_millis(2100));
        v.unlock(Credential::Password("first password")).unwrap();
    }
    timed("lock", || v.lock()).unwrap();

    timed("unlock with the recovery key", || v.unlock(Credential::RecoveryKey(&key.replace('-', " ")))).unwrap();
    assert_eq!(std::fs::read_to_string(v.folder.join("marker.txt")).unwrap(), marker);

    let e = v.change_password(Credential::Password("wrong"), "second password").unwrap_err();
    println!("change password with a wrong current password (unlocked) -> {e}");
    assert_eq!(e, VaultError::WrongPassword);
    std::thread::sleep(Duration::from_millis(1100));
    let after_wrong = v.status().unwrap();
    println!("  state after: {:?}", after_wrong.state);
    if after_wrong.state == State::Locked {
        v.unlock(Credential::Password("first password")).unwrap();
    }

    timed("change password (unlocked: lock, check, swap protectors, mount again)", || v.change_password(Credential::Password("first password"), "second password")).unwrap();
    let st = v.status().unwrap();
    assert_eq!((st.state.clone(), st.mounted), (State::Unlocked, true));
    assert_eq!(std::fs::read_to_string(v.folder.join("marker.txt")).unwrap(), marker);
    v.lock().unwrap();
    assert_eq!(v.unlock(Credential::Password("first password")), Err(VaultError::WrongPassword));
    std::thread::sleep(Duration::from_millis(1100));
    timed("unlock with the new password", || v.unlock(Credential::Password("second password"))).unwrap();
    v.lock().unwrap();

    timed("recover with the key (locked: sets a third password)", || v.recover_with_key(&key, "third password")).unwrap();
    assert_eq!(v.status().unwrap().state, State::Locked);
    assert!(folder_is_empty_plain(&v.folder));
    v.unlock(Credential::Password("third password")).unwrap();
    {
        let fve = Fve::connect().unwrap();
        let vol = fve.volume(&image::mounted_volume(&v.folder).unwrap()).unwrap().unwrap();
        assert_eq!(vol.protectors(fve::PROTECTOR_PASSPHRASE).unwrap().len(), 1);
        assert_eq!(vol.protectors(fve::PROTECTOR_NUMERICAL_PASSWORD).unwrap().len(), 1);
    }

    // A password change cut off after the protector swap: the new password is only in the next header.
    let next = Header { params: kdf::KdfParams::DEFAULT, salt: crate::wire::random() };
    {
        std::fs::write(v.next_header(), next.to_bytes()).unwrap();
        let fve = Fve::connect().unwrap();
        let vol = fve.volume(&image::mounted_volume(&v.folder).unwrap()).unwrap().unwrap();
        for id in vol.protectors(fve::PROTECTOR_PASSPHRASE).unwrap() {
            vol.delete_protector(&id).unwrap();
        }
        vol.add_passphrase(&kdf::passphrase("fourth password", &next).unwrap()).unwrap();
    }
    v.lock().unwrap();
    timed("unlock after an interrupted password change (two derivations)", || v.unlock(Credential::Password("fourth password"))).unwrap();
    assert!(!v.next_header().exists());
    assert_eq!(v.read_header().unwrap().salt, next.salt);
    v.change_password(Credential::Password("fourth password"), "third password").unwrap();
    assert!(crate::core::acl::root_is_protected(Path::new(&image::mounted_volume(&v.folder).unwrap())), "the vault's root lets others write");

    // A restart while unlocked: the vault is gone from the PC and the folder keeps a mount point to nothing.
    image::detach(&v.image).unwrap();
    assert!(image::is_reparse(&v.folder) || folder_is_empty_plain(&v.folder));
    println!("after a simulated restart: folder is a mount point {}, status {:?}", image::is_reparse(&v.folder), v.status().unwrap().state);
    assert_eq!(v.status().unwrap().state, State::Locked);
    timed("unlock after a simulated restart", || v.unlock(Credential::Password("third password"))).unwrap();
    assert_eq!(std::fs::read_to_string(v.folder.join("marker.txt")).unwrap(), marker);

    timed("remove the lock (move 3 files out, delete the vault)", || v.remove(Credential::Password("third password"))).unwrap();
    assert_eq!(v.status().unwrap().state, State::Plain);
    assert!(!image::is_reparse(&v.folder));
    assert_eq!(std::fs::read_to_string(v.folder.join("marker.txt")).unwrap(), marker);
    assert_eq!(std::fs::metadata(v.folder.join("points").join("p1.bin")).unwrap().len(), 3 << 20);
    assert!(v.folder.join("disk.vhdx").exists());
    assert!(!v.image.exists() && !v.header.exists() && !v.staging.exists());
}

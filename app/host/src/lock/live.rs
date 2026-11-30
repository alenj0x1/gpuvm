// The lock end to end on a scratch machine folder (its files only: no machine starts). Needs an elevated shell on an
// edition with BitLocker and takes the lab lock (C:\GpuVM\.lab-lock). Run with:
//   cargo test --release -- --ignored lock_live --nocapture --test-threads=1

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;

const SCRATCH: &str = r"C:\GpuVM\.lab-vault-test";
const LAB_LOCK: &str = r"C:\GpuVM\.lab-lock";

fn me() -> Caller {
    Caller { session: 1, sid: crate::win::own_sid().unwrap() }
}

struct Scratch {
    root: PathBuf,
    name: String,
    lock: PathBuf,
}

impl Scratch {
    fn new() -> Scratch {
        let lock = PathBuf::from(LAB_LOCK);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&lock).unwrap_or_else(|e| panic!("the lab lock is held ({e}): {}", std::fs::read_to_string(LAB_LOCK).unwrap_or_default()));
        use std::io::Write;
        let _ = write!(f, "lock live test, pid {}", std::process::id());
        let root = Path::new(SCRATCH).join(crate::win::random_hex());
        let name = format!("lt{}", &crate::win::random_hex()[..10]);
        let dir = root.join(&name);
        std::fs::create_dir_all(&dir).unwrap();
        let m = machine::Machine { name: name.clone(), dir: dir.clone(), memory_mb: 2048, cpus: 2, mac: "00-15-5D-00-00-01".into(), gpu: None, services: Vec::new(),
            isolated: true, ip: None, endpoint: None, vm_id: None, system: Some(machine::new_system_id()), disks: Vec::new(), repair_off: false };
        m.save().unwrap();
        crate::core::state::save(&root, &name, &json!({ "name": name, "profile": "balanced" })).unwrap();
        Scratch { root, name, lock }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        unseal(&self.root, &self.name);
        if let Ok(v) = Vault::for_machine(&self.root, &self.name) {
            for folder in [&v.folder, &v.staging] {
                if vault::image::mounted_volume(folder).is_some() || vault::image::is_reparse(folder) {
                    let _ = vault::image::unmount(folder);
                }
            }
            let _ = v.lock();
            let _ = vault::image::detach(&v.image);
            v.throttle.clear();
        }
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir(SCRATCH);
        let _ = std::fs::remove_file(&self.lock);
    }
}

fn can_write(dir: &Path) -> bool {
    let probe = dir.join("probe.txt");
    let ok = std::fs::write(&probe, b"x").is_ok();
    let _ = std::fs::remove_file(probe);
    ok
}

// A named pipe whose client is this very process, for the commands that act as the pipe's client.
struct SelfPipe {
    server: HANDLE,
    client: HANDLE,
}

impl SelfPipe {
    fn new() -> SelfPipe {
        use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{CreateFileW, ReadFile, WriteFile, OPEN_EXISTING, PIPE_ACCESS_DUPLEX};
        use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};
        let name: Vec<u16> = format!(r"\\.\pipe\gpuvm-lock-live-{}", crate::win::random_hex()).encode_utf16().chain([0]).collect();
        unsafe {
            let server = CreateNamedPipeW(name.as_ptr(), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_WAIT, 1, 512, 512, 0, std::ptr::null());
            assert_ne!(server, INVALID_HANDLE_VALUE);
            let client = CreateFileW(name.as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
            assert_ne!(client, INVALID_HANDLE_VALUE);
            ConnectNamedPipe(server, std::ptr::null_mut());
            // The server may impersonate its client only after reading from the pipe.
            let mut n = 0u32;
            let mut b = [1u8];
            assert_ne!(WriteFile(client, b.as_ptr(), 1, &mut n, std::ptr::null_mut()), 0);
            assert_ne!(ReadFile(server, b.as_mut_ptr(), 1, &mut n, std::ptr::null_mut()), 0);
            SelfPipe { server, client }
        }
    }
}

impl Drop for SelfPipe {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.client);
            windows_sys::Win32::Foundation::CloseHandle(self.server);
        }
    }
}

#[test]
#[ignore]
fn lock_live_capture_export_and_the_session_lock() {
    let s = Scratch::new();
    let (root, name) = (s.root.as_path(), s.name.as_str());
    let out = enable(root, &mut json!({ "Name": name, "Password": "first password", "Start": true }), &me(), &mut |_| {}).unwrap();
    assert_eq!(out[0]["state"], "unlocked");
    assert!(outside::is_open(root, name));

    let captures = root.join(name).join(CAPTURES);
    std::fs::create_dir_all(&captures).unwrap();
    let file = "shot 2026-11-29 10.00.00.png";
    let png = [&[0x89u8, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a][..], &[7u8; 64][..]].concat();
    std::fs::write(captures.join(file), &png).unwrap();
    let listed = list_captures(root, &json!({ "Name": name })).unwrap();
    assert_eq!(listed[0]["file"], file);

    let dest = root.join("exported");
    std::fs::create_dir_all(&dest).unwrap();
    let pipe = SelfPipe::new();
    let args = json!({ "Name": name, "File": file, "Destination": dest.to_string_lossy() });
    let done = export_capture(root, &args, pipe.server).unwrap();
    assert_eq!(done[0]["bytes"], png.len() as u64);
    assert_eq!(std::fs::read(dest.join(file)).unwrap(), png);
    let zone = std::fs::read_to_string(format!("{}:Zone.Identifier", dest.join(file).display())).unwrap();
    assert!(zone.contains("ZoneId=3"), "{zone}");
    assert_eq!(export_capture(root, &args, pipe.server).unwrap_err().code, "failed", "an export never overwrites a file");
    for bad in [json!({ "Name": name, "File": "..\\x.png", "Destination": dest.to_string_lossy() }), json!({ "Name": name, "File": file, "Destination": "\\\\server\\share" })] {
        assert_eq!(export_capture(root, &bad, pipe.server).unwrap_err().code, "bad_request", "{bad}");
    }

    // Windows locking (the service's session notification) locks every open vault.
    let reason = session_reason(7).unwrap();
    let t = std::time::Instant::now();
    lock_all_in(root, reason, Duration::ZERO, |_| true);
    println!("session lock: {} ms", t.elapsed().as_millis());
    assert!(outside::is_locked(root, name));
    assert_eq!(list_captures(root, &json!({ "Name": name })).unwrap_err().code, "locked");
    assert_eq!(export_capture(root, &args, pipe.server).unwrap_err().code, "locked");
}

#[test]
#[ignore]
fn lock_live_enable_lock_list_unlock_disable() {
    let s = Scratch::new();
    let (root, name) = (s.root.as_path(), s.name.as_str());
    let marker = format!("gpuvm-lock-marker-{}", crate::win::random_hex());
    std::fs::write(root.join(name).join("marker.txt"), &marker).unwrap();
    let mut said = Vec::new();

    assert_eq!(enable(root, &mut json!({ "Name": name, "Password": "short" }), &me(), &mut |_| {}).unwrap_err().code, "bad_password");
    let t = std::time::Instant::now();
    let out = enable(root, &mut json!({ "Name": name, "Password": "first password", "Icon": "variant-3" }), &me(), &mut |m| said.push(m.to_string())).unwrap();
    println!("enable: {} ms, progress {said:?}", t.elapsed().as_millis());
    let key = out[0]["recoveryKey"].as_str().unwrap().to_string();
    assert_eq!(out[0]["state"], "locked", "a new vault ends locked unless asked to start");
    assert!(vault::kdf::normalize_recovery_key(&key).is_some());

    // Locked: only the name and icon outside; every command refused; nothing writable in the folder.
    assert!(outside::is_locked(root, name));
    assert!(!machine::list(root).iter().any(|m| m.name == name), "the machine's record is in the vault");
    let listed = crate::commands::locked_listing(root);
    assert_eq!(listed, vec![json!({ "Name": name, "State": "Locked", "Locked": true, "Icon": "variant-3" })]);
    let status = machine_status(root, name, true);
    assert_eq!((status["state"].as_str(), status["icon"].as_str()), (Some("locked"), Some("variant-3")));
    for (cmd, args) in [("Invoke-GpuVMPower", json!({ "Name": name, "Action": "Start" })), ("Export-GpuVM", json!({ "Name": name, "Path": "C:\\x.zip" })),
        ("Connect-GpuVM", json!({ "Name": name })), ("New-GpuVMTemplate", json!({ "Name": "t", "VMName": name }))] {
        assert_eq!(crate::lockgate::check_in(root, cmd, &args, false).unwrap_err().code, "locked", "{cmd}");
    }
    assert!(!can_write(&root.join(name)), "a locked machine's folder takes no files");
    assert!(std::fs::read_dir(root.join(name)).unwrap().next().is_none());
    let meta = std::fs::read_to_string(outside::dir(root).join(format!("{name}.meta.json"))).unwrap();
    assert!(!meta.contains(&marker) && !meta.contains("balanced"), "the metadata holds nothing of the machine: {meta}");

    let e = unlock(root, &mut json!({ "Name": name, "Password": "not it at all" }), &me()).unwrap_err();
    assert_eq!(e.code, "wrong_password");
    let e = unlock(root, &mut json!({ "Name": name, "Password": "first password" }), &me()).unwrap_err();
    assert_eq!((e.code, e.wait_ms.is_some()), ("throttled", true));
    std::thread::sleep(Duration::from_millis(1100));

    let t = std::time::Instant::now();
    unlock(root, &mut json!({ "Name": name, "Password": "first password" }), &me()).unwrap();
    println!("unlock: {} ms", t.elapsed().as_millis());
    assert!(outside::is_open(root, name));
    assert_eq!(std::fs::read_to_string(root.join(name).join("marker.txt")).unwrap(), marker);
    assert!(machine::list(root).iter().any(|m| m.name == name), "unlocked, the machine lists as usual");
    assert!(crate::commands::locked_listing(root).is_empty());
    assert_eq!(crate::lockgate::check_in(root, "Invoke-GpuVMPower", &json!({ "Name": name, "Action": "Start" }), false), Ok(crate::lockgate::Gate::Pass));
    assert_eq!(crate::lockgate::check_in(root, "Rename-GpuVM", &json!({ "Name": name, "NewName": "other" }), false).unwrap_err().code, "locked");

    let t = std::time::Instant::now();
    assert!(lock_now(root, name, Duration::ZERO).unwrap());
    println!("lock: {} ms", t.elapsed().as_millis());
    assert!(outside::is_locked(root, name) && !can_write(&root.join(name)));

    assert_eq!(set_password(root, &mut json!({ "Name": name, "Password": "first password", "NewPassword": "short" })).unwrap_err().code, "bad_password");
    set_password(root, &mut json!({ "Name": name, "RecoveryKey": key.replace('-', " "), "NewPassword": "second password" })).unwrap();
    assert!(outside::is_locked(root, name), "a password change leaves it locked");

    let t = std::time::Instant::now();
    disable(root, &mut json!({ "Name": name, "Password": "second password" }), &mut |_| {}).unwrap();
    println!("disable: {} ms", t.elapsed().as_millis());
    assert!(!outside::has_vault(root, name));
    assert!(!outside::dir(root).join(format!("{name}.meta.json")).exists());
    assert_eq!(std::fs::read_to_string(root.join(name).join("marker.txt")).unwrap(), marker);
    assert!(can_write(&root.join(name)), "a machine without its lock is writable again");
    assert!(machine::list(root).iter().any(|m| m.name == name));
}

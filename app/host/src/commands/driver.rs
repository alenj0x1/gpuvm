// The GPU driver a machine gets from this PC: its files (the installed driver's file queue, read from SetupAPI the
// way WMI's Win32_PnPSignedDriverCIMDataFile reads it, remembered per driver version) copied into the machine's
// Windows offline, DriverStore folders to HostDriverStore where GPU-P looks for them.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;

use super::power::power_state;
use crate::core::volume::{self, FolderMount};
use crate::core::{json as js, paths, state, sys};
use crate::hcs::{disk, machine};
use crate::win::wide;
use crate::worker::Ctx;

pub struct FileSet {
    pub folders: Vec<String>,
    pub files: Vec<String>,
}

fn windows_dir() -> Option<String> {
    let windir = std::env::var("windir").ok()?;
    Some(format!("{}\\", paths::full(&windir).trim_end_matches('\\')))
}

// Read-GpuDriverFileSetCache: what is copied from this PC into the machine, only while it is still under the driver's folders.
pub fn cached(pnp: &str, version: &str) -> Option<FileSet> {
    let entry = js::read(&paths::data_root().join("gpu-driver-files.json")).ok()?;
    if !entry["pnpDeviceId"].as_str().is_some_and(|p| p.eq_ignore_ascii_case(pnp)) || !entry["driverVersion"].as_str().is_some_and(|v| v.eq_ignore_ascii_case(version)) {
        return None;
    }
    let list = |v: &Value| -> Vec<String> {
        match v {
            Value::Array(a) => a.iter().map(|x| x.as_str().unwrap_or_default().to_string()).collect(),
            Value::String(s) => vec![s.clone()],
            _ => Vec::new(),
        }
    };
    let set = FileSet { folders: list(&entry["driverStoreFolders"]), files: list(&entry["files"]) };
    valid(&set).then_some(set)
}

fn valid(set: &FileSet) -> bool {
    let Some(windows) = windows_dir() else { return false };
    let store = format!("{windows}System32\\DriverStore\\FileRepository\\").to_lowercase();
    let inf = format!("{windows}INF\\").to_lowercase();
    if set.folders.is_empty() {
        return false;
    }
    let plain = |f: &str| !f.is_empty() && paths::full(f).eq_ignore_ascii_case(f);
    set.folders.iter().all(|f| plain(f) && f.to_lowercase().starts_with(&store) && Path::new(f).is_dir())
        && set.files.iter().all(|f| {
            let l = f.to_lowercase();
            plain(f) && l.starts_with(&windows.to_lowercase()) && !l.starts_with(&inf) && Path::new(f).is_file()
        })
}

fn save_cache(pnp: &str, version: &str, set: &FileSet) {
    let _ = state::write(&paths::data_root().join("gpu-driver-files.json"), &json!({
        "pnpDeviceId": pnp, "driverVersion": version, "driverStoreFolders": set.folders, "files": set.files,
    }));
}

unsafe extern "system" fn queued(context: *const core::ffi::c_void, notification: u32, param1: usize, _: usize) -> u32 {
    if notification == SPFILENOTIFY_QUEUESCAN_EX && param1 != 0 {
        let paths = &*(param1 as *const FILEPATHS_W);
        if !paths.Target.is_null() {
            let len = (0..).take_while(|&i| *paths.Target.add(i) != 0).count();
            let list = &mut *(context as *mut Vec<String>);
            list.push(String::from_utf16_lossy(std::slice::from_raw_parts(paths.Target, len)));
        }
    }
    0
}

/// Every file the device's installed driver puts on this PC (target paths), from its install queue, without installing.
pub fn driver_targets(pnp: &str) -> Result<Vec<String>, String> {
    let err = |what: &str| format!("{what} failed for the GPU's driver ({})", std::io::Error::last_os_error());
    unsafe {
        let set = SetupDiCreateDeviceInfoList(std::ptr::null(), std::ptr::null_mut());
        if set as isize == -1 {
            return Err(err("SetupDiCreateDeviceInfoList"));
        }
        struct Set(HDEVINFO);
        impl Drop for Set {
            fn drop(&mut self) {
                unsafe { SetupDiDestroyDeviceInfoList(self.0) };
            }
        }
        let set = Set(set);
        let mut dev: SP_DEVINFO_DATA = std::mem::zeroed();
        dev.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        if SetupDiOpenDeviceInfoW(set.0, wide(pnp).as_ptr(), std::ptr::null_mut(), 0, &mut dev) == 0 {
            return Err(err("SetupDiOpenDeviceInfo"));
        }
        let mut params: SP_DEVINSTALL_PARAMS_W = std::mem::zeroed();
        params.cbSize = std::mem::size_of::<SP_DEVINSTALL_PARAMS_W>() as u32;
        if SetupDiGetDeviceInstallParamsW(set.0, &dev, &mut params) == 0 {
            return Err(err("SetupDiGetDeviceInstallParams"));
        }
        params.FlagsEx |= DI_FLAGSEX_INSTALLEDDRIVER;
        if SetupDiSetDeviceInstallParamsW(set.0, &dev, &params) == 0 || SetupDiBuildDriverInfoList(set.0, &mut dev, SPDIT_CLASSDRIVER) == 0 {
            return Err(err("SetupDiBuildDriverInfoList"));
        }
        let mut info: SP_DRVINFO_DATA_V2_W = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SP_DRVINFO_DATA_V2_W>() as u32;
        if SetupDiEnumDriverInfoW(set.0, &dev, SPDIT_CLASSDRIVER, 0, &mut info) == 0 {
            SetupDiDestroyDriverInfoList(set.0, &dev, SPDIT_CLASSDRIVER);
            return Err(err("SetupDiEnumDriverInfo"));
        }
        let result = (|| {
            if SetupDiSetSelectedDriverW(set.0, &mut dev, &mut info) == 0 {
                return Err(err("SetupDiSetSelectedDriver"));
            }
            let queue = SetupOpenFileQueue();
            if queue as isize == -1 {
                return Err(err("SetupOpenFileQueue"));
            }
            let scanned = (|| {
                if SetupDiGetDeviceInstallParamsW(set.0, &dev, &mut params) == 0 {
                    return Err(err("SetupDiGetDeviceInstallParams"));
                }
                params.FileQueue = queue;
                params.Flags |= DI_NOVCP;
                if SetupDiSetDeviceInstallParamsW(set.0, &dev, &params) == 0 {
                    return Err(err("SetupDiSetDeviceInstallParams"));
                }
                if SetupDiCallClassInstaller(DIF_INSTALLDEVICEFILES, set.0, &dev) == 0 {
                    return Err(err("DIF_INSTALLDEVICEFILES"));
                }
                let mut list: Vec<String> = Vec::new();
                let mut result = 0u32;
                if SetupScanFileQueueW(queue, SPQ_SCAN_USE_CALLBACKEX, std::ptr::null_mut(), Some(queued), (&mut list as *mut Vec<String>).cast(), &mut result) == 0 {
                    return Err(err("SetupScanFileQueue"));
                }
                Ok(list)
            })();
            if SetupDiGetDeviceInstallParamsW(set.0, &dev, &mut params) != 0 {
                params.FileQueue = std::ptr::null_mut();
                params.Flags &= !DI_NOVCP;
                SetupDiSetDeviceInstallParamsW(set.0, &dev, &params);
            }
            SetupCloseFileQueue(queue);
            scanned
        })();
        SetupDiDestroyDriverInfoList(set.0, &dev, SPDIT_CLASSDRIVER);
        result
    }
}

/// The driver's files as GpuVM copies them: DriverStore folders, and loose files under Windows outside INF.
pub fn from_targets(targets: &[String], windows: &str) -> FileSet {
    let windows = windows.to_lowercase();
    let store = format!("{windows}system32\\driverstore\\filerepository\\");
    let inf = format!("{windows}inf\\");
    let (mut folders, mut files): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for t in targets {
        let p = t.to_lowercase();
        if p.starts_with(&store) {
            let folder = p.split('\\').take(6).collect::<Vec<_>>().join("\\");
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        } else if !p.starts_with(&inf) && !files.contains(&p) {
            files.push(p);
        }
    }
    FileSet { folders, files }
}

// Get-GpuDriverFileSet: the remembered list for this driver version, else read and remembered.
pub fn file_set(pnp: &str, version: &str) -> Result<FileSet, String> {
    if let Some(set) = cached(pnp, version) {
        return Ok(set);
    }
    let windows = windows_dir().ok_or("Windows' folder isn't known.")?;
    let set = from_targets(&driver_targets(pnp)?, &windows);
    if set.folders.is_empty() {
        return Err(format!("The driver's folder for {pnp} wasn't found in the DriverStore."));
    }
    save_cache(pnp, version, &set);
    Ok(set)
}

// Assert-NoReparsePoint: the guest could plant a junction (System32 -> this PC's C:\Windows); nothing is written through one.
pub fn assert_plain(root: &Path, path: &Path) -> Result<(), String> {
    let rel = path.strip_prefix(root).map_err(|_| format!("The path {} is outside the VM's disk; nothing is written there.", path.display()))?;
    let mut current = root.to_path_buf();
    for part in rel.components() {
        current.push(part);
        let Ok(md) = std::fs::symlink_metadata(&current) else { return Ok(()) };
        use std::os::windows::fs::MetadataExt;
        if md.file_attributes() & 0x400 != 0 {
            return Err(format!("The VM's disk has a link at {}; nothing is written through it so nothing lands outside the VM.", current.display()));
        }
    }
    Ok(())
}

// Remove-GuestDirectory: links inside are removed themselves, never followed.
fn remove_guest_dir(path: &Path) -> Result<(), String> {
    use std::os::windows::fs::MetadataExt;
    for entry in std::fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let p = entry.path();
        let md = std::fs::symlink_metadata(&p).map_err(|e| e.to_string())?;
        if md.file_attributes() & 0x400 != 0 {
            let _ = std::fs::remove_dir(&p).or_else(|_| std::fs::remove_file(&p));
        } else if md.is_dir() {
            remove_guest_dir(&p)?;
        } else {
            let mut perm = md.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = std::fs::set_permissions(&p, perm);
            std::fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    std::fs::remove_dir(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let target = to.join(entry.file_name());
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target).map_err(|e| format!("{}: {e}", target.display()))?;
        }
    }
    Ok(())
}

// Copy-GpuDriverToWindows: staged first, so a copy that fails halfway leaves the guest with the driver it had.
pub fn copy_to_windows(set: &FileSet, root: &Path) -> Result<(usize, usize), String> {
    let host_store = root.join(r"Windows\System32\HostDriverStore\FileRepository");
    let staging = root.join(r"Windows\System32\HostDriverStore\FileRepository.gpuvm-new");
    let loose: Vec<(PathBuf, PathBuf)> = set.files.iter().filter(|f| Path::new(f).is_file()).map(|f| (PathBuf::from(f), root.join(&f[3..]))).collect();
    for p in [&host_store, &staging].into_iter().chain(loose.iter().map(|(_, t)| t)) {
        assert_plain(root, p)?;
    }
    if staging.exists() {
        remove_guest_dir(&staging)?;
    }
    assert_plain(root, &staging)?;
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    for folder in &set.folders {
        let src = Path::new(folder);
        if src.exists() {
            copy_tree(src, &staging.join(src.file_name().unwrap_or_default()))?;
        }
    }
    assert_plain(root, &host_store)?;
    if host_store.exists() {
        remove_guest_dir(&host_store)?;
    }
    std::fs::rename(&staging, &host_store).map_err(|e| e.to_string())?;
    let mut copied = 0;
    for (source, target) in &loose {
        assert_plain(root, target)?;
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::copy(source, target).map_err(|e| format!("{}: {e}", target.display()))?;
        copied += 1;
    }
    Ok((set.folders.len(), copied))
}

// Sync-GpuVMDriverFiles and the state Sync-GpuVMDriver records: this PC's driver into the machine's Windows, off.
pub fn sync(root: &Path, name: &str, ctx: &mut Ctx) -> Result<sys::Gpu, String> {
    let m = machine::load(root, name)?;
    if power_state(&m) != "Off" {
        return Err(format!("Turn off the VM '{name}' before syncing the driver."));
    }
    let mut saved = state::load(root, name)?;
    let matching = saved["config"]["gpu"]["match"].as_str().unwrap_or("NVIDIA").to_string();
    let gpu = sys::host_gpu(&matching).ok_or_else(|| format!("The GPU '{matching}' wasn't found on the host."))?;
    ctx.progress(&format!("Reading the files of driver {} for {}", gpu.driver_version, gpu.name));
    let set = file_set(&gpu.pnp_id, &gpu.driver_version)?;
    let attached = disk::attach(&m.disk(), false)?;
    let (start, _, _) = volume::largest_basic(attached.number).map_err(|_| format!("The Windows partition wasn't found in {}.", m.disk().display()))?;
    let vol = volume::volume_at(attached.number, start, Duration::from_secs(30))?;
    let mount = FolderMount::new(&vol)?;
    let copied = copy_to_windows(&set, &mount.path);
    drop(mount);
    drop(attached);
    let (folders, files) = copied?;
    ctx.progress(&format!("Driver copied: {folders} DriverStore folders and {files} files"));
    saved["gpu"] = json!({ "name": gpu.name, "pnpDeviceId": gpu.pnp_id, "driverVersion": gpu.driver_version, "syncedAt": crate::core::time::local_iso(std::time::SystemTime::now()) });
    state::save(root, name, &saved)?;
    Ok(gpu)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_become_folders_and_loose_files() {
        let t = [
            r"C:\Windows\System32\DriverStore\FileRepository\nv.inf_amd64_1\a.dll".to_string(),
            r"C:\Windows\System32\DriverStore\FileRepository\nv.inf_amd64_1\sub\b.bin".to_string(),
            r"C:\Windows\System32\nvapi64.dll".to_string(),
            r"C:\Windows\INF\oem1.inf".to_string(),
            r"c:\windows\system32\NVAPI64.dll".to_string(),
        ];
        let s = from_targets(&t, r"C:\Windows\");
        assert_eq!(s.folders, [r"c:\windows\system32\driverstore\filerepository\nv.inf_amd64_1"]);
        assert_eq!(s.files, [r"c:\windows\system32\nvapi64.dll"]);
    }

    #[test]
    fn a_remembered_list_is_used_only_while_it_points_at_the_drivers_places() {
        let windows = windows_dir().unwrap();
        let store = std::fs::read_dir(format!("{windows}System32\\DriverStore\\FileRepository")).unwrap().flatten().map(|e| e.path()).find(|p| p.is_dir()).unwrap();
        let folder = store.to_string_lossy().into_owned();
        let file = format!("{windows}System32\\kernel32.dll");
        assert!(valid(&FileSet { folders: vec![folder.clone()], files: vec![file.clone()] }));
        assert!(!valid(&FileSet { folders: vec![], files: vec![file.clone()] }), "no DriverStore folder");
        assert!(!valid(&FileSet { folders: vec![folder.clone()], files: vec![format!("{windows}INF\\oem1.inf")] }), "INF is never copied");
        assert!(!valid(&FileSet { folders: vec![folder.clone()], files: vec![r"C:\Users\x.dll".into()] }), "outside Windows");
        assert!(!valid(&FileSet { folders: vec![format!("{windows}System32")], files: vec![] }), "a folder outside the DriverStore");
        assert!(!valid(&FileSet { folders: vec![format!("{folder}\\..\\..")], files: vec![] }), "a path that climbs out");
    }

    #[test]
    fn nothing_is_written_through_a_link_in_the_guest() {
        let dir = std::env::temp_dir().join(format!("gpuvm-plain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Windows")).unwrap();
        assert!(assert_plain(&dir, &dir.join(r"Windows\System32\x.dll")).is_ok());
        assert!(assert_plain(&dir, Path::new(r"C:\Windows\x.dll")).is_err());
        let link = dir.join("Windows").join("System32");
        if std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(std::env::temp_dir()).output().is_ok_and(|o| o.status.success()) {
            assert!(assert_plain(&dir, &link.join("x.dll")).unwrap_err().contains("has a link"));
            std::fs::remove_dir(&link).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // Compares the list with the one WMI gave on this PC (gpu-driver-files.json): cargo test -- --ignored driver_files
    #[test]
    #[ignore]
    fn driver_files_match_wmis_list() {
        let gpu = sys::host_gpu("NVIDIA").expect("an NVIDIA GPU");
        let windows = windows_dir().unwrap();
        let set = from_targets(&driver_targets(&gpu.pnp_id).unwrap(), &windows);
        let wmi = js::read(Path::new(r"C:\ProgramData\GpuVM\gpu-driver-files.json")).unwrap();
        let mut want: Vec<String> = wmi["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_lowercase()).collect();
        let mut got = set.files.clone();
        want.sort();
        got.sort();
        assert_eq!(set.folders, [wmi["driverStoreFolders"].as_str().map(str::to_string).unwrap_or_else(|| wmi["driverStoreFolders"][0].as_str().unwrap().to_string())]);
        assert_eq!(got, want);
    }
}

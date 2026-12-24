// The GPU driver files a machine gets from this PC: the installed driver's file queue, read from SetupAPI the way WMI's
// Win32_PnPSignedDriverCIMDataFile reads it, remembered per driver version.

use std::path::Path;

use serde_json::{json, Value};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;

use crate::core::{json as js, paths, state};
use crate::win::{text_of, wide};

pub struct FileSet {
    pub folders: Vec<String>,
    pub files: Vec<String>,
}

fn windows_dir() -> Option<String> {
    Some(format!("{}\\", paths::full(&paths::windows_dir().to_string_lossy()).trim_end_matches('\\')))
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
        // SAFETY: with this notification `param1` points at the paths of one file, valid during the call.
        let target = unsafe { (*(param1 as *const FILEPATHS_W)).Target };
        if !target.is_null() {
            // SAFETY: `context` is the list `driver_targets` lends to the scan, which uses it nowhere else meanwhile; the
            // path is NUL-terminated.
            unsafe { (*(context as *mut Vec<String>)).push(text_of(target)) };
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
            let e = err("SetupDiEnumDriverInfo");
            SetupDiDestroyDriverInfoList(set.0, &dev, SPDIT_CLASSDRIVER);
            return Err(e);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::sys;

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

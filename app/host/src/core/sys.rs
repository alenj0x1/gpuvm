// Facts about this PC that the module read through CIM: memory, drives, processors, GPUs, monitors and whether
// Windows' Virtual Machine Platform is on.

use std::path::Path;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Devices::Display::*;
use windows_sys::Win32::Devices::Properties::*;
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{GetActiveProcessorCount, ALL_PROCESSOR_GROUPS};

use crate::win::{wide, zeroed};

pub struct Memory {
    pub total: u64,
    pub free: u64,
}

pub fn memory() -> Memory {
    let mut m: MEMORYSTATUSEX = zeroed();
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a structure of ours that says its size.
    unsafe { GlobalMemoryStatusEx(&mut m) };
    Memory { total: m.ullTotalPhys, free: m.ullAvailPhys }
}

pub fn logical_processors() -> u32 {
    // The tests' machines fit on any PC that runs them, however few threads it has.
    if cfg!(test) {
        return 16;
    }
    // SAFETY: a plain value, all the groups of processors.
    unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }
}

// "C:" from a path on that drive.
pub fn drive_of(path: &Path) -> String {
    path.to_string_lossy().chars().take(2).collect::<String>().to_uppercase()
}

pub fn drive_free(path: &Path) -> u64 {
    let root = wide(&format!("{}\\", drive_of(path)));
    let mut free = 0u64;
    // SAFETY: a NUL-terminated path and a u64 of ours, which stays 0 if it can't be read.
    unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    free
}

pub fn drive_free_gb(path: &Path) -> f64 {
    super::gb(drive_free(path)).floor()
}

pub struct Gpu {
    pub name: String,
    pub driver_version: String,
    pub pnp_id: String,
}

fn device_string(set: HDEVINFO, info: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut kind = 0u32;
    // SAFETY: a device of the open list `set`, and a buffer with its size in bytes.
    let ok = unsafe {
        SetupDiGetDevicePropertyW(set, info, key, &mut kind, buf.as_mut_ptr() as *mut u8, (buf.len() * 2) as u32, std::ptr::null_mut(), 0)
    };
    if ok == 0 || kind != DEVPROP_TYPE_STRING {
        return None;
    }
    Some(text(&buf))
}

// The display adapters present, as Win32_VideoController lists them.
pub fn gpus() -> Vec<Gpu> {
    let mut out = Vec::new();
    // SAFETY: a class id, and no name nor window.
    let set = unsafe { SetupDiGetClassDevsW(&GUID_DEVCLASS_DISPLAY, std::ptr::null(), std::ptr::null_mut(), DIGCF_PRESENT) };
    if set == INVALID_HANDLE_VALUE as HDEVINFO {
        return out;
    }
    for i in 0.. {
        let mut info: SP_DEVINFO_DATA = zeroed();
        info.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        // SAFETY: the open list and a structure of ours that says its size.
        if unsafe { SetupDiEnumDeviceInfo(set, i, &mut info) } == 0 {
            break;
        }
        if let Some(name) = device_string(set, &info, &DEVPKEY_Device_DriverDesc) {
            let driver_version = device_string(set, &info, &DEVPKEY_Device_DriverVersion).unwrap_or_default();
            let mut id = [0u16; 512];
            // SAFETY: a device of the open list and a buffer valid for the length given, in characters.
            let known = unsafe { SetupDiGetDeviceInstanceIdW(set, &info, id.as_mut_ptr(), id.len() as u32, std::ptr::null_mut()) } != 0;
            out.push(Gpu { name, driver_version, pnp_id: if known { text(&id) } else { String::new() } });
        }
    }
    // SAFETY: the list opened above, closed once.
    unsafe { SetupDiDestroyDeviceInfoList(set) };
    out
}

// The first GPU whose name contains `matching` (PowerShell's -like "*match*", any case).
pub fn host_gpu(matching: &str) -> Option<Gpu> {
    let m = matching.to_lowercase();
    gpus().into_iter().find(|g| g.name.to_lowercase().contains(&m))
}

pub struct Monitor {
    pub id: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub hz: f64,
}

fn text(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

// Windows' active displays and their modes. A monitor turned on between asking for the sizes and for the list leaves no
// room for it, so it is asked again.
fn display_config() -> Option<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    for _ in 0..5 {
        let (mut n_paths, mut n_modes) = (0u32, 0u32);
        // SAFETY: two numbers of ours to fill.
        if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n_paths, &mut n_modes) } != ERROR_SUCCESS {
            return None;
        }
        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![zeroed(); n_paths as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![zeroed(); n_modes as usize];
        // SAFETY: two arrays with room for as many as the numbers say; it says back how many it wrote.
        match unsafe { QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut n_paths, paths.as_mut_ptr(), &mut n_modes, modes.as_mut_ptr(), std::ptr::null_mut()) } {
            ERROR_SUCCESS => {
                paths.truncate(n_paths as usize);
                modes.truncate(n_modes as usize);
                return Some((paths, modes));
            }
            ERROR_INSUFFICIENT_BUFFER => {}
            _ => return None,
        }
    }
    None
}

// The active monitors (a mirrored one counts once), left to right, in physical pixels.
pub fn monitors() -> Vec<Monitor> {
    let mut list = Vec::new();
    let Some((paths, modes)) = display_config() else { return list };
    let mut seen = std::collections::HashSet::new();
    for p in &paths {
        // SAFETY: only numbers; without virtual modes, which weren't asked for, it is the index.
        let m = unsafe { p.sourceInfo.Anonymous.modeInfoIdx } as usize;
        let Some(mode) = modes.get(m).filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE) else { continue };
        let mut source: DISPLAYCONFIG_SOURCE_DEVICE_NAME = zeroed();
        source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        source.header.size = std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
        source.header.adapterId = p.sourceInfo.adapterId;
        source.header.id = p.sourceInfo.id;
        // SAFETY: the structure of the type its header says, with its size.
        let gdi = if unsafe { DisplayConfigGetDeviceInfo((&raw mut source).cast()) } == 0 { text(&source.viewGdiDeviceName) } else { String::new() };
        if !seen.insert(format!("{gdi}|{}|{}", p.sourceInfo.adapterId.LowPart, p.sourceInfo.id)) {
            continue;
        }
        let mut target: DISPLAYCONFIG_TARGET_DEVICE_NAME = zeroed();
        target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        target.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        target.header.adapterId = p.targetInfo.adapterId;
        target.header.id = p.targetInfo.id;
        // SAFETY: the same, for the target's.
        let named = unsafe { DisplayConfigGetDeviceInfo((&raw mut target).cast()) } == 0;
        let path = if named { text(&target.monitorDevicePath) } else { String::new() };
        // SAFETY: a source's mode, as its type says.
        let mode = unsafe { mode.Anonymous.sourceMode };
        let r = p.targetInfo.refreshRate;
        list.push(Monitor {
            id: if path.is_empty() { gdi.clone() } else { path },
            name: if named { text(&target.monitorFriendlyDeviceName) } else { String::new() },
            x: mode.position.x,
            y: mode.position.y,
            width: mode.width,
            height: mode.height,
            hz: if r.Denominator == 0 { 0.0 } else { super::round(r.Numerator as f64 / r.Denominator as f64, 2) },
        });
    }
    list.sort_by_key(|m| (m.x, m.y));
    list
}

// Windows' "Virtual Machine Platform": Enabled (also while it waits for a restart), Disabled or Unknown.
pub fn virtual_machine_platform() -> &'static str {
    static STATE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    if let Some(known) = STATE.get() {
        return known;
    }
    let state = match super::dism::feature_state("VirtualMachinePlatform") {
        Some(4 | 5 | 7) => "Enabled",
        Some(0..=3 | 6) => "Disabled",
        // Not kept: what couldn't be read now can be read the next time.
        _ => return "Unknown",
    };
    STATE.get_or_init(|| state)
}

pub fn service_exists(name: &str) -> bool {
    use windows_sys::Win32::System::Services::*;
    // SAFETY: this PC's own services, and plain values.
    let scm = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
    if scm.is_null() {
        return false;
    }
    // SAFETY: the open manager and a NUL-terminated name.
    let service = unsafe { OpenServiceW(scm, wide(name).as_ptr(), SERVICE_QUERY_STATUS) };
    let found = !service.is_null();
    if found {
        // SAFETY: opened above and closed once.
        unsafe { CloseServiceHandle(service) };
    }
    // SAFETY: the same.
    unsafe { CloseServiceHandle(scm) };
    found
}

fn registry_sz(key: &str, value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let mut buf = [0u16; 64];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: NUL-terminated names and a buffer of ours with its size in bytes.
    let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, wide(key).as_ptr(), wide(value).as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) };
    (rc == 0).then(|| text(&buf[..(size as usize / 2).min(buf.len())]).trim().to_string())
}

/// Windows' build, its update revision (UBR, as in 19045.7846) and whether it is Windows Server.
pub fn windows_build() -> Option<crate::core::gpu_share::Build> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let number = registry_sz(key, "CurrentBuildNumber")?.parse().ok()?;
    let server = registry_sz(key, "InstallationType")?.to_ascii_lowercase().starts_with("server");
    let mut ubr = 0u32;
    let mut size = 4u32;
    // SAFETY: NUL-terminated names and a u32 of ours with its size: only a number of that size is taken.
    let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, wide(key).as_ptr(), wide("UBR").as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut ubr as *mut u32).cast(), &mut size) };
    Some(crate::core::gpu_share::Build { number, revision: (rc == 0).then_some(ubr), server })
}
// Facts about this PC that the module read through CIM: memory, drives, processors, GPUs, monitors and whether
// Windows' Virtual Machine Platform is on.

use std::ffi::c_void;
use std::path::Path;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Devices::Display::*;
use windows_sys::Win32::Devices::Properties::*;
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetActiveProcessorCount;

use crate::win::{wide, zeroed};

pub struct Memory {
    pub total: u64,
    pub free: u64,
}

pub fn memory() -> Memory {
    let mut m: MEMORYSTATUSEX = zeroed();
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    unsafe { GlobalMemoryStatusEx(&mut m) };
    Memory { total: m.ullTotalPhys, free: m.ullAvailPhys }
}

pub fn logical_processors() -> u32 {
    // The tests' machines fit on any PC that runs them, however few threads it has.
    if cfg!(test) {
        return 16;
    }
    unsafe { GetActiveProcessorCount(0xffff) }
}

// "C:" from a path on that drive.
pub fn drive_of(path: &Path) -> String {
    path.to_string_lossy().chars().take(2).collect::<String>().to_uppercase()
}

pub fn drive_free(path: &Path) -> u64 {
    let root = wide(&format!("{}\\", drive_of(path)));
    let mut free = 0u64;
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
    let ok = unsafe {
        SetupDiGetDevicePropertyW(set, info, key, &mut kind, buf.as_mut_ptr() as *mut u8, (buf.len() * 2) as u32, std::ptr::null_mut(), 0)
    };
    if ok == 0 || kind != DEVPROP_TYPE_STRING {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

// The display adapters present, as Win32_VideoController lists them.
pub fn gpus() -> Vec<Gpu> {
    let mut out = Vec::new();
    unsafe {
        let set = SetupDiGetClassDevsW(&GUID_DEVCLASS_DISPLAY, std::ptr::null(), std::ptr::null_mut(), DIGCF_PRESENT);
        if set == -1 {
            return out;
        }
        for i in 0.. {
            let mut info: SP_DEVINFO_DATA = zeroed();
            info.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(set, i, &mut info) == 0 {
                break;
            }
            if let Some(name) = device_string(set, &info, &DEVPKEY_Device_DriverDesc) {
                let driver_version = device_string(set, &info, &DEVPKEY_Device_DriverVersion).unwrap_or_default();
                let mut id = [0u16; 512];
                let pnp_id = if SetupDiGetDeviceInstanceIdW(set, &info, id.as_mut_ptr(), id.len() as u32, std::ptr::null_mut()) != 0 { text(&id) } else { String::new() };
                out.push(Gpu { name, driver_version, pnp_id });
            }
        }
        SetupDiDestroyDeviceInfoList(set);
    }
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
    unsafe {
        let Some((paths, modes)) = display_config() else { return list };
        let mut seen = std::collections::HashSet::new();
        for p in &paths {
            let m = p.sourceInfo.Anonymous.modeInfoIdx as usize;
            if m >= modes.len() || modes[m].infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
                continue;
            }
            let mut source: DISPLAYCONFIG_SOURCE_DEVICE_NAME = zeroed();
            source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            source.header.size = std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            source.header.adapterId = p.sourceInfo.adapterId;
            source.header.id = p.sourceInfo.id;
            let gdi = if DisplayConfigGetDeviceInfo(&mut source.header) == 0 { text(&source.viewGdiDeviceName) } else { String::new() };
            if !seen.insert(format!("{gdi}|{}|{}", p.sourceInfo.adapterId.LowPart, p.sourceInfo.id)) {
                continue;
            }
            let mut target: DISPLAYCONFIG_TARGET_DEVICE_NAME = zeroed();
            target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            target.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
            target.header.adapterId = p.targetInfo.adapterId;
            target.header.id = p.targetInfo.id;
            let named = DisplayConfigGetDeviceInfo(&mut target.header) == 0;
            let path = if named { text(&target.monitorDevicePath) } else { String::new() };
            let mode = modes[m].Anonymous.sourceMode;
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
    }
    list.sort_by_key(|m| (m.x, m.y));
    list
}

#[repr(C, packed)]
struct DismFeatureInfo {
    name: *const u16,
    state: i32,
}

type DismInitialize = unsafe extern "system" fn(i32, *const u16, *const u16) -> i32;
type DismOpenSession = unsafe extern "system" fn(*const u16, *const u16, *const u16, *mut u32) -> i32;
type DismGetFeatureInfo = unsafe extern "system" fn(u32, *const u16, *const u16, i32, *mut *mut DismFeatureInfo) -> i32;
type DismDelete = unsafe extern "system" fn(*const c_void) -> i32;
type DismCloseSession = unsafe extern "system" fn(u32) -> i32;

// Windows' "Virtual Machine Platform": Enabled (also while it waits for a restart), Disabled or Unknown.
pub fn virtual_machine_platform() -> &'static str {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    static STATE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    STATE.get_or_init(|| unsafe {
        const ONLINE: &str = "DISM_{53BFAE52-B167-4E2F-A258-0A37B57FF845}";
        let lib = LoadLibraryExW(wide("dismapi.dll").as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if lib.is_null() {
            return "Unknown";
        }
        let f = |name: &[u8]| GetProcAddress(lib, name.as_ptr());
        let (Some(init), Some(open), Some(get), Some(delete), Some(close)) =
            (f(b"DismInitialize\0"), f(b"DismOpenSession\0"), f(b"DismGetFeatureInfo\0"), f(b"DismDelete\0"), f(b"DismCloseSession\0"))
        else {
            return "Unknown";
        };
        let (init, open, get, delete, close): (DismInitialize, DismOpenSession, DismGetFeatureInfo, DismDelete, DismCloseSession) =
            (std::mem::transmute(init), std::mem::transmute(open), std::mem::transmute(get), std::mem::transmute(delete), std::mem::transmute(close));
        // It isn't S_OK when this process started DISM before (to read an ISO's images); if it really can't start, the
        // session can't open.
        init(0, std::ptr::null(), std::ptr::null());
        let mut session = 0u32;
        if open(wide(ONLINE).as_ptr(), std::ptr::null(), std::ptr::null(), &mut session) != 0 {
            return "Unknown";
        }
        let mut info: *mut DismFeatureInfo = std::ptr::null_mut();
        let state = if get(session, wide("VirtualMachinePlatform").as_ptr(), std::ptr::null(), 0, &mut info) == 0 && !info.is_null() {
            let s = std::ptr::addr_of!((*info).state).read_unaligned();
            delete(info as *const c_void);
            match s {
                4 | 5 | 7 => "Enabled",
                0..=3 | 6 => "Disabled",
                _ => "Unknown",
            }
        } else {
            "Unknown"
        };
        close(session);
        state
    })
}

pub fn service_exists(name: &str) -> bool {
    use windows_sys::Win32::System::Services::*;
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return false;
        }
        let svc = OpenServiceW(scm, wide(name).as_ptr(), SERVICE_QUERY_STATUS);
        let found = !svc.is_null();
        if found {
            CloseServiceHandle(svc);
        }
        CloseServiceHandle(scm);
        found
    }
}

fn registry_sz(key: &[u16], value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let mut buf = [0u16; 64];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), wide(value).as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) };
    (rc == 0).then(|| text(&buf[..(size as usize / 2).min(buf.len())]).trim().to_string())
}

/// Windows' build, its update revision (UBR, as in 19045.7846) and whether it is Windows Server.
pub fn windows_build() -> Option<crate::core::gpu_share::Build> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
    let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let number = registry_sz(&key, "CurrentBuildNumber")?.parse().ok()?;
    let server = registry_sz(&key, "InstallationType")?.to_ascii_lowercase().starts_with("server");
    let mut ubr = 0u32;
    let mut size = 4u32;
    let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), wide("UBR").as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut ubr as *mut u32).cast(), &mut size) };
    Some(crate::core::gpu_share::Build { number, revision: (rc == 0).then_some(ubr), server })
}
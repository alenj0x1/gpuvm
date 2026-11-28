// What a Windows image file (install.wim / install.esd) holds, by DISM's API, as Get-WindowsImage reports it.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::SYSTEMTIME;

use crate::win::wide;

#[repr(C, packed)]
struct DismImageInfo {
    image_type: i32,
    index: u32,
    name: *const u16,
    description: *const u16,
    size: u64,
    architecture: u32,
    product_name: *const u16,
    edition_id: *const u16,
    installation_type: *const u16,
    hal: *const u16,
    product_type: *const u16,
    product_suite: *const u16,
    major: u32,
    minor: u32,
    build: u32,
    sp_build: u32,
    sp_level: u32,
    bootable: i32,
    system_root: *const u16,
    language: *const *const u16,
    language_count: u32,
    default_language: u32,
    customized: *const WimCustomized,
}

#[repr(C, packed)]
struct WimCustomized {
    size: u32,
    directories: u32,
    files: u32,
    created: SYSTEMTIME,
    modified: SYSTEMTIME,
}

#[derive(Clone, Debug)]
pub struct Image {
    pub index: u32,
    pub name: String,
    pub size: u64,
    pub architecture: u32,
    pub version: String,
    pub created: String,
    pub modified: String,
    pub languages: Vec<String>,
    pub default_language: u32,
}

unsafe fn text(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let len = (0..).take_while(|&i| *p.add(i) != 0).count();
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

// A DateTime as PowerShell writes it inside a string: MM/dd/yyyy HH:mm:ss.
fn when(t: &SYSTEMTIME) -> String {
    format!("{:02}/{:02}/{:04} {:02}:{:02}:{:02}", t.wMonth, t.wDay, t.wYear, t.wHour, t.wMinute, t.wSecond)
}

type Init = unsafe extern "system" fn(i32, *const u16, *const u16) -> i32;
type GetImageInfo = unsafe extern "system" fn(*const u16, *mut *mut DismImageInfo, *mut u32) -> i32;
type Delete = unsafe extern "system" fn(*const c_void) -> i32;

pub fn images(file: &str) -> Result<Vec<Image>, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    unsafe {
        let lib = LoadLibraryExW(wide("dismapi.dll").as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if lib.is_null() {
            return Err("Windows' DISM isn't available.".into());
        }
        let f = |name: &[u8]| GetProcAddress(lib, name.as_ptr());
        let (Some(init), Some(get), Some(delete)) = (f(b"DismInitialize\0"), f(b"DismGetImageInfo\0"), f(b"DismDelete\0")) else {
            return Err("Windows' DISM isn't available.".into());
        };
        let (init, get, delete): (Init, GetImageInfo, Delete) = (std::mem::transmute(init), std::mem::transmute(get), std::mem::transmute(delete));
        // Already initialized by an earlier call is fine.
        init(0, std::ptr::null(), std::ptr::null());
        let mut info: *mut DismImageInfo = std::ptr::null_mut();
        let mut count = 0u32;
        let hr = get(wide(file).as_ptr(), &mut info, &mut count);
        if hr != 0 || info.is_null() {
            return Err(format!("DISM couldn't read {file} (0x{:08X}).", hr as u32));
        }
        let mut out = Vec::new();
        for i in 0..count as usize {
            let p = info.add(i);
            let langs = std::ptr::addr_of!((*p).language).read_unaligned();
            let n = std::ptr::addr_of!((*p).language_count).read_unaligned() as usize;
            let languages = (0..n).map(|k| text(langs.add(k).read_unaligned())).collect();
            let custom = std::ptr::addr_of!((*p).customized).read_unaligned();
            let (created, modified) = if custom.is_null() {
                (String::new(), String::new())
            } else {
                (when(&std::ptr::addr_of!((*custom).created).read_unaligned()), when(&std::ptr::addr_of!((*custom).modified).read_unaligned()))
            };
            out.push(Image {
                index: std::ptr::addr_of!((*p).index).read_unaligned(),
                name: text(std::ptr::addr_of!((*p).name).read_unaligned()),
                size: std::ptr::addr_of!((*p).size).read_unaligned(),
                architecture: std::ptr::addr_of!((*p).architecture).read_unaligned(),
                version: format!("{}.{}.{}.{}", std::ptr::addr_of!((*p).major).read_unaligned(), std::ptr::addr_of!((*p).minor).read_unaligned(),
                    std::ptr::addr_of!((*p).build).read_unaligned(), std::ptr::addr_of!((*p).sp_build).read_unaligned()),
                created,
                modified,
                languages,
                default_language: std::ptr::addr_of!((*p).default_language).read_unaligned(),
            });
        }
        delete(info as *const c_void);
        Ok(out)
    }
}

impl Image {
    // Get-WindowsImageKey: which prepared base belongs to this image.
    pub fn key(&self, base_format: u32) -> String {
        let text = format!("{base_format}|{}|{}|{}|{}|{}|{}|{}", self.name, self.version, self.size, self.created, self.modified, self.architecture, self.languages.join(","));
        crate::wire::hex(&crate::wire::sha256(text.as_bytes())[..8]).to_lowercase()
    }

    // Get-WindowsImageLanguage: its default language, or en-US.
    pub fn language(&self) -> String {
        if self.languages.is_empty() {
            return "en-US".into();
        }
        let i = if (self.default_language as usize) < self.languages.len() { self.default_language as usize } else { 0 };
        self.languages[i].clone()
    }
}

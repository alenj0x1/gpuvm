// DISM's API: what a Windows image file (install.wim / install.esd) holds, as Get-WindowsImage reports it, and the state
// of this PC's Windows features. Its structures are the ones in dismapi.h, which packs them to 1 byte.

use std::ffi::{c_void, CStr};

use windows_sys::Win32::Foundation::{HMODULE, SYSTEMTIME};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

use crate::win::{text_of, wide};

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
    pub edition_id: String,
    pub size: u64,
    pub architecture: u32,
    pub version: String,
    pub created: String,
    pub modified: String,
    pub languages: Vec<String>,
    pub default_language: u32,
}

// A DateTime as PowerShell writes it inside a string: MM/dd/yyyy HH:mm:ss.
fn when(t: &SYSTEMTIME) -> String {
    format!("{:02}/{:02}/{:04} {:02}:{:02}:{:02}", t.wMonth, t.wDay, t.wYear, t.wHour, t.wMinute, t.wSecond)
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct DismFeatureInfo {
    name: *const u16,
    state: i32,
}

type Initialize = unsafe extern "system" fn(i32, *const u16, *const u16) -> i32;
type GetImageInfo = unsafe extern "system" fn(*const u16, *mut *mut DismImageInfo, *mut u32) -> i32;
type OpenSession = unsafe extern "system" fn(*const u16, *const u16, *const u16, *mut u32) -> i32;
type GetFeatureInfo = unsafe extern "system" fn(u32, *const u16, *const u16, i32, *mut *mut DismFeatureInfo) -> i32;
type Delete = unsafe extern "system" fn(*const c_void) -> i32;
type CloseSession = unsafe extern "system" fn(u32) -> i32;

/// Windows' dismapi.dll, which windows-sys doesn't have, loaded for good.
struct Dism {
    get_image_info: GetImageInfo,
    open_session: OpenSession,
    get_feature_info: GetFeatureInfo,
    delete: Delete,
    close_session: CloseSession,
}

/// # Safety
/// `F` is the signature of the library's function `name`.
unsafe fn function<F: Copy>(lib: HMODULE, name: &CStr) -> Option<F> {
    const { assert!(std::mem::size_of::<F>() == std::mem::size_of::<usize>()) };
    // SAFETY: a library that is never unloaded and a NUL-terminated name.
    let found = unsafe { GetProcAddress(lib, name.as_ptr().cast()) }?;
    // SAFETY: a function pointer as another of the same size, whose signature the caller answers for.
    Some(unsafe { std::mem::transmute_copy(&found) })
}

impl Dism {
    fn load() -> Option<Dism> {
        // SAFETY: a NUL-terminated name, looked for only in System32.
        let lib = unsafe { LoadLibraryExW(wide("dismapi.dll").as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if lib.is_null() {
            return None;
        }
        // SAFETY: the signatures are the ones in Windows' dismapi.h.
        let (initialize, dism) = unsafe {
            (
                function::<Initialize>(lib, c"DismInitialize")?,
                Dism {
                    get_image_info: function(lib, c"DismGetImageInfo")?,
                    open_session: function(lib, c"DismOpenSession")?,
                    get_feature_info: function(lib, c"DismGetFeatureInfo")?,
                    delete: function(lib, c"DismDelete")?,
                    close_session: function(lib, c"DismCloseSession")?,
                },
            )
        };
        // It isn't S_OK when an earlier call in this process already did it; if it really can't start, every other call
        // says so.
        // SAFETY: no log and no scratch folder of our own.
        unsafe { initialize(0, std::ptr::null(), std::ptr::null()) };
        Some(dism)
    }
}

pub fn images(file: &str) -> Result<Vec<Image>, String> {
    let dism = Dism::load().ok_or("Windows' DISM isn't available.")?;
    let mut info: *mut DismImageInfo = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: a NUL-terminated path, and a pointer and a number of ours to fill.
    let hr = unsafe { (dism.get_image_info)(wide(file).as_ptr(), &mut info, &mut count) };
    if hr != 0 || info.is_null() {
        return Err(format!("DISM couldn't read {file} (0x{:08X}).", hr as u32));
    }
    // SAFETY: as many structures as it counted, one after another (packed, so any address is aligned), alive until they
    // are deleted below.
    let list = unsafe { std::slice::from_raw_parts(info, count as usize) };
    // SAFETY: structures DISM filled, still alive.
    let out = list.iter().map(|i| unsafe { image(i) }).collect();
    // SAFETY: what DISM gave, deleted once; `out` is a copy.
    unsafe { (dism.delete)(info.cast()) };
    Ok(out)
}

/// # Safety
/// `i` was filled by DISM and what it points at is alive: NUL-terminated texts (or null), as many languages as it
/// counts and, for a WIM's image, its dates (or null).
unsafe fn image(i: &DismImageInfo) -> Image {
    // SAFETY: the caller's texts.
    let text = |p: *const u16| unsafe { text_of(p) };
    let languages = (0..i.language_count as usize)
        // SAFETY: inside the list of languages, each a pointer to its text.
        .map(|k| text(unsafe { i.language.add(k).read_unaligned() }))
        .collect();
    // SAFETY: null, or the dates.
    let (created, modified) = unsafe { i.customized.as_ref() }.map_or_else(Default::default, |c| (when(&{ c.created }), when(&{ c.modified })));
    Image {
        index: i.index,
        name: text(i.name),
        edition_id: text(i.edition_id),
        size: i.size,
        architecture: i.architecture,
        version: format!("{}.{}.{}.{}", { i.major }, { i.minor }, { i.build }, { i.sp_build }),
        created,
        modified,
        languages,
        default_language: i.default_language,
    }
}

/// The state of a feature of this PC's Windows, one of DISM's DismPackageFeatureState, or None when it can't be read.
pub fn feature_state(name: &str) -> Option<i32> {
    const ONLINE: &str = "DISM_{53BFAE52-B167-4E2F-A258-0A37B57FF845}";
    let dism = Dism::load()?;
    let mut session = 0u32;
    // SAFETY: a NUL-terminated name, no other folders and a number of ours to fill.
    if unsafe { (dism.open_session)(wide(ONLINE).as_ptr(), std::ptr::null(), std::ptr::null(), &mut session) } != 0 {
        return None;
    }
    let mut info: *mut DismFeatureInfo = std::ptr::null_mut();
    // SAFETY: the session just opened, a NUL-terminated name, no package and a pointer of ours to fill.
    let hr = unsafe { (dism.get_feature_info)(session, wide(name).as_ptr(), std::ptr::null(), 0, &mut info) };
    let state = if hr == 0 && !info.is_null() {
        // SAFETY: the structure DISM filled (packed, so any address is aligned), read before it is deleted, once.
        unsafe {
            let state = (*info).state;
            (dism.delete)(info.cast());
            Some(state)
        }
    } else {
        None
    };
    // SAFETY: the session opened above, closed once.
    unsafe { (dism.close_session)(session) };
    state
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

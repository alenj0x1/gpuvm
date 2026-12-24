// The viewer parses what an untrusted VM sends. Each machine's viewer runs in an AppContainer of its own: Low
// integrity, no file of the user's beyond its own AppContainer folder (another machine's viewer folder included),
// private-network client rights only (the service's filters narrow each one to its own machine), in a job with
// mitigations and a minimal environment. The app and the service both start it here (the service includes this file),
// so a machine's streams and its pairing share its sandbox.

use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, WAIT_TIMEOUT};
use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSidToSidW};
use windows_sys::Win32::Security::Isolation::{CreateAppContainerProfile, DeleteAppContainerProfile, DeriveAppContainerSidFromAppContainerName, GetAppContainerFolderPath};
use windows_sys::Win32::Security::{
    CreateRestrictedToken, FreeSid, GetLengthSid, SetTokenInformation, TokenIntegrityLevel, DISABLE_MAX_PRIVILEGE,
    SECURITY_CAPABILITIES, SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessAsUserW, DeleteProcThreadAttributeList, GetCurrentProcess, InitializeProcThreadAttributeList,
    OpenProcessToken, ResumeThread, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    STARTUPINFOEXW, STARTUPINFOW,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const ADMINISTRATORS: &str = "S-1-5-32-544";
const SE_GROUP_INTEGRITY: u32 = 0x20;
const SE_GROUP_ENABLED: u32 = 0x4;
const LOW: &str = "S-1-16-4096";
const ALREADY_EXISTS: i32 = 0x8007_00B7_u32 as i32;

/// The AppContainer every viewer shared before each machine got its own; what was made for it goes once.
pub const LEGACY_PACKAGE: &str = "GpuVM.Viewer";
/// A machine's sandbox is this prefix and a hash of the machine's id: the app and the service derive the same SID
/// from it, it stays when the machine is renamed, and it carries nothing of the machine's name.
const SANDBOX_PREFIX: &str = "GpuVM.Viewer.";
// A GpuVM adapter has no network profile, so the guest counts as internet: internetClient is needed. GpuVM's WFP
// filters keep the viewer to its machine's Sunshine ports.
const CAPABILITIES: &[&str] = &["S-1-15-3-1", "S-1-15-3-3"];

// Not dynamic code or Microsoft-only binaries (Qt's QML engine and bundled DLLs need them), nor win32k lockdown (it draws a window).
const VIEWER_MITIGATIONS: u64 = (1 << 8)  // FORCE_RELOCATE_IMAGES_ALWAYS_ON
    | (1 << 12) // HEAP_TERMINATE_ALWAYS_ON
    | (1 << 16) // BOTTOM_UP_ASLR_ALWAYS_ON
    | (1 << 20) // HIGH_ENTROPY_ASLR_ALWAYS_ON
    | (1 << 24) // STRICT_HANDLE_CHECKS_ALWAYS_ON
    | (1 << 32) // EXTENSION_POINT_DISABLE_ALWAYS_ON
    | (1 << 52) // IMAGE_LOAD_NO_REMOTE_ALWAYS_ON
    | (1 << 56); // IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON

// Windows' own variables the viewer gets; nothing else of the person's environment (no QT_*, no PATH of theirs).
// CreateProcess points LOCALAPPDATA (and TEMP) of an AppContainer at its own folder, and fails without them.
const PASSED_ENV: &[&str] = &["SystemRoot", "windir", "SystemDrive", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "OS", "USERPROFILE", "LOCALAPPDATA", "APPDATA"];

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// # Safety
/// `p` points at UTF-16 text that ends in a NUL and doesn't change during the call.
pub unsafe fn from_wide(p: *const u16) -> String {
    // SAFETY: reads up to the NUL the caller promises.
    let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
    // SAFETY: the same text, up to its NUL.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

/// # Safety
/// `sid` is null or points at a whole SID, alive during the call.
unsafe fn sid_text(sid: *mut core::ffi::c_void) -> Option<String> {
    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: the caller's SID (a null is refused by Windows); the text it allocates is freed below.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return None;
    }
    // SAFETY: the NUL-terminated text just made.
    let s = unsafe { from_wide(text) };
    // SAFETY: the same text, freed once; `s` is a copy.
    unsafe { LocalFree(text.cast()) };
    Some(s)
}

/// A SID from FreeSid's allocator (AppContainer APIs) or LocalFree's (string conversion).
struct Sid {
    ptr: *mut core::ffi::c_void,
    local: bool,
}

impl Sid {
    fn from_string(text: &str) -> Option<Sid> {
        let mut ptr = std::ptr::null_mut();
        // SAFETY: valid NUL-terminated text; the SID is freed on drop.
        (unsafe { ConvertStringSidToSidW(wide(text).as_ptr(), &mut ptr) } != 0).then_some(Sid { ptr, local: true })
    }
    fn text(&self) -> Option<String> {
        // SAFETY: the SID this value owns.
        unsafe { sid_text(self.ptr) }
    }
}

impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: owned SID (or a null, which both take), freed once with its allocator's function.
        unsafe { if self.local { LocalFree(self.ptr.cast()) } else { FreeSid(self.ptr) } };
    }
}

/// The sandbox of the machine whose id (its compute system id, kept across renames) is `machine_id`.
#[allow(dead_code)]
pub fn sandbox_name(machine_id: &str) -> Option<String> {
    use windows_sys::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
    let id = machine_id.trim().to_ascii_lowercase();
    if id.is_empty() {
        return None;
    }
    let mut digest = [0u8; 32];
    // SAFETY: Windows' SHA-256 pseudo-handle, the input and a 32-byte output buffer.
    if unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, std::ptr::null(), 0, id.as_ptr(), id.len() as u32, digest.as_mut_ptr(), 32) } != 0 {
        return None;
    }
    Some(format!("{SANDBOX_PREFIX}{}", digest[..16].iter().map(|b| format!("{b:02x}")).collect::<String>()))
}

/// A machine sandbox's name, exactly as `sandbox_name` makes it (any case: Windows keeps the profile in lower case).
pub fn is_sandbox(name: &str) -> bool {
    name.len() == SANDBOX_PREFIX.len() + 32
        && name.is_char_boundary(SANDBOX_PREFIX.len())
        && name[..SANDBOX_PREFIX.len()].eq_ignore_ascii_case(SANDBOX_PREFIX)
        && name[SANDBOX_PREFIX.len()..].bytes().all(|b| b.is_ascii_hexdigit())
}

fn checked(sandbox: &str) -> Result<&str, String> {
    if is_sandbox(sandbox) { Ok(sandbox) } else { Err("Invalid viewer sandbox.".into()) }
}

/// Makes a sandbox's profile and folder: true when made now, false when it already existed. Only the app calls this:
/// the elevated service never creates anything in the user's profile, which an unelevated process could redirect.
#[allow(dead_code)]
pub fn prepare(sandbox: &str) -> Result<bool, String> {
    static MAKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    let name = wide(checked(sandbox)?);
    let mut hr = 0;
    for attempt in 0..10 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let mut ptr = std::ptr::null_mut();
        // SAFETY: valid NUL-terminated strings; the SID is freed on drop.
        hr = unsafe { CreateAppContainerProfile(name.as_ptr(), wide("GpuVM viewer").as_ptr(), wide("GpuVM's streaming viewer").as_ptr(), std::ptr::null(), 0, &mut ptr) };
        if hr == 0 {
            drop(Sid { ptr, local: false });
            return Ok(true);
        }
        if hr == ALREADY_EXISTS {
            return Ok(false);
        }
    }
    Err(format!("Couldn't prepare the viewer's sandbox (0x{:08x}).", hr as u32))
}

/// Removes a sandbox's profile and its folder (a deleted machine's). Only the app calls this, for the reason above.
#[allow(dead_code)]
pub fn delete_sandbox(sandbox: &str) -> Result<(), String> {
    delete_profile(checked(sandbox)?)
}

/// Removes the AppContainer every viewer shared before; nothing runs in it once this version starts its viewers.
#[allow(dead_code)]
pub fn remove_legacy_sandbox() -> Result<(), String> {
    delete_profile(LEGACY_PACKAGE)
}

#[allow(dead_code)]
fn delete_profile(name: &str) -> Result<(), String> {
    // SAFETY: valid NUL-terminated name.
    let hr = unsafe { DeleteAppContainerProfile(wide(name).as_ptr()) };
    // A profile that doesn't exist is already gone.
    if hr == 0 || hr == 0x8007_0002_u32 as i32 || hr == 0x8007_0490_u32 as i32 {
        Ok(())
    } else {
        Err(format!("Couldn't remove the viewer's sandbox (0x{:08x}).", hr as u32))
    }
}

/// The machine sandboxes this user has, by name, from the AppContainer profiles Windows keeps for them.
#[allow(dead_code)]
pub fn sandboxes_on_pc() -> Vec<String> {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ};
    const MAPPINGS: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppContainer\Mappings";
    let mut out = Vec::new();
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: a NUL-terminated name, and a pointer of ours for the key.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(MAPPINGS).as_ptr(), 0, KEY_READ, &mut key) } != 0 {
        return out;
    }
    for index in 0.. {
        let mut sid = [0u16; 256];
        let mut len = sid.len() as u32;
        // SAFETY: the open key and a buffer of `len` characters, which gets the name with its NUL; the rest isn't asked for.
        if unsafe { RegEnumKeyExW(key, index, sid.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) } != 0 {
            break;
        }
        let mut moniker = [0u16; 256];
        let mut size = (moniker.len() * 2) as u32;
        // SAFETY: the open key, NUL-terminated names and a buffer of `size` bytes.
        if unsafe { RegGetValueW(key, sid.as_ptr(), wide("Moniker").as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), moniker.as_mut_ptr().cast(), &mut size) } == 0 {
            // SAFETY: a text read with RegGetValueW always ends in a NUL.
            let name = unsafe { from_wide(moniker.as_ptr()) };
            if is_sandbox(&name) {
                out.push(name);
            }
        }
    }
    // SAFETY: the key opened above, closed once.
    unsafe { RegCloseKey(key) };
    out
}

// Derived from the name alone: the same SID in the app and the service, whether or not the profile exists yet.
fn package(name: &str) -> Result<Sid, String> {
    let mut ptr = std::ptr::null_mut();
    // SAFETY: valid NUL-terminated name; the SID is freed on drop.
    let hr = unsafe { DeriveAppContainerSidFromAppContainerName(wide(name).as_ptr(), &mut ptr) };
    if hr != 0 {
        return Err(format!("Couldn't find the viewer's sandbox (0x{:08x}).", hr as u32));
    }
    Ok(Sid { ptr, local: false })
}

/// A sandbox's AppContainer SID as text (S-1-15-2-...), for ACLs and filters that let it in.
pub fn package_sid(sandbox: &str) -> Result<String, String> {
    package(checked(sandbox)?)?.text().ok_or_else(|| "Couldn't read the viewer's sandbox.".to_string())
}

/// The SID of the AppContainer earlier versions shared, so what was made for it can go.
#[allow(dead_code)]
pub fn legacy_package_sid() -> Option<String> {
    package(LEGACY_PACKAGE).ok()?.text()
}

/// The viewer's folder inside its sandbox's own folder, the only place it can write: settings and saved hosts (never
/// its pairing identity, which GpuVM hands it at start), logs, captures and temporary files. None while the sandbox's
/// profile doesn't exist. Nothing is created here: the viewer makes its folders itself, inside its sandbox.
pub fn viewer_data(sandbox: &str) -> Option<PathBuf> {
    container_folder(&package_sid(sandbox).ok()?).map(|f| f.join("Viewer"))
}

/// The shared AppContainer's viewer folder, while its profile still exists.
#[allow(dead_code)]
pub fn legacy_viewer_data() -> Option<PathBuf> {
    container_folder(&legacy_package_sid()?).map(|f| f.join("Viewer"))
}

fn container_folder(sid: &str) -> Option<PathBuf> {
    let mut path: *mut u16 = std::ptr::null_mut();
    // SAFETY: valid NUL-terminated SID text; the path is freed with CoTaskMemFree.
    if unsafe { GetAppContainerFolderPath(wide(sid).as_ptr(), &mut path) } != 0 || path.is_null() {
        return None;
    }
    // SAFETY: the NUL-terminated text just made.
    let folder = PathBuf::from(unsafe { from_wide(path) });
    // SAFETY: allocated by GetAppContainerFolderPath.
    unsafe { windows_sys::Win32::System::Com::CoTaskMemFree(path.cast()) };
    Some(folder)
}

/// Earlier viewers kept their pairing identity in plain text where any Low process could read it (LocalLow, and before
/// that HKCU\Software\GpuVM\Viewer). Machines pair again with an identity of their own; the old copies go.
pub fn remove_legacy_identity() {
    use windows_sys::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let folder = Path::new(&profile).join("AppData").join("LocalLow").join("GpuVM").join("Viewer").join("GpuVM");
        // A Low process can replace those folders with links: only the real folder is touched.
        let real = std::fs::canonicalize(&folder).ok();
        let expected = std::fs::canonicalize(Path::new(&profile).join("AppData").join("LocalLow")).ok().map(|l| l.join("GpuVM").join("Viewer").join("GpuVM"));
        if real.is_some() && real == expected {
            for file in ["Viewer.ini", "Viewer.ini.hosts-lock"] {
                let _ = std::fs::remove_file(folder.join(file));
            }
        }
    }
    // SAFETY: deletes a key of this user's own hive; a missing key is fine.
    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(r"Software\GpuVM\Viewer").as_ptr()) };
}

fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

struct Handle(HANDLE);
// SAFETY: a kernel handle belongs to the process, not to the thread that opened it, and only its owner closes it.
unsafe impl Send for Handle {}
// SAFETY: the same; sharing it shares only its value.
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: owned handle, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

// The process handle names this process for good (a pid can be reused once it exits).
pub struct LowChild {
    pub pid: u32,
    #[allow(dead_code)]
    tid: u32,
    process: Handle,
    _job: Handle,
}

impl LowChild {
    pub fn running(&self) -> bool {
        // SAFETY: owned process handle.
        unsafe { WaitForSingleObject(self.process.0, 0) == WAIT_TIMEOUT }
    }
    pub fn kill(&self) {
        // SAFETY: owned process handle (PROCESS_ALL_ACCESS from CreateProcess).
        unsafe { TerminateProcess(self.process.0, 1) };
    }
    pub fn handle(&self) -> HANDLE {
        self.process.0
    }
    pub fn exit_code(&self) -> Option<u32> {
        use windows_sys::Win32::System::Threading::GetExitCodeProcess;
        if self.running() {
            return None;
        }
        let mut code = 0u32;
        // SAFETY: owned process handle; the code is written to a local.
        (unsafe { GetExitCodeProcess(self.process.0, &mut code) } != 0).then_some(code)
    }
}

fn viewer_job() -> Option<Handle> {
    // SAFETY: no name nor attributes; the job is owned by Handle from here on.
    let job = Handle(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) });
    if job.0.is_null() {
        return None;
    }
    // SAFETY: a structure of numbers, for which zeros are valid.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    // SAFETY: the structure this kind of information asks for, with its size.
    if unsafe { SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const limits).cast(), std::mem::size_of_val(&limits) as u32) } == 0 {
        return None;
    }
    // Not USER handles or global atoms: the picture's window is owned by the app's (GWLP_HWNDPARENT) and the drag
    // notice uses OLE drop targets (window properties). The clipboard goes to machines through GpuVM, not the viewer.
    let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
        UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP | JOB_OBJECT_UILIMIT_EXITWINDOWS | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
            | JOB_OBJECT_UILIMIT_WRITECLIPBOARD | JOB_OBJECT_UILIMIT_READCLIPBOARD,
    };
    // SAFETY: the same, for this other kind.
    if unsafe { SetInformationJobObject(job.0, JobObjectBasicUIRestrictions, (&raw const ui).cast(), std::mem::size_of_val(&ui) as u32) } == 0 {
        return None;
    }
    Some(job)
}

// What CreateProcess reads through the attribute list: kept alive (and in place) until the process exists.
struct Attributes<'a> {
    buffer: Vec<usize>,
    _package: std::marker::PhantomData<&'a Sid>,
    _policy: Box<u64>,
    _capabilities: Box<SECURITY_CAPABILITIES>,
    _capability_list: Vec<SID_AND_ATTRIBUTES>,
    _capability_sids: Vec<Sid>,
    _handles: Box<[HANDLE]>,
}

impl Attributes<'_> {
    fn new<'a>(package: &'a Sid, inherit: &[HANDLE]) -> Option<Attributes<'a>> {
        let count = if inherit.is_empty() { 2 } else { 3 };
        let mut size = 0usize;
        // SAFETY: without a list it only says the size it needs.
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), count, 0, &mut size) };
        let mut buffer = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        let list = buffer.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        // SAFETY: the buffer holds at least `size` bytes, aligned as a pointer.
        if unsafe { InitializeProcThreadAttributeList(list, count, 0, &mut size) } == 0 {
            return None;
        }
        let capability_sids: Vec<Sid> = CAPABILITIES.iter().filter_map(|c| Sid::from_string(c)).collect();
        let mut capability_list: Vec<SID_AND_ATTRIBUTES> = capability_sids.iter().map(|s| SID_AND_ATTRIBUTES { Sid: s.ptr, Attributes: SE_GROUP_ENABLED }).collect();
        let capabilities = Box::new(SECURITY_CAPABILITIES {
            AppContainerSid: package.ptr,
            Capabilities: capability_list.as_mut_ptr(),
            CapabilityCount: capability_list.len() as u32,
            Reserved: 0,
        });
        let policy = Box::new(VIEWER_MITIGATIONS);
        let handles: Box<[HANDLE]> = inherit.to_vec().into_boxed_slice();
        let mut attributes = Attributes { buffer, _package: std::marker::PhantomData, _policy: policy, _capabilities: capabilities, _capability_list: capability_list, _capability_sids: capability_sids, _handles: handles };
        let list = attributes.list();
        let put = |attribute: u32, value: *const core::ffi::c_void, size: usize| {
            // SAFETY: a list made above with room for `count` attributes; the values are the ones `attributes` keeps in
            // place, on the heap, for as long as the list.
            unsafe { UpdateProcThreadAttribute(list, 0, attribute as usize, value, size, std::ptr::null_mut(), std::ptr::null()) != 0 }
        };
        let mut ok = attributes._capability_sids.len() == CAPABILITIES.len();
        ok &= put(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, (&raw const *attributes._capabilities).cast(), std::mem::size_of::<SECURITY_CAPABILITIES>());
        ok &= put(PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, (&raw const *attributes._policy).cast(), std::mem::size_of::<u64>());
        if !attributes._handles.is_empty() {
            ok &= put(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, attributes._handles.as_ptr().cast(), std::mem::size_of_val(&*attributes._handles));
        }
        ok.then_some(attributes)
    }
    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST
    }
}

impl Drop for Attributes<'_> {
    fn drop(&mut self) {
        // SAFETY: initialized in new() (a value is only built after that succeeded).
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

fn own_token(access: u32) -> Option<Handle> {
    let mut own: HANDLE = std::ptr::null_mut();
    // SAFETY: this process, whose handle isn't closed, and a pointer of ours for the token.
    (unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut own) } != 0).then_some(Handle(own))
}

/// The SID of the user this process runs as.
pub fn current_user() -> Option<String> {
    token_user(own_token(TOKEN_QUERY)?.0)
}

fn token_user(token: HANDLE) -> Option<String> {
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_USER};
    let mut buf = vec![0usize; 64];
    let mut len = 0u32;
    // SAFETY: a buffer of the given size.
    if unsafe { GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), std::mem::size_of_val(&*buf) as u32, &mut len) } == 0 {
        return None;
    }
    // SAFETY: TokenUser answers a TOKEN_USER, for which the buffer is aligned, and its SID is in the same buffer.
    unsafe { sid_text((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid) }
}

/// A security descriptor made from SDDL, freed on drop.
struct Descriptor(*mut core::ffi::c_void);

impl Descriptor {
    fn new(sddl: &str) -> Option<Descriptor> {
        use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
        let mut sd = std::ptr::null_mut();
        // SAFETY: valid NUL-terminated SDDL; the descriptor is freed on drop.
        (unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(sddl).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } != 0).then_some(Descriptor(sd))
    }
    fn attributes(&self) -> windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
        windows_sys::Win32::Security::SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: self.0, bInheritHandle: 0 }
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe { LocalFree(self.0) };
    }
}

// Without these the process and its first thread get the lowbox token's default DACL, which lets any Low process of
// the user (another viewer too) read its memory, where the pairing identity and the app's token are. The user and the
// sandbox may only wait on it and ask its basic facts (the user may also end it, as Task Manager does). The label
// can't be raised (Windows gives a process its token's level). GpuVM keeps the full handles CreateProcess returns,
// and windows are reached through the window manager, not these objects.
fn process_sddl(user: &str, package: &str) -> String {
    format!("D:P(A;;GA;;;SY)(A;;0x101001;;;{user})(A;;0x101000;;;{package})")
}

fn thread_sddl(user: &str, package: &str) -> String {
    format!("D:P(A;;GA;;;SY)(A;;0x100800;;;{user})(A;;0x100800;;;{package})")
}

fn environment(extra: &[(&str, &str)], temp: &str, data: &str) -> Vec<u16> {
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut vars: Vec<(String, String)> = PASSED_ENV.iter().filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v))).collect();
    vars.push(("PATH".into(), format!(r"{system_root}\System32;{system_root}")));
    vars.push(("TEMP".into(), temp.into()));
    vars.push(("TMP".into(), temp.into()));
    vars.push(("GPUVM_VIEWER_DATA".into(), data.into()));
    for (k, v) in extra {
        vars.retain(|(name, _)| !name.eq_ignore_ascii_case(k));
        vars.push((k.to_string(), v.to_string()));
    }
    vars.sort_by_key(|(k, _)| k.to_uppercase());
    let mut block: Vec<u16> = Vec::new();
    for (k, v) in vars {
        block.extend(format!("{k}={v}").encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

// The length Windows asks for with a label counts its SID too, so there is as much memory as is said.
#[repr(C)]
struct LabelWithRoom {
    label: TOKEN_MANDATORY_LABEL,
    _sid: [u8; SECURITY_MAX_SID_SIZE as usize],
}

static SPAWNING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Starts the viewer in a machine's sandbox. `inherit` are the only handles it gets (made for it, not inheritable,
/// such as the pipe its pairing identity comes or goes through); their values are passed on its command line by the caller.
pub fn spawn_low(sandbox: &str, exe: &Path, args: &[String], env: &[(&str, &str)], inherit: &[HANDLE]) -> Result<LowChild, String> {
    let fail = || "Couldn't open the viewer with reduced rights.".to_string();
    let package = package(checked(sandbox)?)?;
    let data = viewer_data(sandbox).ok_or("The viewer's sandbox for this machine isn't ready: open the machine from GpuVM's window.")?;
    let temp = data.join("Temp");
    let own = own_token(TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT | TOKEN_ASSIGN_PRIMARY).ok_or_else(fail)?;
    let low = low_token(&own).ok_or_else(fail)?;

    let block = environment(env, &temp.to_string_lossy(), &data.to_string_lossy());
    let exe_text = exe.to_string_lossy().into_owned();
    let line = std::iter::once(quote(&exe_text)).chain(args.iter().map(|a| quote(a))).collect::<Vec<_>>().join(" ");
    let mut line = wide(&line);
    let dir = exe.parent().map(|d| wide(&d.to_string_lossy())).unwrap_or_else(|| wide("."));
    let mut attributes = Attributes::new(&package, inherit).ok_or_else(fail)?;
    // SAFETY: a structure of numbers, handles and pointers, for which zeros are valid.
    let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    si.lpAttributeList = attributes.list();
    let job = viewer_job().ok_or_else(fail)?;
    let user = token_user(own.0).ok_or_else(fail)?;
    let package_text = package.text().ok_or_else(fail)?;
    let process_sd = Descriptor::new(&process_sddl(&user, &package_text)).ok_or_else(fail)?;
    let thread_sd = Descriptor::new(&thread_sddl(&user, &package_text)).ok_or_else(fail)?;
    let (process_sa, thread_sa) = (process_sd.attributes(), thread_sd.attributes());
    let mut pi = PROCESS_INFORMATION { hProcess: std::ptr::null_mut(), hThread: std::ptr::null_mut(), dwProcessId: 0, dwThreadId: 0 };
    // The handles are inheritable only for the length of this call (the handle list keeps any other out of it):
    // a program another thread starts meanwhile could take a copy, but never at any other moment.
    let _one = SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: only a flag of handles the caller holds during this call; a closed one is refused.
    let mark = |h: HANDLE, flags: u32| unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, flags) } != 0;
    let unmark = || inherit.iter().for_each(|&h| { mark(h, 0); });
    if !inherit.iter().all(|&h| mark(h, HANDLE_FLAG_INHERIT)) {
        unmark();
        return Err(fail());
    }
    // Suspended until it is in the job: it never runs a single instruction outside it.
    // SAFETY: an open token, NUL-terminated texts (the command line in memory Windows may write), an environment block in
    // UTF-16 and extended startup information, as the flags say; what they, the attribute list and the descriptors
    // point at is alive through the call.
    let created = unsafe {
        CreateProcessAsUserW(low.0, wide(&exe_text).as_ptr(), line.as_mut_ptr(), &process_sa, &thread_sa, (!inherit.is_empty()) as _,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT, block.as_ptr().cast(), dir.as_ptr(),
            (&raw const si).cast::<STARTUPINFOW>(), &mut pi)
    };
    let error = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    unmark();
    drop(_one);
    if created == 0 {
        return Err(format!("{} (error {error})", fail()));
    }
    drop(attributes);
    let thread = Handle(pi.hThread);
    let child = LowChild { pid: pi.dwProcessId, tid: pi.dwThreadId, process: Handle(pi.hProcess), _job: job };
    // SAFETY: the job and the process are open, and the process hasn't run yet.
    let held = unsafe { AssignProcessToJobObject(child._job.0, child.process.0) } != 0;
    // SAFETY: its first thread, still open.
    if !held || unsafe { ResumeThread(thread.0) } == u32::MAX {
        child.kill();
        return Err(fail());
    }
    Ok(child)
}

// This process's token without its privileges, with Administrators only to deny, and at Low integrity.
fn low_token(own: &Handle) -> Option<Handle> {
    let admins = Sid::from_string(ADMINISTRATORS)?;
    let deny = SID_AND_ATTRIBUTES { Sid: admins.ptr, Attributes: 0 };
    let mut low: HANDLE = std::ptr::null_mut();
    // SAFETY: an open token, one group to deny, whose SID is alive, and a pointer of ours for the new token.
    if unsafe { CreateRestrictedToken(own.0, DISABLE_MAX_PRIVILEGE, 1, &deny, 0, std::ptr::null(), 0, std::ptr::null(), &mut low) } == 0 {
        return None;
    }
    let low = Handle(low);
    let level = Sid::from_string(LOW)?;
    let label = LabelWithRoom {
        label: TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: level.ptr, Attributes: SE_GROUP_INTEGRITY } },
        _sid: [0; SECURITY_MAX_SID_SIZE as usize],
    };
    // SAFETY: the SID made above.
    let size = std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32 + unsafe { GetLengthSid(level.ptr) };
    // SAFETY: the structure this kind of information asks for, in at least `size` bytes of memory; its SID is alive.
    (unsafe { SetTokenInformation(low.0, TokenIntegrityLevel, (&raw const label).cast(), size) } != 0).then_some(low)
}

/// A one-way anonymous pipe for the viewer: `child` is the end it gets (spawn_low makes it inheritable only while it
/// starts the viewer), `ours` stays here.
pub struct ChildPipe {
    pub child: HANDLE,
    pub ours: HANDLE,
}

impl ChildPipe {
    /// `to_child`: the viewer reads (its end is the read end); otherwise it writes.
    pub fn new(to_child: bool) -> Result<ChildPipe, String> {
        use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
        use windows_sys::Win32::System::Pipes::CreatePipe;
        let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: 0 };
        let (mut read, mut write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: out handles are owned by the returned value.
        if unsafe { CreatePipe(&mut read, &mut write, &sa, 64 * 1024) } == 0 {
            return Err("Couldn't prepare the viewer's identity.".into());
        }
        let (child, ours) = if to_child { (read, write) } else { (write, read) };
        Ok(ChildPipe { child, ours })
    }

    /// The child's end as the viewer reads it on its command line.
    pub fn child_value(&self) -> String {
        (self.child as usize).to_string()
    }

    /// Closes the child's end here once the viewer holds its copy.
    pub fn close_child(&mut self) {
        if !self.child.is_null() {
            // SAFETY: owned handle, closed once.
            unsafe { CloseHandle(self.child) };
            self.child = std::ptr::null_mut();
        }
    }

    pub fn write_all(&mut self, data: &[u8]) -> bool {
        use windows_sys::Win32::Storage::FileSystem::WriteFile;
        let mut done = 0usize;
        while done < data.len() {
            let mut n = 0u32;
            // SAFETY: our end of the pipe and a valid buffer.
            if unsafe { WriteFile(self.ours, data[done..].as_ptr(), (data.len() - done) as u32, &mut n, std::ptr::null_mut()) } == 0 || n == 0 {
                return false;
            }
            done += n as usize;
        }
        true
    }

    /// Closes our end (a reader on the other side then sees the end of the data).
    pub fn close_ours(&mut self) {
        if !self.ours.is_null() {
            // SAFETY: owned handle, closed once.
            unsafe { CloseHandle(self.ours) };
            self.ours = std::ptr::null_mut();
        }
    }

    /// Reads what the viewer wrote, up to `limit` bytes, once it has exited: what is in the pipe then is all it wrote.
    /// Never waits for the end of the pipe, which another holder of the viewer's end would keep open. The service
    /// reads the identity a pairing hands back this way.
    #[allow(dead_code)]
    pub fn read_written(&mut self, writer: &LowChild, limit: usize) -> Option<Vec<u8>> {
        use windows_sys::Win32::Storage::FileSystem::ReadFile;
        use windows_sys::Win32::System::Pipes::PeekNamedPipe;
        if writer.running() {
            return None;
        }
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let mut available = 0u32;
            // SAFETY: our end of the pipe; only the count of waiting bytes is asked.
            if unsafe { PeekNamedPipe(self.ours, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut available, std::ptr::null_mut()) } == 0 || available == 0 {
                return Some(out);
            }
            let mut n = 0u32;
            // SAFETY: our end of the pipe and a valid buffer; at most what is waiting, so it never blocks.
            if unsafe { ReadFile(self.ours, buf.as_mut_ptr(), available.min(buf.len() as u32), &mut n, std::ptr::null_mut()) } == 0 || n == 0 {
                return Some(out);
            }
            out.extend_from_slice(&buf[..n as usize]);
            if out.len() > limit {
                return None;
            }
        }
    }
}

impl Drop for ChildPipe {
    fn drop(&mut self) {
        self.close_child();
        self.close_ours();
    }
}

#[cfg(test)]
mod tests {
    use super::quote;

    fn system32(exe: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32").join(exe)
    }

    // The sandboxes these tests make are named and live on the PC: one test at a time uses them, across test
    // processes and concurrent runs.
    struct OneAtATime(windows_sys::Win32::Foundation::HANDLE);

    impl Drop for OneAtATime {
        fn drop(&mut self) {
            // SAFETY: releases and closes the mutex this guard owns.
            unsafe {
                windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }

    fn one_at_a_time() -> OneAtATime {
        use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        // SAFETY: a named mutex of this session, waited on with a bound; the guard releases it.
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, super::wide(r"Local\GpuVMLowboxTests").as_ptr());
            assert!(!h.is_null());
            let r = WaitForSingleObject(h, 120_000);
            assert!(r == WAIT_OBJECT_0 || r == WAIT_ABANDONED, "another test kept the sandboxes for 2 minutes");
            OneAtATime(h)
        }
    }

    fn test_sandbox() -> String {
        super::sandbox_name("gpuvm-lowbox-test").unwrap()
    }

    // From an elevated process a console program ends at once in this sandbox (0xC0000142: its token has Administrators
    // denied; the viewer is a windowed program and runs), but its process object keeps the token, mitigations and job
    // these tests read. Without Windows' error box, which stays on the person's screen after the test: a child takes this
    // process's error mode.
    fn idle_child_in(sandbox: &str, tag: &str) -> super::LowChild {
        extern "system" {
            fn SetErrorMode(mode: u32) -> u32;
        }
        // SAFETY: only sets this test process's error mode (SEM_FAILCRITICALERRORS).
        unsafe { SetErrorMode(1) };
        super::prepare(sandbox).unwrap();
        super::spawn_low(sandbox, &system32("waitfor.exe"), &["/t".into(), "5".into(), tag.into()], &[], &[]).expect("spawn")
    }

    fn idle_child(tag: &str) -> super::LowChild {
        idle_child_in(&test_sandbox(), tag)
    }

    #[test]
    fn each_machine_has_a_sandbox_of_its_own_named_without_its_name() {
        let a = super::sandbox_name("gpuvm-0a1b2c3d4e5f6789").unwrap();
        assert_eq!(a, super::sandbox_name("GPUVM-0A1B2C3D4E5F6789").unwrap(), "the same id in any case");
        assert_ne!(a, super::sandbox_name("gpuvm-0a1b2c3d4e5f678a").unwrap());
        let legacy = super::sandbox_name("gpuvm-myname").unwrap();
        assert!(!legacy.to_lowercase().contains("myname"), "{legacy}");
        assert!(super::is_sandbox(&a) && super::is_sandbox(&a.to_lowercase()) && a.len() <= 64);
        for bad in ["GpuVM.Viewer", "GpuVM.Viewer.", "Other.Viewer.0123456789abcdef0123456789abcdef", "GpuVM.Viewer.0123456789abcdef0123456789abcdeg", "GpuVM.Viewer.0123456789abcdef0123456789abcdef0"] {
            assert!(!super::is_sandbox(bad), "{bad}");
            assert!(super::package_sid(bad).is_err() && super::spawn_low(bad, &system32("waitfor.exe"), &[], &[], &[]).is_err(), "{bad}");
        }
        assert_eq!(super::sandbox_name(" "), None);
        assert_ne!(super::package_sid(&a).unwrap(), super::package_sid(&super::sandbox_name("gpuvm-other").unwrap()).unwrap());
    }

    // What a machine's viewer may do to a file in another machine's viewer folder, decided as Windows decides it for
    // that viewer's token (the AppContainer and integrity checks included).
    #[test]
    fn a_viewer_cant_touch_another_machines_viewer_folder() {
        let _one = one_at_a_time();
        use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
        use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
        use windows_sys::Win32::Security::*;
        use windows_sys::Win32::System::Threading::OpenProcessToken;
        let (a, b) = (super::sandbox_name("gpuvm-lowbox-test-a").unwrap(), super::sandbox_name("gpuvm-lowbox-test-b").unwrap());
        let child_a = idle_child_in(&a, "GpuVMLowboxA");
        let child_b = idle_child_in(&b, "GpuVMLowboxB");
        let folder_b = super::viewer_data(&b).unwrap();
        std::fs::create_dir_all(&folder_b).unwrap();
        let file = folder_b.join("isolation-probe.txt");
        std::fs::write(&file, b"b").unwrap();
        let mapping = GENERIC_MAPPING { GenericRead: 0x0012_0089, GenericWrite: 0x0012_0116, GenericExecute: 0x0012_00a0, GenericAll: 0x001f_01ff };
        let allowed = |child: &super::LowChild, access: u32| -> bool {
            // SAFETY: reads the file's descriptor and checks it against an impersonation copy of the child's token;
            // every handle and buffer is released here.
            unsafe {
                let mut sd = std::ptr::null_mut();
                let info = OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION;
                assert_eq!(GetNamedSecurityInfoW(super::wide(&file.to_string_lossy()).as_ptr(), SE_FILE_OBJECT, info, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), &mut sd), 0);
                let (mut primary, mut token) = (std::ptr::null_mut(), std::ptr::null_mut());
                assert!(OpenProcessToken(child.handle(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut primary) != 0);
                assert!(DuplicateToken(primary, SecurityIdentification, &mut token) != 0);
                let mut privileges = [0u8; 256];
                let mut size = privileges.len() as u32;
                let (mut granted, mut ok) = (0u32, 0i32);
                assert!(AccessCheck(sd, token, access, &mapping, privileges.as_mut_ptr().cast(), &mut size, &mut granted, &mut ok) != 0);
                CloseHandle(token);
                CloseHandle(primary);
                LocalFree(sd);
                ok != 0
            }
        };
        const READ: u32 = 0x0012_0089;
        const WRITE: u32 = 0x0012_0116;
        const DELETE: u32 = 0x0001_0000;
        assert!(allowed(&child_b, READ) && allowed(&child_b, WRITE), "the machine's own viewer can't use its folder");
        assert!(!allowed(&child_a, READ), "another machine's viewer can read it");
        assert!(!allowed(&child_a, WRITE) && !allowed(&child_a, DELETE), "another machine's viewer can change it");
        let _ = std::fs::remove_file(&file);
        drop((child_a, child_b));
        for s in [&a, &b] {
            super::delete_sandbox(s).unwrap();
        }
        assert!(super::viewer_data(&b).is_none() && !folder_b.exists(), "the sandbox's folder outlived its profile");
        assert!(!super::sandboxes_on_pc().iter().any(|s| s.eq_ignore_ascii_case(&a)));
    }

    #[test]
    fn the_sandboxes_on_the_pc_are_found_by_name() {
        let _one = one_at_a_time();
        let s = super::sandbox_name("gpuvm-lowbox-test-list").unwrap();
        super::prepare(&s).unwrap();
        assert!(super::sandboxes_on_pc().iter().any(|x| x.eq_ignore_ascii_case(&s)));
        assert!(!super::prepare(&s).unwrap(), "made twice");
        super::delete_sandbox(&s).unwrap();
        super::delete_sandbox(&s).unwrap();
        assert!(!super::sandboxes_on_pc().iter().any(|x| x.eq_ignore_ascii_case(&s)));
    }

    // The process and its first thread carry their own DACL: the user and the sandbox only wait on them, ask their
    // basic facts and (the user) end the process; nothing reads, writes or runs code in them.
    #[test]
    fn the_viewer_process_is_closed_to_the_users_other_programs() {
        let _one = one_at_a_time();
        use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
        use windows_sys::Win32::Security::Authorization::*;
        use windows_sys::Win32::Security::*;
        use windows_sys::Win32::System::Threading::*;
        let child = idle_child("GpuVMLowboxSd");
        // SAFETY: opened before anything else, since the child may end at once; closed below.
        let thread = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION | 0x0002_0000 /* READ_CONTROL */, 0, child.tid) };
        assert!(!thread.is_null());
        let package = super::package_sid(&test_sandbox()).unwrap();
        // The DACL each has to have, as Windows writes it: it shortens the SID of the built-in administrator.
        let expected = |user_may: &str, package_may: &str| {
            // SAFETY: this process's own token, closed here, and a descriptor turned into text that is freed here.
            unsafe {
                let mut own = std::ptr::null_mut();
                assert!(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut own) != 0);
                let user = super::token_user(own).unwrap();
                CloseHandle(own);
                let sd = super::Descriptor::new(&format!("D:P(A;;0x1fffff;;;SY)(A;;{user_may};;;{user})(A;;{package_may};;;{package})")).unwrap();
                let mut text = std::ptr::null_mut();
                assert!(ConvertSecurityDescriptorToStringSecurityDescriptorW(sd.0, SDDL_REVISION_1, 0x4, &mut text, std::ptr::null_mut()) != 0);
                let dacl = super::from_wide(text);
                LocalFree(text.cast());
                dacl
            }
        };
        // The DACL as text, and whether this user's programs (this token, its privileges aside: the test may run with
        // SeDebugPrivilege) would get `access`.
        let check = |h: HANDLE, access: u32, mapping: GENERIC_MAPPING| -> (String, bool) {
            // SAFETY: reads the DACL of a handle this test holds and checks it against a copy of this process's token;
            // every buffer and handle is released here.
            unsafe {
                let mut sd = std::ptr::null_mut();
                assert_eq!(GetSecurityInfo(h, SE_KERNEL_OBJECT, 0x7, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), &mut sd), 0);
                let mut text = std::ptr::null_mut();
                assert!(ConvertSecurityDescriptorToStringSecurityDescriptorW(sd, SDDL_REVISION_1, 0x4, &mut text, std::ptr::null_mut()) != 0);
                let dacl = super::from_wide(text);
                LocalFree(text.cast());
                let (mut own, mut token) = (std::ptr::null_mut(), std::ptr::null_mut());
                assert!(OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY, &mut own) != 0);
                assert!(DuplicateToken(own, SecurityIdentification, &mut token) != 0);
                let mut privileges = [0u8; 256];
                let mut size = privileges.len() as u32;
                let (mut granted, mut ok) = (0u32, 0i32);
                assert!(AccessCheck(sd, token, access, &mapping, privileges.as_mut_ptr().cast(), &mut size, &mut granted, &mut ok) != 0);
                CloseHandle(token);
                CloseHandle(own);
                LocalFree(sd);
                (dacl, ok != 0)
            }
        };
        let process_map = GENERIC_MAPPING { GenericRead: 0x0002_0410, GenericWrite: 0x0002_0bea, GenericExecute: 0x0012_1000, GenericAll: 0x001f_ffff };
        let thread_map = GENERIC_MAPPING { GenericRead: 0x0002_0048, GenericWrite: 0x0002_0437, GenericExecute: 0x0012_0800, GenericAll: 0x001f_ffff };
        let (process, _) = check(child.handle(), PROCESS_SYNCHRONIZE, process_map);
        assert_eq!(process, expected("0x101001", "0x101000"));
        for (access, what) in [(PROCESS_VM_READ, "read its memory"), (PROCESS_VM_WRITE | PROCESS_VM_OPERATION, "write its memory"), (PROCESS_CREATE_THREAD, "start a thread in it"), (PROCESS_DUP_HANDLE, "take its handles")] {
            assert!(!check(child.handle(), access, process_map).1, "the user's programs can {what}");
        }
        assert!(check(child.handle(), PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, process_map).1, "the user can't end or wait on the viewer");
        let (text, context) = check(thread, THREAD_SET_CONTEXT, thread_map);
        // SAFETY: opened above.
        unsafe { CloseHandle(thread) };
        assert_eq!(text, expected("0x100800", "0x100800"));
        assert!(!context, "the user's programs can redirect its first thread");
    }

    #[test]
    fn child_token_is_an_app_container_with_only_private_network_rights() {
        let _one = one_at_a_time();
        use windows_sys::Win32::Security::*;
        use windows_sys::Win32::System::Threading::OpenProcessToken;
        let child = idle_child("GpuVMLowboxTest");
        let package = super::package_sid(&test_sandbox()).unwrap();
        // SAFETY: queries on the child's token; buffers are large enough for these classes.
        unsafe {
            let mut token = std::ptr::null_mut();
            assert!(OpenProcessToken(child.handle(), TOKEN_QUERY, &mut token) != 0);
            let mut buf = vec![0u64; 1024];
            let mut len = 0u32;
            assert!(GetTokenInformation(token, TokenIntegrityLevel, buf.as_mut_ptr().cast(), std::mem::size_of_val(&*buf) as u32, &mut len) != 0);
            let sid = (*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL)).Label.Sid;
            assert_eq!(*GetSidSubAuthority(sid, *GetSidSubAuthorityCount(sid) as u32 - 1), 0x1000, "not Low");
            assert!(GetTokenInformation(token, TokenIsAppContainer, buf.as_mut_ptr().cast(), std::mem::size_of_val(&*buf) as u32, &mut len) != 0);
            assert_eq!(*(buf.as_ptr() as *const u32), 1, "not an AppContainer");
            assert!(GetTokenInformation(token, TokenAppContainerSid, buf.as_mut_ptr().cast(), std::mem::size_of_val(&*buf) as u32, &mut len) != 0);
            assert_eq!(super::sid_text((*(buf.as_ptr() as *const TOKEN_APPCONTAINER_INFORMATION)).TokenAppContainer).unwrap(), package);
            assert!(GetTokenInformation(token, TokenCapabilities, buf.as_mut_ptr().cast(), std::mem::size_of_val(&*buf) as u32, &mut len) != 0);
            let groups = &*(buf.as_ptr() as *const TOKEN_GROUPS);
            let caps: Vec<String> = std::slice::from_raw_parts(groups.Groups.as_ptr(), groups.GroupCount as usize).iter().map(|g| super::sid_text(g.Sid).unwrap()).collect();
            assert_eq!(caps, ["S-1-15-3-1", "S-1-15-3-3"], "capabilities beyond internetClient and privateNetworkClientServer");
            assert!(GetTokenInformation(token, TokenPrivileges, buf.as_mut_ptr().cast(), std::mem::size_of_val(&*buf) as u32, &mut len) != 0);
            assert!((*(buf.as_ptr() as *const TOKEN_PRIVILEGES)).PrivilegeCount <= 1, "privileges kept");
            windows_sys::Win32::Foundation::CloseHandle(token);
        }
    }

    #[test]
    fn child_has_the_mitigations() {
        let _one = one_at_a_time();
        use windows_sys::Win32::System::Threading::{GetProcessMitigationPolicy, ProcessExtensionPointDisablePolicy, ProcessImageLoadPolicy};
        let child = idle_child("GpuVMLowboxMit");
        // SAFETY: queries on the child's handle into 4-byte policy structs (bit fields in one DWORD).
        unsafe {
            let mut image = 0u32;
            assert!(GetProcessMitigationPolicy(child.handle(), ProcessImageLoadPolicy, (&mut image as *mut u32).cast(), 4) != 0);
            assert!(image & 0b11 == 0b11, "remote and Low-label images not refused: {image:#b}");
            let mut ext = 0u32;
            assert!(GetProcessMitigationPolicy(child.handle(), ProcessExtensionPointDisablePolicy, (&mut ext as *mut u32).cast(), 4) != 0);
            assert!(ext & 1 == 1, "extension points not disabled");
        }
    }

    #[test]
    fn child_is_held_by_its_job() {
        let _one = one_at_a_time();
        use windows_sys::Win32::System::JobObjects::*;
        let child = idle_child("GpuVMLowboxJob");
        let process = child.handle();
        // SAFETY: queries on the child's handle and its job's.
        unsafe {
            let mut inside = 0;
            assert!(IsProcessInJob(process, child._job.0, &mut inside) != 0 && inside != 0, "not in its job");
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            assert!(QueryInformationJobObject(child._job.0, JobObjectExtendedLimitInformation, (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32, std::ptr::null_mut()) != 0);
            assert_eq!(limits.BasicLimitInformation.ActiveProcessLimit, 1);
            let mut ui: JOBOBJECT_BASIC_UI_RESTRICTIONS = std::mem::zeroed();
            assert!(QueryInformationJobObject(child._job.0, JobObjectBasicUIRestrictions, (&mut ui as *mut JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(), std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32, std::ptr::null_mut()) != 0);
            assert!(ui.UIRestrictionsClass & JOB_OBJECT_UILIMIT_READCLIPBOARD != 0, "the clipboard can be read");
        }
        let mut copy = std::ptr::null_mut();
        // SAFETY: duplicating our own handle into this process.
        unsafe {
            use windows_sys::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS};
            use windows_sys::Win32::System::Threading::{GetCurrentProcess, WaitForSingleObject};
            assert!(DuplicateHandle(GetCurrentProcess(), process, GetCurrentProcess(), &mut copy, 0, 0, DUPLICATE_SAME_ACCESS) != 0);
            drop(child);
            assert_eq!(WaitForSingleObject(copy, 3000), 0, "still running after its job closed");
            windows_sys::Win32::Foundation::CloseHandle(copy);
        }
    }

    #[test]
    fn the_viewer_gets_only_windows_variables_and_its_own() {
        std::env::set_var("QT_PLUGIN_PATH", r"C:\elsewhere");
        let block = super::environment(&[("GPUVM_VIEWER_TOKEN", "t")], r"C:\data\Temp", r"C:\data");
        let text = String::from_utf16_lossy(&block);
        let vars: Vec<&str> = text.split('\0').filter(|s| !s.is_empty()).collect();
        assert!(!vars.iter().any(|v| v.starts_with("QT_PLUGIN_PATH=")));
        assert!(vars.contains(&r"TEMP=C:\data\Temp") && vars.contains(&r"GPUVM_VIEWER_DATA=C:\data") && vars.contains(&"GPUVM_VIEWER_TOKEN=t"));
        let root = std::env::var("SystemRoot").unwrap();
        let path = vars.iter().find_map(|v| v.strip_prefix("PATH=")).unwrap();
        assert!(path.split(';').all(|p| p.starts_with(&root)), "{path}");
    }

    #[test]
    fn the_pipe_end_is_inheritable_only_while_the_viewer_starts() {
        let _one = one_at_a_time();
        super::prepare(&test_sandbox()).unwrap();
        let mut pipe = super::ChildPipe::new(false).unwrap();
        let child = super::spawn_low(&test_sandbox(), &system32("rundll32.exe"), &[], &[], &[pipe.child]).expect("spawn");
        let mut flags = 0u32;
        // SAFETY: reads the flags of the pipe end this test owns.
        assert!(unsafe { windows_sys::Win32::Foundation::GetHandleInformation(pipe.child, &mut flags) } != 0);
        assert_eq!(flags & super::HANDLE_FLAG_INHERIT, 0, "the viewer's end stayed inheritable after it started");
        // What the viewer would have written, and a copy of its end still open elsewhere: the read doesn't wait for it.
        let mut viewer_end = std::mem::ManuallyDrop::new(super::ChildPipe { child: std::ptr::null_mut(), ours: pipe.child });
        assert!(viewer_end.write_all(b"identity"));
        let started = std::time::Instant::now();
        while child.running() {
            assert!(started.elapsed() < std::time::Duration::from_secs(20), "rundll32, which ends at once, still running after 20 s");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(child.exit_code(), Some(0), "a windowed program, as the viewer is, doesn't run in the sandbox");
        assert_eq!(pipe.read_written(&child, 1024).as_deref(), Some(&b"identity"[..]));
        assert!(viewer_end.write_all(b"too long"));
        assert_eq!(pipe.read_written(&child, 4), None, "more than the limit was taken");
    }

    // Run by hand: `cargo test viewer_starts_sandboxed -- --ignored --nocapture` (GPUVM_VIEWER overrides the exe).
    #[test]
    #[ignore]
    fn viewer_starts_sandboxed() {
        let exe = std::env::var("GPUVM_VIEWER").map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from(r"C:\Program Files\GpuVM\gpuvm\viewer\GpuVMViewer.exe"));
        // The app's shapes: gpuvm-viewer-<32 hex> and a token of 32+ characters (bridge.cpp refuses anything else).
        let name = format!(r"\\.\pipe\gpuvm-viewer-{:032x}", std::process::id() as u128 * 0x9e37_79b9_7f4a_7c15 + 0x1234);
        let connected = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        super::prepare(&test_sandbox()).unwrap();
        let package = super::package_sid(&test_sandbox()).unwrap();
        // SAFETY: a test-only pipe with a valid descriptor; the handle lives until the test ends.
        let pipe = unsafe {
            use windows_sys::Win32::Security::{Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1}, SECURITY_ATTRIBUTES};
            use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};
            let mut sd = std::ptr::null_mut();
            assert!(ConvertStringSecurityDescriptorToSecurityDescriptorW(super::wide(&format!("D:P(A;;GA;;;WD)(A;;GA;;;{package})S:(ML;;NW;;;LW)")).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) != 0);
            let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
            let h = CreateNamedPipeW(super::wide(&name).as_ptr(), 3 /* PIPE_ACCESS_DUPLEX */, PIPE_TYPE_BYTE | PIPE_WAIT, 1, 65536, 65536, 0, &sa);
            assert!(h != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE);
            h as usize
        };
        {
            let connected = connected.clone();
            // SAFETY: blocks on the test's own pipe handle.
            std::thread::spawn(move || unsafe {
                use windows_sys::Win32::System::Pipes::ConnectNamedPipe;
                let ok = ConnectNamedPipe(pipe as _, std::ptr::null_mut()) != 0 || windows_sys::Win32::Foundation::GetLastError() == 535;
                connected.store(ok, std::sync::atomic::Ordering::SeqCst);
            });
        }
        // GPUVM_LOWBOX_PROBE=cmd: a plain cmd in the same sandbox opens the pipe instead (is it the pipe or the viewer?).
        let probe = std::env::var("GPUVM_LOWBOX_PROBE").is_ok();
        let exe = if probe { system32("cmd.exe") } else { exe };
        let args: Vec<String> = if probe { vec!["/c".into(), format!("echo x> {name}")] } else {
            ["stream", "127.0.0.1", "Desktop", "--gpuvm-pipe", &name, "--gpuvm-token-env", "GPUVM_VIEWER_TOKEN"].iter().map(|s| s.to_string()).collect()
        };
        let child = super::spawn_low(&test_sandbox(), &exe, &args, &[("GPUVM_VIEWER_TOKEN", "0123456789abcdef0123456789abcdef")], &[]).expect("spawn");
        std::thread::sleep(std::time::Duration::from_secs(6));
        let code = child.exit_code();
        let up = connected.load(std::sync::atomic::Ordering::SeqCst);
        println!("viewer in its sandbox after 6 s: connected to its pipe {up}, {}", code.map(|c| format!("ended, exit code {c:#010x}")).unwrap_or_else(|| "running".into()));
        assert!(up, "the viewer never reached its pipe from its sandbox (exit code {code:#x?})");
    }

    #[test]
    fn quotes_like_the_c_runtime() {
        assert_eq!(quote("plain"), "plain");
        assert_eq!(quote("two words"), "\"two words\"");
        assert_eq!(quote(""), "\"\"");
        assert_eq!(quote("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote("C:\\dir with space\\"), "\"C:\\dir with space\\\\\"");
    }
}

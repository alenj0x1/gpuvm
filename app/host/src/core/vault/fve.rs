//! BitLocker on one volume through WMI's Win32_EncryptableVolume (root\CIMV2\Security\MicrosoftVolumeEncryption),
//! the documented interface the BitLocker PowerShell module itself calls. COM is used through hand-written vtables,
//! as elsewhere in the host. Secrets passed in (passphrases, recovery keys) are wiped from the BSTRs before they are
//! freed.

use std::ffi::c_void;
use std::marker::PhantomData;

use zeroize::{Zeroize, Zeroizing};

use windows_sys::core::{BSTR, GUID, HRESULT};
use windows_sys::Win32::Foundation::{SysAllocStringLen, SysFreeString, SysStringLen};
use windows_sys::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_PKT_PRIVACY, RPC_C_IMP_LEVEL_IMPERSONATE, SAFEARRAY};
use windows_sys::Win32::System::Ole::{SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound};
use windows_sys::Win32::System::Variant::{VariantClear, VARIANT};

use crate::win::wide;

const CLSID_WBEM_LOCATOR: GUID = GUID::from_u128(0x4590f811_1d3a_11d0_891f_00aa004b2e24);
const IID_IWBEM_LOCATOR: GUID = GUID::from_u128(0xdc12a687_737f_11cf_884d_00aa004b2e24);
const NAMESPACE: &str = r"ROOT\CIMV2\Security\MicrosoftVolumeEncryption";
const CLASS: &str = "Win32_EncryptableVolume";
const RPC_C_AUTHN_WINNT: u32 = 10;
const WBEM_FLAG_FORWARD_ONLY_RETURN_IMMEDIATELY: i32 = 0x30;
const WBEM_INFINITE: i32 = -1;

const VT_NULL: u16 = 1;
const VT_I4: u16 = 3;
const VT_BSTR: u16 = 8;
const VT_BOOL: u16 = 11;
const VT_ARRAY: u16 = 0x2000;

pub const FVE_E_FAILED_AUTHENTICATION: u32 = 0x8031_0027;
pub const E_ACCESSDENIED: u32 = 0x8007_0005;
pub const FVE_E_NOT_ACTIVATED: u32 = 0x8031_0008;
pub const ENCRYPTION_XTS_AES_256: u32 = 7;
pub const PROTECTOR_NUMERICAL_PASSWORD: u32 = 3;
pub const PROTECTOR_PASSPHRASE: u32 = 8;
const E_FAIL: u32 = 0x8000_4005;
const E_POINTER: u32 = 0x8000_4003;
const CONVERSION_FLAG_USED_SPACE_ONLY: u32 = 1;
// PrepareVolumeEx: software encryption (never a drive's own hardware encryption) of used space only.
const INIT_SOFTWARE_USED_SPACE: u32 = 1 | 256;

/// A failed call: what was asked and the HRESULT (from COM, or a method's ReturnValue).
#[derive(Debug, Clone, PartialEq)]
pub struct FveError {
    pub what: String,
    pub code: u32,
}

impl std::fmt::Display for FveError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "BitLocker {} failed: {} (0x{:08X})", self.what, describe(self.code), self.code)
    }
}

fn describe(code: u32) -> &'static str {
    match code {
        FVE_E_FAILED_AUTHENTICATION => "the password or recovery key is wrong",
        E_ACCESSDENIED => "access is denied (something still has files open on the volume)",
        FVE_E_NOT_ACTIVATED => "BitLocker isn't on for this volume",
        0x8031_0000 => "the volume is locked",
        0x8031_0001 => "the volume isn't locked",
        0x8031_0089 | 0x8031_008A => "Windows' policy refused the password",
        0x8004_1003 => "access denied by WMI (GpuVM must run as an administrator)",
        0x8004_100E | 0x8004_0154 => "BitLocker isn't available on this edition of Windows",
        _ => "Windows error",
    }
}

type Result<T> = std::result::Result<T, FveError>;

fn fail<T>(what: &str, code: u32) -> Result<T> {
    Err(FveError { what: what.to_string(), code })
}

fn check(what: &str, hr: HRESULT) -> Result<()> {
    if hr < 0 { fail(what, hr as u32) } else { Ok(()) }
}

/// A COM object, released when dropped; never null.
struct Com(*mut c_void);

impl Com {
    /// The object a call that succeeded gave. Without one it failed too: a null isn't an object to call.
    ///
    /// # Safety
    /// `p` is null, or a COM object with a reference that is the caller's to release.
    unsafe fn own(what: &str, p: *mut c_void) -> Result<Com> {
        if p.is_null() { fail(what, E_POINTER) } else { Ok(Com(p)) }
    }

    /// # Safety
    /// `F` is the signature of the method at `index` of the interface this object was asked for.
    unsafe fn method<F: Copy>(&self, index: usize) -> F {
        const { assert!(std::mem::size_of::<F>() == std::mem::size_of::<usize>()) };
        // SAFETY: a COM object starts with a pointer to the table of its methods, and the caller answers for this one.
        unsafe { (*self.0.cast::<*const F>()).add(index).read() }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: Release is the third method of every COM object; this reference is ours and released once.
        unsafe {
            let release: unsafe extern "system" fn(*mut c_void) -> u32 = self.method(2);
            release(self.0);
        }
    }
}

/// A BSTR of ours (or null, an empty text), wiped and freed when dropped.
struct Bstr(BSTR);

impl Bstr {
    fn new(s: &str) -> Bstr {
        // With room from the start: a Vec that grows leaves what it held in memory that is never wiped.
        let mut w = Zeroizing::new(Vec::<u16>::with_capacity(s.len()));
        w.extend(s.encode_utf16());
        // SAFETY: as many units as are read, which are copied.
        Bstr(unsafe { SysAllocStringLen(w.as_ptr(), w.len() as u32) })
    }
}

impl Drop for Bstr {
    fn drop(&mut self) {
        // SAFETY: allocated by SysAllocStringLen (or null), owned by this value and freed once.
        unsafe {
            wipe_bstr(self.0);
            SysFreeString(self.0);
        }
    }
}

/// # Safety
/// `b` is null, or a BSTR that nobody else reads meanwhile.
unsafe fn wipe_bstr(b: BSTR) {
    if b.is_null() {
        return;
    }
    // SAFETY: a BSTR's memory can be written, and it holds as many units as its length says.
    unsafe { std::slice::from_raw_parts_mut(b.cast_mut(), SysStringLen(b) as usize) }.zeroize();
}

/// # Safety
/// `b` is null, or a BSTR that doesn't change meanwhile.
unsafe fn bstr_text(b: BSTR) -> String {
    if b.is_null() {
        return String::new();
    }
    // SAFETY: the caller's BSTR.
    let len = unsafe { SysStringLen(b) } as usize;
    // SAFETY: a BSTR holds as many units as its length says.
    let units = unsafe { std::slice::from_raw_parts(b, len) };
    // Room for the longest it can be, as in Bstr::new: it can be a recovery key.
    let mut text = String::with_capacity(len * 3);
    text.extend(char::decode_utf16(units.iter().copied()).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
    text
}

// VARIANT's layout on 64-bit Windows: the type, three reserved words, then 16 bytes of value. What `vt` says is what
// `data` holds, and it is owned: only these functions and WMI write them.
#[repr(C)]
struct Var {
    vt: u16,
    reserved: [u16; 3],
    data: [usize; 2],
}

impl Var {
    fn empty() -> Var {
        Var { vt: 0, reserved: [0; 3], data: [0; 2] }
    }
    fn text(s: &str) -> Var {
        // The BSTR is the variant's from here on.
        let b = std::mem::ManuallyDrop::new(Bstr::new(s));
        let mut v = Var::empty();
        v.vt = VT_BSTR;
        v.data[0] = b.0 as usize;
        v
    }
    fn null() -> Var {
        Var { vt: VT_NULL, ..Var::empty() }
    }
    fn u32(n: u32) -> Var {
        let mut v = Var::empty();
        v.vt = VT_I4;
        v.data[0] = n as usize;
        v
    }
    fn boolean(b: bool) -> Var {
        let mut v = Var::empty();
        v.vt = VT_BOOL;
        v.data[0] = if b { 0xffff } else { 0 };
        v
    }
    fn as_u32(&self) -> Option<u32> {
        (self.vt == VT_I4).then_some(self.data[0] as u32)
    }
    fn as_string(&self) -> Option<String> {
        // SAFETY: a variant of this type holds a BSTR of its own, or null.
        (self.vt == VT_BSTR).then(|| unsafe { bstr_text(self.data[0] as BSTR) })
    }
    fn as_strings(&self) -> Vec<String> {
        if self.vt != (VT_ARRAY | VT_BSTR) || self.data[0] == 0 {
            return Vec::new();
        }
        let sa = self.data[0] as *const SAFEARRAY;
        let (mut lo, mut hi) = (0i32, -1i32);
        // SAFETY: a variant of this type holds an array of its own (not null, checked above); a bound that can't be read
        // leaves none to go through.
        if unsafe { SafeArrayGetLBound(sa, 1, &mut lo) < 0 || SafeArrayGetUBound(sa, 1, &mut hi) < 0 } {
            return Vec::new();
        }
        (lo..=hi).filter_map(|i| {
            let mut b = Bstr(std::ptr::null());
            // SAFETY: the same array, of one dimension and of BSTRs: the element is a copy, for `b` to free.
            if unsafe { SafeArrayGetElement(sa, &i, (&raw mut b.0).cast()) } < 0 {
                return None;
            }
            // SAFETY: the BSTR `b` owns.
            Some(unsafe { bstr_text(b.0) })
        }).collect()
    }
}

impl Drop for Var {
    fn drop(&mut self) {
        if self.vt == VT_BSTR {
            // SAFETY: a variant of this type holds a BSTR of its own, or null.
            unsafe { wipe_bstr(self.data[0] as BSTR) };
        }
        // SAFETY: the same layout as VARIANT, which owns what it holds; it is cleared once.
        unsafe { VariantClear((&raw mut *self).cast::<VARIANT>()) };
    }
}

/// This thread inside COM until it is dropped. It can't go to another thread.
struct ComThread(bool, PhantomData<*const ()>);

impl ComThread {
    fn enter() -> ComThread {
        // SAFETY: no reserved pointer; what it needs is undone on this same thread, which this value's owner can't leave.
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) };
        // S_OK and S_FALSE need a matching CoUninitialize; RPC_E_CHANGED_MODE (an STA thread) works as it is.
        ComThread(hr >= 0, PhantomData)
    }
}

impl Drop for ComThread {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the CoInitializeEx of `enter`, on its thread and after its objects are released.
            unsafe { CoUninitialize() };
        }
    }
}

fn secure(proxy: &Com, what: &str) -> Result<()> {
    // SAFETY: a proxy that is alive, no server name and this process's own identity.
    check(what, unsafe { CoSetProxyBlanket(proxy.0, RPC_C_AUTHN_WINNT, 0, std::ptr::null(), RPC_C_AUTHN_LEVEL_PKT_PRIVACY, RPC_C_IMP_LEVEL_IMPERSONATE, std::ptr::null(), EOAC_NONE as u32) })
}

/// A connection to the BitLocker WMI provider. Fields drop in order: the COM objects before the thread leaves COM.
pub struct Fve {
    services: Com,
    class: Com,
    _thread: ComThread,
}

/// One volume BitLocker knows, by its WMI object path.
pub struct Volume<'a> {
    fve: &'a Fve,
    path: String,
}

/// A WMI object (IWbemClassObject): a volume, or what a method gave back.
struct Out(Com);

impl Out {
    fn get(&self, name: &str) -> Var {
        let mut v = Var::empty();
        // SAFETY: method 4 of IWbemClassObject is Get; a NUL-terminated name and an empty variant to fill, which stays
        // empty if there is no such property.
        unsafe {
            let get: unsafe extern "system" fn(*mut c_void, *const u16, i32, *mut Var, *mut i32, *mut i32) -> HRESULT = self.0.method(4);
            get(self.0.0, wide(name).as_ptr(), 0, &mut v, std::ptr::null_mut(), std::ptr::null_mut());
        }
        v
    }
}

impl Fve {
    pub fn connect() -> Result<Fve> {
        let thread = ComThread::enter();
        let mut p = std::ptr::null_mut();
        // SAFETY: two ids and a pointer of ours for the object it makes.
        check("connect (WMI locator)", unsafe { CoCreateInstance(&CLSID_WBEM_LOCATOR, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &IID_IWBEM_LOCATOR, &mut p) })?;
        // SAFETY: just made, with its reference for us.
        let locator = unsafe { Com::own("connect (WMI locator)", p) }?;
        let namespace = Bstr::new(NAMESPACE);
        let mut p = std::ptr::null_mut();
        // SAFETY: method 3 of IWbemLocator is ConnectServer; a BSTR alive during the call, nulls where it takes them and
        // a pointer of ours for the object.
        let hr = unsafe {
            let connect: unsafe extern "system" fn(*mut c_void, BSTR, BSTR, BSTR, BSTR, i32, BSTR, *mut c_void, *mut *mut c_void) -> HRESULT = locator.method(3);
            connect(locator.0, namespace.0, std::ptr::null(), std::ptr::null(), std::ptr::null(), 0, std::ptr::null(), std::ptr::null_mut(), &mut p)
        };
        check("connect (namespace)", hr)?;
        // SAFETY: just given, with its reference for us.
        let services = unsafe { Com::own("connect (namespace)", p) }?;
        secure(&services, "connect (security)")?;
        let class_name = Bstr::new(CLASS);
        let mut p = std::ptr::null_mut();
        // SAFETY: method 6 of IWbemServices is GetObject; as above.
        let hr = unsafe {
            let get_object: unsafe extern "system" fn(*mut c_void, BSTR, i32, *mut c_void, *mut *mut c_void, *mut c_void) -> HRESULT = services.method(6);
            get_object(services.0, class_name.0, 0, std::ptr::null_mut(), &mut p, std::ptr::null_mut())
        };
        check("connect (class)", hr)?;
        // SAFETY: just given, with its reference for us.
        let class = unsafe { Com::own("connect (class)", p) }?;
        Ok(Fve { services, class, _thread: thread })
    }

    /// The volume with this `\\?\Volume{...}\` path, if BitLocker lists it (a volume appears a moment after its disk).
    pub fn volume(&self, device: &str) -> Result<Option<Volume<'_>>> {
        let (lang, query) = (Bstr::new("WQL"), Bstr::new(&format!("SELECT * FROM {CLASS}")));
        let mut p = std::ptr::null_mut();
        // SAFETY: method 20 of IWbemServices is ExecQuery; two BSTRs alive during the call and a pointer of ours for the
        // object.
        let hr = unsafe {
            let exec: unsafe extern "system" fn(*mut c_void, BSTR, BSTR, i32, *mut c_void, *mut *mut c_void) -> HRESULT = self.services.method(20);
            exec(self.services.0, lang.0, query.0, WBEM_FLAG_FORWARD_ONLY_RETURN_IMMEDIATELY, std::ptr::null_mut(), &mut p)
        };
        check("list volumes", hr)?;
        // SAFETY: just given, with its reference for us.
        let list = unsafe { Com::own("list volumes", p) }?;
        secure(&list, "list volumes (security)")?;
        loop {
            let (mut p, mut n) = (std::ptr::null_mut(), 0u32);
            // SAFETY: method 4 of IEnumWbemClassObject is Next; room for the one object asked for, and for the count.
            let hr = unsafe {
                let next: unsafe extern "system" fn(*mut c_void, i32, u32, *mut *mut c_void, *mut u32) -> HRESULT = list.method(4);
                next(list.0, WBEM_INFINITE, 1, &mut p, &mut n)
            };
            check("list volumes", hr)?;
            if n == 0 {
                return Ok(None);
            }
            // SAFETY: just given, with its reference for us.
            let item = Out(unsafe { Com::own("list volumes", p) }?);
            let id = item.get("DeviceID").as_string().unwrap_or_default();
            if id.eq_ignore_ascii_case(device) {
                let path = item.get("__PATH").as_string().unwrap_or_default();
                if path.is_empty() {
                    return fail("list volumes (path)", E_FAIL);
                }
                return Ok(Some(Volume { fve: self, path }));
            }
        }
    }
}

/// What a method that succeeded had to say. Without it nothing is known, so nothing is assumed.
fn answer<T>(method: &str, said: Option<T>) -> Result<T> {
    said.map_or_else(|| fail(method, E_FAIL), Ok)
}

impl Volume<'_> {
    /// The object that carries a method's inputs, filled in.
    fn inputs(&self, method: &str, inputs: &[(&str, Var)]) -> Result<Com> {
        let class = &self.fve.class;
        let (mut p_in, mut p_out) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: method 19 of IWbemClassObject is GetMethod; a NUL-terminated name and two pointers of ours for the
        // objects.
        let hr = unsafe {
            let get_method: unsafe extern "system" fn(*mut c_void, *const u16, i32, *mut *mut c_void, *mut *mut c_void) -> HRESULT = class.method(19);
            get_method(class.0, wide(method).as_ptr(), 0, &mut p_in, &mut p_out)
        };
        check(method, hr)?;
        // SAFETY: just given, each with its reference for us; a method that gives nothing back has no second signature.
        let (signature, _outputs) = unsafe { (Com::own(method, p_in), Com::own(method, p_out)) };
        let signature = signature?;
        let mut p = std::ptr::null_mut();
        // SAFETY: method 15 of IWbemClassObject is SpawnInstance; a pointer of ours for the object.
        let hr = unsafe {
            let spawn: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> HRESULT = signature.method(15);
            spawn(signature.0, 0, &mut p)
        };
        check(method, hr)?;
        // SAFETY: just given, with its reference for us.
        let instance = unsafe { Com::own(method, p) }?;
        for (name, value) in inputs {
            // SAFETY: method 5 of IWbemClassObject is Put; a NUL-terminated name and a variant, which it copies.
            let hr = unsafe {
                let put: unsafe extern "system" fn(*mut c_void, *const u16, i32, *const Var, i32) -> HRESULT = instance.method(5);
                put(instance.0, wide(name).as_ptr(), 0, value, 0)
            };
            check(method, hr)?;
        }
        Ok(instance)
    }

    fn call(&self, method: &str, inputs: &[(&str, Var)]) -> Result<Out> {
        let params = if inputs.is_empty() { None } else { Some(self.inputs(method, inputs)?) };
        let services = &self.fve.services;
        let (path, name) = (Bstr::new(&self.path), Bstr::new(method));
        let mut p = std::ptr::null_mut();
        // SAFETY: method 24 of IWbemServices is ExecMethod; two BSTRs and the inputs (or null) alive during the call, and
        // a pointer of ours for the object.
        let hr = unsafe {
            let exec: unsafe extern "system" fn(*mut c_void, BSTR, BSTR, i32, *mut c_void, *mut c_void, *mut *mut c_void, *mut c_void) -> HRESULT = services.method(24);
            exec(services.0, path.0, name.0, 0, std::ptr::null_mut(), params.as_ref().map_or(std::ptr::null_mut(), |i| i.0), &mut p, std::ptr::null_mut())
        };
        check(method, hr)?;
        // SAFETY: just given, with its reference for us.
        let out = Out(unsafe { Com::own(method, p) }?);
        match out.get("ReturnValue").as_u32() {
            Some(0) => Ok(out),
            Some(code) => fail(method, code),
            None => fail(method, E_FAIL),
        }
    }

    pub fn locked(&self) -> Result<bool> {
        Ok(answer("GetLockStatus", self.call("GetLockStatus", &[])?.get("LockStatus").as_u32())? == 1)
    }

    /// (ConversionStatus, EncryptionPercentage): 1 is fully encrypted.
    pub fn conversion(&self) -> Result<(u32, u32)> {
        let out = self.call("GetConversionStatus", &[])?;
        Ok((answer("GetConversionStatus", out.get("ConversionStatus").as_u32())?, out.get("EncryptionPercentage").as_u32().unwrap_or(0)))
    }

    pub fn encryption_method(&self) -> Result<u32> {
        answer("GetEncryptionMethod", self.call("GetEncryptionMethod", &[])?.get("EncryptionMethod").as_u32())
    }

    pub fn prepare(&self) -> Result<()> {
        self.call("PrepareVolumeEx", &[("DiscoveryVolumeType", Var::text("<default>")), ("InitializationFlags", Var::u32(INIT_SOFTWARE_USED_SPACE))]).map(drop)
    }

    pub fn add_passphrase(&self, passphrase: &str) -> Result<String> {
        let out = self.call("ProtectKeyWithPassphrase", &[("FriendlyName", Var::null()), ("PassPhrase", Var::text(passphrase))])?;
        Ok(out.get("VolumeKeyProtectorID").as_string().unwrap_or_default())
    }

    /// A recovery password BitLocker makes itself (48 digits); returns the protector's id and the password.
    pub fn add_recovery_password(&self) -> Result<(String, Zeroizing<String>)> {
        let out = self.call("ProtectKeyWithNumericalPassword", &[("FriendlyName", Var::null()), ("NumericalPassword", Var::null())])?;
        let id = answer("ProtectKeyWithNumericalPassword", out.get("VolumeKeyProtectorID").as_string())?;
        let got = self.call("GetKeyProtectorNumericalPassword", &[("VolumeKeyProtectorID", Var::text(&id))])?;
        let password = got.get("NumericalPassword").as_string().filter(|p| !p.is_empty()).map(Zeroizing::new);
        Ok((id, answer("GetKeyProtectorNumericalPassword", password)?))
    }

    pub fn encrypt(&self) -> Result<()> {
        self.call("Encrypt", &[("EncryptionMethod", Var::u32(ENCRYPTION_XTS_AES_256)), ("EncryptionFlags", Var::u32(CONVERSION_FLAG_USED_SPACE_ONLY))]).map(drop)
    }

    pub fn unlock_with_passphrase(&self, passphrase: &str) -> Result<()> {
        self.call("UnlockWithPassphrase", &[("PassPhrase", Var::text(passphrase))]).map(drop)
    }

    pub fn unlock_with_recovery_password(&self, numerical: &str) -> Result<()> {
        self.call("UnlockWithNumericalPassword", &[("NumericalPassword", Var::text(numerical))]).map(drop)
    }

    /// Locks without forcing: refused while anything has a file open on the volume.
    pub fn lock(&self) -> Result<()> {
        self.call("Lock", &[("ForceDismount", Var::boolean(false))]).map(drop)
    }

    pub fn protectors(&self, kind: u32) -> Result<Vec<String>> {
        Ok(self.call("GetKeyProtectors", &[("KeyProtectorType", Var::u32(kind))])?.get("VolumeKeyProtectorID").as_strings())
    }

    pub fn delete_protector(&self, id: &str) -> Result<()> {
        self.call("DeleteKeyProtector", &[("VolumeKeyProtectorID", Var::text(id))]).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variant_matches_windows_layout() {
        assert_eq!(std::mem::size_of::<Var>(), std::mem::size_of::<VARIANT>());
        assert_eq!(Var::u32(0x8031_0027).as_u32(), Some(0x8031_0027));
        assert_eq!(Var::text("Gv1-ab").as_string().as_deref(), Some("Gv1-ab"));
        assert_eq!(Var::null().as_string(), None);
    }

    #[test]
    fn a_text_is_copied_whole_without_growing_on_the_way() {
        for said in ["", "123456-654321", "contraseña 日本 🔒"] {
            let b = Bstr::new(said);
            // SAFETY: the BSTR `b` owns.
            let text = unsafe { bstr_text(b.0) };
            assert_eq!(text, said);
            assert!(text.capacity() >= said.encode_utf16().count() * 3, "it never moved to a larger place");
        }
    }

    #[test]
    fn a_call_that_gives_no_object_failed() {
        // SAFETY: a null is allowed.
        let none = unsafe { Com::own("Lock", std::ptr::null_mut()) };
        assert_eq!(none.err(), Some(FveError { what: "Lock".into(), code: E_POINTER }));
    }

    #[test]
    fn an_answer_that_isnt_there_is_an_error() {
        assert_eq!(answer("GetLockStatus", Var::u32(0).as_u32()), Ok(0));
        assert_eq!(answer("GetLockStatus", Var::null().as_u32()), Err(FveError { what: "GetLockStatus".into(), code: E_FAIL }));
    }

    #[test]
    fn errors_name_the_common_causes() {
        let e = FveError { what: "UnlockWithPassphrase".into(), code: FVE_E_FAILED_AUTHENTICATION };
        assert!(e.to_string().contains("wrong"));
        assert!(e.to_string().contains("0x80310027"));
    }
}

//! Windows' filtering engine (WFP) as wfp.rs and viewer_net.rs use it: one session, closed when dropped, changes that
//! land together or not at all, and filters listed without touching the engine's memory. Codes are the engine's own.

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;

use crate::win::wide;

const RPC_C_AUTHN_DEFAULT: u32 = 0xFFFF_FFFF;
const FWP_E_FILTER_NOT_FOUND: u32 = 0x8032_0003;
const FWP_E_ALREADY_EXISTS: u32 = 0x8032_0009;
/// Filters read from the engine at a time.
const PAGE: u32 = 256;

pub fn guid_u128(g: &GUID) -> u128 {
    ((g.data1 as u128) << 96) | ((g.data2 as u128) << 80) | ((g.data3 as u128) << 64) | u64::from_be_bytes(g.data4) as u128
}

fn result(code: u32) -> Result<(), u32> {
    if code == 0 { Ok(()) } else { Err(code) }
}

/// A session with the filtering engine.
pub struct Engine(HANDLE);

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: the session `open` made, closed once.
        unsafe { FwpmEngineClose0(self.0) };
    }
}

impl Engine {
    pub fn open() -> Result<Engine, String> {
        // SAFETY: no session's settings.
        unsafe { Engine::open_with(std::ptr::null()) }
    }

    /// A session whose filters go when it is closed.
    #[cfg(test)]
    pub fn open_dynamic() -> Result<Engine, String> {
        // SAFETY: a structure of plain numbers and pointers, valid as zeros.
        let mut session: FWPM_SESSION0 = unsafe { std::mem::zeroed() };
        session.flags = FWPM_SESSION_FLAG_DYNAMIC;
        // SAFETY: valid settings whose pointers are all null.
        unsafe { Engine::open_with(&session) }
    }

    /// # Safety
    /// `session` is null, or points at settings whose pointers are null or valid.
    unsafe fn open_with(session: *const FWPM_SESSION0) -> Result<Engine, String> {
        let mut h: HANDLE = std::ptr::null_mut();
        // SAFETY: this PC's engine as this process, the session's settings the caller vouches for, and a pointer of ours for the handle.
        let rc = unsafe { FwpmEngineOpen0(std::ptr::null(), RPC_C_AUTHN_DEFAULT, std::ptr::null(), session, &mut h) };
        if rc != 0 {
            return Err(format!("open the filtering engine failed (0x{rc:08x})"));
        }
        Ok(Engine(h))
    }

    /// Starts a transaction: until it is committed nothing that is done with this session has any effect.
    pub fn transaction(&self) -> Result<Transaction<'_>, u32> {
        // SAFETY: an open session.
        result(unsafe { FwpmTransactionBegin0(self.0, 0) }).map(|_| Transaction(self))
    }

    /// Adds a persistent sublayer, or leaves the one that has its key.
    pub fn add_sublayer(&self, key: GUID, name: &str, weight: u16) -> Result<(), u32> {
        let name = wide(name);
        // SAFETY: a structure of plain numbers and pointers, valid as zeros.
        let mut sub: FWPM_SUBLAYER0 = unsafe { std::mem::zeroed() };
        sub.subLayerKey = key;
        sub.displayData.name = name.as_ptr().cast_mut();
        sub.flags = FWPM_SUBLAYER_FLAG_PERSISTENT;
        sub.weight = weight;
        // SAFETY: an open session and a sublayer whose name outlives the call, which copies it.
        match unsafe { FwpmSubLayerAdd0(self.0, &sub, std::ptr::null_mut()) } {
            FWP_E_ALREADY_EXISTS => Ok(()),
            code => result(code),
        }
    }

    /// Fails while the sublayer has filters.
    pub fn delete_sublayer(&self, key: &GUID) -> Result<(), u32> {
        // SAFETY: an open session and a key.
        result(unsafe { FwpmSubLayerDeleteByKey0(self.0, key) })
    }

    /// # Safety
    /// Every pointer in `filter` is null or valid for what its type and counts say.
    pub unsafe fn add_filter(&self, filter: &FWPM_FILTER0) -> Result<(), u32> {
        let mut id = 0u64;
        // SAFETY: an open session, a filter the caller vouches for, which the call copies, and a pointer of ours.
        result(unsafe { FwpmFilterAdd0(self.0, filter, std::ptr::null_mut(), &mut id) })
    }

    /// One that isn't there is already deleted.
    pub fn delete_filter(&self, key: &GUID) -> Result<(), u32> {
        // SAFETY: an open session and a key.
        match unsafe { FwpmFilterDeleteByKey0(self.0, key) } {
            FWP_E_FILTER_NOT_FOUND => Ok(()),
            code => result(code),
        }
    }

    /// One that isn't there is already deleted.
    pub fn delete_filter_by_id(&self, id: u64) -> Result<(), u32> {
        // SAFETY: an open session.
        match unsafe { FwpmFilterDeleteById0(self.0, id) } {
            FWP_E_FILTER_NOT_FOUND => Ok(()),
            code => result(code),
        }
    }

    /// The sublayer of the filter with this key, if there is one.
    pub fn sublayer_of(&self, filter: &GUID) -> Option<GUID> {
        let mut found = Memory(std::ptr::null_mut());
        // SAFETY: an open session, a key, and a pointer of ours for the filter, which `found` frees.
        let rc = unsafe { FwpmFilterGetByKey0(self.0, filter, &mut found.0) };
        // SAFETY: null, or the filter the call allocated, alive until `found` is dropped.
        unsafe { found.0.as_ref() }.filter(|_| rc == 0).map(|f| f.subLayerKey)
    }

    /// Calls `each` with every filter of the engine, or with those of one layer that the engine finds for it. The
    /// pointers in a filter are valid only during its call. After an error, `each` may have seen only some of them.
    pub fn each_filter(&self, layer: Option<GUID>, mut each: impl FnMut(&FWPM_FILTER0)) -> Result<(), u32> {
        let template = layer.map(|layer| {
            // SAFETY: a structure of plain numbers and pointers, valid as zeros.
            let mut t: FWPM_FILTER_ENUM_TEMPLATE0 = unsafe { std::mem::zeroed() };
            t.layerKey = layer;
            t.enumType = FWP_FILTER_ENUM_OVERLAPPING;
            t.actionMask = 0xFFFF_FFFF;
            t
        });
        let mut list = Listing(self, std::ptr::null_mut());
        // SAFETY: an open session, a template that is null or valid, and a pointer of ours for the handle.
        result(unsafe { FwpmFilterCreateEnumHandle0(self.0, template.as_ref().map_or(std::ptr::null(), |t| t), &mut list.1) })?;
        loop {
            let mut page = Memory(std::ptr::null_mut());
            let mut n = 0u32;
            // SAFETY: an open session and its list, and pointers of ours for the page, which `page` frees, and its count.
            result(unsafe { FwpmFilterEnum0(self.0, list.1, PAGE, &mut page.0, &mut n) })?;
            for i in 0..n as usize {
                // SAFETY: the page has `n` pointers to filters, all alive until it is dropped.
                each(unsafe { &**page.0.add(i) });
            }
            if n < PAGE {
                return Ok(());
            }
        }
    }
}

/// A transaction of a session, aborted when dropped without `commit`.
#[must_use]
pub struct Transaction<'a>(&'a Engine);

impl Transaction<'_> {
    pub fn commit(self) -> Result<(), u32> {
        let t = std::mem::ManuallyDrop::new(self);
        // SAFETY: an open session with a transaction, which nobody else ends.
        result(unsafe { FwpmTransactionCommit0(t.0.0) })
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        // SAFETY: an open session with a transaction that wasn't committed.
        unsafe { FwpmTransactionAbort0(self.0.0) };
    }
}

/// The handle of a list of filters, or null, given back when dropped.
struct Listing<'a>(&'a Engine, HANDLE);

impl Drop for Listing<'_> {
    fn drop(&mut self) {
        if !self.1.is_null() {
            // SAFETY: a list of this open session, given back once.
            unsafe { FwpmFilterDestroyEnumHandle0(self.0.0, self.1) };
        }
    }
}

/// Memory the engine allocated, or null, freed when dropped.
struct Memory<T>(*mut T);

impl<T> Drop for Memory<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: allocated by the engine and freed once; the call takes the address of the pointer.
            unsafe { FwpmFreeMemory0((&raw mut self.0).cast()) };
        }
    }
}

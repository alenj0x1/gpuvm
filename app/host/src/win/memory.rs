// What Windows hands over in its own memory: owned while it is used, copied into Rust's types, freed once.

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Devices::Display::*;
use windows_sys::Win32::Foundation::{LocalFree, SYSTEMTIME};
use windows_sys::Win32::NetworkManagement::IpHelper::MIB_IPFORWARD_ROW2;
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows_sys::Win32::Networking::WinSock::{FD_SET, SOCKADDR_IN, SOCKADDR_INET, WSADATA};
use windows_sys::Win32::Security::Cryptography::{CERT_CHAIN_POLICY_PARA, CERT_CHAIN_POLICY_STATUS};
use windows_sys::Win32::Security::WinTrust::{WINTRUST_DATA, WINTRUST_FILE_INFO};
use windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION;
use windows_sys::Win32::Storage::Vhd::*;
use windows_sys::Win32::System::Diagnostics::ToolHelp::PROCESSENTRY32W;
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::Ioctl::{DISK_GEOMETRY, VOLUME_DISK_EXTENTS};
use windows_sys::Win32::System::JobObjects::JOBOBJECT_EXTENDED_LIMIT_INFORMATION;
use windows_sys::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS;
use windows_sys::Win32::System::Services::{SERVICE_STATUS, SERVICE_STATUS_PROCESS};
use windows_sys::Win32::System::SystemInformation::MEMORYSTATUSEX;
use windows_sys::Win32::System::Threading::STARTUPINFOW;
use windows_sys::Win32::System::Time::DYNAMIC_TIME_ZONE_INFORMATION;

/// A structure of Windows' that can start as zeros, as its documentation asks.
///
/// # Safety
/// All zeros is a valid value: numbers, raw pointers, handles, optional functions, and arrays and unions of them.
pub unsafe trait Zeroed: Sized {}

pub fn zeroed<T: Zeroed>() -> T {
    // SAFETY: what `Zeroed` promises.
    unsafe { std::mem::zeroed() }
}

macro_rules! zeroed {
    ($($t:path),* $(,)?) => {
        // SAFETY: windows-sys declares each one as its C structure: only what `Zeroed` allows.
        $(unsafe impl Zeroed for $t {})*
    };
}
zeroed!(
    ATTACH_VIRTUAL_DISK_PARAMETERS, COMPACT_VIRTUAL_DISK_PARAMETERS, CREATE_VIRTUAL_DISK_PARAMETERS, GET_VIRTUAL_DISK_INFO, MERGE_VIRTUAL_DISK_PARAMETERS,
    OPEN_VIRTUAL_DISK_PARAMETERS, RESIZE_VIRTUAL_DISK_PARAMETERS, SET_VIRTUAL_DISK_INFO, DISK_GEOMETRY, VOLUME_DISK_EXTENTS, BY_HANDLE_FILE_INFORMATION, IO_STATUS_BLOCK,
    CERT_CHAIN_POLICY_PARA, CERT_CHAIN_POLICY_STATUS, WINTRUST_DATA, WINTRUST_FILE_INFO,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    SP_DEVINFO_DATA, SP_DEVINSTALL_PARAMS_W, SP_DRVINFO_DATA_V2_W,
    FWPM_FILTER0, FWPM_FILTER_CONDITION0, FWPM_FILTER_ENUM_TEMPLATE0, FWPM_SESSION0, FWPM_SUBLAYER0,
    FD_SET, MIB_IPFORWARD_ROW2, SOCKADDR_IN, SOCKADDR_INET, WSADATA,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, MEMORYSTATUSEX, PROCESSENTRY32W, PROCESS_MEMORY_COUNTERS, SERVICE_STATUS, SERVICE_STATUS_PROCESS, STARTUPINFOW,
    DYNAMIC_TIME_ZONE_INFORMATION, SYSTEMTIME,
);

/// Memory Windows allocated for the caller to free with LocalFree, freed when dropped. It can be null.
pub struct Local<T>(*mut T);

impl<T> Local<T> {
    /// # Safety
    /// `p` is null, or memory that LocalFree frees and that nobody else frees.
    pub unsafe fn new(p: *mut T) -> Local<T> {
        Local(p)
    }

    /// Valid only while this value lives.
    pub fn as_ptr(&self) -> *mut T {
        self.0
    }

    /// Where a call writes the memory it allocates; what this value held before is freed. Whoever writes there leaves
    /// what `new` asks for.
    pub fn out(&mut self) -> *mut *mut T {
        *self = Local::default();
        &mut self.0
    }
}

impl<T> Default for Local<T> {
    fn default() -> Local<T> {
        Local(std::ptr::null_mut())
    }
}

impl<T> Drop for Local<T> {
    fn drop(&mut self) {
        // SAFETY: owned by this value and freed once; LocalFree takes a null.
        unsafe { LocalFree(self.0.cast()) };
    }
}

/// A text Windows writes in memory for the caller to free with LocalFree.
#[derive(Default)]
pub struct LocalText(Local<u16>);

impl LocalText {
    /// Where a call writes the text it allocates. Whoever writes there leaves a null, or a NUL-terminated text that
    /// LocalFree frees and that nobody else frees.
    pub fn out(&mut self) -> *mut *mut u16 {
        self.0.out()
    }

    /// The text, empty when Windows wrote none.
    pub fn text(&self) -> String {
        // SAFETY: null, or the NUL-terminated text `out` asks for, which lives as long as this value.
        unsafe { text_of(self.0.as_ptr()) }
    }
}

/// A copy of a NUL-terminated text; a null is an empty one.
///
/// # Safety
/// `p` is null, or points at UTF-16 text that ends in a NUL and doesn't change during the call.
pub unsafe fn text_of(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: reads up to the NUL the caller promises.
    let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
    // SAFETY: the same text, up to its NUL.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::wide;

    fn allocated(text: &[u16]) -> *mut u16 {
        use windows_sys::Win32::System::Memory::{LocalAlloc, LPTR};
        // SAFETY: a block with room for the text, written before anyone reads it.
        unsafe {
            let p = LocalAlloc(LPTR, std::mem::size_of_val(text)) as *mut u16;
            assert!(!p.is_null());
            p.copy_from_nonoverlapping(text.as_ptr(), text.len());
            p
        }
    }

    #[test]
    fn a_text_is_copied_up_to_its_nul() {
        let mut buf = wide("máquina 1");
        buf.extend(wide("what follows"));
        // SAFETY: NUL-terminated texts, and a null.
        unsafe {
            assert_eq!(text_of(buf.as_ptr()), "máquina 1");
            assert_eq!(text_of([0u16].as_ptr()), "");
            assert_eq!(text_of(std::ptr::null()), "");
        }
    }

    #[test]
    fn a_text_windows_allocated_is_copied_and_a_second_one_replaces_it() {
        let mut text = LocalText::default();
        assert_eq!(text.text(), "", "nothing written");
        for said in ["GpuVM", "", "another"] {
            // SAFETY: a NUL-terminated text allocated for it to free.
            unsafe { *text.out() = allocated(&wide(said)) };
            assert_eq!(text.text(), said);
        }
        text.out();
        assert_eq!(text.text(), "", "a call that wrote nothing leaves no old text");
    }

    #[test]
    fn memory_of_windows_is_readable_until_it_is_dropped() {
        // SAFETY: allocated for this value alone, and read while it lives.
        unsafe {
            let owned = Local::new(allocated(&wide("ab")));
            assert_eq!((*owned.as_ptr(), *owned.as_ptr().add(2)), (b'a' as u16, 0));
        }
        drop(Local::<u16>::default());
    }
}

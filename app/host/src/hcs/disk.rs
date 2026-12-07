//! VHDX files through virtdisk.dll, which every Windows edition has (New-VHD and Mount-VHD need Hyper-V's module).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::Storage::Vhd::*;
use windows_sys::Win32::System::Ioctl::*;
use windows_sys::Win32::System::IO::DeviceIoControl;

use super::platform::{CloseHandle, GetVirtualDiskInformation, OpenVirtualDisk};
use crate::win::{wide, wide_path};

const VENDOR_MICROSOFT: GUID = GUID::from_u128(0xec984aec_a0f9_47e9_901f_71415a66345b);

fn vhdx() -> VIRTUAL_STORAGE_TYPE {
    VIRTUAL_STORAGE_TYPE { DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_VHDX, VendorId: VENDOR_MICROSOFT }
}

fn any_type() -> VIRTUAL_STORAGE_TYPE {
    VIRTUAL_STORAGE_TYPE { DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_UNKNOWN, VendorId: GUID::from_u128(0) }
}

fn win32(code: u32, what: &str, path: &Path) -> Result<(), String> {
    if code == ERROR_SUCCESS {
        return Ok(());
    }
    Err(format!("{what} {}: {} (Windows error {code})", path.display(), std::io::Error::from_raw_os_error(code as i32)))
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn create(path: &Path, size_bytes: u64, parent: Option<&Path>) -> Result<(), String> {
    create_from(path, size_bytes, parent, None)
}

fn create_from(path: &Path, size_bytes: u64, parent: Option<&Path>, source: Option<&Path>) -> Result<(), String> {
    let parent_w = parent.map(wide_path);
    let source_w = source.map(wide_path);
    let mut params: CREATE_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
    params.Version = CREATE_VIRTUAL_DISK_VERSION_2;
    unsafe {
        let v2 = &mut params.Anonymous.Version2;
        v2.MaximumSize = if parent.is_some() { 0 } else { size_bytes };
        if let Some(p) = &parent_w {
            v2.ParentPath = p.as_ptr();
            v2.ParentVirtualStorageType = any_type();
        }
        if let Some(s) = &source_w {
            v2.SourcePath = s.as_ptr();
            v2.SourceVirtualStorageType = any_type();
        }
    }
    let path_w = wide_path(path);
    let mut handle: HANDLE = std::ptr::null_mut();
    let code = unsafe {
        CreateVirtualDisk(&vhdx(), path_w.as_ptr(), VIRTUAL_DISK_ACCESS_NONE, std::ptr::null_mut(), CREATE_VIRTUAL_DISK_FLAG_NONE, 0, &params, std::ptr::null(), &mut handle)
    };
    win32(code, "create disk", path)?;
    drop(Handle(handle));
    Ok(())
}

/// Takes a disk off this PC if something left it attached (Dismount-VHD); a disk that isn't attached stays as it is.
pub fn detach(path: &Path) {
    let path_w = wide_path(path);
    let mut handle: HANDLE = std::ptr::null_mut();
    let code = unsafe { OpenVirtualDisk(&any_type(), path_w.as_ptr(), VIRTUAL_DISK_ACCESS_DETACH, OPEN_VIRTUAL_DISK_FLAG_NONE, std::ptr::null(), &mut handle) };
    if code == ERROR_SUCCESS {
        let h = Handle(handle);
        unsafe { DetachVirtualDisk(h.0, DETACH_VIRTUAL_DISK_FLAG_NONE, 0) };
    }
}

/// A new dynamically expanding VHDX of `size_bytes` (it only takes what is written).
pub fn create_dynamic(path: &Path, size_bytes: u64) -> Result<(), String> {
    create(path, size_bytes, None)
}

/// A new dynamic VHDX at `dest` with everything `source` shows, its parents included: a disk that stands alone.
pub fn flatten(source: &Path, dest: &Path) -> Result<(), String> {
    create_from(dest, 0, None, Some(source))
}

/// A new VHDX that records only the changes on top of `parent`, which must not change afterwards.
pub fn create_differencing(path: &Path, parent: &Path) -> Result<(), String> {
    create(path, 0, Some(parent))
}

fn open(path: &Path, access: VIRTUAL_DISK_ACCESS_MASK, flags: OPEN_VIRTUAL_DISK_FLAG) -> Result<Handle, String> {
    let mut params: OPEN_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
    params.Version = OPEN_VIRTUAL_DISK_VERSION_1;
    params.Anonymous.Version1.RWDepth = 1;
    let path_w = wide_path(path);
    let mut handle: HANDLE = std::ptr::null_mut();
    let code = unsafe { OpenVirtualDisk(&any_type(), path_w.as_ptr(), access, flags, &params, &mut handle) };
    win32(code, "open disk", path)?;
    Ok(Handle(handle))
}

/// Opens a disk only to read its information: this works while the disk is in use (attached on this PC, or by a
/// running machine), where an ordinary open is refused.
fn open_info(path: &Path) -> Result<Handle, String> {
    let mut params: OPEN_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
    params.Version = OPEN_VIRTUAL_DISK_VERSION_2;
    params.Anonymous.Version2.GetInfoOnly = 1;
    let path_w = wide_path(path);
    // A machine opening its disk (or one just made) holds it alone for a moment.
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let mut handle: HANDLE = std::ptr::null_mut();
        let code = unsafe { OpenVirtualDisk(&any_type(), path_w.as_ptr(), VIRTUAL_DISK_ACCESS_NONE, OPEN_VIRTUAL_DISK_FLAG_NO_PARENTS, &params, &mut handle) };
        match win32(code, "open disk", path) {
            Ok(()) => return Ok(Handle(handle)),
            Err(e) if Instant::now() < until && e.contains("error 32)") => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(e),
        }
    }
}

/// The file a differencing disk builds on, as recorded in it (None for a disk without a parent). A disk that has a
/// parent but names no local file for it (only a relative, network or device path: a disk from a file someone else
/// made) is refused: opening it would make this PC look for its parent there.
pub fn parent_of(path: &Path) -> Result<Option<PathBuf>, String> {
    let disk = open_info(path)?;
    let mut buf = vec![0u64; 1024];
    let mut size = (buf.len() * 8) as u32;
    let info = buf.as_mut_ptr() as *mut GET_VIRTUAL_DISK_INFO;
    unsafe { (*info).Version = GET_VIRTUAL_DISK_INFO_PARENT_LOCATION };
    let code = unsafe { GetVirtualDiskInformation(disk.0, &mut size, info, std::ptr::null_mut()) };
    if code == ERROR_VHD_INVALID_TYPE {
        return Ok(None);
    }
    win32(code, "read parent of", path)?;
    unsafe {
        let loc = &(*info).Anonymous.ParentLocation;
        let start = loc.ParentLocationBuffer.as_ptr();
        let max = (size as usize).saturating_sub(start as usize - info as usize) / 2;
        match absolute_entry(std::slice::from_raw_parts(start, max)) {
            Some(p) => Ok(Some(p)),
            None => Err(format!("{} has a parent disk that isn't a file on this PC", path.display())),
        }
    }
}

// The location list holds the stored relative and absolute paths, null-separated, in no promised order. Only a local
// absolute path counts: a drive path or a volume path, never a network (UNC) or device path.
fn absolute_entry(list: &[u16]) -> Option<PathBuf> {
    let end = list.windows(2).position(|w| w == [0, 0]).map_or(list.len(), |i| i + 1);
    let local = |s: &str| {
        let rest = s.strip_prefix(r"\\?\").unwrap_or(s);
        let b = rest.as_bytes();
        let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
        drive || (s.starts_with(r"\\?\") && rest.to_ascii_lowercase().starts_with("volume{"))
    };
    list[..end].split(|&c| c == 0).map(String::from_utf16_lossy).find(|s| local(s)).map(PathBuf::from)
}

/// The disk's virtual size (what Windows inside sees) and the bytes its file takes now.
pub fn size_of(path: &Path) -> Result<(u64, u64), String> {
    let disk = open_info(path)?;
    let mut info: GET_VIRTUAL_DISK_INFO = unsafe { std::mem::zeroed() };
    info.Version = GET_VIRTUAL_DISK_INFO_SIZE;
    let mut size = std::mem::size_of::<GET_VIRTUAL_DISK_INFO>() as u32;
    let code = unsafe { GetVirtualDiskInformation(disk.0, &mut size, &mut info, std::ptr::null_mut()) };
    win32(code, "read size of", path)?;
    let s = unsafe { info.Anonymous.Size };
    Ok((s.VirtualSize, s.PhysicalSize))
}

/// Grows a disk's virtual size (the partition inside is grown separately).
pub fn resize(path: &Path, new_size: u64) -> Result<(), String> {
    let disk = open(path, VIRTUAL_DISK_ACCESS_ALL, OPEN_VIRTUAL_DISK_FLAG_NONE)?;
    let mut params: RESIZE_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
    params.Version = RESIZE_VIRTUAL_DISK_VERSION_1;
    params.Anonymous.Version1.NewSize = new_size;
    let code = unsafe { ResizeVirtualDisk(disk.0, RESIZE_VIRTUAL_DISK_FLAG_NONE, &params, std::ptr::null()) };
    win32(code, "resize", path)
}

/// A finished merge. `child_left` says why the merged child is still there (it was held open): the parent holds
/// everything either way, and the child was pointed at it again as an empty layer when `relinked`.
pub struct Merged {
    pub parent: PathBuf,
    pub child_left: Option<String>,
    pub relinked: bool,
}

/// Writes everything a differencing disk holds into its parent and deletes the differencing disk, like Merge-VHD.
/// An Err means nothing was merged.
pub fn merge_into_parent(child: &Path) -> Result<Merged, String> {
    let parent = parent_of(child)?.ok_or_else(|| format!("{} has no parent to merge into", child.display()))?;
    {
        let mut open_params: OPEN_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
        open_params.Version = OPEN_VIRTUAL_DISK_VERSION_1;
        // The child and its parent are written to.
        open_params.Anonymous.Version1.RWDepth = 2;
        let path_w = wide_path(child);
        let mut handle: HANDLE = std::ptr::null_mut();
        let code = unsafe { OpenVirtualDisk(&any_type(), path_w.as_ptr(), VIRTUAL_DISK_ACCESS_METAOPS | VIRTUAL_DISK_ACCESS_GET_INFO, OPEN_VIRTUAL_DISK_FLAG_NONE, &open_params, &mut handle) };
        win32(code, "open for merge", child)?;
        let disk = Handle(handle);
        let mut params: MERGE_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
        params.Version = MERGE_VIRTUAL_DISK_VERSION_1;
        params.Anonymous.Version1.MergeDepth = MERGE_VIRTUAL_DISK_DEFAULT_MERGE_DEPTH;
        let code = unsafe { MergeVirtualDisk(disk.0, MERGE_VIRTUAL_DISK_FLAG_NONE, &params, std::ptr::null()) };
        win32(code, "merge", child)?;
    }
    // The parent holds everything now. A child that can't be deleted (a handle still open for a moment) is pointed at
    // its merged parent again, so it stays a valid, empty layer instead of a broken one.
    match remove_retrying(child, Duration::from_secs(5)) {
        Ok(()) => Ok(Merged { parent, child_left: None, relinked: false }),
        Err(e) => {
            let relinked = set_parent(child, &parent).is_ok();
            Ok(Merged { parent, child_left: Some(format!("{}: {e}", child.display())), relinked })
        }
    }
}

/// Deletes a file, trying again for `wait` while something holds it open.
pub fn remove_retrying(path: &Path, wait: Duration) -> std::io::Result<()> {
    let until = Instant::now() + wait;
    loop {
        match std::fs::remove_file(path) {
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(250)),
            r => return r,
        }
    }
}

/// The DataWriteGuid in a VHDX's current header: the id a child records to know its parent is unchanged.
fn data_write_guid(path: &Path) -> Result<GUID, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut best: Option<(u64, [u8; 16])> = None;
    for offset in [64 * 1024u64, 128 * 1024] {
        let mut h = [0u8; 48];
        f.seek(SeekFrom::Start(offset)).and_then(|_| f.read_exact(&mut h)).map_err(|e| format!("read {}: {e}", path.display()))?;
        if &h[0..4] != b"head" {
            continue;
        }
        let seq = u64::from_le_bytes(h[8..16].try_into().unwrap());
        if best.is_none_or(|(s, _)| seq > s) {
            best = Some((seq, h[32..48].try_into().unwrap()));
        }
    }
    let (_, g) = best.ok_or_else(|| format!("{} is not a VHDX", path.display()))?;
    Ok(GUID {
        data1: u32::from_le_bytes(g[0..4].try_into().unwrap()),
        data2: u16::from_le_bytes(g[4..6].try_into().unwrap()),
        data3: u16::from_le_bytes(g[6..8].try_into().unwrap()),
        data4: g[8..16].try_into().unwrap(),
    })
}

/// Points a differencing disk at another parent with the same content (a point merged into the next one, a renamed
/// folder): the link is rewritten to the new file and its current id, like Set-VHD -ParentPath -IgnoreIdMismatch.
pub fn set_parent(child: &Path, parent: &Path) -> Result<(), String> {
    let linkage = data_write_guid(parent)?;
    let mut open_params: OPEN_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
    open_params.Version = OPEN_VIRTUAL_DISK_VERSION_2;
    let path_w = wide_path(child);
    let mut handle: HANDLE = std::ptr::null_mut();
    let code = unsafe { OpenVirtualDisk(&any_type(), path_w.as_ptr(), VIRTUAL_DISK_ACCESS_NONE, OPEN_VIRTUAL_DISK_FLAG_NO_PARENTS, &open_params, &mut handle) };
    win32(code, "open to set the parent of", child)?;
    let disk = Handle(handle);
    // The locator takes the parent relative to the child's folder; the absolute path is then set on its own (that call
    // checks the id, which now matches).
    let full = std::fs::canonicalize(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let child_dir = std::fs::canonicalize(child).map_err(|e| format!("{}: {e}", child.display()))?.parent().map(Path::to_path_buf).unwrap_or_default();
    let relative = relative_to(&child_dir, &full).ok_or_else(|| format!("{} and {} are on different volumes", child.display(), parent.display()))?;
    let relative_w = wide_path(&relative);
    let mut info: SET_VIRTUAL_DISK_INFO = unsafe { std::mem::zeroed() };
    info.Version = SET_VIRTUAL_DISK_INFO_PARENT_LOCATOR;
    info.Anonymous.ParentLocator = SET_VIRTUAL_DISK_INFO_0_0 { LinkageId: linkage, ParentFilePath: relative_w.as_ptr() };
    win32(unsafe { SetVirtualDiskInformation(disk.0, &info) }, "set the parent of", child)?;
    let plain = full.to_string_lossy();
    let absolute_w = wide(plain.strip_prefix(r"\\?\").unwrap_or(&plain));
    let mut info: SET_VIRTUAL_DISK_INFO = unsafe { std::mem::zeroed() };
    info.Version = SET_VIRTUAL_DISK_INFO_PARENT_PATH;
    info.Anonymous.ParentFilePath = absolute_w.as_ptr();
    win32(unsafe { SetVirtualDiskInformation(disk.0, &info) }, "set the parent path of", child)
}

/// `target` relative to the folder `from` (both canonical), as `.\x` or `..\..\x`; None across volumes.
fn relative_to(from: &Path, target: &Path) -> Option<PathBuf> {
    let a: Vec<_> = from.components().collect();
    let b: Vec<_> = target.components().collect();
    if a.first() != b.first() {
        return None;
    }
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out = PathBuf::new();
    if common == a.len() {
        out.push(".");
    }
    for _ in common..a.len() {
        out.push("..");
    }
    for c in &b[common..] {
        out.push(c.as_os_str());
    }
    Some(out)
}

fn compact_once(path: &Path) -> Result<(), String> {
    let disk = open(path, VIRTUAL_DISK_ACCESS_METAOPS, OPEN_VIRTUAL_DISK_FLAG_NONE)?;
    let mut params: COMPACT_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
    params.Version = COMPACT_VIRTUAL_DISK_VERSION_1;
    let code = unsafe { CompactVirtualDisk(disk.0, COMPACT_VIRTUAL_DISK_FLAG_NONE, &params, std::ptr::null()) };
    win32(code, "compact", path)
}

/// Gives back the blocks Windows inside no longer uses, like Optimize-VHD: attached read-only the compaction reads
/// NTFS's free space, then detached it returns the emptied blocks to the host.
pub fn compact(path: &Path) -> Result<(), String> {
    {
        let attached = attach_with(path, true, VIRTUAL_DISK_ACCESS_METAOPS)?;
        let _ = attached.volumes(Duration::from_secs(10));
        let mut params: COMPACT_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
        params.Version = COMPACT_VIRTUAL_DISK_VERSION_1;
        let code = unsafe { CompactVirtualDisk(attached.disk.0, COMPACT_VIRTUAL_DISK_FLAG_NONE, &params, std::ptr::null()) };
        win32(code, "compact (attached)", path)?;
    }
    compact_once(path)
}

/// A disk attached to this PC without a drive letter, detached when dropped.
pub struct Attached {
    disk: Handle,
    pub physical: String,
    pub number: u32,
}

impl Attached {
    /// Volume paths (`\\?\Volume{...}\`) on this disk; they appear a moment after attaching.
    pub fn volumes(&self, wait: Duration) -> Vec<String> {
        let until = Instant::now() + wait;
        loop {
            let found = volumes_on_disk(self.number);
            if !found.is_empty() || Instant::now() >= until {
                return found;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// The volume that holds Windows (`Windows\System32\config\SOFTWARE`), for changes made with the machine off.
    /// A disk a guest has run is guest-controlled: its junctions and symlinks can point at host paths, so writes into
    /// it must refuse reparse points along the way.
    pub fn windows_volume(&self, wait: Duration) -> Option<String> {
        // Small partitions (EFI, recovery) usually mount first: keep looking until Windows' own volume is there.
        self.volume_with(Path::new(r"Windows\System32\config\SOFTWARE"), wait)
    }

    /// The volume on this disk that has the file `relative`, waiting up to `wait` for the volumes to mount. Checked by
    /// handle: a guest's link on the way (to a network share or a pipe) is never followed.
    pub fn volume_with(&self, relative: &Path, wait: Duration) -> Option<String> {
        let until = Instant::now() + wait;
        loop {
            let found = volumes_on_disk(self.number).into_iter().find(|v| super::safe::is_file(Path::new(v), relative));
            if found.is_some() || Instant::now() >= until {
                return found;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        unsafe { DetachVirtualDisk(self.disk.0, DETACH_VIRTUAL_DISK_FLAG_NONE, 0) };
    }
}

pub fn attach(path: &Path, read_only: bool) -> Result<Attached, String> {
    attach_with(path, read_only, 0)
}

fn attach_with(path: &Path, read_only: bool, extra: VIRTUAL_DISK_ACCESS_MASK) -> Result<Attached, String> {
    let access = if read_only {
        VIRTUAL_DISK_ACCESS_ATTACH_RO | VIRTUAL_DISK_ACCESS_DETACH | VIRTUAL_DISK_ACCESS_GET_INFO | extra
    } else {
        VIRTUAL_DISK_ACCESS_ALL
    };
    // A disk another tool just let go of (Windows' own mount, a machine that just stopped) stays busy a moment.
    let until = Instant::now() + Duration::from_secs(10);
    let disk = loop {
        match open(path, access, OPEN_VIRTUAL_DISK_FLAG_NONE) {
            Ok(d) => break d,
            Err(e) if Instant::now() < until && (e.contains("error 5)") || e.contains("error 32)")) => std::thread::sleep(Duration::from_millis(250)),
            Err(e) => return Err(e),
        }
    };
    let mut params: ATTACH_VIRTUAL_DISK_PARAMETERS = unsafe { std::mem::zeroed() };
    params.Version = ATTACH_VIRTUAL_DISK_VERSION_1;
    let mut flags = ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER;
    if read_only {
        flags |= ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY;
    }
    let code = unsafe { AttachVirtualDisk(disk.0, std::ptr::null_mut(), flags, 0, &params, std::ptr::null()) };
    win32(code, "attach", path)?;
    let mut buf = [0u16; 260];
    let mut bytes = (buf.len() * 2) as u32;
    let code = unsafe { GetVirtualDiskPhysicalPath(disk.0, &mut bytes, buf.as_mut_ptr()) };
    if code != ERROR_SUCCESS {
        unsafe { DetachVirtualDisk(disk.0, DETACH_VIRTUAL_DISK_FLAG_NONE, 0) };
        return Err(format!("physical path of {}: Windows error {code}", path.display()));
    }
    let physical = String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]);
    let Some(number) = disk_number(&physical) else {
        unsafe { DetachVirtualDisk(disk.0, DETACH_VIRTUAL_DISK_FLAG_NONE, 0) };
        return Err(format!("unexpected disk path {physical}"));
    };
    Ok(Attached { disk, physical, number })
}

fn disk_number(physical: &str) -> Option<u32> {
    let upper = physical.to_ascii_uppercase();
    upper.strip_prefix(r"\\.\PHYSICALDRIVE")?.parse().ok()
}

fn volumes_on_disk(number: u32) -> Vec<String> {
    let mut out = Vec::new();
    let mut name = [0u16; 64];
    unsafe {
        let find = FindFirstVolumeW(name.as_mut_ptr(), name.len() as u32);
        if find == INVALID_HANDLE_VALUE {
            return out;
        }
        loop {
            let vol = String::from_utf16_lossy(&name[..name.iter().position(|&c| c == 0).unwrap_or(0)]);
            if volume_disk(&vol) == Some(number) {
                out.push(vol);
            }
            if FindNextVolumeW(find, name.as_mut_ptr(), name.len() as u32) == 0 {
                break;
            }
        }
        FindVolumeClose(find);
    }
    out
}

fn volume_disk(volume: &str) -> Option<u32> {
    let device = wide(volume.trim_end_matches('\\'));
    unsafe {
        let h = CreateFileW(device.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let h = Handle(h);
        let mut extents: VOLUME_DISK_EXTENTS = std::mem::zeroed();
        let mut returned = 0u32;
        let ok = DeviceIoControl(h.0, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, std::ptr::null(), 0,
            (&mut extents as *mut VOLUME_DISK_EXTENTS).cast(), std::mem::size_of::<VOLUME_DISK_EXTENTS>() as u32, &mut returned, std::ptr::null_mut());
        (ok != 0 && extents.NumberOfDiskExtents >= 1).then(|| extents.Extents[0].DiskNumber)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_location_prefers_an_absolute_path() {
        let list: Vec<u16> = ".\\base.vhdx\0C:\\GpuVM\\base.vhdx\0\0".encode_utf16().collect();
        assert_eq!(absolute_entry(&list), Some(PathBuf::from(r"C:\GpuVM\base.vhdx")));
        let unc: Vec<u16> = "\\\\?\\Volume{1}\\base.vhdx\0\0".encode_utf16().collect();
        assert_eq!(absolute_entry(&unc), Some(PathBuf::from(r"\\?\Volume{1}\base.vhdx")));
        let none: Vec<u16> = ".\\base.vhdx\0\0".encode_utf16().collect();
        assert_eq!(absolute_entry(&none), None);
        // Network and device paths never count as a parent on this PC.
        for remote in ["\\\\attacker\\share\\p.vhdx", "\\\\?\\UNC\\attacker\\share\\p.vhdx", "\\\\.\\C:\\p.vhdx", "C:p.vhdx"] {
            let list: Vec<u16> = format!("{remote}\0\0").encode_utf16().collect();
            assert_eq!(absolute_entry(&list), None, "{remote}");
        }
        let long: Vec<u16> = "\\\\?\\C:\\GpuVM\\base.vhdx\0\0".encode_utf16().collect();
        assert_eq!(absolute_entry(&long), Some(PathBuf::from(r"\\?\C:\GpuVM\base.vhdx")));
    }

    #[test]
    fn disk_number_ignores_case() {
        assert_eq!(disk_number(r"\\.\PhysicalDrive3"), Some(3));
        assert_eq!(disk_number(r"\\.\PHYSICALDRIVE12"), Some(12));
        assert_eq!(disk_number(r"\\.\CdRom0"), None);
    }
}

#[cfg(test)]
mod live {
    use super::*;

    struct Gone(PathBuf);

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    // Needs an elevated shell; run with `cargo test -- --ignored hcs`.
    #[test]
    #[ignore]
    fn hcs_disks_create_chain_and_attach() {
        let dir = std::env::temp_dir().join(format!("gpuvm-disk-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _gone = Gone(dir.clone());
        let (base, child) = (dir.join("base.vhdx"), dir.join("child.vhdx"));
        create_dynamic(&base, 64 << 20).unwrap();
        create_differencing(&child, &base).unwrap();
        assert_eq!(parent_of(&base).unwrap(), None);
        let parent = parent_of(&child).unwrap().expect("child has a parent");
        assert_eq!(std::fs::canonicalize(&parent).unwrap(), std::fs::canonicalize(&base).unwrap());
        {
            let attached = attach(&child, true).unwrap();
            assert!(attached.physical.to_uppercase().starts_with(r"\\.\PHYSICALDRIVE"));
            assert!(attached.volumes(Duration::from_millis(500)).is_empty(), "a blank disk has no volume");
            // Its information can still be read while it is attached (the module asks for it while a disk is mounted).
            assert!(parent_of(&child).unwrap().is_some());
            assert_eq!(size_of(&child).unwrap().0, 64 << 20);
        }
        assert!(attach(&child, false).is_ok(), "detached on drop, so it can be attached again");
        assert_eq!(size_of(&base).unwrap().0, 64 << 20);
        resize(&base, 128 << 20).unwrap();
        assert_eq!(size_of(&base).unwrap().0, 128 << 20);
    }

    // A restore point deleted in the middle of a chain: base <- p1 <- p2 <- top; p2 merges into p1, p1 takes p2's
    // name, and top is pointed at it again. The chain must still open.
    #[test]
    #[ignore]
    fn hcs_disks_merge_and_reparent() {
        let dir = std::env::temp_dir().join(format!("gpuvm-disk-merge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _gone = Gone(dir.clone());
        let [base, p1, p2, top] = ["base", "p1", "p2", "top"].map(|n| dir.join(format!("{n}.vhdx")));
        create_dynamic(&base, 64 << 20).unwrap();
        create_differencing(&p1, &base).unwrap();
        create_differencing(&p2, &p1).unwrap();
        create_differencing(&top, &p2).unwrap();
        let merged = merge_into_parent(&p2).unwrap();
        assert!(merged.child_left.is_none());
        assert_eq!(std::fs::canonicalize(&merged.parent).unwrap(), std::fs::canonicalize(&p1).unwrap());
        assert!(!p2.exists(), "the merged disk is deleted");
        assert!(attach(&top, true).is_err(), "top's parent is gone");
        std::fs::rename(&p1, &p2).unwrap();
        set_parent(&top, &p2).unwrap();
        let now = parent_of(&top).unwrap().unwrap();
        assert_eq!(std::fs::canonicalize(&now).unwrap_or_else(|e| panic!("{now:?}: {e}")), std::fs::canonicalize(&p2).unwrap());
        drop(attach(&top, true).expect("the chain opens again"));
        compact(&base).expect("a blank disk compacts");
    }

    // GPUVM_TEST_LAYER = the newest layer of a GpuVM template; a throwaway child is attached, never the layer itself.
    #[test]
    #[ignore]
    fn hcs_disks_find_windows_in_a_template_copy() {
        let Ok(layer) = std::env::var("GPUVM_TEST_LAYER") else { panic!("set GPUVM_TEST_LAYER") };
        let dir = std::env::temp_dir().join(format!("gpuvm-disk-test-win-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _gone = Gone(dir.clone());
        let child = dir.join("copy.vhdx");
        create_differencing(&child, Path::new(&layer)).unwrap();
        let found = {
            let attached = attach(&child, true).unwrap();
            attached.windows_volume(Duration::from_secs(10))
        };
        let volume = found.expect("a Windows volume");
        assert!(volume.starts_with(r"\\?\Volume{"), "{volume}");
    }
}

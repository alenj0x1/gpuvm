//! VHDX files through virtdisk.dll, which every Windows edition has (New-VHD and Mount-VHD need Hyper-V's module).

use std::os::windows::io::{AsRawHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::Vhd::*;

use super::platform::{CloseHandle, GetVirtualDiskInformation, OpenVirtualDisk};
use crate::core::volume::{extent, physical_path};
use crate::win::{volume_names, wide, wide_path, zeroed};

const VENDOR_MICROSOFT: GUID = GUID::from_u128(0xec984aec_a0f9_47e9_901f_71415a66345b);

fn vhdx() -> VIRTUAL_STORAGE_TYPE {
    VIRTUAL_STORAGE_TYPE { DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_VHDX, VendorId: VENDOR_MICROSOFT }
}

fn any_type() -> VIRTUAL_STORAGE_TYPE {
    VIRTUAL_STORAGE_TYPE { DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_UNKNOWN, VendorId: GUID::from_u128(0) }
}

fn failure(code: u32, what: &str, path: &Path) -> String {
    format!("{what} {}: {} (Windows error {code})", path.display(), std::io::Error::from_raw_os_error(code as i32))
}

fn win32(code: u32, what: &str, path: &Path) -> Result<(), String> {
    if code == ERROR_SUCCESS { Ok(()) } else { Err(failure(code, what, path)) }
}

/// An open virtual disk. Closed through platform.rs, unlike win::Handle: the tests' platform has disks of its own.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: opened by the call that gave it, owned by this value and closed once.
        unsafe { CloseHandle(self.0) };
    }
}

impl AsRawHandle for Handle {
    fn as_raw_handle(&self) -> RawHandle {
        self.0
    }
}

impl Handle {
    /// Takes the disk off this PC, if it is attached.
    fn detach(&self) {
        // SAFETY: an open disk and plain values.
        unsafe { DetachVirtualDisk(self.0, DETACH_VIRTUAL_DISK_FLAG_NONE, 0) };
    }

    fn compact(&self) -> u32 {
        let mut params: COMPACT_VIRTUAL_DISK_PARAMETERS = zeroed();
        params.Version = COMPACT_VIRTUAL_DISK_VERSION_1;
        // SAFETY: an open disk and version 1 of the parameters; without an OVERLAPPED it ends before returning.
        unsafe { CompactVirtualDisk(self.0, COMPACT_VIRTUAL_DISK_FLAG_NONE, &params, std::ptr::null()) }
    }
}

/// Opens a disk with these parameters (Windows' own without them), or says Windows' error.
fn open_with(path: &Path, access: VIRTUAL_DISK_ACCESS_MASK, flags: OPEN_VIRTUAL_DISK_FLAG, params: Option<&OPEN_VIRTUAL_DISK_PARAMETERS>) -> Result<Handle, u32> {
    let mut handle: HANDLE = std::ptr::null_mut();
    let params = params.map_or(std::ptr::null(), std::ptr::from_ref);
    // SAFETY: a type, a NUL-terminated path and parameters or null, all alive during the call. Versions 1 and 2 of the
    // parameters, the ones used here, are only numbers.
    let code = unsafe { OpenVirtualDisk(&any_type(), wide_path(path).as_ptr(), access, flags, params, &mut handle) };
    if code == ERROR_SUCCESS { Ok(Handle(handle)) } else { Err(code) }
}

fn create(path: &Path, size_bytes: u64, parent: Option<&Path>) -> Result<(), String> {
    create_from(path, size_bytes, parent, None)
}

fn create_from(path: &Path, size_bytes: u64, parent: Option<&Path>, source: Option<&Path>) -> Result<(), String> {
    let parent_w = parent.map(wide_path);
    let source_w = source.map(wide_path);
    let mut params: CREATE_VIRTUAL_DISK_PARAMETERS = zeroed();
    params.Version = CREATE_VIRTUAL_DISK_VERSION_2;
    params.Anonymous.Version2 = CREATE_VIRTUAL_DISK_PARAMETERS_0_1 {
        UniqueId: GUID::from_u128(0),
        MaximumSize: if parent.is_some() { 0 } else { size_bytes },
        BlockSizeInBytes: 0,
        SectorSizeInBytes: 0,
        PhysicalSectorSizeInBytes: 0,
        ParentPath: parent_w.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
        SourcePath: source_w.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
        OpenFlags: OPEN_VIRTUAL_DISK_FLAG_NONE,
        // Unknown, all zeros, whether there is a parent and a source or not.
        ParentVirtualStorageType: any_type(),
        SourceVirtualStorageType: any_type(),
        ResiliencyGuid: GUID::from_u128(0),
    };
    let mut handle: HANDLE = std::ptr::null_mut();
    // SAFETY: a type, NUL-terminated paths and version 2 of the parameters, all alive during the call.
    let code = unsafe {
        CreateVirtualDisk(&vhdx(), wide_path(path).as_ptr(), VIRTUAL_DISK_ACCESS_NONE, std::ptr::null_mut(), CREATE_VIRTUAL_DISK_FLAG_NONE, 0, &params, std::ptr::null(), &mut handle)
    };
    win32(code, "create disk", path)?;
    drop(Handle(handle));
    Ok(())
}

/// Takes a disk off this PC if something left it attached (Dismount-VHD); a disk that isn't attached stays as it is.
pub fn detach(path: &Path) {
    if let Ok(disk) = open_with(path, VIRTUAL_DISK_ACCESS_DETACH, OPEN_VIRTUAL_DISK_FLAG_NONE, None) {
        disk.detach();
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
    let mut params: OPEN_VIRTUAL_DISK_PARAMETERS = zeroed();
    params.Version = OPEN_VIRTUAL_DISK_VERSION_1;
    params.Anonymous.Version1.RWDepth = 1;
    open_with(path, access, flags, Some(&params)).map_err(|code| failure(code, "open disk", path))
}

/// Opens a disk only to read its information: this works while the disk is in use (attached on this PC, or by a
/// running machine), where an ordinary open is refused.
fn open_info(path: &Path) -> Result<Handle, String> {
    let mut params: OPEN_VIRTUAL_DISK_PARAMETERS = zeroed();
    params.Version = OPEN_VIRTUAL_DISK_VERSION_2;
    params.Anonymous.Version2.GetInfoOnly = 1;
    // A machine opening its disk (or one just made) holds it alone for a moment.
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        match open_with(path, VIRTUAL_DISK_ACCESS_NONE, OPEN_VIRTUAL_DISK_FLAG_NO_PARENTS, Some(&params)) {
            Err(ERROR_SHARING_VIOLATION) if Instant::now() < until => std::thread::sleep(Duration::from_millis(200)),
            opened => return opened.map_err(|code| failure(code, "open disk", path)),
        }
    }
}

/// The file a differencing disk builds on, as recorded in it (None for a disk without a parent). A disk that has a
/// parent but names no local file for it (only a relative, network or device path: a disk from a file someone else
/// made) is refused: opening it would make this PC look for its parent there.
pub fn parent_of(path: &Path) -> Result<Option<PathBuf>, String> {
    let disk = open_info(path)?;
    // The structure and, after it, room for the list of paths it ends with; as u64, so it is aligned.
    let mut buf = vec![0u64; 1024];
    let mut size = (buf.len() * 8) as u32;
    let info = buf.as_mut_ptr().cast::<GET_VIRTUAL_DISK_INFO>();
    // SAFETY: inside the buffer, which is longer than the structure and aligned for it.
    unsafe { (*info).Version = GET_VIRTUAL_DISK_INFO_PARENT_LOCATION };
    // SAFETY: an open disk and that structure, with the size of the whole buffer.
    let code = unsafe { GetVirtualDiskInformation(disk.0, &mut size, info, std::ptr::null_mut()) };
    if code == ERROR_VHD_INVALID_TYPE {
        return Ok(None);
    }
    win32(code, "read parent of", path)?;
    match absolute_entry(&parent_list(&buf, size as usize)) {
        Some(p) => Ok(Some(p)),
        None => Err(format!("{} has a parent disk that isn't a file on this PC", path.display())),
    }
}

// The list of paths a GET_VIRTUAL_DISK_INFO of `size` bytes ends with, never past the buffer whatever the size says.
fn parent_list(buf: &[u64], size: usize) -> Vec<u16> {
    let start = std::mem::offset_of!(GET_VIRTUAL_DISK_INFO, Anonymous) + std::mem::offset_of!(GET_VIRTUAL_DISK_INFO_0_1, ParentLocationBuffer);
    let units = buf.iter().flat_map(|word| [*word as u16, (word >> 16) as u16, (word >> 32) as u16, (word >> 48) as u16]);
    units.take(size / 2).skip(start / 2).collect()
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
    let mut info: GET_VIRTUAL_DISK_INFO = zeroed();
    info.Version = GET_VIRTUAL_DISK_INFO_SIZE;
    let mut size = std::mem::size_of::<GET_VIRTUAL_DISK_INFO>() as u32;
    // SAFETY: an open disk and a structure of ours with its size.
    let code = unsafe { GetVirtualDiskInformation(disk.0, &mut size, &mut info, std::ptr::null_mut()) };
    win32(code, "read size of", path)?;
    // SAFETY: the part of the union this version fills; all of them are only numbers.
    let s = unsafe { info.Anonymous.Size };
    Ok((s.VirtualSize, s.PhysicalSize))
}

/// Grows a disk's virtual size (the partition inside is grown separately).
pub fn resize(path: &Path, new_size: u64) -> Result<(), String> {
    let disk = open(path, VIRTUAL_DISK_ACCESS_ALL, OPEN_VIRTUAL_DISK_FLAG_NONE)?;
    let mut params: RESIZE_VIRTUAL_DISK_PARAMETERS = zeroed();
    params.Version = RESIZE_VIRTUAL_DISK_VERSION_1;
    params.Anonymous.Version1.NewSize = new_size;
    // SAFETY: an open disk and version 1 of the parameters; without an OVERLAPPED it ends before returning.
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
        let mut open_params: OPEN_VIRTUAL_DISK_PARAMETERS = zeroed();
        open_params.Version = OPEN_VIRTUAL_DISK_VERSION_1;
        // The child and its parent are written to.
        open_params.Anonymous.Version1.RWDepth = 2;
        let disk = open_with(child, VIRTUAL_DISK_ACCESS_METAOPS | VIRTUAL_DISK_ACCESS_GET_INFO, OPEN_VIRTUAL_DISK_FLAG_NONE, Some(&open_params))
            .map_err(|code| failure(code, "open for merge", child))?;
        let mut params: MERGE_VIRTUAL_DISK_PARAMETERS = zeroed();
        params.Version = MERGE_VIRTUAL_DISK_VERSION_1;
        params.Anonymous.Version1.MergeDepth = MERGE_VIRTUAL_DISK_DEFAULT_MERGE_DEPTH;
        // SAFETY: an open disk and version 1 of the parameters; without an OVERLAPPED it ends before returning.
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
    let mut open_params: OPEN_VIRTUAL_DISK_PARAMETERS = zeroed();
    open_params.Version = OPEN_VIRTUAL_DISK_VERSION_2;
    let disk = open_with(child, VIRTUAL_DISK_ACCESS_NONE, OPEN_VIRTUAL_DISK_FLAG_NO_PARENTS, Some(&open_params)).map_err(|code| failure(code, "open to set the parent of", child))?;
    // The locator takes the parent relative to the child's folder; the absolute path is then set on its own (that call
    // checks the id, which now matches).
    let full = std::fs::canonicalize(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let child_dir = std::fs::canonicalize(child).map_err(|e| format!("{}: {e}", child.display()))?.parent().map(Path::to_path_buf).unwrap_or_default();
    let relative = relative_to(&child_dir, &full).ok_or_else(|| format!("{} and {} are on different volumes", child.display(), parent.display()))?;
    let relative_w = wide_path(&relative);
    let mut info: SET_VIRTUAL_DISK_INFO = zeroed();
    info.Version = SET_VIRTUAL_DISK_INFO_PARENT_LOCATOR;
    info.Anonymous.ParentLocator = SET_VIRTUAL_DISK_INFO_0_0 { LinkageId: linkage, ParentFilePath: relative_w.as_ptr() };
    // SAFETY: an open disk, and a structure that points at a NUL-terminated path, both alive during the call.
    win32(unsafe { SetVirtualDiskInformation(disk.0, &info) }, "set the parent of", child)?;
    let plain = full.to_string_lossy();
    let absolute_w = wide(plain.strip_prefix(r"\\?\").unwrap_or(&plain));
    let mut info: SET_VIRTUAL_DISK_INFO = zeroed();
    info.Version = SET_VIRTUAL_DISK_INFO_PARENT_PATH;
    info.Anonymous.ParentFilePath = absolute_w.as_ptr();
    // SAFETY: as above.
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
    win32(disk.compact(), "compact", path)
}

/// Gives back the blocks Windows inside no longer uses, like Optimize-VHD: attached read-only the compaction reads
/// NTFS's free space, then detached it returns the emptied blocks to the host.
pub fn compact(path: &Path) -> Result<(), String> {
    {
        let attached = attach_with(path, true, VIRTUAL_DISK_ACCESS_METAOPS)?;
        let _ = attached.volumes(Duration::from_secs(10));
        win32(attached.disk.compact(), "compact (attached)", path)?;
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
        self.disk.detach();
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
    let mut params: ATTACH_VIRTUAL_DISK_PARAMETERS = zeroed();
    params.Version = ATTACH_VIRTUAL_DISK_VERSION_1;
    let mut flags = ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER;
    if read_only {
        flags |= ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY;
    }
    // SAFETY: an open disk, no descriptor of its own and version 1 of the parameters.
    let code = unsafe { AttachVirtualDisk(disk.0, std::ptr::null_mut(), flags, 0, &params, std::ptr::null()) };
    win32(code, "attach", path)?;
    // From here on, dropping it detaches the disk.
    let mut attached = Attached { disk, physical: String::new(), number: 0 };
    attached.physical = physical_path(&attached.disk).map_err(|code| format!("physical path of {}: Windows error {code}", path.display()))?;
    attached.number = disk_number(&attached.physical).ok_or_else(|| format!("unexpected disk path {}", attached.physical))?;
    Ok(attached)
}

pub fn disk_number(physical: &str) -> Option<u32> {
    let upper = physical.to_ascii_uppercase();
    upper.strip_prefix(r"\\.\PHYSICALDRIVE")?.parse().ok()
}

fn volumes_on_disk(number: u32) -> Vec<String> {
    volume_names().into_iter().filter(|v| extent(v).is_some_and(|e| e.DiskNumber == number)).collect()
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
    fn a_parent_s_list_is_read_from_its_place_and_never_past_the_buffer() {
        let mut units = [0u16; 32];
        units[6..15].copy_from_slice(&"C:\\p.vhdx".encode_utf16().take(9).collect::<Vec<_>>());
        let buf: Vec<u64> = units.chunks(4).map(|c| c.iter().rev().fold(0, |w, u| w << 16 | u64::from(*u))).collect();
        assert_eq!(parent_list(&buf, 64), units[6..]);
        assert_eq!(parent_list(&buf, 20), units[6..10]);
        assert_eq!(parent_list(&buf, 1 << 20), units[6..], "a size larger than the buffer");
        assert!(parent_list(&buf, 4).is_empty(), "a size smaller than the structure");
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

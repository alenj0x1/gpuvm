// Disks attached on this PC: a GPT layout written from scratch, volumes formatted, and mounted on admin-only folders
// (a drive letter only for bcdboot, which takes nothing else: Explorer, the indexer and AutoPlay don't open them).

use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::Storage::Vhd::*;
use windows_sys::Win32::System::Ioctl::*;
use windows_sys::Win32::System::IO::DeviceIoControl;

use crate::win::{create_file, volume_names, wide, wide_path, zeroed, Handle, Zeroed};

pub const GPT_EFI: GUID = GUID::from_u128(0xc12a7328_f81f_11d2_ba4b_00a0c93ec93b);
pub const GPT_MSR: GUID = GUID::from_u128(0xe3c9e316_0b5c_4db8_817d_f92df00215ae);
pub const GPT_BASIC: GUID = GUID::from_u128(0xebd0a0a2_b9e5_4433_87c0_68b6b72699c7);
const MB: i64 = 1 << 20;

fn new_guid() -> GUID {
    let b: [u8; 16] = crate::wire::random();
    GUID { data1: u32::from_le_bytes(b[0..4].try_into().unwrap()), data2: u16::from_le_bytes([b[4], b[5]]), data3: (u16::from_le_bytes([b[6], b[7]]) & 0x0fff) | 0x4000, data4: {
        let mut d: [u8; 8] = b[8..16].try_into().unwrap();
        d[0] = (d[0] & 0x3f) | 0x80;
        d
    } }
}

fn open_disk(number: u32) -> Result<Handle, String> {
    create_file(format!(r"\\.\PhysicalDrive{number}"), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, OPEN_EXISTING, 0)
        .map_err(|e| format!("open disk {number}: {e}"))
}

/// What a disk or a volume is asked with and answers with.
///
/// # Safety
/// Any bytes are a valid value: numbers and arrays of them, no references.
unsafe trait Plain {}
macro_rules! plain {
    ($($t:ty),*) => {
        // SAFETY: each one is a number, or a structure of numbers, arrays of them and unions of both.
        $(unsafe impl Plain for $t {})*
    };
}
plain!((), i64, CREATE_DISK, DISK_GEOMETRY, DISK_GROW_PARTITION, VOLUME_DISK_EXTENTS);
// SAFETY: the same: a disk's layout, written out below.
unsafe impl<const N: usize> Plain for Layout<N> {}

fn ioctl<I: Plain, O: Plain>(h: &Handle, code: u32, input: Option<&I>, output: Option<&mut O>, what: &str) -> Result<(), String> {
    let mut returned = 0u32;
    let (ip, il) = input.map_or((std::ptr::null(), 0), |i| ((i as *const I).cast(), std::mem::size_of::<I>() as u32));
    let (op, ol) = output.map_or((std::ptr::null_mut(), 0), |o| ((o as *mut O).cast(), std::mem::size_of::<O>() as u32));
    // SAFETY: an open handle, and structures of the callers' with their sizes, which hold any bytes Windows writes.
    if unsafe { DeviceIoControl(h.raw(), code, ip, il, op, ol, &mut returned, std::ptr::null_mut()) } == 0 {
        return Err(format!("{what}: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

pub struct Part {
    pub kind: GUID,
    // None takes the rest of the disk.
    pub bytes: Option<i64>,
}

// DRIVE_LAYOUT_INFORMATION_EX with room for N partitions; Windows refuses to read a disk that has more.
#[repr(C)]
struct Layout<const N: usize> {
    style: u32,
    count: u32,
    gpt: DRIVE_LAYOUT_INFORMATION_GPT,
    entries: [PARTITION_INFORMATION_EX; N],
}

// SAFETY: numbers and a union of numbers.
unsafe impl<const N: usize> Zeroed for Layout<N> {}

impl<const N: usize> Layout<N> {
    fn entries_mut(&mut self) -> &mut [PARTITION_INFORMATION_EX] {
        &mut self.entries[..(self.count as usize).min(N)]
    }

    fn entries(&self) -> &[PARTITION_INFORMATION_EX] {
        &self.entries[..(self.count as usize).min(N)]
    }
}

fn has_type(e: &PARTITION_INFORMATION_EX, kind: &GUID) -> bool {
    // SAFETY: a GPT partition's part of the union, and every part is only numbers.
    e.PartitionStyle == PARTITION_STYLE_GPT && same_guid(&unsafe { e.Anonymous.Gpt.PartitionType }, kind)
}

// Writes a new GPT on an empty attached disk with these partitions, 1 MB aligned; returns each one's starting offset.
pub fn partition_gpt<const N: usize>(number: u32, parts: [Part; N]) -> Result<Vec<i64>, String> {
    let disk = open_disk(number)?;
    let create = CREATE_DISK { PartitionStyle: PARTITION_STYLE_GPT, Anonymous: CREATE_DISK_0 { Gpt: CREATE_DISK_GPT { DiskId: new_guid(), MaxPartitionCount: 128 } } };
    ioctl::<_, ()>(&disk, IOCTL_DISK_CREATE_DISK, Some(&create), None, "initialize the disk")?;
    ioctl::<(), ()>(&disk, IOCTL_DISK_UPDATE_PROPERTIES, None, None, "refresh the disk")?;
    let mut current: Layout<4> = zeroed();
    ioctl::<(), _>(&disk, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, None, Some(&mut current), "read the disk's layout")?;
    let end = (current.gpt.StartingUsableOffset + current.gpt.UsableLength) / MB * MB;
    let mut layout: Layout<N> = zeroed();
    layout.style = PARTITION_STYLE_GPT as u32;
    layout.count = N as u32;
    layout.gpt = current.gpt;
    let mut offset = MB.max((current.gpt.StartingUsableOffset + MB - 1) / MB * MB);
    let mut starts = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        let length = p.bytes.unwrap_or(end - offset);
        if length <= 0 || offset + length > end {
            return Err("The disk is too small for its partitions.".into());
        }
        let e = &mut layout.entries[i];
        e.PartitionStyle = PARTITION_STYLE_GPT;
        e.StartingOffset = offset;
        e.PartitionLength = length;
        e.PartitionNumber = i as u32 + 1;
        e.RewritePartition = 1;
        e.Anonymous.Gpt = PARTITION_INFORMATION_GPT { PartitionType: p.kind, PartitionId: new_guid(), Attributes: 0, Name: [0; 36] };
        starts.push(offset);
        offset += (length + MB - 1) / MB * MB;
    }
    ioctl::<_, ()>(&disk, IOCTL_DISK_SET_DRIVE_LAYOUT_EX, Some(&layout), None, "write the disk's partitions")?;
    ioctl::<(), ()>(&disk, IOCTL_DISK_UPDATE_PROPERTIES, None, None, "refresh the disk")?;
    Ok(starts)
}

// Changes a partition's GPT type (EFI is made as a basic partition so it can be formatted and mounted).
pub fn set_partition_type(number: u32, start: i64, kind: GUID) -> Result<(), String> {
    let disk = open_disk(number)?;
    let mut layout: Layout<8> = zeroed();
    ioctl::<(), _>(&disk, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, None, Some(&mut layout), "read the disk's layout")?;
    let e = layout.entries_mut().iter_mut().find(|e| e.StartingOffset == start).ok_or("The partition wasn't found.")?;
    e.Anonymous.Gpt.PartitionType = kind;
    e.RewritePartition = 1;
    ioctl::<_, ()>(&disk, IOCTL_DISK_SET_DRIVE_LAYOUT_EX, Some(&layout), None, "change the partition's type")?;
    ioctl::<(), ()>(&disk, IOCTL_DISK_UPDATE_PROPERTIES, None, None, "refresh the disk")
}

/// Where a volume (`\\?\Volume{...}\`) that is whole on one disk is: which disk, where it starts and how long it is.
pub fn extent(volume: &str) -> Option<DISK_EXTENT> {
    let h = create_file(volume.trim_end_matches('\\'), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, OPEN_EXISTING, 0).ok()?;
    let mut extents: VOLUME_DISK_EXTENTS = zeroed();
    ioctl::<(), _>(&h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, None, Some(&mut extents), "extents").ok()?;
    (extents.NumberOfDiskExtents >= 1).then_some(extents.Extents[0])
}

/// The device of an attached virtual disk (`\\.\PhysicalDrive3`, `\\.\CDROM1`), or Windows' error.
pub fn physical_path(disk: &impl AsRawHandle) -> Result<String, u32> {
    let mut buf = [0u16; 260];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    // SAFETY: an open handle and a buffer of ours with its size in bytes.
    match unsafe { GetVirtualDiskPhysicalPath(disk.as_raw_handle(), &mut bytes, buf.as_mut_ptr()) } {
        ERROR_SUCCESS => Ok(text(&buf)),
        code => Err(code),
    }
}

fn text(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)])
}

// Volumes (\\?\Volume{...}\) on a disk with the byte offset where each starts, largest first.
pub fn volumes(number: u32) -> Vec<(String, i64, i64)> {
    let mut out: Vec<_> = volume_names()
        .into_iter()
        .filter_map(|v| extent(&v).filter(|e| e.DiskNumber == number).map(|e| (v, e.StartingOffset, e.ExtentLength)))
        .collect();
    out.sort_by(|a, b| b.2.cmp(&a.2));
    out
}

pub fn volume_at(number: u32, start: i64, wait: Duration) -> Result<String, String> {
    let until = Instant::now() + wait;
    loop {
        if let Some((v, _, _)) = volumes(number).into_iter().find(|(_, s, _)| *s == start) {
            return Ok(v);
        }
        if Instant::now() >= until {
            return Err("The new partition's volume didn't appear.".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

// A quick format, like Format-Volume (fs: "NTFS" or "FAT32"), by Windows' format.com: it formats only a volume that
// has a mount point, so the volume gets one of its own for the moment.
pub fn format(volume: &str, fs: &str, label: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    let mount = FolderMount::new(volume)?;
    let mut child = std::process::Command::new(super::paths::system_exe("format.com"))
        .arg(&mount.path)
        .arg(format!("/FS:{fs}"))
        .arg("/Q")
        .arg(format!("/V:{label}"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .creation_flags(0x0800_0000)
        .spawn()
        .map_err(|e| format!("Couldn't start format: {e}"))?;
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(b"Y\r\n");
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stdout);
        return Err(format!("Couldn't format the new volume as {fs}: {}", text.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("").trim()));
    }
    Ok(())
}

// Get-GpuVMMountRoot: ProgramData\GpuVM\mount, only administrators can reach it.
pub fn mount_root() -> Result<PathBuf, String> {
    let base = super::paths::program_data_gpuvm();
    super::acl::init_root(&base)?;
    let mount = base.join("mount");
    if !mount.exists() {
        std::fs::create_dir(&mount).map_err(|e| format!("{}: {e}", mount.display()))?;
    }
    use std::os::windows::fs::MetadataExt;
    if std::fs::symlink_metadata(&mount).map(|m| m.file_attributes() & 0x400 != 0).unwrap_or(true) {
        return Err(format!("{} is a link to another folder; GpuVM won't mount disks there.", mount.display()));
    }
    Ok(mount)
}

/// Mounts a volume on an empty folder or a drive letter; both end in a backslash.
pub fn set_mount_point(point: &str, volume: &str) -> std::io::Result<()> {
    // SAFETY: two NUL-terminated texts.
    if unsafe { SetVolumeMountPointW(wide(point).as_ptr(), wide(volume).as_ptr()) } == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

/// Undoes `set_mount_point`; the volume itself stays as it is.
pub fn delete_mount_point(point: &str) -> std::io::Result<()> {
    // SAFETY: a NUL-terminated text.
    if unsafe { DeleteVolumeMountPointW(wide(point).as_ptr()) } == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

// A volume mounted on an empty folder of its own; unmounted and the folder removed when dropped.
pub struct FolderMount {
    pub path: PathBuf,
}

impl FolderMount {
    pub fn new(volume: &str) -> Result<FolderMount, String> {
        let path = mount_root()?.join(crate::win::random_hex());
        std::fs::create_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Err(e) = set_mount_point(&format!("{}\\", path.display()), volume) {
            let _ = std::fs::remove_dir(&path);
            return Err(format!("Couldn't mount the disk's volume: {e}"));
        }
        Ok(FolderMount { path })
    }

    pub fn free_bytes(&self) -> u64 {
        let mut free = 0u64;
        // SAFETY: a NUL-terminated path and a u64 of ours, which stays 0 if it can't be read.
        unsafe { GetDiskFreeSpaceExW(wide_path(&self.path).as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        free
    }
}

impl Drop for FolderMount {
    fn drop(&mut self) {
        let point = format!("{}\\", self.path.display());
        if delete_mount_point(&point).is_ok() {
            // Only an empty, plain folder is removed: if the volume is still mounted there it stays as it is.
            let _ = std::fs::remove_dir(&self.path);
        }
    }
}

// A volume on a free drive letter, for tools that only take a letter (bcdboot /s); removed when dropped.
pub struct LetterMount {
    pub root: String,
}

impl LetterMount {
    pub fn new(volume: &str) -> Result<LetterMount, String> {
        // SAFETY: no arguments.
        let used = unsafe { GetLogicalDrives() };
        let mut why = std::io::Error::from_raw_os_error(ERROR_ALREADY_ASSIGNED as i32);
        for letter in (b'G'..=b'Z').rev() {
            if used & (1 << (letter - b'A')) != 0 {
                continue;
            }
            let root = format!("{}:\\", letter as char);
            match set_mount_point(&root, volume) {
                Ok(()) => return Ok(LetterMount { root }),
                Err(e) => why = e,
            }
        }
        Err(format!("Couldn't give the disk's boot volume a drive letter: {why}"))
    }
}

impl Drop for LetterMount {
    fn drop(&mut self) {
        let _ = delete_mount_point(&self.root);
    }
}

fn same_guid(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

// Where the EFI system partition of an attached disk starts; None while the disk has none (a machine still installing
// Windows from an ISO).
pub fn efi_partition(number: u32) -> Result<Option<i64>, String> {
    let disk = open_disk(number)?;
    let mut layout: Layout<16> = zeroed();
    ioctl::<(), _>(&disk, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, None, Some(&mut layout), "read the disk's layout")?;
    if layout.style != PARTITION_STYLE_GPT as u32 {
        return Ok(None);
    }
    Ok(layout.entries().iter().find(|e| has_type(e, &GPT_EFI)).map(|e| e.StartingOffset))
}

// The largest basic-data partition of an attached disk: (start, length) and its number.
pub fn largest_basic(number: u32) -> Result<(i64, i64, u32), String> {
    let disk = open_disk(number)?;
    let mut layout: Layout<16> = zeroed();
    ioctl::<(), _>(&disk, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, None, Some(&mut layout), "read the disk's layout")?;
    layout
        .entries()
        .iter()
        .filter(|e| has_type(e, &GPT_BASIC))
        .max_by_key(|e| e.PartitionLength)
        .map(|e| (e.StartingOffset, e.PartitionLength, e.PartitionNumber))
        .ok_or_else(|| "no Windows partition".to_string())
}

// Resize-Partition to the most it can take: the partition grows into the free space after it, then its NTFS volume.
pub fn grow_to_max(number: u32, volume: &str) -> Result<(), String> {
    let disk = open_disk(number)?;
    let mut layout: Layout<16> = zeroed();
    ioctl::<(), _>(&disk, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, None, Some(&mut layout), "read the disk's layout")?;
    let (start, length, part) = largest_basic(number)?;
    let usable_end = layout.gpt.StartingUsableOffset + layout.gpt.UsableLength;
    let next = layout.entries().iter().filter(|e| e.StartingOffset > start && e.PartitionLength > 0).map(|e| e.StartingOffset).min().unwrap_or(usable_end);
    let grow = (next - (start + length)) / MB * MB;
    if grow < MB {
        return Ok(());
    }
    let req = DISK_GROW_PARTITION { PartitionNumber: part, BytesToGrow: grow };
    ioctl::<_, ()>(&disk, IOCTL_DISK_GROW_PARTITION, Some(&req), None, "grow the partition")?;
    ioctl::<(), ()>(&disk, IOCTL_DISK_UPDATE_PROPERTIES, None, None, "refresh the disk")?;
    let h = create_file(volume.trim_end_matches('\\'), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, OPEN_EXISTING, 0)
        .map_err(|e| format!("open the volume: {e}"))?;
    let mut geometry: DISK_GEOMETRY = zeroed();
    ioctl::<(), _>(&disk, IOCTL_DISK_GET_DRIVE_GEOMETRY, None, Some(&mut geometry), "read the disk's sector size")?;
    // 512 bytes in the disks GpuVM makes; one the person brings can have 4,096.
    let sectors: i64 = (length + grow) / i64::from(geometry.BytesPerSector.max(512));
    ioctl::<_, ()>(&h, FSCTL_EXTEND_VOLUME, Some(&sectors), None, "extend the volume")
}

// An ISO attached read-only (a CD drive without a letter), detached when dropped. One the person already has open
// (in Explorer) is used where it is and left attached, as Mount-WindowsIso did.
pub struct Iso {
    disk: Option<Handle>,
    pub volume: String,
}

impl Drop for Iso {
    fn drop(&mut self) {
        if let Some(d) = &self.disk {
            // SAFETY: an open disk that this value attached.
            unsafe { DetachVirtualDisk(d.raw(), DETACH_VIRTUAL_DISK_FLAG_NONE, 0) };
        }
    }
}

fn iso_device(disk: &Handle) -> String {
    let physical = physical_path(disk).unwrap_or_default().to_uppercase();
    physical.strip_prefix(r"\\.\").map(|d| format!(r"\DEVICE\{d}")).unwrap_or_default()
}

fn wait_cd_volume(device: &str) -> Result<String, String> {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(v) = cd_volume(device) {
            return Ok(v);
        }
        if device.is_empty() || Instant::now() >= until {
            return Err("The ISO's volume didn't appear.".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

pub fn attach_iso(path: &Path) -> Result<Iso, String> {
    let kind = VIRTUAL_STORAGE_TYPE { DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_ISO, VendorId: GUID::from_u128(0xec984aec_a0f9_47e9_901f_71415a66345b) };
    let mut params: OPEN_VIRTUAL_DISK_PARAMETERS = zeroed();
    params.Version = OPEN_VIRTUAL_DISK_VERSION_1;
    let open = |access: VIRTUAL_DISK_ACCESS_MASK| {
        let mut h: HANDLE = std::ptr::null_mut();
        // SAFETY: a type, a NUL-terminated path and version 1 of the parameters, all alive during the call.
        let code = unsafe { OpenVirtualDisk(&kind, wide_path(path).as_ptr(), access, OPEN_VIRTUAL_DISK_FLAG_NONE, &params, &mut h) };
        // SAFETY: just opened, and nobody else closes it.
        if code == 0 { Ok(unsafe { Handle::own(h) }) } else { Err(code) }
    };
    let opened = open(VIRTUAL_DISK_ACCESS_READ | VIRTUAL_DISK_ACCESS_ATTACH_RO | VIRTUAL_DISK_ACCESS_DETACH | VIRTUAL_DISK_ACCESS_GET_INFO);
    let disk = match opened {
        Ok(d) => {
            let mut attach: ATTACH_VIRTUAL_DISK_PARAMETERS = zeroed();
            attach.Version = ATTACH_VIRTUAL_DISK_VERSION_1;
            // SAFETY: an open disk, no descriptor of its own and version 1 of the parameters.
            let code = unsafe { AttachVirtualDisk(d.raw(), std::ptr::null_mut(), ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY | ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER, 0, &attach, std::ptr::null()) };
            if code == 0 {
                let mut iso = Iso { volume: String::new(), disk: None };
                let device = iso_device(&d);
                iso.disk = Some(d);
                iso.volume = wait_cd_volume(&device)?;
                return Ok(iso);
            }
            d
        }
        Err(ERROR_SHARING_VIOLATION) => open(VIRTUAL_DISK_ACCESS_GET_INFO).map_err(|c| format!("open {}: {}", path.display(), std::io::Error::from_raw_os_error(c as i32)))?,
        Err(code) => return Err(format!("open {}: {}", path.display(), std::io::Error::from_raw_os_error(code as i32))),
    };
    // Already attached by someone else: its volume, found by its device.
    let volume = wait_cd_volume(&iso_device(&disk)).map_err(|_| format!("The ISO {} is open elsewhere and its drive wasn't found; close it and try again.", path.display()))?;
    Ok(Iso { disk: None, volume })
}

// The volume of a CD device (\Device\CdRom1), by asking each volume which device it is.
fn cd_volume(device: &str) -> Option<String> {
    volume_names().into_iter().find(|vol| {
        let short = vol.trim_start_matches(r"\\?\").trim_end_matches('\\');
        let mut target = [0u16; 260];
        // SAFETY: a NUL-terminated name and a buffer valid for the length given.
        let n = unsafe { QueryDosDeviceW(wide(short).as_ptr(), target.as_mut_ptr(), target.len() as u32) };
        n > 0 && text(&target).to_uppercase() == device
    })
}

pub fn is_link(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & 0x400 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_is_windows_own_with_more_partitions() {
        assert_eq!(std::mem::size_of::<Layout<1>>(), std::mem::size_of::<DRIVE_LAYOUT_INFORMATION_EX>());
        assert_eq!(std::mem::offset_of!(Layout<4>, gpt), std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, Anonymous));
        assert_eq!(std::mem::offset_of!(Layout<4>, entries), std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry));
        let mut layout: Layout<4> = zeroed();
        assert!(layout.entries().is_empty());
        layout.count = 9;
        assert_eq!((layout.entries().len(), layout.entries_mut().len()), (4, 4), "never more than it has room for");
    }

    #[test]
    fn a_volume_is_found_on_its_disk() {
        let (volume, at) = volume_names().into_iter().find_map(|v| extent(&v).map(|e| (v, e))).expect("a volume on one disk");
        assert!(volumes(at.DiskNumber).contains(&(volume, at.StartingOffset, at.ExtentLength)));
        assert!(volumes(u32::MAX).is_empty());
        assert!(extent(r"\\?\Volume{00000000-0000-0000-0000-000000000000}\").is_none());
    }

    #[test]
    fn what_is_no_virtual_disk_has_no_device() {
        let file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        assert!(physical_path(&file).is_err());
    }
}

#[cfg(test)]
mod live {
    use super::*;

    // Needs an elevated shell: cargo test -- --ignored volume_live
    #[test]
    #[ignore]
    fn volume_live_partition_format_and_mount() {
        let dir = std::env::temp_dir().join(format!("gpuvm-vol-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("d.vhdx");
        crate::hcs::disk::create_dynamic(&path, 2 << 30).unwrap();
        {
            let attached = crate::hcs::disk::attach(&path, false).unwrap();
            let starts = partition_gpt(attached.number, [Part { kind: GPT_MSR, bytes: Some(16 << 20) }, Part { kind: GPT_BASIC, bytes: None }]).unwrap();
            let vol = volume_at(attached.number, starts[1], Duration::from_secs(30)).unwrap();
            let r = format(&vol, "NTFS", "t54");
            r.unwrap();
            let m = FolderMount::new(&vol).unwrap();
            assert!(m.free_bytes() > 1 << 30);
            std::fs::write(m.path.join("x.txt"), b"x").unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

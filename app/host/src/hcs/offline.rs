//! Changes to a stopped machine's Windows registry, made on its hive files in this process (hive.rs): the guest's
//! hive is never loaded into the host's registry. Files are read and written by handle, never through a link.

use std::path::{Path, PathBuf};

use super::hive::{Data, Hive};

/// A SYSTEM hive larger than this isn't one GpuVM expects (real ones are 10 to 40 MB).
const HIVE_LIMIT: u64 = 128 << 20;
/// A boot configuration store is tens of KB.
const BCD_LIMIT: u64 = 4 << 20;

/// The service-failure policy the agent's installer sets with `sc failure`: restart after 2 s, 2 s, then 10 s,
/// counters reset after a day (the registry form of SERVICE_FAILURE_ACTIONS).
pub fn failure_actions() -> Vec<u8> {
    let mut v = Vec::new();
    for x in [86_400u32, 0, 0, 3, 0x14] {
        v.extend_from_slice(&x.to_le_bytes());
    }
    for (kind, delay) in [(1u32, 2000u32), (1, 2000), (1, 10_000)] {
        v.extend_from_slice(&kind.to_le_bytes());
        v.extend_from_slice(&delay.to_le_bytes());
    }
    v
}

fn with_ext(path: &Path, ext: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(ext);
    PathBuf::from(s)
}

/// Registers an automatic LocalSystem service in the SYSTEM hive at `hive` (relative to the machine's Windows
/// volume `volume`), in the control set Windows boots with.
pub fn add_service(volume: &Path, hive: &Path, name: &str, display: &str, image_path: &str) -> Result<(), String> {
    let read = |path: &Path| super::safe::read_file(volume, path, HIVE_LIMIT)
        .map_err(|e| format!("Couldn't read the machine's SYSTEM hive to register {display}: {e} (real hives are 10 to 40 MB)"));
    let primary = read(hive)?.ok_or("the machine has no SYSTEM hive")?;
    let logs = [read(&with_ext(hive, ".LOG1"))?, read(&with_ext(hive, ".LOG2"))?];
    let mut h = Hive::open(primary, &logs).map_err(|e| format!("the machine's SYSTEM hive: {e}"))?;
    let current = h.dword("Select", "Current")?.ok_or("the SYSTEM hive has no Select\\Current")?;
    if current == 0 || current > 999 {
        return Err(format!("unexpected control set {current}"));
    }
    let actions = failure_actions();
    h.set_key(&format!(r"ControlSet{current:03}\Services"), name, &[
        ("Type", Data::Dword(0x10)),
        ("Start", Data::Dword(2)),
        ("ErrorControl", Data::Dword(1)),
        ("ImagePath", Data::ExpandString(image_path)),
        ("ObjectName", Data::String("LocalSystem")),
        ("DisplayName", Data::String(display)),
        ("FailureActions", Data::Binary(&actions)),
    ])?;
    super::safe::replace_file(volume, hive, &h.into_bytes())?;
    // The logs are part of the hive now: left there, Windows could replay them over it at the next boot.
    for ext in [".LOG1", ".LOG2"] {
        super::safe::delete_file(volume, &with_ext(hive, ext))?;
    }
    Ok(())
}

/// The SYSTEM hive on a machine's Windows volume.
pub const SYSTEM_HIVE: &str = r"Windows\System32\config\SYSTEM";

/// GPU-PV pairing: a value of 0 stops Windows from pairing the virtual GPU with a display adapter, so games draw and
/// present on the GPU itself (no copy to the display adapter: +9 % with frame generation and half the latency, lab
/// notes of 2026-12-05). Without the value Windows pairs them, as it does by default.
const GRAPHICS_DRIVERS: &str = r"Control\GraphicsDrivers";
const PAIRING_FLAGS: &str = "GpuVirtualizationFlags";

/// Changes the SYSTEM hive at `hive` (relative to `volume`) in the control set Windows boots with, and writes it back
/// only when `change` changed something. Returns whether it did.
fn change_system(volume: &Path, hive: &Path, change: impl FnOnce(&mut Hive, &str) -> Result<bool, String>) -> Result<bool, String> {
    let read = |path: &Path| super::safe::read_file(volume, path, HIVE_LIMIT).map_err(|e| format!("Couldn't read the machine's SYSTEM hive: {e} (real hives are 10 to 40 MB)"));
    let primary = read(hive)?.ok_or("the machine has no SYSTEM hive")?;
    let logs = [read(&with_ext(hive, ".LOG1"))?, read(&with_ext(hive, ".LOG2"))?];
    let mut h = Hive::open(primary, &logs).map_err(|e| format!("the machine's SYSTEM hive: {e}"))?;
    let current = h.dword("Select", "Current")?.ok_or("the SYSTEM hive has no Select\\Current")?;
    if current == 0 || current > 999 {
        return Err(format!("unexpected control set {current}"));
    }
    if !change(&mut h, &format!("ControlSet{current:03}"))? {
        return Ok(false);
    }
    super::safe::replace_file(volume, hive, &h.into_bytes())?;
    for ext in [".LOG1", ".LOG2"] {
        super::safe::delete_file(volume, &with_ext(hive, ext))?;
    }
    Ok(true)
}

/// Whether the machine's Windows pairs the virtual GPU with a display adapter (only reads).
pub fn gpu_paired(volume: &Path, hive: &Path) -> Result<bool, String> {
    let read = |path: &Path| super::safe::read_file(volume, path, HIVE_LIMIT);
    let primary = read(hive)?.ok_or("the machine has no SYSTEM hive")?;
    let logs = [read(&with_ext(hive, ".LOG1"))?, read(&with_ext(hive, ".LOG2"))?];
    let h = Hive::open(primary, &logs).map_err(|e| format!("the machine's SYSTEM hive: {e}"))?;
    let current = h.dword("Select", "Current")?.ok_or("the SYSTEM hive has no Select\\Current")?;
    Ok(h.dword(&format!(r"ControlSet{current:03}\{GRAPHICS_DRIVERS}"), PAIRING_FLAGS)? != Some(0))
}

/// Pairs the virtual GPU with a display adapter (`paired`, Windows' default) or not. Returns whether it changed.
pub fn set_gpu_paired(volume: &Path, hive: &Path, paired: bool) -> Result<bool, String> {
    change_system(volume, hive, |h, set| {
        h.set_value(&format!(r"{set}\{GRAPHICS_DRIVERS}"), PAIRING_FLAGS, (!paired).then_some(Data::Dword(0)))
    })
}

pub const NVAPI: &str = r"Windows\System32\nvapi64.dll";
pub const NVAPI_ORIG: &str = r"Windows\System32\nvapi64_orig.dll";
/// The driver's copy in the machine, and NVIDIA's OpenGL/Vulkan driver in it (64 and 32 bits) with the name the bridge
/// loads it by.
pub const HOST_STORE: &str = r"Windows\System32\HostDriverStore\FileRepository";
pub const GL_DRIVERS: [(&str, &str); 2] = [("nvoglv64.dll", "nvoglv64_nv.dll"), ("nvoglv32.dll", "nvoglv32_nv.dll")];
/// NVIDIA's own files are tens of MB (nvoglv64.dll is about 50).
const DRIVER_FILE_LIMIT: u64 = 256 << 20;

/// Whether a file loads `kept` (it names it, as GpuVM's files and other proxies and bridges do): that one is never
/// NVIDIA's, whoever put it there.
fn loads(bytes: &[u8], kept: &Path) -> bool {
    let name: Vec<u8> = kept.file_name().unwrap_or_default().to_string_lossy().encode_utf16().flat_map(u16::to_le_bytes).collect();
    !name.is_empty() && bytes.windows(name.len()).any(|w| w == name.as_slice())
}

/// With `ours`, NVIDIA's `dll` is kept as `kept` and GpuVM's file takes its place; without, NVIDIA's goes back. A file
/// that loads `kept` is never kept as NVIDIA's. Returns whether anything changed.
fn swap_in(volume: &Path, dll: &Path, kept: &Path, ours: Option<&[u8]>) -> Result<bool, String> {
    use super::safe;
    let now = safe::read_file(volume, dll, DRIVER_FILE_LIMIT)?;
    let in_place = now.as_deref().is_some_and(|b| loads(b, kept));
    match ours {
        Some(p) => {
            if now.as_deref() == Some(p) {
                return Ok(false);
            }
            if !in_place {
                let name = dll.file_name().unwrap_or_default().to_string_lossy();
                let nvidia = now.ok_or_else(|| format!("NVIDIA's {name} isn't in the machine's Windows: its GPU driver isn't copied. Update the GPU driver from the machine's menu, then turn games mode on."))?;
                safe::write_file(volume, kept, &nvidia)?;
            }
            safe::write_file(volume, dll, p)?;
        }
        None => {
            let nvidia = safe::read_file(volume, kept, DRIVER_FILE_LIMIT)?.filter(|b| !loads(b, kept));
            match (now.is_some(), in_place, nvidia) {
                (_, true, Some(nvidia)) | (false, _, Some(nvidia)) => safe::write_file(volume, dll, &nvidia)?,
                (_, true, None) => {
                    let name = dll.file_name().unwrap_or_default().to_string_lossy();
                    return Err(format!("NVIDIA's {name} isn't kept beside GpuVM's in the machine's Windows. Update the GPU driver from the machine's menu, then turn games mode off."));
                }
                (true, false, _) if safe::is_file(volume, kept) => {}
                _ => return Ok(false),
            }
            safe::delete_file(volume, kept)?;
        }
    }
    Ok(true)
}

/// With `proxy`, NVIDIA's nvapi64.dll is kept as nvapi64_orig.dll and the proxy takes its place (what DLSS needs in a
/// machine); without, NVIDIA's goes back. Returns whether anything changed.
pub fn place_nvapi(volume: &Path, proxy: Option<&[u8]>) -> Result<bool, String> {
    swap_in(volume, Path::new(NVAPI), Path::new(NVAPI_ORIG), proxy)
}

/// With `bridge` (64 and 32 bits), every NVIDIA OpenGL/Vulkan driver in the machine's driver copy is kept under the
/// name the bridge loads and the bridge takes its place (what OpenGL and Vulkan need to reach the GPU in a machine);
/// without, NVIDIA's go back. Returns whether anything changed.
pub fn place_gl_bridge(volume: &Path, bridge: Option<[&[u8]; 2]>) -> Result<bool, String> {
    use super::safe;
    let store = Path::new(HOST_STORE);
    let mut changed = false;
    for (name, kind) in safe::list(volume, store)?.unwrap_or_default() {
        if !matches!(kind, safe::Entry::Folder) {
            continue;
        }
        let folder = store.join(&name);
        for (i, (dll, kept)) in GL_DRIVERS.iter().enumerate() {
            let (dll, kept) = (folder.join(dll), folder.join(kept));
            if !safe::is_file(volume, &dll) && !safe::is_file(volume, &kept) {
                continue;
            }
            changed |= swap_in(volume, &dll, &kept, bridge.map(|b| b[i]))?;
        }
    }
    Ok(changed)
}

/// The boot configuration store on a machine's EFI partition.
pub const BCD: &str = r"EFI\Microsoft\Boot\BCD";
const BOOT_MANAGER: &str = "{9dea862c-5cdd-4e70-acc1-f32b344d4795}";
/// BcdBootMgrObject_DefaultObject: the entry the boot manager starts.
const DEFAULT_ENTRY: &str = "23000003";
/// BcdLibraryBoolean_AutoRecoveryEnabled (bcdedit `recoveryenabled`).
const AUTO_RECOVERY: &str = "16000009";
/// BcdOSLoaderInteger_BootStatusPolicy (bcdedit `bootstatuspolicy`); 1 is IgnoreAllFailures.
const BOOT_STATUS_POLICY: &str = "250000E0";

/// The store and its default entry's element key.
fn boot_store(volume: &Path, bcd: &Path) -> Result<(Hive, String), String> {
    let primary = super::safe::read_file(volume, bcd, BCD_LIMIT)?.ok_or("the machine has no boot configuration")?;
    let logs = [
        super::safe::read_file(volume, &with_ext(bcd, ".LOG1"), BCD_LIMIT)?,
        super::safe::read_file(volume, &with_ext(bcd, ".LOG2"), BCD_LIMIT)?,
    ];
    let h = Hive::open(primary, &logs).map_err(|e| format!("the machine's boot configuration: {e}"))?;
    let entry = h.string(&format!(r"Objects\{BOOT_MANAGER}\Elements\{DEFAULT_ENTRY}"), "Element")?.ok_or("the boot manager has no default entry")?;
    if !(entry.len() == 38 && entry.starts_with('{') && entry.ends_with('}') && entry[1..37].chars().all(|c| c.is_ascii_hexdigit() || c == '-')) {
        return Err(format!("unexpected default boot entry {entry}"));
    }
    Ok((h, format!(r"Objects\{entry}\Elements")))
}

fn repair_off_in(h: &Hive, elements: &str) -> Result<bool, String> {
    let has = |element: &str, want: &[u8]| h.binary(&format!(r"{elements}\{element}"), "Element").map(|v| v.as_deref() == Some(want));
    Ok(has(AUTO_RECOVERY, &[0u8])? && has(BOOT_STATUS_POLICY, &1u64.to_le_bytes())?)
}

/// Whether the store at `bcd` already has automatic repair off (only reads; works on a disk attached read-only).
pub fn repair_is_off(volume: &Path, bcd: &Path) -> Result<bool, String> {
    let (h, elements) = boot_store(volume, bcd)?;
    repair_off_in(&h, &elements)
}

/// Keeps Windows from starting its automatic repair after unexpected shutdowns. After two power-offs soon after
/// boot, the boot manager starts Windows RE instead of Windows, and Windows RE waits for someone at a screen a GpuVM
/// machine doesn't show: the machine looked frozen at every third start (lab 082). Sets `recoveryenabled No` and
/// `bootstatuspolicy IgnoreAllFailures` on the default boot entry of the store at `bcd` (relative to the machine's
/// EFI volume `volume`). Returns whether it changed anything.
pub fn boot_without_repair(volume: &Path, bcd: &Path) -> Result<bool, String> {
    let (mut h, elements) = boot_store(volume, bcd)?;
    if repair_off_in(&h, &elements)? {
        return Ok(false);
    }
    let off = [0u8];
    let ignore = 1u64.to_le_bytes();
    h.set_key(&elements, AUTO_RECOVERY, &[("Element", Data::Binary(&off))])?;
    h.set_key(&elements, BOOT_STATUS_POLICY, &[("Element", Data::Binary(&ignore))])?;
    super::safe::replace_file(volume, bcd, &h.into_bytes())?;
    for ext in [".LOG1", ".LOG2"] {
        super::safe::delete_file(volume, &with_ext(bcd, ext))?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for a proxy or bridge: it names the file it loads, as a DLL does in UTF-16.
    fn loader(tag: &str, kept: &str) -> Vec<u8> {
        let mut b = format!("MZ {tag} ").into_bytes();
        b.extend(kept.encode_utf16().flat_map(u16::to_le_bytes));
        b
    }

    #[test]
    fn the_proxy_takes_nvidias_place_and_gives_it_back() {
        let root = std::env::temp_dir().join(format!("gpuvm-nvapi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(r"Windows\System32")).unwrap();
        let (dll, orig) = (root.join(NVAPI), root.join(NVAPI_ORIG));
        let proxy = loader("v1", "nvapi64_orig.dll");
        assert!(place_nvapi(&root, Some(&proxy)).unwrap_err().contains("isn't in"), "no driver, nothing to keep");
        std::fs::write(&dll, b"MZ nvidia 610").unwrap();
        assert!(place_nvapi(&root, Some(&proxy)).unwrap());
        assert_eq!(std::fs::read(&dll).unwrap(), proxy);
        assert_eq!(std::fs::read(&orig).unwrap(), b"MZ nvidia 610");
        assert!(!place_nvapi(&root, Some(&proxy)).unwrap(), "already there");
        let newer = loader("v2", "nvapi64_orig.dll");
        assert!(place_nvapi(&root, Some(&newer)).unwrap());
        assert_eq!(std::fs::read(&orig).unwrap(), b"MZ nvidia 610", "an older proxy is never kept as NVIDIA's");
        std::fs::write(&dll, loader("someone else's", "nvapi64_orig.dll")).unwrap();
        assert!(place_nvapi(&root, Some(&newer)).unwrap());
        assert_eq!(std::fs::read(&orig).unwrap(), b"MZ nvidia 610", "nor another proxy put there by hand");
        std::fs::write(&dll, b"MZ nvidia 620").unwrap();
        assert!(place_nvapi(&root, Some(&newer)).unwrap());
        assert_eq!(std::fs::read(&orig).unwrap(), b"MZ nvidia 620", "a driver copied meanwhile becomes the one kept");
        assert!(place_nvapi(&root, None).unwrap());
        assert_eq!(std::fs::read(&dll).unwrap(), b"MZ nvidia 620");
        assert!(!orig.exists());
        assert!(!place_nvapi(&root, None).unwrap(), "NVIDIA's is left alone");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn turning_it_off_never_leaves_windows_without_nvidias_file() {
        let root = std::env::temp_dir().join(format!("gpuvm-nvapi-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(r"Windows\System32")).unwrap();
        let (dll, orig) = (root.join(NVAPI), root.join(NVAPI_ORIG));
        std::fs::write(&orig, b"MZ nvidia 610").unwrap();
        assert!(place_nvapi(&root, None).unwrap(), "only the kept copy is left: it goes back");
        assert_eq!(std::fs::read(&dll).unwrap(), b"MZ nvidia 610");
        assert!(!orig.exists());
        std::fs::write(&orig, b"MZ nvidia 600").unwrap();
        assert!(place_nvapi(&root, None).unwrap(), "a stray kept copy beside NVIDIA's goes");
        assert_eq!(std::fs::read(&dll).unwrap(), b"MZ nvidia 610");
        assert!(!orig.exists());
        std::fs::write(&dll, loader("v1", "nvapi64_orig.dll")).unwrap();
        assert!(place_nvapi(&root, None).unwrap_err().contains("isn't kept"), "the proxy stays rather than leave no nvapi64.dll");
        assert!(dll.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_bridge_takes_both_opengl_drivers_and_gives_them_back() {
        let root = std::env::temp_dir().join(format!("gpuvm-glbridge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let nv = root.join(HOST_STORE).join("nvmd.inf_amd64_1");
        let other = root.join(HOST_STORE).join("other.inf_amd64_2");
        std::fs::create_dir_all(&nv).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(nv.join("nvoglv64.dll"), b"MZ nv gl 64").unwrap();
        std::fs::write(nv.join("nvoglv32.dll"), b"MZ nv gl 32").unwrap();
        let (b64, b32) = (loader("bridge 64", "nvoglv64_nv.dll"), loader("bridge 32", "nvoglv32_nv.dll"));
        // A bridge put in by hand earlier: it goes, NVIDIA's file it loaded stays the one kept.
        std::fs::write(nv.join("nvoglv64_nv.dll"), b"MZ nv gl 64").unwrap();
        std::fs::write(nv.join("nvoglv64.dll"), loader("lab", "nvoglv64_nv.dll")).unwrap();
        assert!(place_gl_bridge(&root, Some([&b64, &b32])).unwrap());
        assert_eq!(std::fs::read(nv.join("nvoglv64_nv.dll")).unwrap(), b"MZ nv gl 64");
        assert_eq!(std::fs::read(nv.join("nvoglv64.dll")).unwrap(), b64);
        assert_eq!(std::fs::read(nv.join("nvoglv32_nv.dll")).unwrap(), b"MZ nv gl 32");
        assert!(std::fs::read_dir(&other).unwrap().next().is_none(), "a folder without NVIDIA's OpenGL is left alone");
        assert!(!place_gl_bridge(&root, Some([&b64, &b32])).unwrap(), "already there");
        assert!(place_gl_bridge(&root, None).unwrap());
        assert_eq!(std::fs::read(nv.join("nvoglv64.dll")).unwrap(), b"MZ nv gl 64");
        assert_eq!(std::fs::read(nv.join("nvoglv32.dll")).unwrap(), b"MZ nv gl 32");
        assert!(!nv.join("nvoglv64_nv.dll").exists() && !nv.join("nvoglv32_nv.dll").exists());
        assert!(!place_gl_bridge(&root, None).unwrap());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn failure_actions_layout() {
        let v = failure_actions();
        assert_eq!(v.len(), 20 + 3 * 8);
        assert_eq!(u32::from_le_bytes(v[0..4].try_into().unwrap()), 86_400);
        assert_eq!(u32::from_le_bytes(v[12..16].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(v[24..28].try_into().unwrap()), 2000);
    }

    fn bcdedit(store: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("bcdedit.exe").arg("/store").arg(store).args(args).output().unwrap();
        assert!(out.status.success(), "bcdedit {args:?}: {}", String::from_utf8_lossy(&out.stdout));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    // A turned-off machine's real boot store, copied out and read: GPUVM_TEST_DISK=<disk.vhdx> cargo test -- --ignored machine_boot_store
    #[test]
    #[ignore]
    fn machine_boot_store_reads() {
        let Ok(path) = std::env::var("GPUVM_TEST_DISK") else { return };
        let out = std::env::temp_dir().join("gpuvm-machine-bcd");
        fs_reset(&out);
        {
            let attached = super::super::disk::attach(Path::new(&path), true).unwrap();
            let volume = attached.volume_with(Path::new(BCD), std::time::Duration::from_secs(5)).unwrap();
            for ext in ["", ".LOG1", ".LOG2"] {
                let from = Path::new(&volume).join(format!("{BCD}{ext}"));
                if from.exists() {
                    std::fs::copy(&from, out.join(format!("BCD{ext}"))).unwrap();
                }
            }
        }
        let read = |ext: &str| std::fs::read(out.join(format!("BCD{ext}"))).ok();
        let h = Hive::open(read("").unwrap(), &[read(".LOG1"), read(".LOG2")]);
        assert!(h.is_ok(), "{:?} (copies in {})", h.err(), out.display());
        let changed = boot_without_repair(&out, Path::new("BCD"));
        assert!(changed.is_ok(), "{changed:?}");
        assert!(!boot_without_repair(&out, Path::new("BCD")).unwrap(), "the second pass finds it done");
    }

    // Needs an elevated shell (bcdedit); run with `cargo test -- --ignored boot_store`.
    // A store made by bcdedit, with automatic repair on as Windows sets it up, is changed here and read by bcdedit.
    #[test]
    #[ignore]
    fn boot_store_loses_automatic_repair() {
        let dir = std::env::temp_dir().join(format!("gpuvm-bcd-{}", std::process::id()));
        fs_reset(&dir);
        let store = dir.join("BCD");
        let made = std::process::Command::new("bcdedit.exe").arg("/createstore").arg(&store).output().unwrap();
        assert!(made.status.success());
        bcdedit(&store, &["/create", "{bootmgr}", "/d", "Windows Boot Manager"]);
        let created = bcdedit(&store, &["/create", "/d", "Windows 10", "/application", "osloader"]);
        let entry = &created[created.find('{').unwrap()..=created.find('}').unwrap()];
        bcdedit(&store, &["/set", "{bootmgr}", "default", entry]);
        bcdedit(&store, &["/set", entry, "recoveryenabled", "Yes"]);

        assert!(boot_without_repair(&dir, Path::new("BCD")).unwrap(), "the first pass changes the store");
        assert!(!boot_without_repair(&dir, Path::new("BCD")).unwrap(), "the second finds it done");
        let shown = bcdedit(&store, &["/enum", entry]);
        let _ = std::fs::remove_dir_all(&dir);
        let line = |name: &str| shown.lines().find(|l| l.starts_with(name)).map(|l| l.split_whitespace().last().unwrap_or("").to_string());
        assert_eq!(line("recoveryenabled").as_deref(), Some("No"), "{shown}");
        assert_eq!(line("bootstatuspolicy").as_deref(), Some("IgnoreAllFailures"), "{shown}");
        assert_eq!(line("description").as_deref(), Some("10"), "the entry keeps its other settings: {shown}");
    }

    fn fs_reset(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
    }

    #[test]
    fn log_names_follow_the_hive() {
        assert_eq!(with_ext(Path::new(r"Windows\System32\config\SYSTEM"), ".LOG1"), PathBuf::from(r"Windows\System32\config\SYSTEM.LOG1"));
    }
}

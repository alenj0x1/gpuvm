use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::json;

// The folder with GpuVM's profiles, catalogs and guest scripts: installed next to the service, or the repository
// a development build runs from.
pub fn repo_root() -> PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let exe_dir = crate::server::install_dir();
        let installed = exe_dir.join("gpuvm");
        if installed.join("profiles").exists() {
            return installed;
        }
        exe_dir.ancestors().find(|d| d.join("profiles").join("base.json").exists() && d.join("guest").is_dir()).map(Path::to_path_buf).unwrap_or(installed)
    })
    .clone()
}

// Windows' folders as Windows itself records them. Never from the environment: an elevated process started with the
// user's environment block gets their HKCU\Environment values (SystemRoot, ProgramData...), which they can set.
pub fn windows_dir() -> PathBuf {
    let mut buf = [0u16; 260];
    let n = unsafe { windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return PathBuf::from(r"C:\Windows");
    }
    PathBuf::from(String::from_utf16_lossy(&buf[..n]))
}

pub fn system32() -> PathBuf {
    let mut buf = [0u16; 260];
    let n = unsafe { windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return windows_dir().join("System32");
    }
    PathBuf::from(String::from_utf16_lossy(&buf[..n]))
}

pub fn system_exe(name: &str) -> PathBuf {
    system32().join(name)
}

fn system_drive() -> String {
    windows_dir().to_string_lossy().chars().take(2).collect()
}

// A machine-wide registry value, unexpanded; %SystemDrive% is the drive Windows runs from, nothing else is expanded.
fn machine_folder(key: &str, value: &str) -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::*;
    let (k, v) = (crate::win::wide(key), crate::win::wide(value));
    let mut buf = [0u16; 520];
    let mut size = (buf.len() * 2) as u32;
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
    let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), v.as_ptr(), flags, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) };
    if rc != 0 {
        return None;
    }
    let text = String::from_utf16_lossy(&buf[..(size as usize / 2)]).trim_end_matches('\0').to_string();
    expand_system_drive(&text, &system_drive())
}

fn expand_system_drive(text: &str, drive: &str) -> Option<PathBuf> {
    let lower = text.to_lowercase();
    let out = match lower.strip_prefix("%systemdrive%") {
        Some(_) => format!("{drive}{}", &text["%systemdrive%".len()..]),
        None => text.to_string(),
    };
    let b = out.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' && !out.contains('%')).then(|| PathBuf::from(out))
}

pub fn program_data() -> PathBuf {
    machine_folder(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList", "ProgramData").unwrap_or_else(|| PathBuf::from(format!(r"{}\ProgramData", system_drive())))
}

pub fn program_files() -> PathBuf {
    machine_folder(r"SOFTWARE\Microsoft\Windows\CurrentVersion", "ProgramFilesDir").unwrap_or_else(|| PathBuf::from(format!(r"{}\Program Files", system_drive())))
}

pub fn program_files_x86() -> PathBuf {
    machine_folder(r"SOFTWARE\Microsoft\Windows\CurrentVersion", "ProgramFilesDir (x86)").unwrap_or_else(|| PathBuf::from(format!(r"{}\Program Files (x86)", system_drive())))
}

// The folder that holds every user's profile (C:\Users).
pub fn profiles_dir() -> PathBuf {
    machine_folder(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList", "ProfilesDirectory").unwrap_or_else(|| PathBuf::from(format!(r"{}\Users", system_drive())))
}

pub fn installed() -> bool {
    let program_files = program_files().to_string_lossy().to_lowercase();
    repo_root().to_string_lossy().to_lowercase().starts_with(&format!("{}\\", program_files.trim_end_matches('\\')))
}

pub fn program_data_gpuvm() -> PathBuf {
    program_data().join("GpuVM")
}

// Installed under Program Files, what GpuVM writes lives in ProgramData; a checkout keeps it in the repository.
pub fn data_root() -> PathBuf {
    if installed() { program_data_gpuvm() } else { repo_root() }
}

// The service's part: ProgramData\GpuVM exists, belongs to Administrators and nobody else writes to it (what was there
// otherwise is moved aside, named in the answer).
pub fn secure_data_root() -> Result<Option<PathBuf>, String> {
    if !installed() {
        return Ok(None);
    }
    super::acl::secure_root(&program_data_gpuvm())
}

// The worker's part: it uses the data folder only once the service has protected it.
pub fn data_root_is_protected() -> bool {
    !installed() || super::acl::root_is_protected(&program_data_gpuvm())
}

// Where elevated work keeps temporary files: inside the protected data folder, never the user's %TEMP%.
pub fn private_temp() -> Result<PathBuf, String> {
    let dir = if installed() { program_data_gpuvm().join("temp") } else { std::env::temp_dir().join("gpuvm-dev") };
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let meta = std::fs::symlink_metadata(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    use std::os::windows::fs::MetadataExt;
    if meta.file_attributes() & 0x400 != 0 {
        return Err(format!("{} is a link; GpuVM won't use it.", dir.display()));
    }
    Ok(dir)
}

pub fn profile_dir() -> PathBuf {
    repo_root().join("profiles")
}

pub fn user_profile_dir() -> PathBuf {
    data_root().join("user-profiles")
}

// From the built-in base profile only: a machine's own state file never decides where deletions happen.
pub fn default_root() -> Result<PathBuf, String> {
    let base = json::read(&profile_dir().join("base.json"))?;
    let root = base["vm"]["root"].as_str().ok_or("base.json has no vm.root")?;
    Ok(PathBuf::from(root.trim_end_matches('\\')))
}

// [IO.Path]::GetFullPath as .NET on Windows does it: absolute, and 8.3 names (USERNA~1) expanded for the part that exists.
pub fn full(p: &str) -> String {
    let abs = std::path::absolute(p).map(|a| a.to_string_lossy().into_owned()).unwrap_or_else(|_| p.to_string());
    if !abs.contains('~') {
        return abs;
    }
    let mut existing = Path::new(&abs);
    let mut rest = Vec::new();
    while !existing.exists() {
        let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else { return abs };
        rest.push(name.to_os_string());
        existing = parent;
    }
    let mut buf = vec![0u16; 1024];
    let wide = crate::win::wide_path(existing);
    let n = unsafe { windows_sys::Win32::Storage::FileSystem::GetLongPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return abs;
    }
    let mut out = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
    for part in rest.iter().rev() {
        out.push(part);
    }
    out.to_string_lossy().into_owned()
}

pub fn valid_name(name: &str) -> bool {
    (1..=40).contains(&name.chars().count()) && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_names_never_reach_other_folders() {
        assert!(valid_name("win11") && valid_name("a_b-2") && valid_name(&"x".repeat(40)));
        for bad in [".templates", ".shared", "a b", r"..\out", "a/b", "", &"x".repeat(41)] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    #[ignore]
    fn probe_windows_folders() {
        println!("@@{}|{}|{}|{}|{}|{}|{}", windows_dir().display(), system32().display(), program_data().display(), program_files().display(),
            program_files_x86().display(), profiles_dir().display(), data_root().display());
    }

    #[test]
    #[ignore]
    fn probe_old_and_new_lookups() {
        for (k, new) in [("SystemRoot", windows_dir()), ("ProgramData", program_data())] {
            println!("@@{k}|old={}|new={}", std::env::var(k).unwrap_or_default(), new.display());
        }
    }

    // The test program itself, started again with every variable a user can set in HKCU\Environment pointing elsewhere.
    #[test]
    fn windows_folders_never_come_from_the_environment() {
        let exe = std::env::current_exe().unwrap();
        let run = |planted: bool| {
            let mut c = std::process::Command::new(&exe);
            c.args(["--ignored", "--exact", "core::paths::tests::probe_windows_folders", "--nocapture", "--test-threads=1"]);
            if planted {
                for k in ["SystemRoot", "windir", "SystemDrive", "ProgramData", "ALLUSERSPROFILE", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "USERPROFILE", "PUBLIC"] {
                    c.env(k, r"Q:\planted");
                }
            }
            let out = c.output().unwrap();
            String::from_utf8_lossy(&out.stdout).lines().find_map(|l| l.split_once("@@").map(|(_, v)| v.to_string())).expect("probe output")
        };
        let (clean, planted) = (run(false), run(true));
        assert_eq!(clean, planted);
        assert!(!planted.contains("planted") && planted.contains(r":\Windows|"), "{planted}");
    }

    #[test]
    fn only_the_system_drive_is_expanded() {
        assert_eq!(expand_system_drive(r"%SystemDrive%\ProgramData", "D:"), Some(PathBuf::from(r"D:\ProgramData")));
        assert_eq!(expand_system_drive(r"C:\Program Files", "D:"), Some(PathBuf::from(r"C:\Program Files")));
        for bad in [r"%ProgramData%\x", r"\\server\share", "relative", r"%SystemDrive%%x%"] {
            assert_eq!(expand_system_drive(bad, "C:"), None, "{bad}");
        }
    }

    // The worker runs with the user's environment: no code outside the tests reads Windows' folders from it.
    #[test]
    fn no_command_reads_windows_folders_from_the_environment() {
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let text = std::fs::read_to_string(&p).unwrap();
                    let code = text.split("#[cfg(test)]").next().unwrap_or_default().to_string();
                    out.push((p, code));
                }
            }
        }
        let mut files = Vec::new();
        walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        assert!(files.len() > 50);
        let names = ["SystemRoot", "windir", "SystemDrive", "ProgramData", "ProgramFiles", "ALLUSERSPROFILE", "USERPROFILE", "PSModulePath"];
        for (path, code) in &files {
            for n in names {
                for call in ["env::var(\"", "env::var_os(\""] {
                    assert!(!code.contains(&format!("{call}{n}\"")), "{} reads {n} from the environment", path.display());
                }
            }
            assert!(!code.contains("Command::new(\"") || path.ends_with("gpuvm-console.rs"), "{} starts a program by a bare name", path.display());
        }
    }

    #[test]
    fn a_checkout_keeps_its_data_in_the_repository() {
        assert!(repo_root().join("profiles").join("base.json").exists());
        assert_eq!(data_root(), repo_root());
    }
}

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

// Installed under Program Files, what GpuVM writes lives in ProgramData; a checkout keeps it in the repository.
pub fn data_root() -> PathBuf {
    let repo = repo_root();
    let program_files = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    if repo.to_string_lossy().to_lowercase().starts_with(&program_files.to_lowercase()) {
        PathBuf::from(std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into())).join("GpuVM")
    } else {
        repo
    }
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
    fn a_checkout_keeps_its_data_in_the_repository() {
        assert!(repo_root().join("profiles").join("base.json").exists());
        assert_eq!(data_root(), repo_root());
    }
}

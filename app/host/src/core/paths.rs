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
        exe_dir.ancestors().find(|d| d.join("src").join("GpuVM").exists()).map(Path::to_path_buf).unwrap_or(installed)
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

pub fn valid_name(name: &str) -> bool {
    (1..=40).contains(&name.chars().count()) && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

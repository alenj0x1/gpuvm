// The failing checks of Test-GpuVMHost, which creating and importing a machine refuse to go past.

use serde_json::Value;

use crate::core::{gb, profile, round, sys};

pub fn virtualization() -> bool {
    use windows_sys::Win32::System::Threading::IsProcessorFeaturePresent;
    const PF_VIRT_FIRMWARE_ENABLED: u32 = 21;
    let hypervisor = std::arch::x86_64::__cpuid(1).ecx & (1 << 31) != 0;
    // SAFETY: a plain value; Windows answers 0 for a feature it doesn't know.
    hypervisor || unsafe { IsProcessorFeaturePresent(PF_VIRT_FIRMWARE_ENABLED) } != 0
}

// "Name: Detail" for each check that fails, in Test-GpuVMHost's order.
pub fn failures(profile_name: &str, over: Option<&Value>) -> Vec<String> {
    let mut out = Vec::new();
    if !virtualization() {
        out.push("Virtualization: Start Intel VT-x / AMD-V in the BIOS.".to_string());
    }
    let config = match profile::resolve(profile_name, over) {
        Ok(c) => c,
        Err(e) => {
            out.push(format!("Profile {profile_name}: {e}"));
            return out;
        }
    };
    let problems = profile::problems(&config, sys::logical_processors(), gb(sys::memory().total));
    if !problems.is_empty() {
        out.push(format!("Profile {profile_name}: {}", problems.join(" ")));
    }
    let matching = config["gpu"]["match"].as_str().unwrap_or_default();
    if sys::host_gpu(matching).is_none() {
        out.push(format!("GPU: There's no GPU matching '{matching}'."));
    }
    let root = config["vm"]["root"].as_str().unwrap_or_default();
    let drive: String = root.chars().take(2).collect();
    let volume = std::path::Path::new(&format!("{drive}\\")).is_dir();
    if volume && root.len() >= 2 {
        let free = round(gb(sys::drive_free(std::path::Path::new(root))), 0);
        let disk = &config["vm"]["disk"];
        let need = if disk["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("Fixed")) { disk["sizeGB"].as_f64().unwrap_or(0.0) + 10.0 } else { 40.0 };
        if free < need {
            out.push(format!("Space: {free} GB free on {drive}; about {need} GB are needed"));
        }
    } else {
        out.push(format!("Space: The drive for {root} doesn't exist"));
    }
    if sys::virtual_machine_platform() == "Disabled" {
        out.push("Virtual Machine Platform: Windows' \"Virtual Machine Platform\" is off: GpuVM can turn it on (needs a restart).".to_string());
    } else if !sys::service_exists("vmcompute") {
        out.push("Host Compute Service: The Host Compute Service (vmcompute) is missing; restart after turning on Virtual Machine Platform.".to_string());
    }
    out
}

pub fn assert_passes(profile_name: &str, over: Option<&Value>) -> Result<(), String> {
    let failed = failures(profile_name, over);
    if failed.is_empty() { Ok(()) } else { Err(format!("This PC doesn't pass the check: {}", failed.join("; "))) }
}

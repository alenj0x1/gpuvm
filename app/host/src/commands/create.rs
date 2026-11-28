// Creating a machine from a Windows ISO: the edition picked from the image, Windows applied once per image into a
// prepared base (DISM and bcdboot at idle priority), copied and grown for the machine, the unattended install, GpuVM's
// guest scripts, the streaming components and the GPU driver written into it offline, then its agent. Copies of a
// template, agent machines and disposable ones are made by the module.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::power::{self, power_state};
use super::transfer::{install_agent, machine_from_disk, now};
use crate::core::volume::{self, FolderMount, IsoAttach, Part};
use crate::core::{acl, dism, download, gb, json as js, lowprio, paths, profile, secure, state, sys};
use crate::hcs::{disk, machine};
use crate::worker::{only, pattern_error, Args, Ctx, PASS};

const BASE_FORMAT: u32 = 1;
const BASE_DISK_GB: u64 = 32;

fn flag(args: &Args, key: &str) -> bool {
    args.get(key).is_some_and(js::truthy)
}

pub(super) struct FileSet {
    pub(super) folders: Vec<String>,
    pub(super) files: Vec<String>,
}

// Read-GpuDriverFileSetCache: what is copied from this PC into the machine, only while it is still under the driver's
// folders. Without a valid list the module reads it from WMI.
pub(super) fn driver_files(pnp: &str, version: &str) -> Option<FileSet> {
    let entry = js::read(&paths::data_root().join("gpu-driver-files.json")).ok()?;
    if !entry["pnpDeviceId"].as_str().is_some_and(|p| p.eq_ignore_ascii_case(pnp)) || !entry["driverVersion"].as_str().is_some_and(|v| v.eq_ignore_ascii_case(version)) {
        return None;
    }
    let windir = std::env::var("windir").ok()?;
    let windows = format!("{}\\", paths::full(&windir).trim_end_matches('\\'));
    let store = format!("{windows}System32\\DriverStore\\FileRepository\\").to_lowercase();
    let inf = format!("{windows}INF\\").to_lowercase();
    let list = |v: &Value| -> Vec<String> {
        match v {
            Value::Array(a) => a.iter().map(|x| x.as_str().unwrap_or_default().to_string()).collect(),
            Value::String(s) => vec![s.clone()],
            _ => Vec::new(),
        }
    };
    let (folders, files) = (list(&entry["driverStoreFolders"]), list(&entry["files"]));
    if folders.is_empty() {
        return None;
    }
    let plain = |f: &str| !f.is_empty() && paths::full(f).eq_ignore_ascii_case(f);
    for f in &folders {
        if !plain(f) || !f.to_lowercase().starts_with(&store) || !Path::new(f).is_dir() {
            return None;
        }
    }
    for f in &files {
        let l = f.to_lowercase();
        if !plain(f) || !l.starts_with(&windows.to_lowercase()) || l.starts_with(&inf) || !Path::new(f).is_file() {
            return None;
        }
    }
    Some(FileSet { folders, files })
}

fn escape(v: &str) -> String {
    v.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn user_locale() -> String {
    let mut buf = [0u16; 85];
    let n = unsafe { windows_sys::Win32::Globalization::GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) } as usize;
    String::from_utf16_lossy(&buf[..n.saturating_sub(1)])
}

fn time_zone() -> String {
    let mut tz: windows_sys::Win32::System::Time::DYNAMIC_TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::Time::GetDynamicTimeZoneInformation(&mut tz) };
    let k = &tz.TimeZoneKeyName;
    String::from_utf16_lossy(&k[..k.iter().position(|&c| c == 0).unwrap_or(k.len())])
}

fn admin_group(language: &str) -> &'static str {
    match language.split('-').next().unwrap_or_default().to_lowercase().as_str() {
        "es" | "pt" => "Administradores",
        "fr" => "Administrateurs",
        "de" => "Administratoren",
        _ => "Administrators",
    }
}

// ConvertTo-ComputerName: the NetBIOS name, 15 letters, digits and hyphens at most.
pub fn computer_name(name: &str) -> String {
    let mut slug = String::new();
    let mut dash = false;
    for c in name.chars().flat_map(char::to_lowercase) {
        let base = match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            other => other,
        };
        if base.is_ascii_lowercase() || base.is_ascii_digit() {
            slug.push(base);
            dash = false;
        } else if !dash {
            slug.push('-');
            dash = true;
        }
    }
    let mut clean = slug.trim_matches('-').to_uppercase();
    if clean.is_empty() {
        clean = "GPUVM".into();
    }
    if clean.len() > 15 {
        clean = clean[..15].trim_end_matches('-').to_string();
    }
    clean
}

// New-UnattendXml.
fn unattend(computer: &str, user: &str, password: &str, language: &str, auto_logon: bool) -> Result<String, String> {
    let template = paths::repo_root().join("templates").join("unattend.xml");
    let mut xml = std::fs::read_to_string(&template).map_err(|e| format!("{}: {e}", template.display()))?;
    let locale = user_locale();
    let values = [
        ("ComputerName", computer.to_string()),
        ("TimeZone", time_zone()),
        ("InputLocale", locale.clone()),
        ("SystemLocale", language.to_string()),
        ("UILanguage", language.to_string()),
        ("UserLocale", locale),
        ("UserName", user.to_string()),
        ("AdminGroup", admin_group(language).to_string()),
        ("Password", password.to_string()),
    ];
    for (k, v) in values {
        xml = xml.replace(&format!("{{{{{k}}}}}"), &escape(&v));
    }
    let auto = if auto_logon {
        format!("      <AutoLogon>\r\n        <Enabled>true</Enabled>\r\n        <Username>{}</Username>\r\n        <Password>\r\n          <Value>{}</Value>\r\n          <PlainText>true</PlainText>\r\n        </Password>\r\n        <LogonCount>9999999</LogonCount>\r\n      </AutoLogon>", escape(user), escape(password))
    } else {
        String::new()
    };
    xml = xml.replace("{{AutoLogon}}", &auto);
    if let Some(i) = xml.find("{{") {
        if let Some(j) = xml[i + 2..].find("}}") {
            let inner = &xml[i + 2..i + 2 + j];
            if !inner.is_empty() && inner.chars().all(|c| c.is_alphanumeric() || c == '_') {
                return Err(format!("A placeholder was left unreplaced in unattend.xml: {{{{{inner}}}}}"));
            }
        }
    }
    Ok(xml)
}

struct GuestFile {
    source: PathBuf,
    destination: String,
    sha256: String,
}

struct Streaming {
    files: Vec<GuestFile>,
    config_json: Value,
    state: Value,
}

fn audio(s: &Value) -> bool {
    s["audio"].as_str().is_some_and(|a| a.eq_ignore_ascii_case("usb") || a.eq_ignore_ascii_case("vbcable"))
}

// New-StreamingPayload: the components (checked against their hashes), GpuVM's Sunshine and the guest's settings.
fn streaming_payload(config: &Value, ctx: &mut Ctx) -> Result<Option<Streaming>, String> {
    let s = &config["streaming"];
    if !js::truthy(s) || s["provider"].as_str() == Some("none") {
        return Ok(None);
    }
    let manifest = download::manifest();
    let sunshine = s["provider"].as_str().is_some_and(|p| p.eq_ignore_ascii_case("sunshine"));
    let mut names = Vec::new();
    if sunshine {
        names.push("sunshine");
    }
    if js::truthy(&s["virtualDisplay"]) {
        names.push("vdd");
    }
    if audio(s) {
        names.push("usbip");
    }
    if js::truthy(&s["virtualDisplay"]) {
        names.push("nefcon");
    }
    let mut files = Vec::new();
    for name in names {
        let source = download::component(name, &manifest, &mut |m| ctx.progress(m))?;
        files.push(GuestFile { source, destination: "streaming".into(), sha256: manifest[name]["sha256"].as_str().unwrap_or_default().into() });
    }
    if sunshine {
        let bundle = paths::repo_root().join("sunshine");
        for key in ["sunshine.exe", r"tools\sunshine_wgc_capture.exe"] {
            let path = bundle.join(key);
            if !path.is_file() {
                return Err(format!("This GpuVM build is missing its Sunshine ({}). A developer's copy publishes it with gpuvm-sunshine\\gpuvm\\publish.ps1.", path.display()));
            }
            let sha = download::file_sha256(&path).unwrap_or_default();
            let parent = Path::new(key).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            let destination = if parent.is_empty() { r"streaming\fork".to_string() } else { format!(r"streaming\fork\{parent}") };
            files.push(GuestFile { source: path, destination, sha256: sha });
        }
    }
    let password = secure::random_password();
    Ok(Some(Streaming {
        files,
        config_json: json!({
            "provider": s["provider"],
            "user": "gpuvm",
            "password": password,
            "gpuMatch": config["gpu"]["match"],
            "virtualDisplay": js::truthy(&s["virtualDisplay"]),
            "disableHyperVVideo": js::truthy(&s["disableHyperVVideo"]),
            "audio": s["audio"],
            "sunshine": s["sunshine"],
        }),
        state: json!({ "provider": s["provider"], "user": "gpuvm", "password": secure::protect(&password)?, "pairedClient": null }),
    }))
}

fn icacls(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("icacls.exe").args(args).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).creation_flags(0x0800_0000).status().is_ok_and(|s| s.success())
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let target = to.join(entry.file_name());
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target).map_err(|e| format!("{}: {e}", target.display()))?;
        }
    }
    Ok(())
}

fn write_json(path: &Path, data: &Value) -> Result<(), String> {
    state::write(path, data)
}

// Copy-GpuDriverToWindows: DriverStore folders go to HostDriverStore (where GPU-P looks for them), staged first.
fn copy_driver(set: &FileSet, root: &Path) -> Result<(usize, usize), String> {
    let host_store = root.join(r"Windows\System32\HostDriverStore\FileRepository");
    let staging = root.join(r"Windows\System32\HostDriverStore\FileRepository.gpuvm-new");
    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    for folder in &set.folders {
        let src = Path::new(folder);
        if src.exists() {
            copy_tree(src, &staging.join(src.file_name().unwrap_or_default()))?;
        }
    }
    if host_store.exists() {
        std::fs::remove_dir_all(&host_store).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&staging, &host_store).map_err(|e| e.to_string())?;
    let mut copied = 0;
    for file in set.files.iter().filter(|f| Path::new(f).is_file()) {
        let target = root.join(&file[3..]);
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::copy(file, &target).map_err(|e| format!("{}: {e}", target.display()))?;
        copied += 1;
    }
    Ok((set.folders.len(), copied))
}

// Initialize-NewGuestWindows.
fn prepare_guest(root: &Path, config: &Value, unattend_xml: &str, streaming: Option<&Streaming>, set: &FileSet, ctx: &mut Ctx) -> Result<(), String> {
    ctx.progress("Preparing the unattended install and the guest scripts");
    let panther = root.join(r"Windows\Panther");
    std::fs::create_dir_all(&panther).map_err(|e| e.to_string())?;
    std::fs::write(panther.join("unattend.xml"), format!("{unattend_xml}\r\n")).map_err(|e| e.to_string())?;
    let guest = root.join("GpuVM");
    std::fs::create_dir_all(&guest).map_err(|e| e.to_string())?;
    let g = guest.to_string_lossy().into_owned();
    icacls(&[&g, "/setowner", "*S-1-5-32-544", "/Q"]);
    if !icacls(&[&g, "/inheritance:r", "/grant:r", "*S-1-5-32-544:(OI)(CI)F", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-545:(OI)(CI)RX", "/Q"]) {
        return Err("Couldn't restrict the permissions of the guest's C:\\GpuVM.".into());
    }
    copy_tree(&paths::repo_root().join("guest"), &guest)?;
    write_json(&guest.join("guest-config.json"), &config["guest"])?;
    if let Some(s) = streaming {
        for f in &s.files {
            if !f.sha256.is_empty() && !download::file_sha256(&f.source).unwrap_or_default().eq_ignore_ascii_case(&f.sha256) {
                return Err(format!("The file {} changed since it was verified; it won't be copied to the VM.", f.source.display()));
            }
            let target = guest.join(&f.destination);
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            std::fs::copy(&f.source, target.join(f.source.file_name().unwrap_or_default())).map_err(|e| e.to_string())?;
        }
        write_json(&guest.join(r"streaming\streaming-config.json"), &s.config_json)?;
    }
    ctx.progress("Copying the GPU driver to the guest");
    let (folders, files) = copy_driver(set, root)?;
    ctx.progress(&format!("Driver copied: {folders} DriverStore folders and {files} files"));
    Ok(())
}

// New-WindowsBaseVhdx: GPT with EFI, MSR and Windows; the image applied by DISM and made bootable by bcdboot.
fn build_base(path: &Path, image_file: &str, index: u32, ctx: &mut Ctx) -> Result<(), String> {
    ctx.progress("Preparing Windows from this ISO (first time only, 5 to 15 minutes; you can keep using your PC)");
    disk::create_dynamic(path, BASE_DISK_GB << 30)?;
    let attached = disk::attach(path, false)?;
    let n = attached.number;
    let starts = volume::partition_gpt(n, [Part { kind: volume::GPT_BASIC, bytes: Some(260 << 20) }, Part { kind: volume::GPT_MSR, bytes: Some(16 << 20) }, Part { kind: volume::GPT_BASIC, bytes: None }])?;
    let applied = (|| {
        let efi_vol = volume::volume_at(n, starts[0], Duration::from_secs(30))?;
        volume::format(&efi_vol, "FAT32", "System")?;
        let os_vol = volume::volume_at(n, starts[2], Duration::from_secs(30))?;
        volume::format(&os_vol, "NTFS", "Windows")?;
        let efi = FolderMount::new(&efi_vol)?;
        let os = FolderMount::new(&os_vol)?;
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let dism_exe = format!(r"{system}\System32\Dism.exe");
        let code = lowprio::run(&dism_exe, &["/Apply-Image", &format!("/ImageFile:{image_file}"), &format!("/Index:{index}"), &format!("/ApplyDir:{}", os.path.display())])?;
        if code != 0 {
            return Err(format!("DISM failed to apply the image (code {}; details in {system}\\Logs\\DISM\\dism.log).", code as i32));
        }
        use std::os::windows::process::CommandExt;
        let status = std::process::Command::new(format!(r"{system}\System32\bcdboot.exe"))
            .arg(os.path.join("Windows"))
            .arg("/s")
            .arg(&efi.path)
            .args(["/f", "UEFI"])
            .stdout(std::process::Stdio::null())
            .creation_flags(0x0800_0000)
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("bcdboot failed (code {}).", status.code().unwrap_or(-1)));
        }
        Ok(())
    })();
    let _ = volume::set_partition_type(n, starts[0], volume::GPT_EFI);
    drop(attached);
    applied
}

fn set_read_only(path: &Path, value: bool) {
    if let Ok(md) = std::fs::metadata(path) {
        let mut p = md.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        p.set_readonly(value);
        let _ = std::fs::set_permissions(path, p);
    }
}

// Get-WindowsBaseDisk: Windows from this image, applied once and kept read-only in <root>\.bases\<key>.
fn base_disk(root: &Path, image_file: &str, image: &dism::Image, language: &str, ctx: &mut Ctx) -> Result<PathBuf, String> {
    let key = image.key(BASE_FORMAT);
    let bases = root.join(".bases");
    let dir = bases.join(&key);
    let vhd = dir.join("base.vhdx");
    if vhd.exists() {
        ctx.progress("Windows from this ISO is already prepared; copying it");
        return Ok(vhd);
    }
    acl::init_root(root)?;
    std::fs::create_dir_all(&bases).map_err(|e| e.to_string())?;
    acl::protect_shared(&bases)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let free = sys::drive_free_gb(&bases);
    if free < 40.0 {
        return Err(format!("There's no room to prepare Windows: about 40 GB free are needed and there are {free} GB."));
    }
    // One still attached is another build in progress: deleting it fails and it stays.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            if n.starts_with("building-") && n.ends_with(".vhdx") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let building = dir.join(format!("building-{}.vhdx", crate::win::random_hex()));
    let made = (|| {
        build_base(&building, image_file, image.index, ctx)?;
        set_read_only(&building, true);
        write_json(&dir.join("base.json"), &json!({ "edition": image.name, "language": language, "imageFile": image_file, "createdAt": now() }))?;
        if !vhd.exists() {
            std::fs::rename(&building, &vhd).map_err(|e| e.to_string())?;
        }
        Ok::<(), String>(())
    })();
    if building.exists() {
        set_read_only(&building, false);
        let _ = std::fs::remove_file(&building);
    }
    made?;
    Ok(vhd)
}

// New-WindowsVhdx (dynamic): the base copied at a pace that keeps the PC responsive, grown, and prepared offline.
fn machine_disk(path: &Path, size_gb: u64, base: &Path, prepare: &mut dyn FnMut(&Path, &mut Ctx) -> Result<(), String>, ctx: &mut Ctx) -> Result<(), String> {
    if path.exists() {
        return Err(format!("The disk {} already exists.", path.display()));
    }
    ctx.progress("Copying Windows to the machine's disk");
    let (seconds, rate, pauses) = lowprio::paced_copy(base, path)?;
    ctx.progress(&format!("Windows copied ({} s, {} MB/s, {pauses} pauses to keep your PC responsive)", grouped(seconds), grouped(rate)));
    disk::resize(path, size_gb << 30)?;
    let attached = disk::attach(path, false)?;
    let (start, _, _) = volume::largest_basic(attached.number).map_err(|_| format!("The Windows partition wasn't found in {}.", path.display()))?;
    let vol = volume::volume_at(attached.number, start, Duration::from_secs(30))?;
    volume::grow_to_max(attached.number, &vol)?;
    let mount = FolderMount::new(&vol)?;
    if !mount.path.join(r"Windows\System32").is_dir() {
        return Err(format!("The partition in {} doesn't contain Windows.", path.display()));
    }
    let done = prepare(&mount.path, ctx);
    drop(mount);
    drop(attached);
    done
}

// .NET's {0:N0}: rounded, with thousands separators.
fn grouped(x: f64) -> String {
    let digits = format!("{}", x.round() as i64);
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 && c != '-' {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn register_iso(path: &str, vm: &str) -> Result<(), String> {
    let file = paths::data_root().join("isos.json");
    let mut entries: Vec<Value> = if file.exists() { js::read(&file)?["isos"].as_array().cloned().unwrap_or_default().into_iter().filter(js::truthy).collect() } else { Vec::new() };
    let pos = entries.iter().position(|e| e["path"].as_str().is_some_and(|p| p.eq_ignore_ascii_case(path)));
    let mut entry = match pos {
        Some(i) => entries.remove(i),
        None => json!({ "path": path, "addedAt": now(), "lastUsed": null, "usedBy": [] }),
    };
    entry["lastUsed"] = json!(now());
    let mut used: Vec<String> = Vec::new();
    for u in entry["usedBy"].as_array().cloned().unwrap_or_default().iter().filter_map(Value::as_str).chain(std::iter::once(vm)) {
        if !u.is_empty() && !used.iter().any(|x| x.eq_ignore_ascii_case(u)) {
            used.push(u.to_string());
        }
    }
    entry["usedBy"] = json!(used);
    entries.insert(0, entry);
    write_json(&file, &json!({ "isos": entries }))
}

fn start_new(root: &Path, name: &str, ctx: &mut Ctx) -> Value {
    let started = (|| {
        let m = machine::load(root, name)?;
        if power_state(&m) == "Off" {
            power::assert_free_memory(gb(m.memory_mb << 20), 0.0)?;
        }
        power::transition(&m, true, ctx, |ctx| power::start_machine(root, name, ctx))
    })();
    match started {
        Ok(()) => json!({ "started": true, "startError": null, "neededGB": null, "freeGB": null }),
        Err(message) => {
            ctx.warning(&format!("The VM was created but couldn't turn on: {message}"));
            let num = |s: &str| s.replace(',', ".").parse::<f64>().ok();
            let (mut needed, mut free) = (None, None);
            if let Some(rest) = message.split("needs ").nth(1) {
                if let Some((a, b)) = rest.split_once(" GB free and there are ") {
                    needed = num(a);
                    free = b.split(" GB").next().and_then(num);
                }
            }
            json!({ "started": false, "startError": message, "neededGB": needed, "freeGB": free })
        }
    }
}

pub fn create(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "IsoPath", "Profile", "Override", "Edition", "Credential", "Template", "Start", "Disposable", "Use", "AgentUser", "ForAgent", "Confirm", "WhatIf"])?;
    for key in ["Template", "Disposable", "Use", "ForAgent", "WhatIf"] {
        if args.get(key).is_some_and(js::truthy) {
            return Err(PASS.into());
        }
    }
    let name = args.get("Name").and_then(Value::as_str).unwrap_or_default();
    if !name.is_empty() && !paths::valid_name(name) {
        return Err(pattern_error("Name", name, r"^[\w-]{1,40}$"));
    }
    if name.is_empty() {
        return Err("Choose a name for the machine (-Name).".into());
    }
    let root = paths::default_root()?;
    if machine::load(&root, name).is_ok() {
        return Err(format!("There's already a VM called '{name}'."));
    }
    let profile_name = args.get("Profile").and_then(Value::as_str).unwrap_or("balanced");
    let over = args.get("Override").filter(|o| o.is_object());
    super::hostcheck::assert_passes(profile_name, over)?;
    let config = profile::resolve(profile_name, over)?;
    let iso = args.get("IsoPath").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).or_else(|| config["iso"].as_str().filter(|s| !s.is_empty()).map(str::to_string));
    let Some(iso) = iso else { return Err("Choose the Windows image (ISO).".into()) };
    let edition = args.get("Edition").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| config["guest"]["edition"].as_str().unwrap_or_default().to_string());
    // Without a password the module asks for one.
    let Some(cred) = args.get("Credential").filter(|c| c["user"].is_string() && c["password"].is_string()) else { return Err(PASS.into()) };
    let gpu_match = config["gpu"]["match"].as_str().unwrap_or_default().to_string();
    let host = sys::host_gpu(&gpu_match);
    // The driver's file list comes from WMI the first time: that, and an ISO someone has open, stay in the module.
    let file_set = match &host {
        Some(g) => match driver_files(&g.pnp_id, &g.driver_version) {
            Some(s) => Some(s),
            None => return Err(PASS.into()),
        },
        None => None,
    };
    let iso_full = paths::full(&iso);
    if !Path::new(&iso_full).exists() {
        return Err(format!("Cannot find path '{iso}' because it does not exist."));
    }
    let attached_iso = match volume::attach_iso(Path::new(&iso_full))? {
        IsoAttach::Attached(i) => i,
        IsoAttach::InUse => return Err(PASS.into()),
    };
    let iso_mount = FolderMount::new(&attached_iso.volume)?;
    let image_file = ["install.wim", "install.esd"].iter().map(|f| iso_mount.path.join("sources").join(f)).find(|p| p.is_file());
    let Some(image_file) = image_file else { return Err(format!("The ISO doesn't contain sources\\install.wim or install.esd: {iso_full}")) };
    let image_file = image_file.to_string_lossy().into_owned();
    let images = dism::images(&image_file)?;
    let wanted = edition.to_lowercase();
    let image = images.iter().find(|i| i.name.to_lowercase() == wanted).or_else(|| images.iter().find(|i| i.name.to_lowercase().ends_with(&format!(" {wanted}"))));
    let Some(image) = image.cloned() else {
        return Err(format!("There's no '{edition}' edition in the image. Available: {}", images.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(", ")));
    };
    let language = image.language();
    ctx.progress(&format!("Edition: {} ({language})", image.name));
    let user = cred["user"].as_str().unwrap_or_default();
    let password = cred["password"].as_str().unwrap_or_default();
    let xml = unattend(&computer_name(name), user, password, &language, js::truthy(&config["guest"]["autoLogon"]))?;
    let streaming = streaming_payload(&config, ctx)?;

    // The HCS backend's New.
    if root.join(name).exists() {
        return Err(format!("The folder {} already exists from an earlier attempt. Choose another name or delete it.", root.join(name).display()));
    }
    acl::init_root(&root)?;
    let Some(gpu) = host else { return Err(format!("The GPU '{gpu_match}' wasn't found on the host.")) };
    let set = file_set.unwrap();
    ctx.progress(&format!("Reading the files of driver {} for {}", gpu.driver_version, gpu.name));
    let staging = root.join(format!(".staging-{name}.vhdx"));
    let made = (|| {
        let base = base_disk(&root, &image_file, &image, &language, ctx)?;
        let size_gb = config["vm"]["disk"]["sizeGB"].as_f64().unwrap_or(128.0) as u64;
        machine_disk(&staging, size_gb, &base, &mut |win, ctx| prepare_guest(win, &config, &xml, streaming.as_ref(), &set, ctx), ctx)?;
        let dir = machine_from_disk(&root, name, &config, machine::DiskSource::Own(&staging))?;
        let agent = install_agent(&root, name, ctx)?;
        Ok::<(PathBuf, Value), String>((dir, agent))
    })();
    let (dir, agent) = match made {
        Ok(v) => v,
        Err(e) => {
            ctx.progress("Creation failed; cleaning up what was already made");
            if root.join(name).join("hcs-machine.json").exists() {
                if let Ok(m) = machine::load(&root, name) {
                    let _ = machine::delete(&m);
                }
            }
            let _ = std::fs::remove_file(&staging);
            return Err(e);
        }
    };
    let pending: Vec<Value> = config["guest"]["apps"].as_array().cloned().unwrap_or_default();
    let saved = json!({
        "name": name,
        "backend": "hcs",
        "profile": config["name"],
        "config": config,
        "vmDir": dir,
        "vhdPath": dir.join("disk.vhdx"),
        "gpu": { "name": gpu.name, "pnpDeviceId": gpu.pnp_id, "driverVersion": gpu.driver_version, "syncedAt": now() },
        "agentChannel": agent,
        "createdAt": now(),
        "toolVersion": super::transfer::TOOL_VERSION,
        "edition": image.name,
        "streaming": streaming.as_ref().map(|s| s.state.clone()).unwrap_or(Value::Null),
        "guest": { "user": user, "password": secure::protect(password)? },
        "pendingApps": pending,
    });
    state::save(&root, name, &saved)?;
    if let Err(e) = register_iso(&iso_full, name) {
        ctx.warning(&format!("Couldn't remember the ISO: {e}"));
    }
    drop(iso_mount);
    drop(attached_iso);
    ctx.progress(&format!("VM '{name}' is ready. The first time, Windows finishes setting itself up (a few minutes)."));
    if streaming.is_some() {
        ctx.progress(&format!("To see it with the GPU: ./gpuvm.ps1 connect -Name {name}"));
    }
    let start = flag(args, "Start").then(|| start_new(&root, name, ctx));
    let mut list = Map::new();
    list.insert("Name".into(), json!(name));
    let mut info = super::lifecycle::list(&list, ctx)?;
    if let Some(Value::Object(o)) = info.first_mut() {
        if let Some(id) = machine::load(&root, name).ok().and_then(|m| m.vm_id) {
            o.insert("vmId".into(), json!(id.to_lowercase()));
        }
        if let Some(Value::Object(s)) = start {
            for k in ["started", "startError", "neededGB", "freeGB"] {
                o.insert(k.into(), s[k].clone());
            }
        }
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computer_names_fit_netbios() {
        assert_eq!(computer_name("t54-rust"), "T54-RUST");
        assert_eq!(computer_name("Máquina_de_juegos-2026"), "MAQUINA-DE-JUEG");
        assert_eq!(computer_name("___"), "GPUVM");
        assert_eq!(computer_name("abcdefghijklmn-pq"), "ABCDEFGHIJKLMN");
    }

    #[test]
    fn numbers_are_grouped_like_dotnet() {
        assert_eq!(grouped(36.4), "36");
        assert_eq!(grouped(1234.5), "1,235");
        assert_eq!(grouped(260.0), "260");
    }

    #[test]
    fn unattend_follows_the_module() {
        let xml = unattend("WIN11", "gpuvm", "P&ss<word>", "es-ES", true).unwrap();
        assert!(xml.contains("P&amp;ss&lt;word&gt;"));
        assert!(xml.contains("<Group>Administradores</Group>"));
        assert!(xml.contains("<Enabled>true</Enabled>") && xml.contains(r"C:\GpuVM\setup.ps1"));
        assert!(!unattend("WIN11", "gpuvm", "x", "en-US", false).unwrap().contains("<AutoLogon>"));
        assert_eq!(computer_name("Café gaming rig 2026"), "CAFE-GAMING-RIG");
    }

    #[test]
    fn unattend_escapes_and_fills_every_placeholder() {
        let xml = unattend("PC", "gpuvm", "a<b&\"c", "es-MX", true).unwrap();
        assert!(xml.contains("<Value>a&lt;b&amp;&quot;c</Value>"));
        assert!(xml.contains("<Group>Administradores</Group>"));
        assert!(!xml.contains("{{"));
    }
}

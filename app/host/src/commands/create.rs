// Creating a machine from a Windows ISO: the edition picked from the image, Windows applied once per image into a
// prepared base (DISM and bcdboot at idle priority), copied and grown for the machine, the unattended install, GpuVM's
// guest scripts, the streaming components and the GPU driver written into it offline, then its agent. Or a copy of a
// template: a differencing disk on its newest layer with its own streaming identity and agent. Either can be a
// disposable machine or an agent machine.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::driver::{self, FileSet};
use super::maintenance::copy_driver;
use super::power::{self, power_state};
use super::transfer::{install_agent, machine_from_disk, now};
use crate::core::volume::{self, FolderMount, Part};
use crate::core::{acl, dism, download, gb, gpu_share, json as js, lowprio, paths, profile, secure, state, sys};
use crate::hcs::{disk, machine, safe};
use crate::worker::{only, pattern_error, Args, Ctx};

const BASE_FORMAT: u32 = 1;
const BASE_DISK_GB: u64 = 32;

fn flag(args: &Args, key: &str) -> bool {
    args.get(key).is_some_and(js::truthy)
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
    let manifest = download::manifest();
    let bundle = paths::repo_root().join("sunshine");
    streaming_payload_from(config, &manifest, &bundle, &mut |name, manifest| download::component(name, manifest, &mut |m| ctx.progress(m)))
}

type Component<'a> = dyn FnMut(&str, &Value) -> Result<PathBuf, String> + 'a;

fn streaming_payload_from(config: &Value, manifest: &Value, bundle: &Path, component: &mut Component) -> Result<Option<Streaming>, String> {
    let s = &config["streaming"];
    if !js::truthy(s) || s["provider"].as_str() == Some("none") {
        return Ok(None);
    }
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
        let source = component(name, manifest)?;
        files.push(GuestFile { source, destination: "streaming".into(), sha256: manifest[name]["sha256"].as_str().unwrap_or_default().into() });
    }
    if sunshine {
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

fn json_bytes(data: &Value) -> Result<Vec<u8>, String> {
    // Line breaks as ConvertTo-Json writes them on Windows, as state::write does.
    Ok((serde_json::to_string_pretty(data).map_err(|e| e.to_string())?.replace('\n', "\r\n") + "\r\n").into_bytes())
}

// C:\GpuVM in the guest: Administrators and SYSTEM, Users may read.
const GUEST_DIR_SDDL: &str = "O:BAD:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)(A;OICI;0x1200a9;;;BU)";
// What GpuVM's guest runner keeps while a command runs (its arguments, Sunshine's web login): SYSTEM and
// Administrators only, not the Users read access the rest of C:\GpuVM has.
const RUN_DIR_SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

// Initialize-NewGuestWindows. Into a freshly applied image from an ISO the user chose, whose volume any local user can
// reach through \\?\Volume{...} while it is attached: every write goes by handle, so a link the image carries or
// someone plants (a junction to this PC's C:\Windows) is never written through as administrator.
fn prepare_guest(root: &Path, config: &Value, unattend_xml: &str, streaming: Option<&Streaming>, set: Option<&FileSet>, ctx: &mut Ctx) -> Result<(), String> {
    ctx.progress("Preparing the unattended install and the guest scripts");
    safe::write_file(root, Path::new(r"Windows\Panther\unattend.xml"), format!("{unattend_xml}\r\n").as_bytes())?;
    let guest = Path::new("GpuVM");
    safe::make_folder(root, guest, Some(GUEST_DIR_SDDL)).map_err(|e| format!("Couldn't prepare the guest's C:\\GpuVM: {e}"))?;
    safe::copy_tree(&paths::repo_root().join("guest"), root, guest, &mut |_| {})?;
    safe::make_folder(root, &guest.join("hcs-run"), Some(RUN_DIR_SDDL)).map_err(|e| format!("Couldn't prepare the guest's C:\\GpuVM\\hcs-run: {e}"))?;
    safe::write_file(root, &guest.join("guest-config.json"), &json_bytes(&config["guest"])?)?;
    if let Some(s) = streaming {
        for f in &s.files {
            if !f.sha256.is_empty() && !download::file_sha256(&f.source).unwrap_or_default().eq_ignore_ascii_case(&f.sha256) {
                return Err(format!("The file {} changed since it was verified; it won't be copied to the VM.", f.source.display()));
            }
            let file = guest.join(&f.destination).join(f.source.file_name().unwrap_or_default());
            safe::copy_file(&f.source, root, &file)?;
        }
        safe::write_file(root, &guest.join(r"streaming\streaming-config.json"), &json_bytes(&s.config_json)?)?;
    }
    if let Some(set) = set {
        ctx.progress("Copying the GPU driver to the guest");
        let (folders, files) = copy_driver(set, root)?;
        ctx.progress(&format!("Driver copied: {folders} DriverStore folders and {files} files"));
    }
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
        let os = FolderMount::new(&os_vol)?;
        let system = paths::windows_dir().display().to_string();
        let dism_exe = paths::system_exe("Dism.exe").display().to_string();
        let code = lowprio::run(&dism_exe, &["/Apply-Image", &format!("/ImageFile:{image_file}"), &format!("/Index:{index}"), &format!("/ApplyDir:{}", os.path.display())])?;
        if code != 0 {
            return Err(format!("DISM failed to apply the image (code {}; details in {system}\\Logs\\DISM\\dism.log).", code as i32));
        }
        // bcdboot takes only a drive letter. /offline makes it use the image's own boot files: on an updated host it
        // otherwise looks for the 2023 "EX" boot manager, which older images lack, and writes no boot manager at all.
        let efi = volume::LetterMount::new(&efi_vol)?;
        std::fs::create_dir_all(Path::new(&efi.root).join(r"EFI\Microsoft\Boot")).map_err(|e| format!("Couldn't prepare the boot volume: {e}"))?;
        let bcdboot = |offline: bool| {
            use std::os::windows::process::CommandExt;
            std::process::Command::new(paths::system_exe("bcdboot.exe"))
                .arg(os.path.join("Windows")).arg("/s").arg(efi.root.trim_end_matches('\\')).args(["/f", "UEFI"]).args(offline.then_some("/offline"))
                .stdin(std::process::Stdio::null()).creation_flags(0x0800_0000).output().map_err(|e| e.to_string())
        };
        let mut out = bcdboot(true)?;
        if out.status.code() == Some(87) {
            out = bcdboot(false)?;
        }
        if !out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
            let detail = text.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("").to_string();
            return Err(format!("bcdboot failed (code {}). {detail}", out.status.code().unwrap_or(-1)).trim_end().to_string());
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
        state::write(&dir.join("base.json"), &json!({ "edition": image.name, "language": language, "imageFile": image_file, "createdAt": now() }))?;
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
    // Worked on through its volume path, by handle: a folder mount would itself be a link the safe writes refuse.
    let root = Path::new(&vol);
    if !safe::is_dir(root, Path::new(r"Windows\System32")) {
        return Err(format!("The partition in {} doesn't contain Windows.", path.display()));
    }
    let done = prepare(root, ctx);
    drop(attached);
    done
}

// .NET's {0:N0}: rounded, with thousands separators.
pub(super) fn grouped(x: f64) -> String {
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
    state::write(&file, &json!({ "isos": entries }))
}

fn start_new(root: &Path, name: &str, disposable: bool, ctx: &mut Ctx) -> Value {
    let started = (|| -> Result<(), NotStarted> {
        let m = machine::load(root, name)?;
        if power_state(&m) == "Off" {
            if let Some(short) = power::memory_short(gb(m.memory_mb << 20)) {
                return Err(NotStarted::Memory(short));
            }
        }
        power::transition(&m, true, ctx, |ctx| power::start_machine(root, name, ctx))?;
        if disposable {
            power::mark_disposable_started(root, name)?;
        }
        Ok(())
    })();
    if let Err(why) = &started {
        ctx.warning(&format!("The VM was created but couldn't turn on: {}", why.message()));
    }
    start_outcome(started)
}

enum NotStarted {
    Memory(power::MemoryShort),
    Other(String),
}

impl NotStarted {
    fn message(&self) -> String {
        match self {
            NotStarted::Memory(short) => short.to_string(),
            NotStarted::Other(e) => e.clone(),
        }
    }
}

impl From<String> for NotStarted {
    fn from(e: String) -> NotStarted {
        NotStarted::Other(e)
    }
}

// What a new machine's start answers; the MCP reads neededGB and freeGB to say how much memory is missing.
fn start_outcome(started: Result<(), NotStarted>) -> Value {
    let short = match &started {
        Err(NotStarted::Memory(short)) => Some(short),
        _ => None,
    };
    json!({
        "started": started.is_ok(),
        "startError": started.as_ref().err().map(NotStarted::message),
        "neededGB": short.map(|s| s.needed_gb),
        "freeGB": short.map(|s| s.free_gb),
    })
}

fn in_set(param: &str, value: &str, set: &[&str]) -> Result<String, String> {
    match set.iter().find(|s| s.eq_ignore_ascii_case(value)) {
        Some(s) => Ok(s.to_string()),
        None => Err(format!("Cannot validate argument on parameter '{param}'. The argument \"{value}\" does not belong to the set \"{}\" specified by the ValidateSet attribute. Supply an argument that is in the set and then try the command again.", set.join(","))),
    }
}

// Add-DefaultMemory: the override with this memory unless it names one.
fn default_memory(over: Option<&Value>, gb: u64) -> Value {
    let mut copy = over.filter(|o| o.is_object()).cloned().unwrap_or_else(|| json!({}));
    let mut vm = copy["vm"].as_object().cloned().unwrap_or_default();
    vm.entry("memoryGB").or_insert(json!(gb));
    copy["vm"] = Value::Object(vm);
    copy
}

// Get-TemplateMachineOverride: the template's memory and processors unless the override names them.
fn template_machine_override(meta: &Value, over: Option<&Value>) -> Value {
    let mut copy = over.filter(|o| o.is_object()).cloned().unwrap_or_else(|| json!({}));
    let mut vm = copy["vm"].as_object().cloned().unwrap_or_default();
    let source = &meta["config"]["vm"];
    if source.is_object() {
        if !vm.contains_key("memoryGB") && js::truthy(&source["memoryGB"]) {
            vm.insert("memoryGB".into(), json!(source["memoryGB"].as_f64().unwrap_or(0.0).round() as i64));
        }
        let count = &source["cpu"]["count"];
        if js::truthy(count) {
            let mut cpu = vm.get("cpu").and_then(Value::as_object).cloned().unwrap_or_default();
            cpu.entry("count").or_insert(json!(count.as_f64().unwrap_or(0.0).round() as i64));
            vm.insert("cpu".into(), Value::Object(cpu));
        }
    }
    copy["vm"] = Value::Object(vm);
    copy
}

// The memory (GB) a plain copy of the template turns on with, as from_template gives it without a profile.
pub(super) fn template_copy_memory_gb(meta: &Value) -> Result<f64, String> {
    let config = profile::resolve("balanced", Some(&template_machine_override(meta, None)))?;
    Ok(config["vm"]["memoryGB"].as_f64().unwrap_or(0.0).trunc())
}

// New-TemplateCloneConfig: Windows, its apps and password from the template; a differencing disk of its exact size.
fn clone_config(mut config: Value, meta: &Value) -> Value {
    config["guest"] = meta["config"]["guest"].clone();
    config["vm"]["disk"]["sizeGB"] = json!(meta["sizeGB"].as_f64().unwrap_or(0.0).round() as i64);
    config["vm"]["disk"]["type"] = json!("Differencing");
    if let Some(o) = config.as_object_mut() {
        o.shift_remove("iso");
    }
    config
}

const SUNSHINE_CONFIG: &str = r"Program Files\Sunshine\config";
const SUNSHINE_STATE_LIMIT: u64 = 1 << 20;

// The web login as Sunshine stores it (httpcommon.cpp save_user_creds): the SHA-256 of password + salt, written by
// util::hex, which puts the digest's bytes last to first, in upper case.
fn sunshine_hash(password: &str, salt: &str) -> String {
    crate::wire::sha256(format!("{password}{salt}").as_bytes()).iter().rev().map(|b| format!("{b:02X}")).collect()
}

// Reset-ClonedGuestIdentity: Sunshine makes a new identity and certificate when they are missing, and the copy gets
// its own web login (`web`: user and password) instead of the template's; never the template's agent secret or its
// answer file. Everything on the guest's volume is read and written by handle, never through a link.
fn reset_cloned_identity(volume: &Path, web: Option<(&str, &str)>) -> Result<(), String> {
    let config = Path::new(SUNSHINE_CONFIG);
    let state_path = config.join("sunshine_state.json");
    let state = safe::read_json(volume, &state_path, SUNSHINE_STATE_LIMIT)?;
    if state.is_some() || safe::is_dir(volume, config) {
        let mut s = state.filter(Value::is_object).unwrap_or_else(|| json!({}));
        let o = s.as_object_mut().unwrap();
        o.shift_remove("root");
        if let Some((user, password)) = web {
            let salt: String = secure::random_password().chars().take(16).collect();
            o.insert("username".into(), json!(user));
            o.insert("password".into(), json!(sunshine_hash(password, &salt)));
            o.insert("salt".into(), json!(salt));
        }
        safe::replace_file(volume, &state_path, &serde_json::to_vec_pretty(&s).map_err(|e| e.to_string())?)?;
    }
    for pem in [r"credentials\cacert.pem", r"credentials\cakey.pem"] {
        safe::delete_file(volume, &config.join(pem))?;
    }
    super::transfer::clean_copy(volume)
}

const DISPOSABLE_RESERVE_GB: f64 = 20.0;
const AGENT_MEMORY_GB: u64 = 4;

#[allow(clippy::too_many_arguments)]
fn from_template(root: &Path, name: &str, template: &str, profile_name: &str, over: Option<&Value>, start: bool, disposable: bool, profile_given: bool, for_agent: bool, gpu: GpuAsk, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    let base = super::templates::read(root, template)?;
    let meta = &base.meta;
    let over = if profile_given { over.cloned() } else { Some(template_machine_override(meta, over)) };
    let size = meta["sizeGB"].as_f64().unwrap_or(0.0).round() as i64;
    let disk_over = json!({ "vm": { "disk": { "type": "Dynamic", "sizeGB": size } } });
    let check_over = match &over {
        Some(o) => js::merge(o, &disk_over),
        None => disk_over,
    };
    let mut failed = super::hostcheck::failures(profile_name, Some(&check_over));
    if disposable {
        let budget = super::machines::fresh_budget(root, root, None);
        let available = budget["availableGB"].as_f64().unwrap_or(0.0);
        if available < DISPOSABLE_RESERVE_GB {
            failed.push(format!("Disk: A disposable machine needs {} GB free on {} besides what is reserved for the other machines; there are {} GB.", DISPOSABLE_RESERVE_GB, budget["drive"].as_str().unwrap_or_default(), available));
        }
    }
    if !failed.is_empty() {
        return Err(format!("This PC doesn't pass the check: {}", failed.join("; ")));
    }
    let mut config = clone_config(profile::resolve(profile_name, over.as_ref())?, meta);
    let agent_copy = meta["use"].as_str() == Some("agent");
    if for_agent && !agent_copy {
        return Err(format!("An agent session can only copy a template made for agents, and '{template}' isn't one (its source wasn't an agent machine)."));
    }
    if agent_copy {
        agent_copy_config(&mut config);
    }
    let gpu = gpu.decide(disposable, agent_copy)?;

    // The HCS backend's Clone.
    if root.join(name).exists() {
        return Err(format!("The folder {} already exists from an earlier attempt. Choose another name or delete it.", root.join(name).display()));
    }
    acl::init_root(root)?;
    ctx.progress(&format!("Creating the disk on top of the template '{template}'"));
    let layer = base.layers.last().cloned().ok_or("The template has no disk.")?;
    let dir = machine_from_disk(root, name, &config, machine::DiskSource::Template(&layer), gpu)?;
    // Each copy has its own Sunshine web login: a copy's guest can't sign in to its siblings' Sunshine.
    let web = meta["streaming"].is_object().then(|| (meta["streaming"]["user"].as_str().filter(|u| !u.is_empty()).unwrap_or("gpuvm").to_string(), secure::random_password()));
    let host_gpu = if gpu { sys::host_gpu(config["gpu"]["match"].as_str().unwrap_or_default()) } else { None };
    let driver = host_gpu.filter(|g| needs_driver(&meta["gpu"], g));
    let agent = (|| {
        {
            let attached = disk::attach(&dir.join("disk.vhdx"), false)?;
            let vol = attached.windows_volume(Duration::from_secs(15)).ok_or_else(|| format!("The Windows partition wasn't found in {}.", dir.join("disk.vhdx").display()))?;
            ctx.progress("Giving the copy its own streaming identity");
            reset_cloned_identity(Path::new(&vol), web.as_ref().map(|(u, p)| (u.as_str(), p.as_str())))?;
            if let Some(g) = &driver {
                ctx.progress(&format!("Reading the files of driver {} for {}", g.driver_version, g.name));
                let set = driver::file_set(&g.pnp_id, &g.driver_version)?;
                ctx.progress("Copying the GPU driver to the guest");
                let (folders, files) = copy_driver(&set, Path::new(&vol))?;
                // The driver brings NVIDIA's own files: the template's games mode files go back over them.
                let games = crate::core::games::Files::of(&crate::core::games::of(meta))?;
                crate::hcs::offline::place_nvapi(Path::new(&vol), games.nvapi.as_deref())?;
                crate::hcs::offline::place_gl_bridge(Path::new(&vol), games.gl())?;
                ctx.progress(&format!("Driver copied: {folders} DriverStore folders and {files} files"));
            }
        }
        install_agent(root, name, ctx)
    })();
    let agent = match agent {
        Ok(a) => a,
        Err(e) => {
            ctx.progress("Creation failed; cleaning up what was already made");
            if let Ok(m) = machine::load(root, name) {
                let _ = machine::delete(&m);
            }
            return Err(e);
        }
    };
    let mut saved = copy_state(name, template, &config, &dir, meta, agent, disposable, agent_copy, &super::templates::bundled_stamp());
    saved["gpuShared"] = json!(gpu);
    if let Some(g) = &driver {
        saved["gpu"] = json!({ "name": g.name, "pnpDeviceId": g.pnp_id, "driverVersion": g.driver_version, "syncedAt": now() });
        if let Ok(files) = crate::core::games::Files::of(&crate::core::games::of(meta)) {
            files.record(&mut saved);
        }
    }
    if let Some((user, password)) = &web {
        saved["streaming"]["user"] = json!(user);
        saved["streaming"]["password"] = json!(secure::protect(password)?);
    }
    state::save(root, name, &saved)?;
    ctx.progress(&format!("VM '{name}' is ready, based on the template '{template}'."));
    let started = start.then(|| start_new(root, name, disposable, ctx));
    with_start(root, name, started, ctx)
}

// A copy that shares the GPU needs the PC's driver in its Windows: a template made without the GPU has none, and one
// made on an older driver has that one.
fn needs_driver(template_gpu: &Value, host: &sys::Gpu) -> bool {
    template_gpu["driverVersion"].as_str() != Some(host.driver_version.as_str())
}

// New-GpuVM's -Gpu: what was asked, or the default for the kind of machine. Never the GPU while Windows here lacks the
// fix for the escape through it: asked for, that is refused; by default, the machine is made without it.
struct GpuAsk {
    asked: Option<bool>,
    for_agents: bool,
}

impl GpuAsk {
    fn decide(&self, disposable: bool, agent_copy: bool) -> Result<bool, String> {
        decide_gpu(self.asked, gpu_share::default_for(disposable, self.for_agents || agent_copy), gpu_share::host_block())
    }
}

pub(super) fn decide_gpu(asked: Option<bool>, default: bool, blocked: Option<String>) -> Result<bool, String> {
    match (asked, blocked) {
        (Some(true), Some(why)) => Err(why),
        (Some(a), _) => Ok(a),
        (None, Some(_)) => Ok(false),
        (None, None) => Ok(default),
    }
}

// An agent machine is isolated whatever its config says, and keeps the Hyper-V display for the agent.
fn agent_copy_config(config: &mut Value) {
    if config["vm"]["network"]["isolation"] == json!(false) {
        config["vm"]["network"]["isolation"] = json!(true);
    }
    if config["streaming"].is_object() {
        config["streaming"]["disableHyperVVideo"] = json!(false);
    }
}

// A template copy's state: the template's Windows, apps and streaming; an agent copy is born an agent machine with its
// agent pending.
#[allow(clippy::too_many_arguments)]
fn copy_state(name: &str, template: &str, config: &Value, dir: &Path, meta: &Value, agent: Value, disposable: bool, agent_copy: bool, bundled: &Map<String, Value>) -> Value {
    let mut saved = json!({
        "name": name,
        "backend": "hcs",
        "profile": config["name"],
        "config": config,
        "vmDir": dir,
        "vhdPath": dir.join("disk.vhdx"),
        "gpu": meta["gpu"],
        "template": template,
        "agentChannel": agent,
        "createdAt": now(),
        "toolVersion": super::transfer::TOOL_VERSION,
        "edition": meta["edition"],
        "streaming": meta["streaming"],
        "guest": super::guest_password::for_copy(&meta["guest"]),
        "pendingRename": true,
    });
    // The template's disk carries what games mode changed in its Windows.
    if meta["games"].is_object() {
        saved["games"] = meta["games"].clone();
        saved["gamesFiles"] = meta["gamesFiles"].clone();
    }
    // reset_cloned_identity removed the template's certificate: the copy's own is pinned on its first open.
    if let Some(s) = saved["streaming"].as_object_mut() {
        s.shift_remove("certSha256");
    }
    if js::truthy(&meta["gamepad"]) {
        saved["gamepad"] = json!(super::inside::ps_string(&meta["gamepad"]));
    }
    let list = |v: &Value| match v {
        Value::Array(a) => json!(a),
        Value::Null => json!([]),
        one => json!([one]),
    };
    saved["pendingApps"] = list(&meta["pendingApps"]);
    saved["installedApps"] = list(&meta["installedApps"]);
    if disposable {
        saved["disposable"] = json!({ "createdAt": now(), "startedAt": null });
    }
    if agent_copy {
        saved["use"] = json!("agent");
        let sign_in = if meta["agentSignInAs"].as_str() == Some("own") { "own" } else { "agent" };
        saved["agent"] = json!({ "pending": true, "signInAs": sign_in });
        if js::truthy(&meta["updatedAt"]) && js::truthy(&meta["components"]) && !super::templates::stale(meta, bundled) {
            saved["streamingFromTemplate"] = json!(true);
        }
    }
    saved
}

// Add-StartResult on Get-GpuVM's answer: the machine's id, and how starting it went.
fn with_start(root: &Path, name: &str, start: Option<Value>, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    let mut list = Map::new();
    list.insert("Name".into(), json!(name));
    let mut info = super::lifecycle::list(&list, ctx)?;
    if let Some(Value::Object(o)) = info.first_mut() {
        if !o.contains_key("vmId") {
            if let Some(id) = machine::load(root, name).ok().and_then(|m| m.vm_id) {
                o.insert("vmId".into(), json!(id.to_lowercase()));
            }
        }
        if let Some(Value::Object(s)) = start {
            for k in ["started", "startError", "neededGB", "freeGB"] {
                o.insert(k.into(), s[k].clone());
            }
        }
    }
    Ok(info)
}

// Initialize-GpuVMAgentUse: the machine becomes an agent machine, with the agent installed now if it runs.
fn init_agent_use(root: &Path, name: &str, user: &str, ctx: &mut Ctx) -> Result<(), String> {
    let mut saved = state::load(root, name)?;
    saved["agent"] = json!({ "pending": true, "signInAs": user });
    saved["use"] = json!("agent");
    state::save(root, name, &saved)?;
    let done = (|| {
        if power_state(&machine::load(root, name)?) == "Running" && js::truthy(&saved["guest"]) {
            super::inside::wait_ready(root, name, ctx, 1800, "Waiting for Windows")?;
        }
        let mut a = Map::new();
        a.insert("Name".into(), json!(name));
        a.insert("Use".into(), json!("agent"));
        super::inside::set_use(&a, ctx)
    })();
    if let Err(e) = done {
        ctx.warning(&format!("The machine is ready, but GpuVM's agent isn't installed yet: {e}"));
    }
    Ok(())
}

/// The name of a disposable copy nobody named (with a number after it when it is taken).
pub fn copy_name(template: &str) -> String {
    format!("{}-desechable", template.chars().take(29).collect::<String>())
}

pub fn create(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "IsoPath", "Profile", "Override", "Edition", "Credential", "Template", "Start", "Disposable", "Use", "AgentUser", "ForAgent", "Gpu", "Confirm", "WhatIf"])?;
    let whatif = flag(args, "WhatIf");
    let mut name = args.get("Name").and_then(Value::as_str).unwrap_or_default().to_string();
    if !name.is_empty() && !paths::valid_name(&name) {
        return Err(pattern_error("Name", &name, r"^[\w-]{1,40}$"));
    }
    let template = args.get("Template").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    if let Some(t) = &template {
        if !paths::valid_name(t) {
            return Err(pattern_error("Template", t, r"^[\w-]{1,40}$"));
        }
    }
    let use_ = match args.get("Use").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        Some(u) => Some(in_set("Use", u, &["agent"])?),
        None => None,
    };
    let agent_user = match args.get("AgentUser").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        Some(u) => in_set("AgentUser", u, &["agent", "own"])?,
        None => "agent".to_string(),
    };
    let for_agent = flag(args, "ForAgent");
    let disposable = flag(args, "Disposable");
    let gpu_ask = GpuAsk {
        asked: match args.get("Gpu") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(_) => return Err("Cannot process argument transformation on parameter 'Gpu'.".into()),
        },
        for_agents: for_agent || use_.is_some(),
    };
    let mut start = flag(args, "Start");
    if for_agent && template.is_none() {
        return Err("An agent session only makes copies of a template made for agents.".into());
    }
    let mut over = args.get("Override").filter(|o| o.is_object()).cloned();
    if use_.is_some() {
        let with_memory = default_memory(over.as_ref(), AGENT_MEMORY_GB);
        // Its first-time setup must not turn the Hyper-V display off (the agent needs a display before any viewer).
        over = Some(js::merge(&with_memory, &json!({ "streaming": { "disableHyperVVideo": false } })));
    }
    let root = paths::default_root()?;
    if disposable {
        let Some(t) = &template else { return Err("A disposable machine is made from a template (-Template).".into()) };
        if name.is_empty() {
            name = super::transfer::free_name(&root, &copy_name(t))?;
        }
        start = true;
    }
    if name.is_empty() {
        return Err("Choose a name for the machine (-Name).".into());
    }
    let name = name.as_str();
    if machine::load(&root, name).is_ok() {
        return Err(format!("There's already a VM called '{name}'."));
    }
    let profile_name = args.get("Profile").and_then(Value::as_str).unwrap_or("balanced");
    if let Some(t) = &template {
        if ["IsoPath", "Edition", "Credential"].iter().any(|k| args.get(*k).is_some_and(js::truthy)) {
            return Err("With -Template, Windows, its edition and its password come from the template; remove -IsoPath, -Edition and -Credential.".into());
        }
        if whatif {
            return Ok(Vec::new());
        }
        let made = from_template(&root, name, t, profile_name, over.as_ref(), start, disposable, args.contains_key("Profile"), for_agent, gpu_ask, ctx)?;
        let Some(_) = use_ else { return Ok(made) };
        init_agent_use(&root, name, &agent_user, ctx)?;
        let started = made.first().filter(|m| m.get("started").is_some()).map(|m| json!({ "started": m["started"], "startError": m["startError"], "neededGB": m["neededGB"], "freeGB": m["freeGB"] }));
        return with_start(&root, name, started, ctx);
    }
    let over = over.as_ref();
    super::hostcheck::assert_passes(profile_name, over)?;
    let config = profile::resolve(profile_name, over)?;
    let iso = args.get("IsoPath").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).or_else(|| config["iso"].as_str().filter(|s| !s.is_empty()).map(str::to_string));
    let Some(iso) = iso else { return Err("Choose the Windows image (ISO).".into()) };
    let edition = args.get("Edition").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| config["guest"]["edition"].as_str().unwrap_or_default().to_string());
    // The module asked for one in a console; the service has none to ask in.
    let Some(cred) = args.get("Credential").filter(|c| c["user"].is_string() && c["password"].is_string()) else { return Err("The VM needs a user name.".into()) };
    let gpu_shared = gpu_ask.decide(false, false)?;
    let gpu_match = config["gpu"]["match"].as_str().unwrap_or_default().to_string();
    let host = sys::host_gpu(&gpu_match);
    let iso_full = paths::full(&iso);
    if !Path::new(&iso_full).exists() {
        return Err(format!("Cannot find path '{iso}' because it does not exist."));
    }
    let attached_iso = volume::attach_iso(Path::new(&iso_full))?;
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
    if whatif {
        return Ok(Vec::new());
    }
    let streaming = streaming_payload(&config, ctx)?;

    // The HCS backend's New.
    if root.join(name).exists() {
        return Err(format!("The folder {} already exists from an earlier attempt. Choose another name or delete it.", root.join(name).display()));
    }
    acl::init_root(&root)?;
    let gpu = match host {
        Some(g) if gpu_shared => Some(g),
        None if gpu_shared => return Err(format!("The GPU '{gpu_match}' wasn't found on the host.")),
        _ => None,
    };
    let set = match &gpu {
        Some(g) => {
            ctx.progress(&format!("Reading the files of driver {} for {}", g.driver_version, g.name));
            Some(driver::file_set(&g.pnp_id, &g.driver_version)?)
        }
        None => None,
    };
    let staging = root.join(format!(".staging-{name}.vhdx"));
    let made = (|| {
        let base = base_disk(&root, &image_file, &image, &language, ctx)?;
        let size_gb = config["vm"]["disk"]["sizeGB"].as_f64().unwrap_or(128.0) as u64;
        machine_disk(&staging, size_gb, &base, &mut |win, ctx| prepare_guest(win, &config, &xml, streaming.as_ref(), set.as_ref(), ctx), ctx)?;
        let dir = machine_from_disk(&root, name, &config, machine::DiskSource::Own(&staging), gpu_shared)?;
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
        "gpu": gpu.as_ref().map(|g| json!({ "name": g.name, "pnpDeviceId": g.pnp_id, "driverVersion": g.driver_version, "syncedAt": now() })),
        "gpuShared": gpu_shared,
        "agentChannel": agent,
        "createdAt": now(),
        "toolVersion": super::transfer::TOOL_VERSION,
        "edition": image.name,
        "streaming": streaming.as_ref().map(|s| s.state.clone()).unwrap_or(Value::Null),
        "guest": super::guest_password::record(&root, user, password)?,
        "pendingApps": pending,
    });
    state::save(&root, name, &saved)?;
    if let Err(e) = register_iso(&iso_full, name) {
        ctx.warning(&format!("Couldn't remember the ISO: {e}"));
    }
    drop(iso_mount);
    drop(attached_iso);
    ctx.progress(&format!("VM '{name}' is ready. The first time, Windows finishes setting itself up (a few minutes)."));
    let started = start.then(|| start_new(&root, name, false, ctx));
    if use_.is_some() {
        init_agent_use(&root, name, &agent_user, ctx)?;
    }
    with_start(&root, name, started, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    // A Windows image applied from an ISO the user chose can carry junctions that point at this PC once it is mounted.
    #[test]
    fn preparing_a_new_windows_never_writes_through_its_links() {
        let base = std::env::temp_dir().join(format!("gpuvm-prepare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let junction = |link: &Path| assert!(std::process::Command::new(paths::system_exe("cmd.exe")).args(["/c", "mklink", "/J"]).arg(link).arg(&outside).output().unwrap().status.success());
        let set = FileSet { folders: Vec::new(), files: Vec::new() };
        let config = json!({ "guest": {} });
        let id = Value::Null;
        let mut sink = std::io::sink();
        for (case, link) in [("panther", r"Windows\Panther"), ("guest", "GpuVM"), ("inside", r"GpuVM\run"), ("runner", r"GpuVM\hcs-run")] {
            let vol = base.join(case);
            std::fs::create_dir_all(vol.join(link).parent().unwrap()).unwrap();
            junction(&vol.join(link));
            let e = prepare_guest(&vol, &config, "<unattend/>", None, Some(&set), &mut Ctx::new(&id, &mut sink)).unwrap_err();
            assert!(e.contains("is a link"), "{case}: {e}");
            assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "{case}: nothing written outside");
        }
        let vol = base.join("clean");
        std::fs::create_dir_all(vol.join(r"Windows\System32")).unwrap();
        prepare_guest(&vol, &config, "<unattend/>", None, Some(&set), &mut Ctx::new(&id, &mut sink)).unwrap();
        let acl = String::from_utf8_lossy(&std::process::Command::new(paths::system_exe("icacls.exe")).arg(vol.join(r"GpuVM\hcs-run")).output().unwrap().stdout).to_string();
        assert!(!acl.contains(r"BUILTIN\Users") && !acl.contains(r"BUILTIN\Usuarios") && acl.contains("SYSTEM") && acl.matches("(OI)(CI)(F)").count() == 2, "{acl}");
        let _ = std::process::Command::new(paths::system_exe("cmd.exe")).args(["/c", "rmdir", "/s", "/q"]).arg(&base).output();
    }

    // Everything here is refused before the machines' folder is looked at.
    #[test]
    fn what_a_new_machine_asks_for_is_checked_in_order() {
        let refused = |args: Value| {
            let Value::Object(args) = args else { unreachable!() };
            let id = Value::Null;
            let mut out = Vec::new();
            let e = create(&args, &mut Ctx::new(&id, &mut out)).unwrap_err();
            assert!(out.is_empty(), "{e}");
            e
        };
        assert_eq!(refused(json!({ "Name": "a b", "Other": 1 })), "Argument not allowed: Other");
        assert!(refused(json!({ "Name": "a b", "Template": "c d" })).contains("parameter 'Name'"));
        assert!(refused(json!({ "Name": "a", "Template": "c d", "Use": "x" })).contains("parameter 'Template'"));
        assert!(refused(json!({ "Name": "a", "Use": "x", "AgentUser": "x" })).contains("parameter 'Use'"));
        assert!(refused(json!({ "Name": "a", "AgentUser": "x", "Gpu": 1 })).contains("parameter 'AgentUser'"));
        assert!(refused(json!({ "Name": "a", "Gpu": 1, "ForAgent": true })).contains("parameter 'Gpu'"));
        assert_eq!(refused(json!({ "Name": "a", "ForAgent": true, "Disposable": true })), "An agent session only makes copies of a template made for agents.");
        assert_eq!(refused(json!({ "Disposable": true })), "A disposable machine is made from a template (-Template).");
        assert_eq!(refused(json!({ "Template": "t" })), "Choose a name for the machine (-Name).");
    }

    #[test]
    fn a_copy_keeps_the_templates_memory_and_processors_unless_the_override_names_them() {
        let meta = json!({ "config": { "vm": { "memoryGB": 6, "cpu": { "count": 4 } }, "guest": { "user": "t" } }, "sizeGB": 64.0 });
        assert_eq!(template_machine_override(&meta, None), json!({ "vm": { "memoryGB": 6, "cpu": { "count": 4 } } }));
        let over = json!({ "vm": { "memoryGB": 12 }, "gpu": { "match": "x" } });
        assert_eq!(template_machine_override(&meta, Some(&over)), json!({ "vm": { "memoryGB": 12, "cpu": { "count": 4 } }, "gpu": { "match": "x" } }));
        assert_eq!(default_memory(None, 4), json!({ "vm": { "memoryGB": 4 } }));
        assert_eq!(default_memory(Some(&json!({ "vm": { "memoryGB": 8 } })), 4), json!({ "vm": { "memoryGB": 8 } }));
        let config = json!({ "iso": "x.iso", "vm": { "disk": { "sizeGB": 128, "type": "Dynamic" } }, "guest": { "user": "p" } });
        let c = clone_config(config, &meta);
        assert_eq!(c, json!({ "vm": { "disk": { "sizeGB": 64, "type": "Differencing" } }, "guest": { "user": "t" } }));
    }

    #[test]
    fn a_copy_gets_its_own_sunshine_identity_and_no_agent_secret() {
        let vol = std::env::temp_dir().join(format!("gpuvm-clone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vol);
        let config = vol.join(r"Program Files\Sunshine\config");
        std::fs::create_dir_all(config.join("credentials")).unwrap();
        std::fs::write(config.join("sunshine_state.json"), r#"{"root":{"uniqueid":"A"},"username":"gpuvm"}"#).unwrap();
        std::fs::write(config.join(r"credentials\cacert.pem"), "x").unwrap();
        std::fs::write(config.join(r"credentials\cakey.pem"), "x").unwrap();
        let agent = vol.join(r"ProgramData\GpuVM\Agent");
        std::fs::create_dir_all(&agent).unwrap();
        std::fs::write(agent.join("secret"), "s").unwrap();
        reset_cloned_identity(&vol, None).unwrap();
        assert_eq!(js::read(&config.join("sunshine_state.json")).unwrap(), json!({ "username": "gpuvm" }));
        assert!(!config.join(r"credentials\cacert.pem").exists() && !config.join(r"credentials\cakey.pem").exists());
        assert!(!agent.join("secret").exists());
        std::fs::remove_dir_all(&vol).unwrap();
    }

    #[test]
    fn a_new_machine_gets_the_gpu_asked_for_or_its_kinds_default_never_on_an_unpatched_host() {
        assert_eq!(decide_gpu(None, true, None), Ok(true));
        assert_eq!(decide_gpu(None, false, None), Ok(false));
        assert_eq!(decide_gpu(Some(true), false, None), Ok(true));
        assert_eq!(decide_gpu(Some(false), true, None), Ok(false));
        let why = Some("lacks the update".to_string());
        assert_eq!(decide_gpu(None, true, why.clone()), Ok(false));
        assert_eq!(decide_gpu(Some(false), true, why.clone()), Ok(false));
        assert_eq!(decide_gpu(Some(true), true, why), Err("lacks the update".to_string()));
    }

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

#[cfg(test)]
mod copies {
    use super::*;

    fn junction(link: &Path, target: &Path) {
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().map(|o| o.status.success()).unwrap_or(false);
        assert!(made, "the test could not create a junction");
    }

    #[test]
    fn a_start_without_memory_says_how_much_is_needed_and_free() {
        let short = power::memory_short(1_000_000.0).unwrap();
        let message = short.to_string();
        let v = start_outcome(Err(NotStarted::Memory(short)));
        assert_eq!(v["started"], json!(false));
        assert_eq!(v["startError"], json!(message));
        assert!(v["neededGB"].as_f64().is_some_and(|n| n > 999_999.0), "{v}");
        assert!(v["freeGB"].as_f64().is_some_and(|f| f > 0.0 && f < 1_000_000.0), "{v}");
        let other = start_outcome(Err("HCS failed".to_string().into()));
        assert!(other["neededGB"].is_null() && other["freeGB"].is_null());
        assert_eq!(start_outcome(Ok(())), json!({ "started": true, "startError": null, "neededGB": null, "freeGB": null }));
    }

    #[test]
    fn a_copy_sharing_the_gpu_gets_the_pcs_driver_unless_its_template_has_it() {
        let host = sys::Gpu { name: "NVIDIA GeForce RTX 4060".into(), driver_version: "32.0.16.1088".into(), pnp_id: "PCI-VEN_10DE".into() };
        assert!(needs_driver(&Value::Null, &host), "a template made without the GPU has no driver");
        assert!(needs_driver(&json!({ "driverVersion": "32.0.15.6094" }), &host), "an older driver is replaced");
        assert!(!needs_driver(&json!({ "driverVersion": "32.0.16.1088" }), &host));
    }

    #[test]
    fn a_copy_of_an_agent_template_is_born_an_agent_machine_and_isolated() {
        let meta = json!({ "use": "agent", "agentSignInAs": "own", "pendingApps": "vlc", "installedApps": ["7zip"], "guest": { "user": "gpuvm" }, "streaming": { "provider": "sunshine", "certSha256": "a".repeat(64) } });
        let mut config = json!({ "vm": { "network": { "isolation": false } }, "streaming": { "disableHyperVVideo": true } });
        agent_copy_config(&mut config);
        assert_eq!((config["vm"]["network"]["isolation"].clone(), config["streaming"]["disableHyperVVideo"].clone()), (json!(true), json!(false)));
        let s = copy_state("c1", "tpl", &config, Path::new(r"C:\GpuVM\c1"), &meta, json!({ "vmId": "x" }), true, true, &Map::new());
        assert_eq!(s["use"], json!("agent"));
        assert_eq!(s["agent"], json!({ "pending": true, "signInAs": "own" }));
        assert!(super::super::machines::network_isolation(&s));
        assert_eq!((s["pendingApps"].clone(), s["installedApps"].clone()), (json!(["vlc"]), json!(["7zip"])));
        assert!(s["disposable"]["createdAt"].is_string() && s["disposable"]["startedAt"].is_null());
        assert!(s.get("streamingFromTemplate").is_none(), "a template never updated sets Sunshine up again");
        assert_eq!(s["streaming"], json!({ "provider": "sunshine" }), "the copy's Sunshine makes a new certificate");

        let plain = json!({ "guest": { "user": "gpuvm" } });
        let other = copy_state("c2", "tpl", &json!({}), Path::new(r"C:\GpuVM\c2"), &plain, Value::Null, false, false, &Map::new());
        assert!(other.get("use").is_none() && other.get("agent").is_none() && other.get("disposable").is_none(), "other copies are untouched");
        assert_eq!(other["pendingRename"], json!(true));
        assert_eq!(other["guest"], json!({ "user": "gpuvm", "rotate": true }), "each copy gets its own Windows password");
    }

    #[test]
    fn the_streaming_payload_carries_what_the_profile_asks_for_and_gpuvms_sunshine() {
        let root = std::env::temp_dir().join(format!("gpuvm-payload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bundle = root.join("sunshine");
        std::fs::create_dir_all(bundle.join("tools")).unwrap();
        let manifest = json!({ "sunshine": { "sha256": "A" }, "vdd": { "sha256": "B" }, "usbip": { "sha256": "C" }, "nefcon": { "sha256": "D" } });
        let asked = std::cell::RefCell::new(Vec::<String>::new());
        let mut get = |n: &str, _: &Value| -> Result<PathBuf, String> {
            asked.borrow_mut().push(n.to_string());
            Ok(root.join(n))
        };
        assert!(streaming_payload_from(&json!({ "streaming": { "provider": "none" } }), &manifest, &bundle, &mut get).unwrap().is_none());
        assert!(streaming_payload_from(&json!({}), &manifest, &bundle, &mut get).unwrap().is_none());
        let config = json!({ "streaming": { "provider": "sunshine", "virtualDisplay": true, "audio": "usb" }, "gpu": { "match": "RTX" } });
        let missing = streaming_payload_from(&config, &manifest, &bundle, &mut get).err().unwrap();
        assert!(missing.contains("missing its Sunshine"), "{missing}");
        std::fs::write(bundle.join("sunshine.exe"), b"s").unwrap();
        std::fs::write(bundle.join(r"tools\sunshine_wgc_capture.exe"), b"c").unwrap();
        asked.borrow_mut().clear();
        let p = streaming_payload_from(&config, &manifest, &bundle, &mut get).unwrap().unwrap();
        assert_eq!(*asked.borrow(), vec!["sunshine", "vdd", "usbip", "nefcon"]);
        let dest: Vec<(&str, &str)> = p.files.iter().map(|f| (f.destination.as_str(), f.sha256.as_str())).collect();
        assert_eq!(&dest[..4], &[("streaming", "A"), ("streaming", "B"), ("streaming", "C"), ("streaming", "D")]);
        assert_eq!(dest[4].0, r"streaming\fork");
        assert_eq!(dest[5].0, r"streaming\fork\tools");
        assert_eq!((p.config_json["user"].clone(), p.config_json["gpuMatch"].clone(), p.config_json["virtualDisplay"].clone()), (json!("gpuvm"), json!("RTX"), json!(true)));
        let password = p.config_json["password"].as_str().unwrap();
        assert!(password.len() >= 16 && p.state["password"].as_str().unwrap() != password, "kept protected in the state");
        assert_eq!(crate::core::secure::unprotect(p.state["password"].as_str().unwrap()).unwrap(), password);
        asked.borrow_mut().clear();
        streaming_payload_from(&json!({ "streaming": { "provider": "parsec" } }), &manifest, &bundle, &mut get).unwrap();
        assert!(asked.borrow().is_empty(), "nothing GpuVM ships for another provider");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_copy_gets_its_own_sunshine_identity_and_never_follows_a_planted_link() {
        let root = std::env::temp_dir().join(format!("gpuvm-copy-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let vol = root.join("vol");
        let config = vol.join(r"Program Files\Sunshine\config");
        std::fs::create_dir_all(config.join("credentials")).unwrap();
        std::fs::write(config.join("sunshine_state.json"), r#"{"root":{"uniqueid":"T"},"username":"gpuvm"}"#).unwrap();
        for pem in ["cacert.pem", "cakey.pem"] {
            std::fs::write(config.join("credentials").join(pem), b"pem").unwrap();
        }
        std::fs::create_dir_all(vol.join(r"Windows\Panther")).unwrap();
        std::fs::write(vol.join(r"Windows\Panther\unattend.xml"), b"<Password>").unwrap();
        reset_cloned_identity(&vol, Some(("gpuvm", "copy-password"))).unwrap();
        let state = js::read(&config.join("sunshine_state.json")).unwrap();
        assert!(state.get("root").is_none() && state["username"] == json!("gpuvm"));
        let salt = state["salt"].as_str().unwrap();
        assert_eq!(salt.len(), 16);
        assert_eq!(state["password"], json!(sunshine_hash("copy-password", salt)), "the copy's own web login, not the template's");
        assert!(!config.join(r"credentials\cakey.pem").exists() && !config.join(r"credentials\cacert.pem").exists());
        assert!(!vol.join(r"Windows\Panther\unattend.xml").exists(), "no Windows password in the copy's answer file");

        // The guest replaced its config folder with a link towards the host.
        let outside = root.join("host");
        std::fs::create_dir_all(outside.join("credentials")).unwrap();
        std::fs::write(outside.join(r"credentials\cakey.pem"), b"host key").unwrap();
        std::fs::remove_dir_all(&config).unwrap();
        junction(&config, &outside);
        assert!(reset_cloned_identity(&vol, Some(("gpuvm", "x"))).unwrap_err().contains("is a link"));
        assert_eq!(std::fs::read(outside.join(r"credentials\cakey.pem")).unwrap(), b"host key");
        let _ = std::fs::remove_dir_all(&root);
    }

    // Sunshine's own hash (src/httpcommon.cpp: util::hex(crypto::hash(password + salt))): the digest's bytes from last
    // to first, upper case. Checked against SHA-256("abc") = ba7816bf...15ad.
    #[test]
    fn sunshine_hashes_its_web_login_with_the_digest_reversed() {
        let h = sunshine_hash("ab", "c");
        assert_eq!(h.len(), 64);
        assert!(h.starts_with("AD1500F2") && h.ends_with("BF1678BA"), "{h}");
    }
}

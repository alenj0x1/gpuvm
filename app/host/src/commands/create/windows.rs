// A new machine from a Windows ISO, step by step: what was asked for, the edition found in the image, the driver this
// PC's GPU needs, the disk and the machine, and its state. The ISO stays attached until the machine is saved.

use super::*;

/// The Windows asked for: the image, its edition and the account it is set up with.
struct Wanted<'a> {
    iso: String,
    edition: String,
    user: &'a str,
    password: &'a str,
}

impl<'a> Wanted<'a> {
    fn read(args: &'a Args, config: &Value) -> Result<Wanted<'a>, String> {
        let Some(iso) = text(args, "IsoPath").or_else(|| config["iso"].as_str().filter(|s| !s.is_empty())) else { return Err("Choose the Windows image (ISO).".into()) };
        let edition = text(args, "Edition").unwrap_or_else(|| config["guest"]["edition"].as_str().unwrap_or_default());
        // The module asked for one in a console; the service has none to ask in.
        let Some((user, password)) = args.get("Credential").and_then(|c| c["user"].as_str().zip(c["password"].as_str())) else { return Err("The VM needs a user name.".into()) };
        Ok(Wanted { iso: iso.into(), edition: edition.into(), user, password })
    }
}

/// An edition of Windows in an attached ISO. Dropped, the ISO is unmounted first and detached after.
struct WindowsImage {
    _mount: FolderMount,
    _iso: volume::Iso,
    path: String,
    file: String,
    edition: dism::Image,
    language: String,
}

impl WindowsImage {
    fn open(wanted: &Wanted) -> Result<WindowsImage, String> {
        let (iso, edition) = (&wanted.iso, &wanted.edition);
        let iso_full = paths::full(iso);
        if !Path::new(&iso_full).exists() {
            return Err(format!("Cannot find path '{iso}' because it does not exist."));
        }
        let attached = volume::attach_iso(Path::new(&iso_full))?;
        let mount = FolderMount::new(&attached.volume)?;
        let file = ["install.wim", "install.esd"].iter().map(|f| mount.path.join("sources").join(f)).find(|p| p.is_file());
        let Some(file) = file else { return Err(format!("The ISO doesn't contain sources\\install.wim or install.esd: {iso_full}")) };
        let file = file.to_string_lossy().into_owned();
        let images = dism::images(&file)?;
        let Some(found) = find_edition(&images, edition).cloned() else {
            return Err(format!("There's no '{edition}' edition in the image. Available: {}", images.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(", ")));
        };
        let language = found.language();
        Ok(WindowsImage { _mount: mount, _iso: attached, path: iso_full, file, edition: found, language })
    }
}

// The edition with that name, the first whose name ends in it ("Pro" is "Windows 11 Pro"), or the image with the
// edition ID the name stands for: Windows localizes the image name ("Windows 11 专业版"), not the edition ID.
fn find_edition<'a>(images: &'a [dism::Image], edition: &str) -> Option<&'a dism::Image> {
    let edition = edition.trim();
    let wanted = edition.to_lowercase();
    let by_name = images.iter().find(|i| i.name.to_lowercase() == wanted).or_else(|| images.iter().find(|i| i.name.to_lowercase().ends_with(&format!(" {wanted}"))));
    if by_name.is_some() {
        return by_name;
    }
    let family = wanted.strip_prefix("windows 11 ").or_else(|| wanted.strip_prefix("windows 10 ")).unwrap_or(&wanted);
    let edition_id = edition_id(family);
    images.iter().find(|i| {
        !i.edition_id.is_empty() && (i.edition_id.eq_ignore_ascii_case(edition) || edition_id.is_some_and(|id| i.edition_id.eq_ignore_ascii_case(id)))
    })
}

// The edition IDs (DismImageInfo.EditionId, as DISM has always reported them) for the names used in profiles and
// the console. The same IDs are behind every language's display name.
fn edition_id(edition: &str) -> Option<&'static str> {
    Some(match edition {
        "home" => "Core",
        "home n" => "CoreN",
        "home single language" => "CoreSingleLanguage",
        "home china" | "home country specific" => "CoreCountrySpecific",
        "pro" => "Professional",
        "pro n" => "ProfessionalN",
        "education" => "Education",
        "education n" => "EducationN",
        "pro education" => "ProfessionalEducation",
        "pro education n" => "ProfessionalEducationN",
        "pro for workstations" => "ProfessionalWorkstation",
        "pro for workstations n" => "ProfessionalWorkstationN",
        "enterprise" => "Enterprise",
        "enterprise n" => "EnterpriseN",
        "enterprise ltsc" => "EnterpriseS",
        "enterprise ltsc n" => "EnterpriseSN",
        _ => return None,
    })
}

/// What goes into the machine being made. It shares the GPU when it has one here.
struct Install<'a> {
    root: &'a Path,
    name: &'a str,
    config: &'a Value,
    image: &'a WindowsImage,
    unattend: String,
    streaming: Option<Streaming>,
    gpu: Option<sys::Gpu>,
    driver: Option<FileSet>,
}

pub(super) fn install(root: &Path, r: &Request, args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    let (name, over) = (r.name.as_str(), r.over.as_ref());
    super::super::hostcheck::assert_passes(profile_name(args), over)?;
    let config = profile::resolve(profile_name(args), over)?;
    let wanted = Wanted::read(args, &config)?;
    let gpu_shared = r.gpu.decide(false, false)?;
    let gpu_match = config["gpu"]["match"].as_str().unwrap_or_default();
    let host = sys::host_gpu(gpu_match);
    let image = WindowsImage::open(&wanted)?;
    ctx.progress(&format!("Edition: {} ({})", image.edition.name, image.language));
    let unattend = unattend(&computer_name(name), wanted.user, wanted.password, &image.language, js::truthy(&config["guest"]["autoLogon"]))?;
    if flag(args, "WhatIf") {
        return Ok(Vec::new());
    }
    let streaming = streaming_payload(&config, ctx)?;

    // The HCS backend's New.
    acl::init_root(root)?;
    let creation = state::Creation::begin(root, name)?;
    if root.join(name).exists() {
        return Err(format!("The folder {} already exists from an earlier attempt. Choose another name or delete it.", root.join(name).display()));
    }
    if gpu_shared && host.is_none() {
        return Err(format!("The GPU '{gpu_match}' wasn't found on the host."));
    }
    let gpu = host.filter(|_| gpu_shared);
    let driver = gpu.as_ref().map(|g| driver_files(g, ctx)).transpose()?;
    let new = Install { root, name, config: &config, image: &image, unattend, streaming, gpu, driver };
    new.make_or_undo(&wanted, ctx)?;
    drop(creation);
    if let Err(e) = register_iso(&image.path, name) {
        ctx.warning(&format!("Couldn't remember the ISO: {e}"));
    }
    drop(image);
    ctx.progress(&format!("VM '{name}' is ready. The first time, Windows finishes setting itself up (a few minutes)."));
    let started = r.start.then(|| start_new(root, name, false, ctx));
    if let Some(user) = &r.agent_user {
        init_agent_use(root, name, user, ctx)?;
    }
    with_start(root, name, started, ctx)
}

fn driver_files(g: &sys::Gpu, ctx: &mut Ctx) -> Result<FileSet, String> {
    ctx.progress(&format!("Reading the files of driver {} for {}", g.driver_version, g.name));
    driver::file_set(&g.pnp_id, &g.driver_version)
}

impl Install<'_> {
    fn staging(&self) -> PathBuf {
        self.root.join(format!(".staging-{}.vhdx", self.name))
    }

    // The machine and its saved state; when a step fails, nothing of the machine is left.
    fn make_or_undo(&self, wanted: &Wanted, ctx: &mut Ctx) -> Result<(), String> {
        // Left by an attempt that a power cut ended: nobody else is making this machine now.
        let _ = std::fs::remove_file(self.staging());
        let made = self.make(ctx).and_then(|(dir, agent)| state::save(self.root, self.name, &self.state(&dir, agent, wanted)?));
        made.inspect_err(|_| {
            undo(self.root, self.name, ctx);
            let _ = std::fs::remove_file(self.staging());
        })
    }

    fn make(&self, ctx: &mut Ctx) -> Result<(PathBuf, Value), String> {
        let staging = self.staging();
        let base = base_disk(self.root, &self.image.file, &self.image.edition, &self.image.language, ctx)?;
        let size_gb = self.config["vm"]["disk"]["sizeGB"].as_f64().unwrap_or(128.0) as u64;
        let mut prepare = |win: &Path, ctx: &mut Ctx| prepare_guest(win, self.config, &self.unattend, self.streaming.as_ref(), self.driver.as_ref(), ctx);
        machine_disk(&staging, size_gb, &base, &mut prepare, ctx)?;
        let dir = machine_from_disk(self.root, self.name, self.config, machine::DiskSource::Own(&staging), self.gpu.is_some())?;
        let agent = install_agent(self.root, self.name, ctx)?;
        Ok((dir, agent))
    }

    fn state(&self, dir: &Path, agent: Value, wanted: &Wanted) -> Result<Value, String> {
        let pending: Vec<Value> = self.config["guest"]["apps"].as_array().cloned().unwrap_or_default();
        Ok(json!({
            "name": self.name,
            "backend": "hcs",
            "profile": self.config["name"],
            "config": self.config,
            "vmDir": dir,
            "vhdPath": dir.join("disk.vhdx"),
            "gpu": self.gpu.as_ref().map(|g| json!({ "name": g.name, "pnpDeviceId": g.pnp_id, "driverVersion": g.driver_version, "syncedAt": now() })),
            "gpuShared": self.gpu.is_some(),
            "agentChannel": agent,
            "createdAt": now(),
            "toolVersion": super::super::transfer::TOOL_VERSION,
            "edition": self.image.edition.name,
            "streaming": self.streaming.as_ref().map(|s| s.state.clone()).unwrap_or(Value::Null),
            "guest": super::super::guest_password::record(self.root, wanted.user, wanted.password)?,
            "pendingApps": pending,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edition_is_found_by_its_name_or_its_last_word() {
        let image = |index: u32, name: &str, edition_id: &str| dism::Image {
            index, name: name.into(), edition_id: edition_id.into(), size: 0, architecture: 9, version: String::new(), created: String::new(), modified: String::new(), languages: Vec::new(), default_language: 0,
        };
        let images = [
            image(1, "Windows 11 Home", "Core"),
            image(2, "Windows 11 Pro", "Professional"),
            image(3, "Pro", "Professional"),
            image(4, "Windows 11 Pro N", "ProfessionalN"),
        ];
        let found = |edition: &str| find_edition(&images, edition).map(|i| i.index);
        assert_eq!(found("windows 11 pro"), Some(2));
        assert_eq!(found("PRO"), Some(3), "the whole name goes first");
        assert_eq!(found("Home"), Some(1));
        assert_eq!(found("Education"), None);
    }

    #[test]
    fn a_localized_name_is_found_by_its_edition_id() {
        let image = |index: u32, name: &str, edition_id: &str| dism::Image {
            index, name: name.into(), edition_id: edition_id.into(), size: 0, architecture: 9, version: String::new(), created: String::new(), modified: String::new(), languages: Vec::new(), default_language: 0,
        };
        let images = [
            image(1, "Windows 11 家庭版", "Core"),
            image(2, "Windows 11 家庭单语言版", "CoreSingleLanguage"),
            image(3, "Windows 11 教育版", "Education"),
            image(4, "Windows 11 专业版", "Professional"),
            image(5, "Windows 11 专业教育版", "ProfessionalEducation"),
            image(6, "Windows 11 专业工作站版", "ProfessionalWorkstation"),
        ];
        let found = |edition: &str| find_edition(&images, edition).map(|i| i.index);
        assert_eq!(found("Pro"), Some(4));
        assert_eq!(found("Windows 11 Pro"), Some(4));
        assert_eq!(found("Professional"), Some(4));
        assert_eq!(found("Home"), Some(1));
        assert_eq!(found("Home Single Language"), Some(2));
        assert_eq!(found("Education"), Some(3));
        assert_eq!(found("Pro Education"), Some(5));
        assert_eq!(found("Pro for Workstations"), Some(6));
        assert_eq!(found("Windows 11 专业版"), Some(4), "a localized name still works as written");
    }

    #[test]
    fn the_windows_asked_for_comes_from_the_arguments_then_the_profile() {
        let asked = |args: Value, config: Value| {
            let Value::Object(args) = args else { unreachable!() };
            Wanted::read(&args, &config).map(|w| (w.iso, w.edition, w.user.to_string(), w.password.to_string()))
        };
        let profile = json!({ "iso": "p.iso", "guest": { "edition": "Pro" } });
        let cred = json!({ "user": "u", "password": "p" });
        let given = |iso: &str, edition: &str| Ok((iso.to_string(), edition.to_string(), "u".to_string(), "p".to_string()));
        assert_eq!(asked(json!({ "Credential": cred, "IsoPath": "", "Edition": "" }), profile.clone()), given("p.iso", "Pro"));
        assert_eq!(asked(json!({ "Credential": cred, "IsoPath": "a.iso", "Edition": "Home" }), profile.clone()), given("a.iso", "Home"));
        assert_eq!(asked(json!({}), json!({ "iso": "" })), Err("Choose the Windows image (ISO).".into()));
        assert_eq!(asked(json!({ "Credential": { "user": "u" } }), profile), Err("The VM needs a user name.".into()));
    }
}

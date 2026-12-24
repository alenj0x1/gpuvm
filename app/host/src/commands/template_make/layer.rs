// A template's new layer: a temporary copy gets the install every copy would otherwise get, is shut down cleanly and
// its disk becomes the template's newest, read-only layer, without the agent's secret or Sunshine's identity. Whatever
// fails, the template stays as it was and only the reason is kept.

use std::path::PathBuf;
use std::time::Instant;

use super::*;
use crate::commands::{agent_setup, create, guestops, inside, lifecycle, machines};

const LAYER_IDENTITY: &str = include_str!("../../../../../guest/run/layer-identity.ps1");

/// The temporary machine of this run. Its state carries the run's mark: no other machine is ever taken for it.
struct Copy {
    name: String,
    run: String,
    made: bool,
}

/// The new layer's disk: where the copy's disk waits while it is made ready, and its place in the template.
struct Layer {
    file: String,
    path: PathBuf,
    building: PathBuf,
    /// This run put it there.
    placed: bool,
}

struct Update<'a> {
    root: &'a Path,
    t: &'a templates::Template,
    bundled: &'a Map<String, Value>,
    agent: bool,
    streams: bool,
    copy: Copy,
    layer: Layer,
    watch: Instant,
}

pub(super) fn add(root: &Path, t: &templates::Template, bundled: &Map<String, Value>, ctx: &mut Ctx) -> Result<Value, String> {
    let (n, index) = (&t.name, t.layers.len());
    let file = format!("{n}.{index}.vhdx");
    let mut update = Update {
        root,
        t,
        bundled,
        agent: t.meta["use"].as_str() == Some("agent"),
        streams: t.meta["streaming"].is_object() && t.meta["streaming"]["provider"].as_str() == Some("sunshine"),
        copy: Copy { name: format!("{n}-update").chars().take(40).collect(), run: crate::win::random_hex(), made: false },
        // Windows' disk engine only opens a disk whose name ends in .vhdx.
        layer: Layer { path: t.dir.join(&file), building: t.dir.join(format!("{n}.{index}.building.vhdx")), file, placed: false },
        watch: Instant::now(),
    };
    let marker = t.dir.join("updating.json");
    take_marker(&marker, t, &update.copy)?;
    let made = update.run(ctx);
    if let Err(message) = &made {
        update.note_failure(message);
    }
    update.clean_up(ctx);
    let _ = std::fs::remove_file(&marker);
    made
}

// Only one update per template: the marker is created, never overwritten (a second run stops here).
fn take_marker(marker: &Path, t: &templates::Template, copy: &Copy) -> Result<(), String> {
    let n = t.name.as_str();
    let mark = json!({ "pid": std::process::id(), "startedAt": time::utc_iso(std::time::SystemTime::now()), "copy": copy.name, "run": copy.run });
    match std::fs::OpenOptions::new().write(true).create_new(true).open(marker) {
        Ok(mut f) => {
            use std::io::Write;
            f.write_all(serde_json::to_string_pretty(&mark).unwrap_or_default().as_bytes()).map_err(|e| e.to_string())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if templates::updating(&t.dir) {
                return Err(format!("The template '{n}' is already being updated."));
            }
            state::write(marker, &mark)
        }
        Err(e) => Err(format!("{}: {e}", marker.display())),
    }
}

impl Update<'_> {
    fn run(&mut self, ctx: &mut Ctx) -> Result<Value, String> {
        let n = self.t.name.as_str();
        self.clear_leftovers(ctx)?;
        ctx.progress(&format!("Updating the template '{n}' with this GpuVM's Sunshine{} (a temporary copy, a few minutes)", if self.agent { " and agent" } else { "" }));
        self.make_copy(ctx)?;
        let install_ms = self.install(ctx)?;
        let defender = update_defender(&self.copy.name, ctx);
        let components = self.clear_copy(ctx)?;
        self.shut_down(ctx)?;
        let mut timing = Map::new();
        timing.insert("install".into(), install_ms);
        timing.insert("ready".into(), json!(self.watch.elapsed().as_millis() as u64));
        self.place_disk(ctx)?;
        self.record(components, defender)?;
        timing.insert("total".into(), json!(self.watch.elapsed().as_millis() as u64));
        let index = self.t.layers.len();
        let mb = std::fs::metadata(&self.layer.path).map(|m| m.len()).unwrap_or(0) as f64 / (1u64 << 20) as f64;
        ctx.progress(&format!("Template '{n}' is up to date (layer {index}, {} MB)", round(mb, 0)));
        Ok(json!({ "name": n, "layer": self.layer.file, "layers": index + 1, "ms": timing }))
    }

    // What an update that was cut short left: its layer, its copy and its disk. Never what isn't an update's.
    fn clear_leftovers(&self, ctx: &mut Ctx) -> Result<(), String> {
        let (n, copy, layer_name) = (&self.t.name, &self.copy.name, &self.layer.file);
        let Layer { path: layer, building, .. } = &self.layer;
        if layer.exists() {
            if let Some(locked) = machines::locked(self.root).first() {
                return Err(format!("'{}' is locked and may be built on it: unlock the locked machines first.", locked.name));
            }
            if !templates::children_of(self.root, std::slice::from_ref(layer))?.is_empty() {
                return Err(format!("The template '{n}' has a disk {layer_name} that it doesn't list and a machine uses; GpuVM leaves it alone."));
            }
            set_read_only(layer, false);
            std::fs::remove_file(layer).map_err(|e| format!("{}: {e}", layer.display()))?;
        }
        if !js::truthy(&self.t.meta["guest"]) {
            return Err(format!("GpuVM doesn't know the Windows account of the template '{n}', so it can't update it."));
        }
        if machine::load(self.root, copy).is_ok() {
            let old = state::load(self.root, copy).ok();
            let mine = old.as_ref().is_some_and(|o| o["templateUpdate"].is_object() && inside::ps_string(&o["templateUpdate"]["template"]) == *n);
            if !mine {
                return Err(format!("A machine called '{copy}' exists and isn't an update of '{n}'; rename it so the template can be updated."));
            }
            lifecycle::remove_machine(self.root, copy, true, ctx)?;
        }
        if building.exists() {
            std::fs::remove_file(building).map_err(|e| format!("{}: {e}", building.display()))?;
        }
        Ok(())
    }

    fn make_copy(&mut self, ctx: &mut Ctx) -> Result<(), String> {
        let (root, n, copy, run) = (self.root, &self.t.name, &self.copy.name, &self.copy.run);
        let mut a = Map::new();
        a.insert("Name".into(), json!(copy));
        a.insert("Template".into(), json!(n));
        create::create(&a, ctx)?;
        // The copy was made by this run just now: without its mark no later update would take it as its own.
        let marked = state::load(root, copy).and_then(|mut s| {
            s["templateUpdate"] = json!({ "template": n, "run": run });
            state::save(root, copy, &s)
        });
        if let Err(e) = marked {
            if let Err(gone) = lifecycle::remove_machine(root, copy, true, ctx) {
                ctx.warning(&format!("The temporary copy '{copy}' couldn't be deleted: {gone}"));
            }
            return Err(e);
        }
        self.copy.made = true;
        Ok(())
    }

    // The copy turned on, with this GpuVM's agent and Sunshine installed and Windows ready again; how long the install took.
    fn install(&self, ctx: &mut Ctx) -> Result<Value, String> {
        let (root, copy) = (self.root, self.copy.name.as_str());
        let m = machine::load(root, copy)?;
        power::transition(&m, true, ctx, |ctx| power::start_machine(root, copy, ctx))?;
        let installed = if self.agent { self.install_agent(ctx)? } else { self.install_sunshine(ctx)? };
        if self.streams {
            guestops::install_gamepad(copy, ctx)?;
        }
        // Right after the install Windows shuts down but the machine never turns off; after one more boot it shuts down cleanly.
        if !js::truthy(&installed["restarted"]) {
            agent_setup::restart_cold(root, copy, ctx)?;
        }
        inside::wait_ready(root, copy, ctx, 1800, "Waiting for Windows")?;
        Ok(installed["ms"]["total"].clone())
    }

    fn install_agent(&self, ctx: &mut Ctx) -> Result<Value, String> {
        let (root, copy) = (self.root, self.copy.name.as_str());
        let sign_in = if self.t.meta["agentSignInAs"].as_str() == Some("own") { "own" } else { "agent" };
        let installed = agent_setup::install(root, copy, sign_in, ctx)?;
        if installed["streaming"] == json!("failed") {
            return Err(sunshine_unfinished(&installed["streamingError"]));
        }
        if self.streams && installed["streaming"] != json!("ready") {
            guestops::install_sunshine_capture(root, copy, ctx)?;
        }
        Ok(installed)
    }

    fn install_sunshine(&self, ctx: &mut Ctx) -> Result<Value, String> {
        let (root, copy) = (self.root, self.copy.name.as_str());
        let w = Instant::now();
        inside::wait_ready(root, copy, ctx, 1800, "Waiting for Windows")?;
        guestops::install_sunshine_capture(root, copy, ctx)?;
        guestops::capture_mode(copy, false, ctx)?;
        Ok(json!({ "restarted": false, "ms": { "total": w.elapsed().as_millis() as u64 } }))
    }

    // Read and cleaned inside the copy, not by mounting its disk on this PC: its components' hashes, all this GpuVM's.
    fn clear_copy(&self, ctx: &mut Ctx) -> Result<Map<String, Value>, String> {
        let keys = component_keys(&self.t.meta, self.bundled);
        let components = clear_identity(&self.copy.name, &keys, ctx)?;
        for key in &keys {
            let have = components.get(key).map(inside::ps_string).unwrap_or_default();
            if !have.eq_ignore_ascii_case(&inside::ps_string(&self.bundled[key.as_str()])) {
                let leaf = key.rsplit('\\').next().unwrap_or(key);
                return Err(format!("The temporary copy doesn't have this GpuVM's {leaf}; the template stays as it was."));
            }
        }
        Ok(components)
    }

    fn shut_down(&self, ctx: &mut Ctx) -> Result<(), String> {
        let (root, copy) = (self.root, self.copy.name.as_str());
        ctx.progress("Shutting the temporary copy down");
        if !stop_cleanly(root, copy, ctx)? {
            return Err(format!("Windows in the temporary copy '{copy}' didn't shut down cleanly; the template stays as it was."));
        }
        // The agent ran this cleanup, so its secret and machine id go with the copy off, by the service's own writer.
        machine::clear_agent(&machine::load(root, copy)?)
    }

    // The copy's disk becomes the template's newest layer, and the copy goes.
    fn place_disk(&mut self, ctx: &mut Ctx) -> Result<(), String> {
        let Layer { path: layer, building, .. } = &self.layer;
        let disk_path = machine::load(self.root, &self.copy.name)?.disk();
        let parent = disk::parent_of(&disk_path).ok().flatten();
        let newest = self.t.layers.last().cloned().unwrap_or_default();
        if !parent.is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&newest.to_string_lossy())) {
            return Err("The temporary copy's disk isn't on the template's newest layer; the template stays as it was.".into());
        }
        std::fs::rename(&disk_path, building).map_err(|e| format!("{}: {e}", building.display()))?;
        lifecycle::remove_machine(self.root, &self.copy.name, true, ctx)?;
        self.copy.made = false;
        // The template folder's permissions (Administrators and SYSTEM), not the copy's (it carried the machine's own access).
        let mut icacls = std::process::Command::new(crate::core::paths::system_exe("icacls.exe"));
        if !crate::win::program::status(icacls.arg(building).args(["/reset", "/Q"])).is_ok_and(|s| s.success()) {
            return Err(format!("Couldn't set the permissions of {}.", building.display()));
        }
        std::fs::rename(building, layer).map_err(|e| format!("{}: {e}", layer.display()))?;
        self.layer.placed = true;
        set_read_only(&self.layer.path, true);
        Ok(())
    }

    fn record(&self, components: Map<String, Value>, defender: Option<Value>) -> Result<(), String> {
        let meta_path = self.t.dir.join("template.json");
        let mut data = js::read(&meta_path)?;
        let mut layers: Vec<Value> = self.t.layers.iter().map(|p| json!(p.file_name().unwrap_or_default().to_string_lossy())).collect();
        layers.push(json!(self.layer.file));
        data["layers"] = json!(layers);
        data["components"] = Value::Object(components);
        if self.streams {
            data["gamepad"] = json!("vigembus");
        }
        if let Some(d) = defender {
            data["defender"] = d;
        }
        data["updatedAt"] = json!(now());
        state::write(&meta_path, &data)?;
        let _ = std::fs::remove_file(self.t.dir.join("update-failed.json"));
        Ok(())
    }

    fn note_failure(&self, message: &str) {
        let layer = &self.layer;
        // Put there by this run but not recorded (template.json is swapped in whole, so it either lists it or not): not
        // the template's. One that was there before can be a machine's.
        let listed = js::read(&self.t.dir.join("template.json")).ok().and_then(|d| d["layers"].as_array().cloned()).is_some_and(|l| l.iter().any(|x| x.as_str() == Some(layer.file.as_str())));
        if layer.placed && layer.path.exists() && !listed {
            set_read_only(&layer.path, false);
            let _ = std::fs::remove_file(&layer.path);
        }
        let _ = state::write(&self.t.dir.join("update-failed.json"), &json!({ "at": time::utc_iso(std::time::SystemTime::now()), "message": message }));
    }

    fn clean_up(&self, ctx: &mut Ctx) {
        let (root, copy, building) = (self.root, &self.copy.name, &self.layer.building);
        // Only the copy this run made (by its mark): never another machine with the same name.
        if self.copy.made && machine::load(root, copy).is_ok() {
            let mine = state::load(root, copy).is_ok_and(|s| inside::ps_string(&s["templateUpdate"]["run"]) == self.copy.run);
            if mine {
                if let Err(e) = lifecycle::remove_machine(root, copy, true, ctx) {
                    ctx.warning(&format!("The temporary copy '{copy}' couldn't be deleted: {e}"));
                }
            }
        }
        if building.exists() {
            if let Err(e) = std::fs::remove_file(building) {
                ctx.warning(&format!("{} couldn't be deleted: {e}", building.display()));
            }
        }
    }
}

// Stop-GuestCleanly: true when Windows shut down by itself; turned off (and false) when it didn't in time.
fn stop_cleanly(root: &Path, name: &str, ctx: &mut Ctx) -> Result<bool, String> {
    let off = |secs: u64| {
        let deadline = std::time::Instant::now() + Duration::from_secs(secs);
        while std::time::Instant::now() < deadline && machine::load(root, name).map(|m| power_state(&m) != "Off").unwrap_or(false) {
            std::thread::sleep(Duration::from_secs(1));
        }
        machine::load(root, name).map(|m| power_state(&m) == "Off").unwrap_or(true)
    };
    if off(0) {
        return Ok(true);
    }
    if let Err(e) = crate::core::broker::agent(name, "sys.power", json!({ "action": "shutdown" }), 15) {
        crate::core::power::log(name, &format!("didn't take the shutdown ({e})"));
    }
    if off(120) {
        return Ok(true);
    }
    ctx.warning(&format!("Windows in '{name}' didn't shut down in 120 s; it is turned off."));
    let mut m = machine::load(root, name)?;
    machine::power_off(&mut m)?;
    if !off(30) {
        return Err(format!("'{name}' couldn't be turned off (it is {}).", power_state(&machine::load(root, name)?)));
    }
    Ok(false)
}

// Clear-GuestIdentityForLayer: the copy's own identity removed inside it, and its components' hashes.
fn clear_identity(name: &str, keys: &[String], ctx: &mut Ctx) -> Result<Map<String, Value>, String> {
    ctx.progress("Removing the temporary copy's own identity");
    let out = crate::core::guest::run(name, LAYER_IDENTITY, &[json!(keys)], 180)
        .map_err(|e| if e.contains("didn't finish") { "The temporary copy didn't answer in 3 minutes.".to_string() } else { e })?;
    let result = out.last().cloned().unwrap_or(Value::Null);
    let mut components = Map::new();
    for key in keys {
        let hash = inside::ps_string(&result[key.as_str()]);
        let ok = hash.len() == 64 && hash.chars().all(|c| c.is_ascii_digit() || ('A'..='F').contains(&c));
        components.insert(key.clone(), if ok { json!(hash) } else { Value::Null });
    }
    Ok(components)
}

fn sunshine_unfinished(why: &Value) -> String {
    let why: String = why.as_str().unwrap_or_default().chars().take(300).collect();
    if why.is_empty() {
        return "Sunshine's setup in the temporary copy didn't finish; the template stays as it was.".into();
    }
    format!("Sunshine's setup in the temporary copy didn't finish ({}); the template stays as it was.", why.trim_end_matches('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unfinished_sunshine_setup_says_why() {
        assert_eq!(sunshine_unfinished(&Value::Null), "Sunshine's setup in the temporary copy didn't finish; the template stays as it was.");
        assert_eq!(sunshine_unfinished(&json!("Sunshine didn't answer in 180 s.")), "Sunshine's setup in the temporary copy didn't finish (Sunshine didn't answer in 180 s); the template stays as it was.");
    }
}

#[cfg(all(test, feature = "fake-platform"))]
mod layers {
    use super::*;
    use crate::hcs::fake_platform as fake;

    struct Env {
        root: std::path::PathBuf,
        dir: std::path::PathBuf,
        _fake: fake::Fake,
    }

    // A template with one layer. Its Windows account isn't known, so an update stops before it makes a copy.
    fn env() -> Env {
        let fake = fake::install();
        let root = fake.dir.join("machines");
        let dir = root.join(".templates").join("tpl");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tpl.vhdx"), b"layer").unwrap();
        state::write(&dir.join("template.json"), &json!({ "streaming": { "provider": "sunshine" }, "layers": ["tpl.vhdx"] })).unwrap();
        Env { root, dir, _fake: fake }
    }

    impl Env {
        fn machine(&self, name: &str, parent: &Path) -> machine::Machine {
            let dir = self.root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("disk.vhdx"), b"disk").unwrap();
            fake::set_disk_parent(&dir.join("disk.vhdx"), parent);
            let m = machine::Machine { name: name.into(), dir, memory_mb: 4096, cpus: 2, mac: "00-15-5D-01-02-03".into(), gpu: None, services: Vec::new(), isolated: true,
                ip: None, endpoint: None, vm_id: None, system: Some(machine::new_system_id()), disks: Vec::new(), repair_off: false };
            m.save().unwrap();
            m
        }

        fn update(&self) -> (String, String) {
            let t = templates::read(&self.root, "tpl").unwrap();
            let id = json!(1);
            let mut out = Vec::new();
            let e = add(&self.root, &t, &Map::new(), &mut Ctx::new(&id, &mut out)).unwrap_err();
            (e, String::from_utf8_lossy(&out).into_owned())
        }

        fn failure(&self) -> String {
            failure(&self.dir).expect("the failure is recorded").1
        }
    }

    #[test]
    fn an_update_that_fails_leaves_the_template_as_it_was_and_says_why() {
        let env = env();
        // What an update that was cut short left: its disk half made, and one in place but never listed.
        std::fs::write(env.dir.join("tpl.1.vhdx"), b"unlisted").unwrap();
        set_read_only(&env.dir.join("tpl.1.vhdx"), true);
        std::fs::write(env.dir.join("tpl.1.building.vhdx"), b"half").unwrap();
        state::write(&env.dir.join("updating.json"), &json!({ "pid": std::process::id(), "startedAt": "2020-01-01T00:00:00Z", "copy": "tpl-update" })).unwrap();
        let before = std::fs::read(env.dir.join("template.json")).unwrap();
        let (e, said) = env.update();
        assert_eq!(e, "GpuVM doesn't know the Windows account of the template 'tpl', so it can't update it.");
        assert_eq!(env.failure(), e);
        assert_eq!(said, "", "nothing was started");
        assert_eq!(std::fs::read(env.dir.join("template.json")).unwrap(), before);
        let mut left: Vec<String> = std::fs::read_dir(&env.dir).unwrap().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["template.json", "tpl.vhdx", "update-failed.json"]);
    }

    #[test]
    fn a_machine_with_the_copys_name_that_isnt_an_update_is_left_alone() {
        let env = env();
        let mut meta = js::read(&env.dir.join("template.json")).unwrap();
        meta["guest"] = json!({ "user": "someone" });
        state::write(&env.dir.join("template.json"), &meta).unwrap();
        let m = env.machine("tpl-update", &env.dir.join("tpl.vhdx"));
        for saved in [None, Some(json!({ "name": "tpl-update" })), Some(json!({ "templateUpdate": { "template": "other", "run": "x" } }))] {
            if let Some(saved) = saved {
                state::save(&env.root, "tpl-update", &saved).unwrap();
            }
            let (e, _) = env.update();
            assert_eq!(e, "A machine called 'tpl-update' exists and isn't an update of 'tpl'; rename it so the template can be updated.");
            assert_eq!(env.failure(), e);
            assert!(m.disk().exists() && machine::load(&env.root, "tpl-update").is_ok());
            assert!(!env.dir.join("updating.json").exists());
        }
    }

    #[test]
    fn a_second_update_of_a_template_touches_nothing_of_the_first() {
        let env = env();
        let mark = json!({ "pid": std::process::id(), "startedAt": time::utc_iso(std::time::SystemTime::now()), "copy": "tpl-update", "run": "first" });
        state::write(&env.dir.join("updating.json"), &mark).unwrap();
        std::fs::write(env.dir.join("tpl.1.building.vhdx"), b"the first's").unwrap();
        assert_eq!(env.update().0, "The template 'tpl' is already being updated.");
        assert_eq!(js::read(&env.dir.join("updating.json")).unwrap(), mark);
        assert!(env.dir.join("tpl.1.building.vhdx").exists());
        assert!(!env.dir.join("update-failed.json").exists());
    }

    // A disk that can't be read, or a locked machine, may be built on the disk in the way: it stays until that is known.
    #[test]
    fn an_unlisted_disk_stays_while_a_machine_cant_be_read_or_is_locked() {
        let env = env();
        let used = env.dir.join("tpl.1.vhdx");
        std::fs::write(&used, b"a machine's Windows").unwrap();
        let m = env.machine("m1", &used);
        fake::fail(fake::Api::OpenDisk, 1, fake::Fault::Fail(5));
        let (e, _) = env.update();
        assert!(e.starts_with("Nothing was deleted: the disk of 'm1' couldn't be read"), "{e}");
        assert!(used.exists());

        let record = m.dir.join("hcs-machine.json");
        let good = std::fs::read(&record).unwrap();
        std::fs::write(&record, b"{").unwrap();
        let (e, _) = env.update();
        assert!(e.starts_with("Nothing was deleted: the disk of 'm1' couldn't be read"), "{e}");
        assert!(used.exists());
        std::fs::write(&record, good).unwrap();

        let vaults = crate::core::vault::outside::dir(&env.root);
        std::fs::create_dir_all(&vaults).unwrap();
        std::fs::write(vaults.join("m2.vhdx"), b"vault").unwrap();
        let (e, _) = env.update();
        assert_eq!(e, "'m2' is locked and may be built on it: unlock the locked machines first.");
        assert!(used.exists());
    }

    #[test]
    fn a_template_isnt_deleted_while_a_machine_cant_be_read() {
        let env = env();
        env.machine("m1", &env.dir.join("other.vhdx"));
        let layers = [env.dir.join("tpl.vhdx")];
        assert_eq!(templates::children_of(&env.root, &layers), Ok(Vec::new()));
        fake::fail(fake::Api::OpenDisk, 1, fake::Fault::Fail(5));
        assert!(templates::children_of(&env.root, &layers).unwrap_err().contains("'m1'"));
        let gone = env.machine("m2", &env.dir.join("tpl.vhdx"));
        assert_eq!(templates::children_of(&env.root, &layers), Ok(vec!["m2".to_string()]));
        std::fs::remove_file(gone.disk()).unwrap();
        assert_eq!(templates::children_of(&env.root, &layers), Ok(Vec::new()), "a disk that is gone is on nothing");
    }

    #[test]
    fn a_machine_whose_creation_failed_leaves_its_name_free() {
        let env = env();
        let m = env.machine("m1", &env.dir.join("tpl.vhdx"));
        let id = json!(1);
        create::undo(&env.root, "m1", &mut Ctx::new(&id, &mut Vec::new()));
        assert!(!m.dir.exists() && env.dir.join("tpl.vhdx").exists());
    }

    // template.json put back from a backup no longer lists the newest layer, and a machine made on it is still there.
    #[test]
    fn an_unlisted_disk_a_machine_uses_survives_the_update_that_refuses_it() {
        let env = env();
        let used = env.dir.join("tpl.1.vhdx");
        std::fs::write(&used, b"a machine's Windows").unwrap();
        set_read_only(&used, true);
        env.machine("m1", &used);
        for _ in 0..2 {
            let (e, _) = env.update();
            assert_eq!(e, "The template 'tpl' has a disk tpl.1.vhdx that it doesn't list and a machine uses; GpuVM leaves it alone.");
            assert_eq!(std::fs::read(&used).unwrap(), b"a machine's Windows");
            assert!(std::fs::metadata(&used).unwrap().permissions().readonly());
        }
        set_read_only(&used, false);
    }
}

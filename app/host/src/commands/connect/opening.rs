// One opening of a machine, step by step: on, Windows ready, the screens laid out, what GpuVM keeps inside brought up
// to date, its Sunshine reached, the viewer paired, the sound, and the launch the app opens the viewer with. A step
// that only makes the picture better warns and goes on; the ones the viewer can't do without fail the opening.

use super::*;

/// What this Windows start already has set up (`guestPrepared` in the machine's state), and what this opening leaves.
struct Setup {
    done: Map<String, Value>,
    now: Map<String, Value>,
    restart_sunshine: bool,
    /// The virtual screens as Windows names them: the main one and the second.
    screen_names: (String, String),
}

impl Setup {
    fn since(boot: &str, saved: &Value) -> Setup {
        let done = match &saved["guestPrepared"] {
            Value::Object(p) if !boot.is_empty() && p.get("boot").is_some_and(|b| ps_string(b) == boot) => p.clone(),
            _ => Map::new(),
        };
        Setup { done, now: Map::from_iter([("boot".to_string(), json!(boot))]), restart_sunshine: false, screen_names: Default::default() }
    }

    fn has(&self, key: &str, value: &str) -> bool {
        self.done.get(key).map(ps_string).as_deref() == Some(value)
    }

    fn is_set(&self, key: &str) -> bool {
        self.done.get(key).is_some_and(js::truthy)
    }

    fn keep(&mut self, key: &str, value: Value) {
        self.now.insert(key.into(), value);
    }
}

/// How the machine is shown: the viewer's settings and the PC's monitors its screens go to.
struct Picture {
    client: Map<String, Value>,
    target: Option<Value>,
    second: Option<Value>,
    /// The machine can have a second screen, even when this opening has one.
    can_two: bool,
    /// The side of the main monitor the second screen is on, and its refresh rate.
    beside: Option<(&'static str, i64)>,
}

impl Picture {
    fn choose(r: &Request, saved: &Value, guest: bool, streaming: &Value, ctx: &mut Ctx) -> Picture {
        let mut client = client_settings(r, streaming);
        let chosen = r.monitor.clone().unwrap_or_else(|| client.get("monitor").map(ps_string).unwrap_or_default());
        let target = guestops::resolve_monitor(&chosen, ctx);
        if int(client.get("fps").unwrap_or(&Value::Null)) <= 0 {
            let hz = target.as_ref().and_then(|t| t["hz"].as_f64()).unwrap_or(0.0);
            client.insert("fps".into(), json!(guestops::stream_fps(0, hz)));
        }
        // Two screens: the second goes on the PC's other monitor, on its side, and both windows let the pointer cross.
        let wanted = client.get("secondMonitor").map(ps_string).filter(|m| !m.is_empty());
        let can_two = guest && js::truthy(&streaming["virtualDisplay"]) && !for_agents(saved);
        let mut second = None;
        if let (Some(id), true) = (&wanted, can_two) {
            second = target.as_ref().and_then(|t| second_monitor(t, id));
            if second.is_none() {
                ctx.warning("The second screen's monitor isn't connected: opening with one screen");
            }
        }
        if second.is_some() {
            client.insert("mouse".into(), json!("absolute"));
        }
        let beside = target.as_ref().zip(second.as_ref()).map(|(t, o)| beside(t, o));
        Picture { client, target, second, can_two, beside }
    }

    fn fps(&self) -> i64 {
        int(&self.client["fps"])
    }

    fn resolution(&self) -> String {
        self.client.get("resolution").map(ps_string).unwrap_or_default()
    }
}

fn for_agents(saved: &Value) -> bool {
    saved["use"].as_str() == Some("agent")
}

// The machine's viewer settings with this opening's own over them.
fn client_settings(r: &Request, streaming: &Value) -> Map<String, Value> {
    let over = [
        ("resolution", r.resolution.as_ref().map(|v| json!(v))),
        ("fps", r.fps.map(|v| json!(v))),
        ("bitrateKbps", r.bitrate.filter(|b| *b != 0).map(|v| json!(v))),
        ("codec", r.codec.as_ref().map(|v| json!(v))),
        ("app", r.app.as_ref().map(|v| json!(v))),
    ];
    let over: Map<String, Value> = over.into_iter().filter_map(|(k, v)| Some((k.to_string(), v?))).collect();
    js::merge(&streaming["client"], &Value::Object(over)).as_object().cloned().unwrap_or_default()
}

// The second screen runs at its own monitor's refresh rate: a 60 Hz monitor doesn't need the main one's 180 FPS.
fn beside(main: &Value, second: &Value) -> (&'static str, i64) {
    let side = if second["x"].as_i64() < main["x"].as_i64() { "left" } else { "right" };
    (side, guestops::stream_fps(0, second["hz"].as_f64().unwrap_or(60.0)))
}

struct Opening<'a> {
    r: &'a Request,
    root: &'a Path,
    name: &'a str,
    vm: machine::Machine,
    saved: Value,
    /// GpuVM can work inside its Windows.
    guest: bool,
}

/// The machine's Sunshine, answering.
struct Reached {
    api: Api,
    endpoint: Endpoint,
    sandbox: String,
}

/// A pairing made by this opening: the viewer's identity, its client in Sunshine, and the clients it replaces.
struct Paired {
    identity: String,
    client: Option<String>,
    replaces: Vec<String>,
}

pub(super) fn open(r: &Request, root: &Path, again: bool, run: &mut Run, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    *run = Run { pairing_from: run.pairing_from.take(), ..Run::default() };
    let name = r.name.as_str();
    let saved = load_state(root, name)?;
    if !js::truthy(&saved["streaming"]) {
        return Err(format!("The VM '{name}' was created without streaming."));
    }
    let viewer = viewer_path().ok_or("GpuVM's viewer isn't installed. Install GpuVM again.")?;
    acl::init_root(root)?;
    let vm = load_vm(root, name)?;
    let power = power_state(&vm);
    if power == "Off" && again {
        return still_on(root, name, false).map(|_| Vec::new());
    }
    let mut o = Opening { r, root, name, vm, saved, guest: false };
    o.turn_on(power, ctx)?;
    o.guest = js::truthy(&o.saved["guest"]);
    if o.guest {
        o.finish_windows(ctx)?;
    }

    let streaming = o.saved["config"]["streaming"].clone();
    run.boot = if o.guest { inside::boot_time(name).unwrap_or_default() } else { String::new() };
    run.system = system_start(root, name);
    let mut setup = Setup::since(&run.boot, &o.saved);
    let audio = guestops::audio_wanted(&streaming);
    let audio_check = (o.guest && setup.done.is_empty() && audio).then(|| AudioCheck::start(name));

    // Display first: a display change after Sunshine tested its encoders makes it test them all again (10-15 s of black).
    let mut picture = Picture::choose(r, &o.saved, o.guest, &streaming, ctx);
    if picture.can_two {
        o.set_screens(&picture, &mut setup, ctx);
    }
    if o.guest {
        o.show_session(ctx);
        if js::truthy(&streaming["virtualDisplay"]) {
            o.lay_out(&picture, &mut setup, ctx);
        }
        o.update_inside(&mut setup, ctx)?;
    }

    let reached = o.reach_sunshine(run, ctx)?;
    o.configure_sunshine(&reached.api, &streaming, &mut picture, &setup, ctx)?;
    let host_id = o.pair_viewer(&reached, &viewer, picture.second.is_some(), run, ctx)?;
    let audio_later = audio && o.set_audio(&reached.api, &streaming, audio_check, &mut setup, ctx);

    ctx.progress(&format!("Opening at {} and {} FPS", picture.resolution(), guestops::stream_fps(picture.fps(), 0.0)));
    save_with(root, name, |s| {
        s["lastOpenedAt"] = json!(now());
        if !run.boot.is_empty() {
            s["guestPrepared"] = Value::Object(setup.now.clone());
        }
    })?;
    if audio_later {
        ctx.warning("The VM's audio will be ready in a few seconds or the next time you open it.");
    }
    let system = system_start(root, name);
    let boot_now = || if run.boot.is_empty() { None } else { inside::boot_time(name).ok().filter(|b| !b.is_empty()) };
    if launch_stale(run, &system, None) || launch_stale(run, &system, boot_now().as_deref()) {
        return Err("The machine restarted while it opened.".into());
    }
    ctx.progress("Connecting the picture");
    Ok(vec![json!({ "viewerLaunch": launch(&reached.endpoint.address, &host_id, &picture)? })])
}

impl Opening<'_> {
    fn reload(&mut self) -> Result<(), String> {
        self.saved = load_state(self.root, self.name)?;
        Ok(())
    }

    fn turn_on(&mut self, power: &str, ctx: &mut Ctx) -> Result<(), String> {
        if power != "Off" {
            power::sync_isolation(self.root, self.name, Some(&self.saved), ctx)?;
            if power == "Paused" {
                machine::pause(&self.vm, false)?;
            }
            return Ok(());
        }
        // While the machine is off: a stale driver means a black screen or code 43.
        let host = crate::core::gpu_share::shared(&self.saved).then(|| sys::host_gpu(self.saved["config"]["gpu"]["match"].as_str().unwrap_or("NVIDIA"))).flatten();
        if host.is_some_and(|g| g.driver_version != ps_string(&self.saved["gpu"]["driverVersion"])) {
            ctx.progress("Updating the GPU driver");
            super::super::maintenance::sync_driver(&args([("Name", json!(self.name)), ("Confirm", json!(false))]), ctx)?;
            self.reload()?;
        }
        if let Some(gb) = self.r.memory_gb.filter(|gb| self.saved["config"]["vm"]["memoryGB"].as_f64() != Some(*gb as f64)) {
            ctx.progress(&format!("Memory: {gb} GB"));
            let memory = json!({ "vm": { "memoryGB": gb } });
            super::super::settings::set(&args([("Name", json!(self.name)), ("Override", memory), ("Confirm", json!(false))]), ctx)?;
            self.reload()?;
        }
        inside::start(self.root, self.name, ctx)?;
        Ok(())
    }

    // Windows signed in, and what waited for it: updates, an imported machine's identity, a new password, the agent.
    fn finish_windows(&mut self, ctx: &mut Ctx) -> Result<(), String> {
        let (root, name) = (self.root, self.name);
        let boot_message = if js::truthy(&self.saved["updatesPending"]) { "Finishing updates" } else { "Waiting for Windows" };
        inside::wait_ready(root, name, ctx, 1800, boot_message)?;
        // A copy of an agent template with its agent pending has no automatic sign-in until the agent is installed.
        let agent_pending = for_agents(&self.saved) && self.saved["agent"].is_object() && js::truthy(&self.saved["agent"]["pending"]);
        if !agent_pending {
            guestops::wait_sign_in(root, name, ctx, 900)?;
        }
        if js::truthy(&self.saved["pendingIdentityReset"]) {
            self.reset_identity(ctx)?;
        }
        if js::truthy(&self.saved["updatesPending"]) {
            save_with(root, name, |s| s["updatesPending"] = json!(false))?;
        }
        super::super::guest_password::rotate_if_pending(root, name, ctx);
        self.reload()?;
        if js::truthy(&self.saved["agentRemovalPending"]) && inside::complete_agent_removal(root, name, "", ctx)? {
            save_with(root, name, |s| {
                if let Some(o) = s.as_object_mut() {
                    o.shift_remove("agentRemovalPending");
                }
            })?;
        }
        if for_agents(&self.saved) {
            if let Err(e) = guestops::enable_hyperv_video(name) {
                ctx.warning(&format!("Couldn't turn the machine's Hyper-V display on: {e}"));
            }
        }
        if super::super::agent_setup::update_if_stale(root, name, ctx)? {
            inside::wait_ready(root, name, ctx, 1800, "Waiting for Windows")?;
            guestops::wait_sign_in(root, name, ctx, 900)?;
        }
        self.reload()
    }

    // An imported disk is never mounted on this PC: its streaming identity is reset inside the machine.
    fn reset_identity(&self, ctx: &mut Ctx) -> Result<(), String> {
        let (root, name) = (self.root, self.name);
        ctx.progress("Giving the machine its own streaming identity");
        let web = sunshine_api(&self.saved, "")?;
        guestops::reset_streaming_identity(name, &web.user, &web.password)?;
        save_with(root, name, |s| {
            s["pendingIdentityReset"] = json!(false);
            if let Some(o) = s["streaming"].as_object_mut() {
                o.shift_remove(PAIRING);
            }
        })?;
        forget_certificate(root, name)?;
        ctx.progress("Restarting Windows to finish");
        // The next checks must see the restarted Windows, not the one still shutting down.
        power::restart_machine(root, name, ctx)?;
        std::thread::sleep(Duration::from_secs(5));
        wait_agent(root, name, 600)?;
        inside::wait_ready(root, name, ctx, 1800, "Waiting for Windows")?;
        guestops::wait_sign_in(root, name, ctx, 900).map(|_| ())
    }

    fn set_screens(&self, picture: &Picture, setup: &mut Setup, ctx: &mut Ctx) {
        let count: i64 = if picture.beside.is_some() { 2 } else { 1 };
        if setup.done.get("screens").and_then(Value::as_i64) == Some(count) {
            return setup.keep("screens", json!(count));
        }
        match guestops::screens(self.name, count as u8) {
            Ok(changed) => {
                if changed {
                    ctx.progress(if count == 2 { "The machine has two screens now" } else { "The machine has one screen again" });
                    setup.restart_sunshine = true;
                    setup.done.shift_remove("display");
                }
                setup.keep("screens", json!(count));
            }
            Err(e) => ctx.warning(&format!("Couldn't set the machine's screens: {e}")),
        }
    }

    // The display is set in the user's session, so it has to be on the screen Sunshine captures first.
    fn show_session(&self, ctx: &mut Ctx) {
        match guestops::repair_console_session(self.name) {
            Ok(s) if s == "moved" => ctx.progress("Windows session moved back to the GPU's display"),
            Ok(_) => {}
            Err(e) => ctx.warning(&format!("Couldn't check the session inside the VM: {e}")),
        }
    }

    fn lay_out(&self, picture: &Picture, setup: &mut Setup, ctx: &mut Ctx) {
        let name = self.name;
        let mode = format!("{}@{}", picture.resolution(), guestops::stream_fps(picture.fps(), 0.0));
        let laid = laid_out_as(&mode, picture.beside);
        if for_agents(&self.saved) {
            let told = guestops::agent_display_mode(self.root, name, &mode).and_then(|changed| match (changed, guestops::parse_mode(&mode)) {
                (true, Some((w, h, hz))) => guestops::vdd_preferred_mode(name, w, h, hz).map(|_| ()),
                _ => Ok(()),
            });
            if let Err(e) = told {
                ctx.warning(&format!("Couldn't tell the agent the viewer's display mode: {e}"));
            }
        }
        if setup.has("display", &laid) {
            setup.keep("display", json!(laid));
            if let Some(names) = setup.done.get("screenNames").cloned() {
                setup.screen_names = (ps_string(&names[0]), ps_string(&names[1]));
                setup.keep("screenNames", names);
            }
            return;
        }
        let mut set = guestops::display_resolution(name, &picture.resolution(), picture.fps(), picture.beside, ctx);
        if set.as_ref().is_ok_and(|r| !r.ok && r.error.contains("wasn't found")) && self.repair_display(ctx) {
            setup.restart_sunshine = true;
            set = guestops::display_resolution(name, &picture.resolution(), picture.fps(), picture.beside, ctx);
        }
        match set {
            Ok(res) if res.ok => {
                ctx.progress(&format!("The VM's display set to {}", res.applied));
                setup.keep("display", json!(laid));
                setup.keep("screenNames", json!([res.device, res.second]));
                setup.screen_names = (res.device, res.second);
                setup.restart_sunshine |= res.changed;
            }
            Ok(res) => {
                let detail = res.available.map(|a| format!(" Available: {a}")).unwrap_or_default();
                ctx.warning(&format!("Couldn't set the VM's resolution: {}{detail}", res.error));
            }
            Err(e) => ctx.warning(&format!("Couldn't set the VM's resolution: {e}")),
        }
    }

    // The virtual display Windows stopped; true when it was started again.
    fn repair_display(&self, ctx: &mut Ctx) -> bool {
        match guestops::vdd_repair(self.name).as_deref() {
            Ok("repaired") => {
                ctx.progress("The machine's virtual display was stopped by Windows and started again");
                return true;
            }
            Ok("ok" | "missing") => {}
            Ok(state) => ctx.warning(&format!("The machine's virtual display doesn't start ({state}); turning the machine off and on again usually brings it back")),
            Err(e) => ctx.warning(&format!("Couldn't check the machine's virtual display: {e}")),
        }
        false
    }

    // What GpuVM keeps inside: controller support, its Sunshine and the capture, the administrator prompts.
    fn update_inside(&mut self, setup: &mut Setup, ctx: &mut Ctx) -> Result<(), String> {
        let (root, name) = (self.root, self.name);
        if !js::truthy(&self.saved["gamepad"]) {
            let installed = guestops::install_gamepad(name, ctx).and_then(|now| {
                setup.restart_sunshine |= now;
                save_with(root, name, |s| s["gamepad"] = json!("vigembus"))
            });
            if let Err(e) = installed {
                ctx.warning(&format!("Couldn't set up controller support in the VM: {e}"));
            }
        }
        match guestops::sync_sunshine_fork(root, name, ctx) {
            Ok("installed") => {
                setup.done.shift_remove("capture");
            }
            Ok(_) => {}
            Err(e) => ctx.warning(&format!("Couldn't install GpuVM's Sunshine in the VM: {e}")),
        }
        self.reload()?;
        if setup.has("capture", "wgc") && !setup.restart_sunshine {
            setup.keep("capture", json!("wgc"));
        } else {
            if setup.restart_sunshine {
                ctx.progress("Sunshine is restarting to pick up the changes");
            }
            match guestops::capture_mode(name, setup.restart_sunshine, ctx) {
                Ok(_) => setup.keep("capture", json!("wgc")),
                Err(e) => ctx.warning(&format!("Couldn't set Sunshine's capture: {e}")),
            }
        }
        if setup.is_set("adminPrompt") {
            setup.keep("adminPrompt", json!(true));
        } else {
            match guestops::install_admin_prompt(name) {
                Ok(now) => {
                    if now {
                        ctx.progress("The VM's administrator prompts now show in GpuVM");
                    }
                    setup.keep("adminPrompt", json!(true));
                }
                Err(e) => ctx.warning(&format!("Couldn't set up the VM's administrator prompts: {e}")),
            }
        }
        let disk_bytes = crate::hcs::disk::size_of(&self.vm.disk()).map(|(s, _)| s.to_string()).unwrap_or_default();
        guestops::pending_work(root, name, &disk_bytes, ctx)
    }

    fn reach_sunshine(&self, run: &mut Run, ctx: &mut Ctx) -> Result<Reached, String> {
        let (root, name) = (self.root, self.name);
        let endpoint = endpoint(root, name, 1200, ctx)?;
        // The viewer this open starts (here to pair, or the app's stream) only reaches this machine.
        let sandbox = ensure_viewer_net(root, name, &endpoint.address)?;
        let mut api = sunshine_api(&self.saved, &endpoint.address)?;
        // Pairing again is the person's way to accept a new certificate (streaming reinstalled in the machine).
        if self.r.pair {
            api.pin = None;
        }
        let waiting = if self.guest { "Waiting for Sunshine" } else { "Waiting for Sunshine (the first start installs Windows and streaming; it can take several minutes)" };
        wait_sunshine(&api, 900, waiting, Some((root, name)), ctx)?;
        keep_certificate(root, name, &api)?;
        run.address = endpoint.address.clone();
        api.pin = api.seen.borrow().clone().or(api.pin.take());
        Ok(Reached { api, endpoint, sandbox })
    }

    fn configure_sunshine(&self, api: &Api, streaming: &Value, picture: &mut Picture, setup: &Setup, ctx: &mut Ctx) -> Result<(), String> {
        let name = self.name;
        let inside = self.guest.then_some(name);
        let two = picture.beside.is_some();
        let gpu_on = load_vm(self.root, name)?.gpu.as_deref() != Some(crate::hcs::cli::NO_GPU) && crate::core::gpu_share::host_block().is_none();
        set_encoder(api, gpu_on.then(|| self.saved["gpu"]["name"].as_str().unwrap_or_default()), inside, ctx)?;
        let (main, second) = &setup.screen_names;
        if js::truthy(&streaming["virtualDisplay"]) {
            let only = js::truthy(&streaming["disableHyperVVideo"]) || for_agents(&self.saved) || two;
            set_virtual_display_on(api, only, inside, main, ctx)?;
        }
        if picture.can_two {
            if let Err(e) = set_second_screen(api, name, two, second, main, ctx) {
                ctx.warning(&format!("Couldn't prepare the second screen: {e}"));
                picture.second = None;
            }
        }
        Ok(())
    }

    // The viewer paired with this machine's Sunshine, again when needed; the machine's streaming id.
    fn pair_viewer(&self, reached: &Reached, viewer: &Path, two: bool, run: &mut Run, ctx: &mut Ctx) -> Result<String, String> {
        let (root, name, api) = (self.root, self.name, &reached.api);
        let host_id = machine_host_id(&reached.endpoint.address)?;
        if let Some(other) = host_id_owner(root, name, &host_id) {
            return Err(format!("The VM '{name}' answers with the streaming id of the VM '{other}'. For safety it won't connect: reset streaming in it and pair again."));
        }
        let pairing = pairing_of(&self.saved);
        // The id GpuVM paired this machine under changes only when the person pairs again.
        let recorded = pairing.and_then(|p| p["hostId"].as_str()).filter(|id| !id.is_empty());
        if recorded.is_some_and(|id| !id.eq_ignore_ascii_case(&host_id)) && !self.r.pair {
            return Err(format!("The streaming id of the VM '{name}' changed since it was paired. If streaming was reinstalled in it, pair the viewer again."));
        }
        let me = user_sid()?;
        // Decided from GpuVM's own record and the viewer's saved hosts; Sunshine losing the client (unpaired in its
        // page) also pairs again.
        let before = client_ids(api, &client_name())?;
        let recorded_client = pairing.and_then(|p| p["identities"][&me]["client"].as_str());
        let must_pair = self.r.pair || saved_identity(&self.saved, &me).is_none() || !viewer_paired(&reached.sandbox, &host_id) || !still_paired(&before, recorded_client);
        let paired = if must_pair { Some(self.pair_now(reached, viewer, &host_id, &me, before, run, ctx)?) } else { None };
        self.record_pairing(&host_id, &me, paired.as_ref())?;
        let Some(paired) = paired else { return Ok(host_id) };
        // The second screen's Sunshine reads the paired viewers when it starts.
        if two {
            guestops::capture_mode(name, true, ctx)?;
            std::thread::sleep(Duration::from_secs(5));
            wait_sunshine(api, SUNSHINE_BACK_SEC, "Sunshine is restarting for the second screen", Some((root, name)), ctx)?;
        }
        for id in paired.replaces {
            if let Err(e) = api.post("/api/clients/unpair", &json!({ "uuid": id })) {
                ctx.warning(&format!("Couldn't remove an earlier pairing of the viewer from Sunshine: {e}"));
            }
        }
        Ok(host_id)
    }

    #[allow(clippy::too_many_arguments)]
    fn pair_now(&self, reached: &Reached, viewer: &Path, host_id: &str, me: &str, before: Vec<String>, run: &mut Run, ctx: &mut Ctx) -> Result<Paired, String> {
        let (api, client_name) = (&reached.api, client_name());
        let since = run.pairing_from.get_or_insert_with(|| before.clone()).clone();
        let (identity, earlier) = pair(self.root, self.name, api, viewer, &client_name, &reached.endpoint.host_address, host_id, ctx)?;
        let client = match client_ids(api, &client_name) {
            Ok(after) => added_client(&earlier, after),
            Err(e) => {
                ctx.warning(&format!("Couldn't tell which of Sunshine's clients is the new pairing: {e}"));
                None
            }
        };
        // This user's earlier pairing goes; without one, the identities earlier versions shared (kept in plain
        // text) go too, but never another user's.
        let identities = pairing_of(&self.saved).and_then(|p| p["identities"].as_object());
        let client_of = |v: &Value| v["client"].as_str().map(str::to_string);
        let recorded = identities.and_then(|m| m.get(me)).and_then(client_of);
        let others: Vec<String> = identities.map(|m| m.iter().filter(|(sid, _)| *sid != me).filter_map(|(_, v)| client_of(v)).collect()).unwrap_or_default();
        let replaces = stale_clients(&before, &since, &earlier, recorded.as_deref(), &others, client.as_deref());
        Ok(Paired { identity, client, replaces })
    }

    fn record_pairing(&self, host_id: &str, me: &str, paired: Option<&Paired>) -> Result<(), String> {
        let streaming = &self.saved["streaming"];
        let name_client = paired.is_some() || !js::truthy(&streaming["pairedClient"]);
        if !name_client && streaming["hostId"].as_str() == Some(host_id) {
            return Ok(());
        }
        let key = paired.map(|p| secure::protect(&p.identity)).transpose()?;
        let created = machine_tag(&self.saved);
        save_with(self.root, self.name, |s| {
            if name_client {
                s["streaming"]["pairedClient"] = json!(client_name());
                s["streaming"]["pairedAt"] = json!(now());
            }
            s["streaming"]["hostId"] = json!(host_id);
            if let Some(key) = &key {
                let mut p = pairing_of(s).cloned().filter(|p| p["hostId"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(host_id)))
                    .unwrap_or_else(|| json!({ "identities": {} }));
                p["machine"] = created.clone();
                p["hostId"] = json!(host_id);
                p["identities"][me] = json!({ "key": key, "client": paired.and_then(|p| p.client.as_ref()) });
                s["streaming"][PAIRING] = p;
            }
        }).map(|_| ())
    }

    // True when the sound's check is still running: it finishes by itself, and the picture doesn't wait for it.
    fn set_audio(&self, api: &Api, streaming: &Value, check: Option<AudioCheck>, setup: &mut Setup, ctx: &mut Ctx) -> bool {
        if check.as_ref().is_some_and(|c| !c.wait(Duration::ZERO)) {
            return true;
        }
        if self.guest {
            if let Err(e) = self.install_audio(api, streaming, setup, ctx) {
                ctx.warning(&format!("Couldn't set up the audio inside the VM: {e}"));
            }
        } else if let Ok(config) = api.get_json("/api/config") {
            if !config.get("virtual_sink").map(ps_string).unwrap_or_default().contains("GpuVM Audio") {
                ctx.warning("The VM's audio isn't ready yet. Save the VM's Windows password so GpuVM can set it up.");
            }
        }
        false
    }

    fn install_audio(&self, api: &Api, streaming: &Value, setup: &mut Setup, ctx: &mut Ctx) -> Result<(), String> {
        let (root, name) = (self.root, self.name);
        let installed = guestops::install_audio(name, ctx)?;
        if installed {
            wait_sunshine(api, SUNSHINE_BACK_SEC, "Sunshine is restarting with the new audio", Some((root, name)), ctx)?;
        }
        if streaming["audio"].as_str() != Some("usb") {
            save_with(root, name, |s| s["config"]["streaming"]["audio"] = json!("usb"))?;
        }
        if installed || !setup.is_set("audioSink") {
            set_audio_sink(name, api, ctx)?;
        }
        setup.keep("audioSink", json!(true));
        Ok(())
    }
}

fn args<const N: usize>(pairs: [(&str, Value); N]) -> Args {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

// The display's arrangement as `guestPrepared` keeps it: the same text means there is nothing to change.
fn laid_out_as(mode: &str, beside: Option<(&str, i64)>) -> String {
    format!("{mode}{}", beside.map(|(side, hz)| format!(" {side}@{hz}")).unwrap_or_default())
}

// What the app starts the viewer with, and its second window when the machine has two screens.
fn launch(address: &str, host_id: &str, picture: &Picture) -> Result<Value, String> {
    let mut arguments = stream_arguments(address, host_id, &picture.client)?;
    let Some(other) = &picture.second else {
        return Ok(json!({ "arguments": arguments, "monitor": picture.target }));
    };
    arguments.extend(["--gpuvm-screens".into(), "2".into()]);
    let mut client = picture.client.clone();
    client.insert("fps".into(), json!(guestops::stream_fps(0, other["hz"].as_f64().unwrap_or(60.0))));
    // Full screen over the desktop, like the main window: a monitor's exclusive mode may not match the stream.
    client.insert("displayMode".into(), json!("borderless"));
    let mut second = stream_arguments(&format!("{address}:{}", crate::hcs::wfp::SECOND_SCREEN_PORT), host_id, &client)?;
    second.extend(["--gpuvm-screens".into(), "2".into(), "--gpuvm-second-screen".into()]);
    Ok(json!({ "arguments": arguments, "monitor": picture.target, "second": { "arguments": second, "monitor": other } }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(v: Value) -> Request {
        request(v.as_object().unwrap()).unwrap()
    }

    #[test]
    fn this_openings_settings_go_over_the_machines() {
        let streaming = json!({ "client": { "resolution": "1920x1080", "fps": 60, "codec": "auto", "bitrateKbps": 40000 } });
        let kept = client_settings(&asked(json!({ "Name": "x" })), &streaming);
        assert_eq!(Value::Object(kept), streaming["client"]);
        let over = client_settings(&asked(json!({ "Name": "x", "Resolution": "2560x1440", "Fps": 144, "BitrateKbps": 0 })), &streaming);
        assert_eq!(Value::Object(over), json!({ "resolution": "2560x1440", "fps": 144, "codec": "auto", "bitrateKbps": 40000 }));
        assert!(client_settings(&asked(json!({ "Name": "x" })), &Value::Null).is_empty());
    }

    #[test]
    fn what_is_set_up_counts_only_for_the_same_windows_start() {
        let saved = json!({ "guestPrepared": { "boot": "b1", "capture": "wgc", "adminPrompt": true, "display": "1920x1080@60" } });
        let same = Setup::since("b1", &saved);
        assert!(same.has("capture", "wgc") && same.is_set("adminPrompt") && !same.is_set("audioSink"));
        assert_eq!(Value::Object(same.now), json!({ "boot": "b1" }), "what is set up is kept again as each step finds it");
        assert!(Setup::since("b2", &saved).done.is_empty());
        // A boot time that couldn't be read is never the one kept.
        assert!(Setup::since("", &json!({ "guestPrepared": { "boot": "", "capture": "wgc" } })).done.is_empty());
        assert!(Setup::since("b1", &json!({})).done.is_empty());
    }

    #[test]
    fn the_second_screen_goes_on_its_monitors_side_at_its_rate() {
        let main = json!({ "x": 0, "hz": 180.0 });
        assert_eq!(beside(&main, &json!({ "x": -1920, "hz": 60.0 })), ("left", 60));
        assert_eq!(beside(&main, &json!({ "x": 2560 })), ("right", 60));
        assert_eq!(laid_out_as("1920x1080@144", None), "1920x1080@144");
        assert_eq!(laid_out_as("1920x1080@144", Some(("left", 60))), "1920x1080@144 left@60");
    }

    #[test]
    fn a_machine_with_two_screens_launches_two_windows() {
        let client = json!({ "app": "Desktop", "resolution": "1920x1080", "fps": 144, "mouse": "absolute" }).as_object().cloned().unwrap();
        let mut picture = Picture { client, target: Some(json!({ "id": "a" })), second: None, can_two: true, beside: None };
        let id = "0123456789ABCDEF";
        let one = launch("172.29.1.2", id, &picture).unwrap();
        assert_eq!((&one["monitor"]["id"], one.get("second")), (&json!("a"), None));
        assert!(!one["arguments"].to_string().contains("--gpuvm-screens"));
        picture.second = Some(json!({ "id": "b", "hz": 60.0 }));
        let two = launch("172.29.1.2", id, &picture).unwrap();
        let ends = |v: &Value, n: usize| v.as_array().unwrap().iter().rev().take(n).rev().cloned().collect::<Vec<_>>();
        assert_eq!(ends(&two["arguments"], 2), [json!("--gpuvm-screens"), json!("2")]);
        assert_eq!(ends(&two["second"]["arguments"], 3), [json!("--gpuvm-screens"), json!("2"), json!("--gpuvm-second-screen")]);
        assert_eq!(two["second"]["monitor"]["id"], "b");
        let second = two["second"]["arguments"].to_string();
        assert!(second.contains(&format!("172.29.1.2:{}", crate::hcs::wfp::SECOND_SCREEN_PORT)) && second.contains("borderless"), "{second}");
    }
}

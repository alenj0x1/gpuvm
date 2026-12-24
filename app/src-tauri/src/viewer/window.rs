// One viewer window: its process started inside the machine's sandbox and proved to be ours, and its messages followed
// until it ends. The machine's own window tells the app what happens; the second screen's only shows the machine.

use super::*;

pub(super) struct Start<'a> {
    pub vm: &'a str,
    pub sandbox: &'a str,
    pub exe: &'a std::path::Path,
    pub arguments: Vec<String>,
    pub identity: &'a [u8],
    pub embed: bool,
    pub full_screen: bool,
}

type Line = Vec<u8>;

/// The machine's window.
pub(super) fn open(app: &AppHandle, start: Start) -> Result<(), String> {
    let _ = APP.set(app.clone());
    let (viewer, pending) = launch(&start, None)?;
    let (app, vm) = (app.clone(), start.vm.to_string());
    viewers().get_or_insert_with(HashMap::new).insert(vm.clone(), viewer.clone());
    crate::dropzone::watch(&app);
    crate::gamepad::start(&app);
    let _ = app.emit("viewer", json!({ "vm": vm, "msg": { "type": "opened", "pid": viewer.child.pid } }));
    send_raw(&viewer, &crate::capture::setup_message());
    std::thread::spawn(move || {
        follow(&viewer, pending, |msg| on_message(&app, &vm, &viewer, msg));
        ended(&app, &vm, &viewer);
    });
    Ok(())
}

/// The second screen's window, with a data folder of its own.
pub(super) fn open_beside(app: &AppHandle, start: Start, data: &std::path::Path) -> Result<(), String> {
    let _ = APP.set(app.clone());
    let (viewer, pending) = launch(&start, Some(data))?;
    let vm = start.vm.to_string();
    seconds().get_or_insert_with(HashMap::new).insert(vm.clone(), viewer.clone());
    std::thread::spawn(move || {
        follow(&viewer, pending, |msg| on_second_message(&viewer, &msg));
        forget(&mut seconds(), &vm, &viewer);
        // Closed from its own window (Ctrl+Alt+Shift+Q): the machine's picture closes as a whole.
        if !viewer.replaced.load(Ordering::Relaxed) {
            let main = viewers().as_ref().and_then(|v| v.get(&vm).cloned());
            if let Some(main) = main {
                send_raw(&main, &json!({ "type": "quit" }));
            }
        }
    });
    Ok(())
}

// The pipe only this user can open, and only through this machine's sandbox; the Low label lets the sandboxed viewer
// open it.
fn pipe_for(sandbox: &str) -> Result<(Pipe, String), String> {
    let name = format!(r"\\.\pipe\gpuvm-viewer-{}", random_hex(16)?);
    let sddl = format!("D:P(A;;GA;;;{})(A;;GA;;;{})S:(ML;;NW;;;LW)", current_user_sid()?, crate::lowbox::package_sid(sandbox)?);
    let mut sd = std::ptr::null_mut();
    // SAFETY: valid NUL-terminated SDDL; the descriptor is freed after the pipe is created.
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(&sddl).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
        return Err("Couldn't prepare the connection with the viewer.".into());
    }
    let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
    // SAFETY: valid name and attributes; the handle is owned by Pipe from here on.
    let handle = unsafe {
        CreateNamedPipeW(wide(&name).as_ptr(), PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 65536, 65536, 0, &sa)
    };
    // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
    unsafe { LocalFree(sd) };
    if handle == INVALID_HANDLE_VALUE {
        return Err("Couldn't prepare the connection with the viewer.".into());
    }
    Ok((Pipe(handle), name))
}

// The viewer's process, connected and identified; what it already said after its greeting comes with it.
fn launch(start: &Start, data: Option<&std::path::Path>) -> Result<(Arc<Viewer>, Line), String> {
    const TOKEN_VAR: &str = "GPUVM_VIEWER_TOKEN";
    let (pipe, pipe_name) = pipe_for(start.sandbox)?;
    let token = random_hex(32)?;
    crate::lowbox::remove_legacy_identity();
    let mut keys = crate::lowbox::ChildPipe::new(true)?;
    if !keys.write_all(start.identity) {
        return Err("Couldn't prepare the viewer's identity.".into());
    }
    keys.close_ours();
    let mut arguments = start.arguments.clone();
    arguments.extend(["--gpuvm-pipe".into(), pipe_name, "--gpuvm-token-env".into(), TOKEN_VAR.into(), "--gpuvm-identity-in".into(), keys.child_value()]);
    let data = data.map(|d| d.to_string_lossy().into_owned());
    let mut env = vec![(TOKEN_VAR, token.as_str())];
    if let Some(d) = &data {
        env.push(("GPUVM_VIEWER_DATA", d.as_str()));
    }
    let child = crate::lowbox::spawn_low(start.sandbox, start.exe, &arguments, &env, &[keys.child]);
    drop(keys);
    let child = child?;
    let pending = match greeting(start.vm, &pipe, &child, &token) {
        Ok(pending) => pending,
        Err(e) => {
            child.kill();
            return Err(e);
        }
    };
    let viewer = Viewer {
        pipe,
        child,
        sandbox: start.sandbox.to_string(),
        raise_until: Mutex::new(None),
        write: Mutex::new(()),
        hwnd: AtomicIsize::new(0),
        embed: start.embed,
        visible: AtomicBool::new(!start.embed),
        revealed: AtomicBool::new(!start.embed),
        first_frame: AtomicBool::new(false),
        full_now: AtomicBool::new(false),
        last_toggle: Mutex::new(None),
        last_drag: Mutex::new(None),
        full_screen: start.full_screen,
        replaced: AtomicBool::new(false),
        ended: AtomicBool::new(false),
        fence: Mutex::new(None),
        rumble: Mutex::default(),
    };
    Ok((Arc::new(viewer), pending))
}

// Whoever connected must be the process just started, and know the token it was given.
fn greeting(vm: &str, pipe: &Pipe, child: &crate::lowbox::LowChild, token: &str) -> Result<Line, String> {
    if !wait_connect(pipe.0, child.handle(), Duration::from_secs(20)) {
        // Say how a viewer that ended before connecting failed (0xC0000142: a DLL or the console failed at Low or in its job).
        let Some(code) = child.exit_code() else { return Err("The viewer didn't respond.".into()) };
        eprintln!("viewer {vm}: ended before connecting, exit code {code:#010x}");
        return Err(format!("The viewer closed as it started (code {code:#010x})."));
    }
    let mut client = 0u32;
    // SAFETY: connected pipe handle.
    if unsafe { GetNamedPipeClientProcessId(pipe.0, &mut client) } == 0 || client != child.pid {
        return Err("Another program tried to connect instead of the viewer.".into());
    }
    let mut pending = Vec::new();
    let hello = read_line(pipe.0, &mut pending, Some(Duration::from_secs(10)))
        .and_then(|l| serde_json::from_slice::<Value>(&l).ok())
        .unwrap_or(Value::Null);
    if hello["type"] != "hello" || !same_token(hello["token"].as_str().unwrap_or(""), token) {
        return Err("The viewer didn't identify itself.".into());
    }
    Ok(pending)
}

fn follow(viewer: &Viewer, mut pending: Line, mut on_message: impl FnMut(Value)) {
    while let Some(line) = read_line(viewer.pipe.0, &mut pending, None) {
        if let Ok(msg) = serde_json::from_slice::<Value>(&line) {
            on_message(msg);
        }
    }
}

// Only a window of the viewer's own process: another program's handle would put GpuVM's panel and focus there.
fn note_window(viewer: &Viewer, msg: &Value) -> isize {
    let hwnd = msg["hwnd"].as_f64().unwrap_or(0.0) as isize;
    let own = if window_of(hwnd, viewer.child.pid) { hwnd } else { 0 };
    viewer.hwnd.store(own, Ordering::Relaxed);
    own
}

// The second screen only shows the machine: what it says goes nowhere, and it ends with the main window.
fn on_second_message(viewer: &Arc<Viewer>, msg: &Value) {
    if msg["type"] == "window" {
        let hwnd = note_window(viewer, msg);
        // At Low integrity it can't come in front of the other monitor's windows by itself.
        if hwnd != 0 && msg["fullScreen"] == true {
            raise_without_focus(hwnd, false);
        }
    }
    // Full screen on its monitor, taking the mouse, once it has a picture.
    if msg["type"] == "first-frame" && !viewer.first_frame.swap(true, Ordering::AcqRel) {
        send_raw(viewer, &for_picture(json!({ "type": "reveal", "fullscreen": true }), viewer.child.pid));
        let late = viewer.clone();
        std::thread::spawn(move || {
            for wait in [300, 700, 1500] {
                std::thread::sleep(Duration::from_millis(wait));
                let hwnd = late.hwnd.load(Ordering::Relaxed);
                if hwnd != 0 && window_of(hwnd, late.child.pid) {
                    raise_without_focus(hwnd, false);
                }
            }
        });
    }
}

fn on_message(app: &AppHandle, vm: &str, viewer: &Arc<Viewer>, mut msg: Value) {
    let kind = msg["type"].as_str().unwrap_or("").to_string();
    let kind = kind.as_str();
    if !FROM_VIEWER.contains(&kind) || kind == "hello" || viewer.replaced.load(Ordering::Relaxed) {
        return;
    }
    match kind {
        "window" => {
            on_window(app, viewer, &msg);
            if let Some(o) = msg.as_object_mut() {
                o.remove("hwnd");
            }
        }
        "ended" => to_second(vm, &json!({ "type": "quit" })),
        "recording" => crate::capture::on_recording(vm, msg["on"].as_bool().unwrap_or(false)),
        // The ones below end here: the page has nothing to do with them.
        "pointer-fence" => {
            *viewer.fence.lock().unwrap_or_else(|e| e.into_inner()) = fence_of(&msg);
            return start_fence();
        }
        "rumble" => {
            if let Some((slot, motors)) = crate::gamepad::rumble_of(&msg) {
                viewer.rumble.lock().unwrap_or_else(|e| e.into_inner()).ask(slot, motors, Instant::now());
            }
            return;
        }
        "drag" => {
            if viewer.visible.load(Ordering::Relaxed) && spaced(&viewer.last_drag) {
                crate::dropzone::on_drag(app, vm);
            }
            return;
        }
        "input" => return crate::agent::on_input(app, vm),
        "capture" => return crate::capture::on_file(app, vm, &msg),
        "panel" | "home" if !spaced(&viewer.last_toggle) => return,
        _ => {}
    }
    let _ = app.emit("viewer", json!({ "vm": vm, "msg": msg }));
    crate::overlay::on_viewer(app, vm, &msg);
    crate::agent::on_viewer(app, vm, &msg);
    crate::status::on_viewer(app, vm, &msg);
    crate::live::on_viewer(app, vm, &msg);
    if kind == "first-frame" {
        on_first_frame(app, vm, viewer);
    }
    if matches!(kind, "connected" | "first-frame") {
        keep_below_app(app, viewer);
    }
    if kind == "connected" {
        stay_below_until_shown(app, viewer);
    }
    if !viewer.replaced.load(Ordering::Relaxed) {
        tell_waiter(vm, kind, &msg);
    }
}

// True at most once every PANEL_GAP.
fn spaced(last: &Mutex<Option<Instant>>) -> bool {
    let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_some_and(|t| t.elapsed() < PANEL_GAP) {
        return false;
    }
    *last = Some(Instant::now());
    true
}

fn on_window(app: &AppHandle, viewer: &Arc<Viewer>, msg: &Value) {
    let shown = note_window(viewer, msg);
    let full = msg["fullScreen"].as_bool().unwrap_or(false);
    viewer.full_now.store(full, Ordering::Relaxed);
    // At Low integrity the viewer can't come in front of this app: raised once, only right after the app asked for the picture.
    if full && shown != 0 && viewer.visible.load(Ordering::Relaxed) && take_raise(viewer) {
        bring_forward(shown, viewer.child.pid);
    }
    keep_below_app(app, viewer);
    // Out of full screen inside the window: at Low integrity it can't go above the app by itself.
    if !full && viewer.embed && viewer.visible.load(Ordering::Relaxed) {
        let app = app.clone();
        // On the main thread, which owns GpuVM's windows: moved from another thread, each move waits on it.
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            let a = app.clone();
            let _ = app.run_on_main_thread(move || raise_embedded(&a));
            guard_embedded(app);
        });
    }
}

fn on_first_frame(app: &AppHandle, vm: &str, viewer: &Arc<Viewer>) {
    let sent_home = viewer.revealed.load(Ordering::Relaxed) && !viewer.visible.load(Ordering::Relaxed);
    if !background(vm) && !sent_home {
        publish_state(vm, "picture");
    }
    if background(vm) && !viewer.first_frame.swap(true, Ordering::AcqRel) {
        viewer.visible.store(false, Ordering::Relaxed);
        send_raw(viewer, &json!({ "type": "hide" }));
        announce_cover();
    }
    if !viewer.replaced.load(Ordering::Relaxed) {
        let second = PENDING_SECOND.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|p| p.remove(vm));
        if let Some((launch, sandbox, exe, identity)) = second {
            let (app, vm) = (app.clone(), vm.to_string());
            std::thread::spawn(move || {
                if let Err(e) = open_second(&app, &vm, &launch, &sandbox, &exe, &identity) {
                    eprintln!("viewer {vm}: second screen: {e}");
                }
            });
        }
    }
    if viewer.embed && !viewer.first_frame.swap(true, Ordering::AcqRel) {
        let (late, app) = (viewer.clone(), app.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(2000));
            if !late.revealed.load(Ordering::Relaxed) {
                reveal(&app, &late);
            }
        });
    }
}

fn stay_below_until_shown(app: &AppHandle, viewer: &Arc<Viewer>) {
    let (app, viewer) = (app.clone(), viewer.clone());
    std::thread::spawn(move || {
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(100));
            if viewer.visible.load(Ordering::Relaxed) || !viewer.child.running() {
                break;
            }
            keep_below_app(&app, &viewer);
        }
    });
}

// Whoever waits for this machine to open: told that it connected, and once how the start ended.
fn tell_waiter(vm: &str, kind: &str, msg: &Value) {
    let mut waiters = WAITERS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(waiters) = waiters.as_mut() else { return };
    let waiter = match kind {
        "connected" => waiters.get(vm).cloned(),
        "first-frame" | "error" | "app-running" | "stage-failed" | "ended" | "closed" => waiters.remove(vm),
        _ => None,
    };
    if let Some(waiter) = waiter {
        let _ = waiter.send(msg.clone());
    }
}

// Out of the list, unless a newer window of the machine already took its place; true when none is left.
fn forget(all: &mut Option<HashMap<String, Arc<Viewer>>>, vm: &str, viewer: &Arc<Viewer>) -> bool {
    let Some(all) = all.as_mut() else { return true };
    if all.get(vm).is_some_and(|v| Arc::ptr_eq(v, viewer)) {
        all.remove(vm);
    }
    all.is_empty()
}

fn ended(app: &AppHandle, vm: &str, viewer: &Arc<Viewer>) {
    if viewer.replaced.load(Ordering::Relaxed) {
        forget(&mut viewers(), vm, viewer);
        viewer.ended.store(true, Ordering::Release);
        return;
    }
    set_background(vm, false);
    to_second(vm, &json!({ "type": "quit" }));
    let none_left = forget(&mut viewers(), vm, viewer);
    if none_left {
        crate::clipboard::clear();
    }
    announce_cover();
    crate::capture::on_recording(vm, false);
    write_state(vm, "closed", closes);
    let closed = json!({ "type": "closed" });
    tell_waiter(vm, "closed", &closed);
    let _ = app.emit("viewer", json!({ "vm": vm, "msg": closed }));
    crate::overlay::on_viewer(app, vm, &closed);
    viewer.ended.store(true, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_held_down_counts_once() {
        let last = Mutex::new(None);
        assert!(spaced(&last));
        assert!(!spaced(&last));
        *last.lock().unwrap() = Instant::now().checked_sub(PANEL_GAP);
        assert!(spaced(&last));
    }

    #[test]
    fn whoever_waits_for_an_opening_is_told_that_it_connected_and_once_how_it_ended() {
        let (tx, rx) = std::sync::mpsc::channel();
        let vm = "waiter-test";
        WAITERS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(vm.into(), tx);
        for kind in ["stage", "connected", "stats", "first-frame", "ended", "closed"] {
            tell_waiter(vm, kind, &json!({ "type": kind }));
        }
        let told: Vec<String> = rx.try_iter().map(|m| m["type"].as_str().unwrap().to_string()).collect();
        assert_eq!(told, ["connected", "first-frame"]);
    }
}

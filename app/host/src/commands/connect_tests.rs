// The waits of opening a machine end when the machine goes away, and only an address on the host's network is used.

use super::*;

fn root_with(tag: &str, machine: Option<&str>) -> PathBuf {
    let root = std::env::temp_dir().join(format!("gpuvm-connect-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    if let Some(name) = machine {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        // A system id no compute system has: the machine reads as off.
        let m = machine::Machine { name: name.into(), dir, memory_mb: 4096, cpus: 2, mac: "00-15-5D-01-02-03".into(), gpu: None, services: Vec::new(), isolated: true,
            ip: None, endpoint: None, vm_id: None, system: Some(format!("gpuvm-{name}-{:08x}", std::process::id())), disks: Vec::new(), repair_off: false };
        m.save().unwrap();
    }
    root
}

// Nothing listens on this PC's Sunshine port: every request fails at once, as when the machine's Sunshine isn't up.
fn silent_sunshine() -> Api {
    Api::new("127.0.0.1", "gpuvm", "x".into(), None)
}

fn waited(f: impl FnOnce(&mut Ctx) -> Result<(), String>) -> (Result<(), String>, Duration) {
    let id = json!(1);
    let mut out = Vec::new();
    let t = Instant::now();
    let r = f(&mut Ctx::new(&id, &mut out));
    (r, t.elapsed())
}

#[test]
fn the_wait_for_sunshine_ends_when_the_machine_is_deleted() {
    let root = root_with("deleted", None);
    let (r, took) = waited(|ctx| wait_sunshine(&silent_sunshine(), 600, "Waiting for Sunshine", Some((&root, "gone")), ctx));
    assert!(r.unwrap_err().contains("no longer exists"));
    assert!(took < Duration::from_secs(20), "{took:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_wait_for_sunshine_ends_when_the_machine_is_turned_off() {
    let root = root_with("off", Some("tfix-off"));
    let (r, took) = waited(|ctx| wait_sunshine(&silent_sunshine(), 600, "Waiting for Sunshine", Some((&root, "tfix-off")), ctx));
    assert!(r.unwrap_err().contains("is off"));
    assert!(took < Duration::from_secs(20), "{took:?}");
    let _ = std::fs::remove_dir_all(&root);
}

// The machine restarting while the viewer pairs (games mode applied meanwhile): Sunshine stops answering. The pairing
// waits for it and pairs again; a Sunshine that doesn't come back within the wait is the error, and a machine turned
// off ends it like the opening's other waits.
#[test]
fn a_pairing_that_sunshine_stops_answering_waits_for_it_and_pairs_again() {
    let timed_out = "The request was canceled due to the configured HttpClient.Timeout of 15 seconds elapsing. (asking Sunshine for pairing requests)";
    let id = json!(1);
    let mut out = Vec::new();
    let mut ctx = Ctx::new(&id, &mut out);
    let (mut tries, mut waits) = (0, 0);
    let paired = pair_until(|_| {
        tries += 1;
        if tries == 1 { Err(timed_out.into()) } else { Ok("identity".into()) }
    }, |_| {
        waits += 1;
        Ok(())
    }, &mut ctx);
    assert_eq!(paired.as_deref(), Ok("identity"));
    assert_eq!((tries, waits), (2, 1));

    let mut tries = 0;
    let never = pair_until(|_| {
        tries += 1;
        Err(timed_out.into())
    }, |ctx| wait_sunshine(&silent_sunshine(), 1, "Waiting for Sunshine", None, ctx), &mut ctx);
    let said = never.as_ref().unwrap_err();
    assert!(said.starts_with("Sunshine isn't answering at 127.0.0.1:47990 after ") && said.contains(" s. Check C:\\GpuVM\\setup.log"), "{never:?}");
    assert_eq!(tries, 1);

    let mut tries = 0;
    let other = pair_until(|_| {
        tries += 1;
        Err(format!("Sunshine at 127.0.0.1 {} for this machine; the login wasn't sent.", "showed another certificate than the one GpuVM keeps"))
    }, |_| -> Result<(), String> { panic!("a certificate it refuses isn't Sunshine starting") }, &mut ctx);
    assert!(sunshine::is_certificate_error(&other.unwrap_err()));
    assert_eq!(tries, 1);

    let root = root_with("pair-off", Some("tfix-pair-off"));
    let off = pair_until(|_| Err(timed_out.into()), |ctx| wait_sunshine(&silent_sunshine(), 600, "Waiting for Sunshine", Some((&root, "tfix-pair-off")), ctx), &mut ctx);
    assert!(off.as_ref().unwrap_err().ends_with("is off. Open it from GpuVM to turn it on."), "{off:?}");
    let _ = std::fs::remove_dir_all(&root);
}

// Whatever call an opening had on its way when the machine restarted, the opening starts over once on the new run; a
// failure on the same run is returned as it is, and a machine turned off or deleted ends it as the machine's state.
const FAULT: &str = "Response status code does not indicate success: 500 (Internal Server Error).";
const TIMED_OUT: &str = "The request was canceled due to the configured HttpClient.Timeout of 15 seconds elapsing. (asking Sunshine for its paired clients)";

fn opened<T>(f: impl FnOnce(&mut Ctx) -> T) -> T {
    let id = json!(1);
    let mut out = Vec::new();
    f(&mut Ctx::new(&id, &mut out))
}

#[test]
fn an_opening_that_fails_on_the_same_run_is_not_redone() {
    let mut opens = 0;
    let r = opened(|ctx| redo_after_restart(|_, _| -> Result<(), String> {
        opens += 1;
        Err(FAULT.into())
    }, |_| Meanwhile::Same, ctx));
    assert_eq!((r, opens), (Err(FAULT.to_string()), 1));
}

#[test]
fn an_opening_the_machine_restarted_under_starts_over_once() {
    let mut opens = 0;
    let mut redone = Vec::new();
    let r = opened(|ctx| redo_after_restart(|again, _| {
        opens += 1;
        redone.push(again);
        if opens == 1 { Err("The viewer didn't ask to pair in time.".to_string()) } else { Ok("opened") }
    }, |_| Meanwhile::Restarted, ctx));
    assert_eq!((r, opens), (Ok("opened"), 2));
    assert_eq!(redone, [false, true], "the second opening is told not to turn the machine on");
}

#[test]
fn an_opening_that_fails_again_after_starting_over_returns_that_failure() {
    let mut opens = 0;
    let r = opened(|ctx| redo_after_restart(|_, _| -> Result<(), String> {
        opens += 1;
        Err(if opens == 1 { TIMED_OUT.into() } else { FAULT.into() })
    }, |_| Meanwhile::Restarted, ctx));
    assert_eq!((r, opens), (Err(FAULT.to_string()), 2));
}

#[test]
fn an_opening_whose_machine_is_off_or_deleted_ends_as_its_state() {
    let root = root_with("redo-off", Some("tfix-redo-off"));
    let run = Run { boot: "638700000000000000".into(), address: "127.0.0.1".into(), ..Run::default() };
    let off = opened(|ctx| redo_after_restart(|_, _| -> Result<(), String> { Err(TIMED_OUT.into()) }, |ctx| meanwhile(&root, "tfix-redo-off", &run, ctx), ctx));
    assert!(off.as_ref().unwrap_err().ends_with("is off. Open it from GpuVM to turn it on."), "{off:?}");
    let gone = opened(|ctx| redo_after_restart(|_, _| -> Result<(), String> { Err(TIMED_OUT.into()) }, |ctx| meanwhile(&root, "tfix-redo-gone", &run, ctx), ctx));
    assert!(gone.as_ref().unwrap_err().ends_with("no longer exists."), "{gone:?}");
    let _ = std::fs::remove_dir_all(&root);
}

// A machine without a Windows boot time GpuVM can read is told apart by when its compute system started, which a turn
// off and on (games mode's Shut down and apply) changes; a restart inside Windows is told by the boot time.
#[test]
fn a_restart_is_told_by_the_compute_system_or_by_windows_boot_time() {
    let only_system = Run { system: "2026-12-07T21:26:20Z".into(), ..Run::default() };
    assert_eq!(run_changed(&only_system, "2026-12-07T21:27:01Z", None), Some(true));
    assert_eq!(run_changed(&only_system, "2026-12-07T21:26:20Z", None), Some(false));
    assert_eq!(run_changed(&only_system, "", None), None, "not running, or HCS didn't say");
    let both = Run { system: "2026-12-07T21:26:20Z".into(), boot: "100".into(), ..Run::default() };
    assert_eq!(run_changed(&both, "2026-12-07T21:26:20Z", Some("200")), Some(true), "Windows restarted inside the same compute system");
    assert_eq!(run_changed(&both, "2026-12-07T21:26:20Z", Some("100")), Some(false));
    assert_eq!(run_changed(&both, "2026-12-07T21:26:20Z", None), None, "Windows going down or coming up");
}

// An opening whose waits spanned a restart doesn't hand out the launch it prepared for the run before.
#[test]
fn an_opening_that_spanned_a_restart_starts_over_instead_of_giving_its_launch() {
    let run = Run { system: "2026-12-07T21:26:20Z".into(), boot: "100".into(), ..Run::default() };
    assert!(!launch_stale(&run, "2026-12-07T21:26:20Z", Some("100")));
    assert!(!launch_stale(&run, "2026-12-07T21:26:20Z", None), "the boot time not read: the same compute system is enough");
    assert!(launch_stale(&run, "2026-12-07T21:28:02Z", Some("300")), "turned off and on (games mode)");
    assert!(launch_stale(&run, "2026-12-07T21:26:20Z", Some("200")), "restarted inside Windows");
    assert!(launch_stale(&run, "", None), "off again: the launch has nothing to reach");
    assert!(!launch_stale(&Run::default(), "", None), "nothing was prepared on a run GpuVM could read");
}

fn looks(list: Vec<(Option<bool>, bool)>) -> impl FnMut() -> Look {
    let mut list = list.into_iter();
    move || {
        let (restarted, answering) = list.next().expect("looked once too often");
        Look { gone: None, restarted, answering }
    }
}

// A failure in the first instants of a shutdown sees the same Windows still answering: it is looked at once more
// a moment later, when Windows going down shows, before the failure counts as its own.
#[test]
fn a_failure_on_the_same_run_is_looked_at_again_before_it_counts() {
    let (settle, tick, bound) = (Duration::from_millis(50), Duration::from_millis(10), Duration::from_secs(5));
    let shutting = opened(|ctx| judge(looks(vec![(Some(false), true), (None, false), (Some(true), true)]), settle, tick, bound, ctx));
    assert_eq!(shutting, Meanwhile::Restarted);
    let own = opened(|ctx| judge(looks(vec![(Some(false), true), (Some(false), true)]), settle, tick, bound, ctx));
    assert_eq!(own, Meanwhile::Same, "the same run twice, a moment apart: Sunshine's own failure");
    let silent = opened(|ctx| judge(|| Look { gone: None, restarted: None, answering: false }, settle, tick, Duration::from_millis(30), ctx));
    assert!(matches!(silent, Meanwhile::Unanswered(_)));
    let said = opened(|ctx| redo_after_restart(|_, _| -> Result<(), String> { Err(TIMED_OUT.into()) }, |_| Meanwhile::Unanswered(300), ctx));
    assert_eq!(said.unwrap_err(), format!("{TIMED_OUT} (GpuVM waited 300 s for the machine to answer again)"));
}

// Clients a failed attempt left in Sunshine (it took the PIN, the attempt didn't finish) go after the pairing, in the
// same opening or the one started over; never the client just paired, another user's, or one listed before pairing
// began that isn't this user's.
#[test]
fn a_pairing_removes_the_clients_its_failed_attempts_left() {
    let ids = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let (before, others) = (ids(&["MINE", "OTHER-USER", "UNKNOWN"]), ids(&["OTHER-USER"]));
    let earlier = ids(&["MINE", "OTHER-USER", "UNKNOWN", "LEFT"]);
    assert_eq!(stale_clients(&before, &before, &earlier, Some("MINE"), &others, Some("NEW")), ids(&["MINE", "LEFT"]));
    assert_eq!(stale_clients(&before, &before, &earlier, Some("MINE"), &others, Some("LEFT")), ids(&["MINE"]), "never the client just paired");
    assert_eq!(stale_clients(&before, &before, &before, None, &others, Some("NEW")), ids(&["MINE", "UNKNOWN"]), "without a record, as before");
    let redone = ids(&["MINE", "OTHER-USER", "UNKNOWN", "LEFT"]);
    assert_eq!(stale_clients(&redone, &before, &redone, Some("MINE"), &others, Some("NEW")), ids(&["MINE", "LEFT"]), "left by the opening started over");
    assert_eq!(stale_clients(&before, &before, &ids(&["MINE", "OTHER-USER"]), None, &others, None), ids(&["MINE"]), "one Sunshine already dropped isn't asked again");
}

// The waits before an opening reads the machine's run (Windows, its sign-in) end when the machine is turned off or
// deleted; a restart comes back to them.
#[test]
fn the_wait_for_windows_to_be_ready_ends_when_the_machine_is_off_or_deleted() {
    let root = root_with("ready-off", Some("tfix-ready-off"));
    let (r, _) = waited(|ctx| inside::wait_ready(&root, "tfix-ready-off", ctx, 5, "Waiting for Windows"));
    assert!(r.as_ref().is_err_and(|e| e.ends_with("is off. Open it from GpuVM to turn it on.")), "{r:?}");
    let (r, _) = waited(|ctx| inside::wait_ready(&root, "tfix-ready-gone", ctx, 5, "Waiting for Windows"));
    assert!(r.as_ref().is_err_and(|e| e.ends_with("no longer exists.")), "{r:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_wait_for_windows_ends_when_the_machine_is_deleted_or_off() {
    let root = root_with("agent", Some("tfix-agent"));
    let (r, took) = waited(|_| wait_agent(&root, "tfix-agent", 600));
    assert!(r.unwrap_err().contains("is off") && took < Duration::from_secs(60), "{took:?}");
    let (r, _) = waited(|_| wait_agent(&root, "tfix-none", 600));
    assert!(r.unwrap_err().contains("unable to find"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_address_outside_the_host_network_is_refused_and_link_local_ignored() {
    let nets = [(Ipv4Addr::new(192, 168, 185, 1), 24)];
    let ips = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let found = choose_endpoint("m1", ips(&["169.254.3.4", "192.168.185.2"]), &nets, None).unwrap().unwrap();
    assert_eq!((found.address.as_str(), found.host_address.as_str()), ("192.168.185.2", "192.168.185.1"));
    let e = choose_endpoint("m1", ips(&["10.1.2.3"]), &nets, None).err().unwrap();
    assert!(e.contains("10.1.2.3") && e.contains("192.168.185.1/24") && e.contains("won't connect"), "{e}");
    assert!(choose_endpoint("m1", ips(&["169.254.3.4", "not an ip", "192.168.185.1"]), &nets, None).is_err(), "the host's own address isn't the machine's");
    assert!(choose_endpoint("m1", ips(&["169.254.3.4", "fe80::1"]), &nets, None).unwrap().is_none(), "nothing usable yet: keep waiting");
}

#[test]
fn an_isolated_machine_is_reached_only_at_its_assigned_address() {
    let nets = [(Ipv4Addr::new(192, 168, 185, 1), 24)];
    let ips = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let found = choose_endpoint("m1", ips(&["192.168.185.7", "192.168.185.2"]), &nets, Some("192.168.185.2")).unwrap().unwrap();
    assert_eq!(found.address, "192.168.185.2");
    assert!(choose_endpoint("m1", ips(&["192.168.185.7"]), &nets, Some("192.168.185.2")).unwrap().is_none(), "another address it reports is never taken");
}

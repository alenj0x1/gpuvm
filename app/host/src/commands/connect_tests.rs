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
    assert!(never.as_ref().unwrap_err().starts_with("Sunshine isn't answering at 127.0.0.1:47990."), "{never:?}");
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

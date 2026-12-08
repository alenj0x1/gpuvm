// The agent state kept in agent.rs's statics, driven without a running app.
// Run with cargo-nextest (a process per test); SERIAL and fresh() also keep `cargo test` threads apart.

use super::*;
use std::sync::MutexGuard;

static SERIAL: Mutex<()> = Mutex::new(());

fn fresh() -> MutexGuard<'static, ()> {
    let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    *lock(&AGENT_VIEW) = None;
    *lock(&AGENT_VIEW_READY) = None;
    *lock(&CLIENTS) = Vec::new();
    *lock(&WATCHING) = None;
    *lock(&HELD) = None;
    *lock(&STATUS) = None;
    *lock(&PAUSED_AT) = None;
    *lock(&RESUMED_AT) = None;
    *lock(&CHANGED_AT) = None;
    *lock(&PAUSING) = None;
    *lock(&HAND_BACK) = None;
    *lock(&SHOWN_AT) = None;
    *lock(&DOCKED) = None;
    TAKE_ON_INPUT.store(true, Ordering::Relaxed);
    guard
}

fn ago(d: Duration) -> Instant {
    Instant::now().checked_sub(d).expect("the PC has been up longer than the test's offsets")
}

fn client(id: &str, machine: &str, state: &str) -> Value {
    json!({ "id": id, "name": "lab", "machine": machine, "state": state })
}

fn set(items: &[&str]) -> HashSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn add(m: &Mutex<Option<HashSet<String>>>, vm: &str) {
    lock(m).get_or_insert_with(HashSet::new).insert(vm.to_string());
}

fn has(m: &Mutex<Option<HashSet<String>>>, vm: &str) -> bool {
    lock(m).as_ref().is_some_and(|s| s.contains(vm))
}

fn at(m: &Mutex<Option<HashMap<String, Instant>>>, vm: &str, when: Instant) {
    lock(m).get_or_insert_with(HashMap::new).insert(vm.to_string(), when);
}

fn dock(vm: &str, request: Value, shown: Instant) {
    *lock(&DOCKED) = Some(Docked { vm: vm.into(), request, shown });
}

// ---- the viewer an agent asks for (request_view, release_view, pending_agent_view) ----

#[test]
fn a_requested_view_waits_until_the_session_holds_the_machine() {
    let _g = fresh();
    assert_eq!(queue_view("m1"), Vec::<Value>::new());
    assert_eq!(claim_view(&[]), None);
    assert_eq!(pending_agent_view(), None);
    assert!(lock(&AGENT_VIEW).is_some(), "still waiting");
    let clients = vec![client("c1", "m1", "idle")];
    assert_eq!(claim_view(&clients), Some("m1".into()));
    assert!(lock(&AGENT_VIEW).is_none());
    assert_eq!(pending_agent_view(), Some("m1".into()));
    assert_eq!(pending_agent_view(), None, "the page takes it once");
    assert_eq!(claim_view(&clients), None, "nothing more to release");
}

#[test]
fn a_requested_view_uses_the_sessions_the_app_last_saw() {
    let _g = fresh();
    *lock(&CLIENTS) = vec![client("c1", "LAB-1", "working")];
    let clients = queue_view("lab-1");
    assert_eq!(clients, vec![client("c1", "LAB-1", "working")]);
    assert_eq!(claim_view(&clients), Some("lab-1".into()), "names match whatever their case");
}

#[test]
fn a_machine_in_a_sessions_list_counts_as_held() {
    let _g = fresh();
    queue_view("b");
    assert_eq!(claim_view(&[json!({ "id": "c1", "machines": ["a", "B"], "state": "working" })]), Some("b".into()));
}

#[test]
fn a_stopped_session_or_another_machine_never_releases_the_view() {
    let _g = fresh();
    queue_view("m1");
    assert_eq!(claim_view(&[client("c1", "m1", "stopped")]), None);
    assert_eq!(claim_view(&[client("c1", "m2", "working")]), None);
    assert_eq!(claim_view(&[json!({ "id": "c1", "machine": "m1" })]), None, "a session without a state");
    assert_eq!(pending_agent_view(), None);
    assert!(lock(&AGENT_VIEW).is_some());
}

#[test]
fn a_view_request_expires_after_view_wait() {
    let _g = fresh();
    let held = vec![client("c1", "m1", "idle")];
    *lock(&AGENT_VIEW) = Some(("m1".into(), ago(VIEW_WAIT + Duration::from_secs(1))));
    assert_eq!(claim_view(&held), None);
    assert!(lock(&AGENT_VIEW).is_none(), "an expired request is dropped");
    assert_eq!(pending_agent_view(), None);
    assert_eq!(claim_view(&held), None, "and never opens later");
    *lock(&AGENT_VIEW) = Some(("m1".into(), ago(VIEW_WAIT - Duration::from_secs(5))));
    assert_eq!(claim_view(&held), Some("m1".into()), "just inside VIEW_WAIT it still opens");
}

#[test]
fn a_newer_view_request_replaces_the_older_one() {
    let _g = fresh();
    queue_view("a");
    queue_view("b");
    let both = vec![client("c1", "a", "idle"), client("c2", "b", "idle")];
    assert_eq!(claim_view(&both), Some("b".into()));
    assert_eq!(pending_agent_view(), Some("b".into()));
    assert_eq!(claim_view(&both), None);
}

#[test]
fn the_page_taking_the_view_clears_it() {
    let _g = fresh();
    queue_view("m1");
    claim_view(&[client("c1", "m1", "working")]);
    agent_view_taken();
    assert_eq!(pending_agent_view(), None);
}

// ---- which viewers watch the person's input and leave the mouse free (update) ----

#[test]
fn input_is_watched_on_open_viewers_of_machines_an_agent_works_in() {
    let _g = fresh();
    let clients = vec![client("c1", "a", "working"), client("c2", "b", "idle"), client("c3", "c", "control"), client("c4", "d", "stopped"),
        client("c5", "e", "human"), json!({ "id": "c6", "state": "working" })];
    assert_eq!(to_watch(&clients, &set(&[]), true, |_| true), set(&["a", "b"]));
    assert_eq!(to_watch(&clients, &set(&["c"]), true, |_| true), set(&["a", "b", "c"]), "just handed back: watched again at once");
    assert_eq!(to_watch(&clients, &set(&[]), false, |_| true), set(&[]), "take control by button only");
    assert_eq!(to_watch(&clients, &set(&[]), true, |vm| vm == "b"), set(&["b"]), "only open viewers");
    lock(&STATUS).get_or_insert_with(HashMap::new).insert("a".into(), ("control".into(), "c1".into()));
    pausing("b");
    assert_eq!(to_watch(&clients, &set(&[]), true, |_| true), set(&[]), "not while the person has it or it is being paused");
}

#[test]
fn the_mouse_is_left_free_on_machines_an_agent_holds_or_paused() {
    let _g = fresh();
    let clients: Vec<Value> = ["working", "idle", "waiting", "control", "paused", "human", "stopped"].iter().enumerate()
        .map(|(i, s)| client(&format!("c{i}"), &format!("m{i}"), s)).collect();
    assert_eq!(to_hold(&clients, |_| true), set(&["m0", "m1", "m2", "m3", "m4", "m5"]));
    assert_eq!(to_hold(&clients, |vm| vm == "m3"), set(&["m3"]));
    assert_eq!(to_hold(&[json!({ "id": "c", "state": "working" })], |_| true), set(&[]));
}

#[test]
fn a_viewer_joins_held_only_once_it_took_the_message() {
    let _g = fresh();
    let sent = Mutex::new(Vec::new());
    let refuse = Mutex::new(set(&["b"]));
    let send = |vm: &str, on: bool| {
        sent.lock().unwrap().push((vm.to_string(), on));
        !refuse.lock().unwrap().contains(vm)
    };
    let sorted = |v: &Mutex<Vec<(String, bool)>>| { let mut v = std::mem::take(&mut *v.lock().unwrap()); v.sort(); v };
    sync_flag(&HELD, &set(&["a", "b"]), send);
    assert_eq!(sorted(&sent), [("a".into(), true), ("b".into(), true)]);
    assert!(has(&HELD, "a") && !has(&HELD, "b"), "b's viewer didn't take it");
    refuse.lock().unwrap().clear();
    sync_flag(&HELD, &set(&["a", "b"]), send);
    assert_eq!(sorted(&sent), [("b".into(), true)], "only b is asked again");
    sync_flag(&HELD, &set(&["b"]), send);
    assert_eq!(sorted(&sent), [("a".into(), false)]);
    assert_eq!(lock(&HELD).clone(), Some(set(&["b"])));
    sync_flag(&HELD, &set(&["b"]), send);
    assert!(sorted(&sent).is_empty(), "nothing is resent while nothing changes");
}

#[test]
fn a_viewer_that_connects_again_is_told_what_it_was_told_before() {
    let _g = fresh();
    assert!(reasserted("m").is_empty());
    add(&HELD, "m");
    assert_eq!(reasserted("m"), [json!({ "type": "agent-mouse", "on": true })]);
    add(&WATCHING, "m");
    assert_eq!(reasserted("m"), [json!({ "type": "agent-watch", "on": true }), json!({ "type": "agent-mouse", "on": true })]);
    assert!(reasserted("other").is_empty());
}

#[test]
fn a_closed_viewer_forgets_the_machines_state_and_dock() {
    let _g = fresh();
    for vm in ["m", "n"] {
        add(&WATCHING, vm);
        add(&HELD, vm);
        lock(&STATUS).get_or_insert_with(HashMap::new).insert(vm.into(), ("control".into(), "c1".into()));
    }
    dock("m", json!({ "id": "r1" }), Instant::now());
    assert!(!undock("n"));
    assert_eq!(docked_vm(), Some("m".into()));
    assert!(undock("m"));
    assert_eq!(docked_vm(), None);
    forget_viewer("m");
    assert!(!has(&WATCHING, "m") && !has(&HELD, "m") && !person_has("m"));
    assert!(has(&WATCHING, "n") && has(&HELD, "n") && person_has("n"), "other machines keep theirs");
}

#[test]
fn a_replaced_viewer_is_watched_again_by_the_next_round() {
    let _g = fresh();
    add(&WATCHING, "m");
    viewer_replaced("m");
    assert!(!has(&WATCHING, "m"));
}

// ---- the person's input on a watched viewer (on_input) ----

#[test]
fn input_on_a_watched_machine_pauses_the_agent_working_in_it() {
    let _g = fresh();
    *lock(&CLIENTS) = vec![client("c1", "m", "working"), client("c2", "other", "working")];
    add(&WATCHING, "m");
    assert_eq!(input_outcome("m"), Input::Pause(client("c1", "m", "working")));
    assert!(!has(&WATCHING, "m"), "the viewer stopped watching when it reported");
    assert!(lock(&PAUSED_AT).as_ref().unwrap().contains_key("m"));
}

#[test]
fn input_is_ignored_when_not_watched_or_take_control_is_by_button() {
    let _g = fresh();
    *lock(&CLIENTS) = vec![client("c1", "m", "working")];
    assert_eq!(input_outcome("m"), Input::Ignore);
    add(&WATCHING, "m");
    set_agent_prefs("button".into()).unwrap();
    assert!(!TAKE_ON_INPUT.load(Ordering::Relaxed));
    assert!(lock(&WATCHING).is_none(), "nothing is watched any more");
    add(&WATCHING, "m");
    assert_eq!(input_outcome("m"), Input::Ignore);
    assert!(has(&WATCHING, "m"));
    assert!(lock(&PAUSED_AT).is_none());
    set_agent_prefs("input".into()).unwrap();
    assert_eq!(input_outcome("m"), Input::Pause(client("c1", "m", "working")));
}

#[test]
fn input_while_the_picture_settles_is_not_the_person() {
    let _g = fresh();
    *lock(&CLIENTS) = vec![client("c1", "m", "working")];
    add(&WATCHING, "m");
    picture_shown("m");
    assert_eq!(input_outcome("m"), Input::Ignore);
    assert!(lock(&PAUSED_AT).is_none());
    add(&WATCHING, "m");
    at(&SHOWN_AT, "m", ago(VIEWER_SETTLE + Duration::from_millis(100)));
    assert!(matches!(input_outcome("m"), Input::Pause(_)));
}

#[test]
fn a_second_report_within_a_moment_pauses_only_once() {
    let _g = fresh();
    *lock(&CLIENTS) = vec![client("c1", "m", "working")];
    add(&WATCHING, "m");
    assert!(matches!(input_outcome("m"), Input::Pause(_)));
    add(&WATCHING, "m");
    assert_eq!(input_outcome("m"), Input::Ignore);
    add(&WATCHING, "m");
    at(&PAUSED_AT, "m", ago(Duration::from_millis(1600)));
    assert!(matches!(input_outcome("m"), Input::Pause(_)));
}

#[test]
fn input_without_an_agent_working_rewatches() {
    let _g = fresh();
    *lock(&CLIENTS) = vec![client("c1", "m", "control"), client("c2", "n", "working")];
    add(&WATCHING, "m");
    assert_eq!(input_outcome("m"), Input::Rewatch);
    assert!(!has(&WATCHING, "m"), "watched again only once the viewer takes the message");
}

// ---- taking control and giving it back (take_control, pause_for_control, resume) ----

#[test]
fn take_control_needs_an_agent_working_in_the_machine() {
    let _g = fresh();
    *lock(&CLIENTS) = vec![client("c1", "m", "working"), client("c2", "p", "control")];
    add(&WATCHING, "m");
    assert_eq!(control_client("m"), Ok(client("c1", "m", "working")));
    assert!(!has(&WATCHING, "m"));
    assert_eq!(control_client("p"), Err("No agent is working on this machine.".to_string()));
    assert_eq!(control_client("x"), Err("No agent is working on this machine.".to_string()));
    assert_eq!(suspend_args("m", "c1"), json!({ "Name": "m", "Connection": "c1", "Reason": "control", "Message": "You took control" }));
}

#[test]
fn a_pause_that_fails_lets_the_machine_be_watched_again() {
    let _g = fresh();
    let clients = vec![client("c1", "m", "working")];
    pausing("m");
    assert_eq!(to_watch(&clients, &set(&[]), true, |_| true), set(&[]));
    pause_failed("m");
    assert!(!person_has("m"));
    assert_eq!(to_watch(&clients, &set(&[]), true, |_| true), set(&["m"]));
}

#[test]
fn taking_control_and_handing_back_round_trip() {
    let _g = fresh();
    *lock(&CLIENTS) = vec![client("c1", "m", "working")];
    add(&WATCHING, "m");
    let Input::Pause(c) = input_outcome("m") else { panic!("the person's input pauses the agent") };
    pausing("m");
    paused_for_control("m", c["id"].as_str().unwrap().to_string());
    assert!(person_has("m"));
    assert_eq!(lock(&STATUS).as_ref().unwrap()["m"], ("control".to_string(), "c1".to_string()));
    assert!(!has(&PAUSING, "m"));

    let paused = vec![client("c1", "m", "control")];
    *lock(&CLIENTS) = paused.clone();
    assert_eq!(to_watch(&paused, &set(&[]), true, |_| true), set(&[]), "not watched while the person has it");
    assert_eq!(to_hold(&paused, |_| true), set(&["m"]), "the mouse stays free");
    assert_eq!(control_client("m"), Err("No agent is working on this machine.".to_string()), "no second take");

    mark_resumed("m");
    assert!(!person_has("m"));
    assert!(lock(&RESUMED_AT).as_ref().unwrap().contains_key("m"));
    let resumed: HashSet<String> = lock(&RESUMED_AT).as_ref().unwrap().keys().cloned().collect();
    assert_eq!(to_watch(&paused, &resumed, true, |_| true), set(&["m"]), "watched again although the service still says paused");
    add(&WATCHING, "m");
    at(&PAUSED_AT, "m", ago(Duration::from_secs(2)));
    assert_eq!(input_outcome("m"), Input::Pause(client("c1", "m", "control")), "input right after the hand-back pauses again");
    add(&WATCHING, "m");
    at(&PAUSED_AT, "m", ago(Duration::from_secs(2)));
    at(&RESUMED_AT, "m", ago(Duration::from_secs(6)));
    assert_eq!(input_outcome("m"), Input::Rewatch, "a stale paused state long after the hand-back isn't an agent working");
}

#[test]
fn taking_control_again_right_after_a_hand_back_keeps_the_next_hand_back() {
    let _g = fresh();
    let listed = |state: &str| vec![client("c1", "m", state)];
    let tick = || std::thread::sleep(Duration::from_millis(5));
    let at = || { tick(); let t = Instant::now(); tick(); t };

    // Ctrl+Alt+Shift+A, then a key a second later takes control again.
    mark_resumed("m");
    let between = at();
    paused_for_control("m", "c1".into());
    // A round that read the list before that take-control (still working) and applied it after.
    let _ = status_changes(&listed("working"), between);
    assert!(person_has("m"), "a list older than the take-control dropped it");
    // The next round reads control.
    let _ = status_changes(&listed("control"), at());
    assert!(person_has("m"), "the take-control right after a hand-back was dropped: the next hand-back finds nothing");

    // The hand-back: a list read before it still says control and doesn't bring the row back.
    let before = at();
    mark_resumed("m");
    let (_, shown) = status_changes(&listed("control"), before);
    assert!(shown.is_empty() && !person_has("m"));
    let (gone, shown) = status_changes(&listed("working"), at());
    assert!(gone.is_empty() && shown.is_empty() && !person_has("m"));

    // A pause the app didn't make (the main window's Pause) is shown, and goes when the list says so.
    let (_, shown) = status_changes(&[client("c2", "other", "paused")], at());
    assert_eq!(shown.len(), 1);
    assert!(person_has("other"));
    let (gone, _) = status_changes(&[client("c2", "other", "working")], at());
    assert_eq!(gone, vec!["other".to_string()]);
}

#[test]
fn a_hand_back_while_the_take_control_is_on_its_way_gives_the_machine_back_once_it_lands() {
    let _g = fresh();
    // A click takes control; Ctrl+Alt+Shift+A comes before the service has paused the agent.
    pausing("m");
    assert_eq!(hand_back_target("m"), None, "nothing to give back yet");
    assert!(paused_for_control("m", "c1".into()), "the pause landed: the hand-back pressed meanwhile gives the machine back");
    assert!(person_has("m"), "until the service resumes it, the person has it");
    mark_resumed("m");

    // A take-control that fails gives nothing back, and its hand-back doesn't carry over to the next one.
    pausing("m");
    assert_eq!(hand_back_target("m"), None);
    pause_failed("m");
    pausing("m");
    assert!(!paused_for_control("m", "c1".into()));
    assert_eq!(hand_back_target("m"), Some("c1".to_string()), "a hand-back after the pause landed resumes at once");
}

#[test]
fn return_to_agent_names_the_session_that_was_paused() {
    let _g = fresh();
    assert_eq!(resume_args("c1", "m"), json!({ "Name": "m", "Connection": "c1" }));
    dock("m", json!({ "id": "human:c1", "client": "c1", "human": true }), Instant::now());
    assert_eq!(resumable("human:c1"), Ok(("c1".to_string(), "m".to_string())));
    dock("m", json!({ "id": "r1", "kind": "network" }), Instant::now());
    assert_eq!(resumable("r1"), Err("Answer it with its buttons.".to_string()));
}

// ---- answering a request from the dock (agent_dock_answer) ----

#[test]
fn the_dock_answers_only_a_request_shown_long_enough() {
    let _g = fresh();
    let shown = ago(ARM + Duration::from_millis(100));
    assert_eq!(answerable("r1", true, false), Err("The request already closed.".to_string()));
    dock("m", json!({ "id": "r1", "kind": "network" }), shown);
    assert_eq!(answerable("r1", true, true), Ok(json!({ "id": "r1", "kind": "network" })));
    assert_eq!(answerable("r0", true, false), Err("That request changed. Look again before answering.".to_string()));
    dock("m", json!({ "id": "r1", "kind": "network" }), Instant::now());
    assert_eq!(answerable("r1", true, false), Err("The request just appeared.".to_string()));
    dock("m", json!({ "id": "human:c1", "human": true }), shown);
    assert_eq!(answerable("human:c1", true, false), Err("Only you can do this, in the machine.".to_string()));
    dock("m", json!({ "id": "s1", "kind": "send", "paths": [] }), shown);
    assert_eq!(answerable("s1", false, true), Err("This one is answered on its own.".to_string()));
    assert_eq!(answerable("s1", true, false), Err("It doesn't say what it would copy.".to_string()));
    assert!(answerable("s1", false, false).is_ok(), "a copy can always be refused");
}

#[test]
fn allow_refuse_and_allow_for_the_task_reach_the_service() {
    let _g = fresh();
    let r = json!({ "id": "r1", "kind": "network" });
    assert_eq!(resolve_command(&r, true, false), Ok(("Resolve-GpuVMAgentRequest", json!({ "Id": "r1", "Allow": true }))));
    assert_eq!(resolve_command(&r, false, false), Ok(("Resolve-GpuVMAgentRequest", json!({ "Id": "r1", "Allow": false }))));
    assert_eq!(resolve_command(&r, true, true), Ok(("Resolve-GpuVMAgentRequest", json!({ "Id": "r1", "Allow": true, "ForTask": true }))));
    assert_eq!(resolve_command(&r, false, true), Ok(("Resolve-GpuVMAgentRequest", json!({ "Id": "r1", "Allow": false }))), "a refusal is never for the task");
    assert_eq!(resolve_command(&json!({ "kind": "network" }), true, false), Err("The request isn't valid.".to_string()));
}

#[test]
fn an_offered_file_is_accepted_or_refused_by_its_offer_id() {
    let _g = fresh();
    let offer = json!({ "id": "o7", "name": "report.md", "machine": "m", "connection": "c1", "clientName": "lab", "note": "The report",
        "createdAt": 1, "expiresAt": 2, "sizeBytes": 10, "state": "pending" });
    let request = offer_request(&offer);
    assert_eq!(request["id"], "offer:o7");
    assert_eq!(request["kind"], "deliver");
    assert_eq!(request["title"], "Deliver report.md");
    assert_eq!(resolve_command(&request, true, false), Ok(("Resolve-GpuVMAgentOffer", json!({ "Id": "o7", "Accept": true }))));
    assert_eq!(resolve_command(&request, false, false), Ok(("Resolve-GpuVMAgentOffer", json!({ "Id": "o7", "Accept": false }))));
    dock("m", request.clone(), ago(Duration::from_secs(1)));
    assert!(answerable("offer:o7", true, true).is_ok());
}

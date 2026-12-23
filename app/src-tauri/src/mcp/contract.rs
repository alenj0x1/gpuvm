// The MCP contract over FakeBroker: what each tool sends to the broker and what it answers, call by call.
// Run with cargo-nextest (a process per test). Tests that touch process-wide state also hold SERIAL.

use super::broker::{Broker, BrokerError, Reply, Result};
use super::fake::FakeBroker;
use super::server::{Client, Out, Server};
use super::tools::{self, Ctx};
use base64::Engine;
use serde_json::{json, Value};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

static SERIAL: Mutex<()> = Mutex::new(());

type Hook = Arc<dyn Fn(&str, &Value, &FakeBroker) -> Option<Result<Reply>> + Send + Sync>;

#[derive(Clone, Debug, PartialEq)]
struct Sent {
    op: String,
    args: Value,
    long: bool,
}

// FakeBroker behind a recorder: every call is kept, and a hook can answer an operation instead of the fake.
struct Rec {
    fake: FakeBroker,
    log: Mutex<Vec<Sent>>,
    hooks: Mutex<Vec<Hook>>,
}

impl Rec {
    fn answer(&self, op: &str, args: Value, long: bool) -> Result<Reply> {
        self.log.lock().unwrap().push(Sent { op: op.into(), args: args.clone(), long });
        let hooks: Vec<Hook> = self.hooks.lock().unwrap().clone();
        for h in hooks {
            if let Some(r) = h(op, &args, &self.fake) {
                return r;
            }
        }
        self.fake.call(op, args)
    }
}

impl Broker for Rec {
    fn call(&self, op: &str, args: Value) -> Result<Reply> {
        self.answer(op, args, false)
    }
    fn call_long(&self, op: &str, args: Value) -> Result<Reply> {
        self.answer(op, args, true)
    }
}

const MUTATING: &[&str] = &["agent.invoke", "machine.create", "machine.take", "machine.start", "machine.release", "machine.destroy",
    "approval.request", "request.revoke", "file.send", "offer.create", "restore.create", "restore.revert", "human.request", "viewer.open"];

struct T {
    ctx: Ctx,
    rec: Arc<Rec>,
    client: Client,
}

fn legacy_client() -> Client {
    Client { name: "contract".into(), version: "1".into(), protocol: "2025-11-25".into(), legacy: true, elicitation: false }
}

impl T {
    fn new() -> T {
        T::with(|_| {}, legacy_client())
    }

    fn with(setup: impl FnOnce(&mut super::fake::State), client: Client) -> T {
        let rec = Arc::new(Rec { fake: FakeBroker::new(), log: Mutex::new(Vec::new()), hooks: Mutex::new(Vec::new()) });
        rec.fake.with(setup);
        let ctx = Ctx::new(rec.clone());
        ctx.poll_ms.store(1, Ordering::Relaxed);
        ctx.min_answer_ms.store(0, Ordering::Relaxed);
        ctx.identify(&client);
        let t = T { ctx, rec, client };
        assert_eq!(t.sent(), vec![Sent { op: "client.connect".into(), long: false,
            args: json!({ "client": { "name": t.client.name, "version": t.client.version, "protocol": t.client.protocol, "pid": std::process::id() } }) }]);
        t
    }

    // t1: a disposable this connection made, with screenshot 1 taken.
    fn held() -> T {
        let t = T::new();
        t.ok("create_disposable", json!({ "template": "win11-agent", "name": "t1" }));
        t.ok("screenshot", json!({ "machine": "t1" }));
        t.sent();
        t
    }

    // t1 with screenshot 1 and the person's work-pc taken too, with screenshot 2; both pictures are small, as drawing them is slow.
    fn both() -> T {
        let t = T::new();
        t.ok("create_disposable", json!({ "template": "win11-agent", "name": "t1" }));
        t.ok("screenshot", json!({ "machine": "t1", "maxWidth": 64 }));
        t.ok("take_machine", json!({ "machine": "work-pc" }));
        t.ok("screenshot", json!({ "machine": "work-pc", "maxWidth": 64 }));
        t.sent();
        t
    }

    fn hook(&self, h: impl Fn(&str, &Value, &FakeBroker) -> Option<Result<Reply>> + Send + Sync + 'static) {
        self.rec.hooks.lock().unwrap().push(Arc::new(h));
    }

    fn run(&self, name: &str, args: Value, cancelled: &dyn Fn() -> bool, ask: &dyn Fn(&str) -> Option<bool>) -> Value {
        let call = tools::Call { client: &self.client, args: &args, input_responses: None, request_state: None, cancelled, ask_legacy: ask };
        tools::call(&self.ctx, name, &call)
    }

    fn call(&self, name: &str, args: Value) -> Value {
        self.run(name, args, &|| false, &|_| None)
    }

    fn ok(&self, name: &str, args: Value) -> String {
        let r = self.call(name, args);
        assert_ne!(r["isError"], true, "{name}: {}", text(&r));
        text(&r)
    }

    fn err(&self, name: &str, args: Value) -> String {
        let r = self.call(name, args);
        assert_eq!(r["isError"], true, "{name} should fail: {}", text(&r));
        text(&r)
    }

    fn sent(&self) -> Vec<Sent> {
        std::mem::take(&mut *self.rec.log.lock().unwrap())
    }

    fn ops(&self) -> Vec<String> {
        self.sent().into_iter().map(|s| s.op).collect()
    }

    fn machine(&self, name: &str, f: impl FnOnce(&mut super::fake::Machine)) {
        self.rec.fake.with(|s| f(s.machines.iter_mut().find(|m| m.name == name).unwrap()));
    }

    fn actions(&self, name: &str) -> Vec<Value> {
        self.rec.fake.with(|s| s.machines.iter().find(|m| m.name == name).unwrap().actions.clone())
    }
}

fn text(r: &Value) -> String {
    r["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
}

fn s(op: &str, args: Value) -> Sent {
    Sent { op: op.into(), args, long: false }
}

fn l(op: &str, args: Value) -> Sent {
    Sent { op: op.into(), args, long: true }
}

fn list() -> Sent {
    s("machines.list", json!({ "connection": "c1" }))
}

fn invoke(machine: &str, method: &str, params: Value, note: &str, extra: Value) -> Sent {
    let mut args = json!({ "connection": "c1", "name": machine, "method": method, "params": params, "note": note });
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    s("agent.invoke", args)
}

fn on(machine: &str, op: &str, extra: Value) -> Sent {
    let mut args = json!({ "connection": "c1", "name": machine });
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    s(op, args)
}

fn long_on(machine: &str, op: &str, extra: Value) -> Sent {
    Sent { long: true, ..on(machine, op, extra) }
}

fn request_id(sent: &[Sent]) -> String {
    sent.iter().find(|c| c.op == "approval.get").and_then(|c| c.args["requestId"].as_str()).unwrap().to_string()
}

fn host_file(tag: &str, bytes: &[u8]) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("gpuvm-contract-{tag}-{}.bin", std::process::id()));
    std::fs::write(&p, bytes).unwrap();
    p
}

#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    cv: Condvar,
}

impl Gate {
    fn wait(&self) {
        let mut open = self.open.lock().unwrap();
        while !*open {
            open = self.cv.wait(open).unwrap();
        }
    }
    fn open(&self) {
        *self.open.lock().unwrap() = true;
        self.cv.notify_all();
    }
}

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn answers(buf: &Buf) -> Vec<Value> {
    String::from_utf8(buf.0.lock().unwrap().clone()).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

// ---- tools/list ----

#[test]
fn tools_list_is_the_published_contract() {
    let buf = Buf::default();
    let out: Out = Arc::new(Mutex::new(Box::new(buf.clone())));
    let server = Server::new(Arc::new(FakeBroker::new()), out);
    server.handle_line(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-11-25",
        "capabilities": {}, "clientInfo": { "name": "contract", "version": "1" } } }).to_string());
    server.handle_line(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }).to_string());
    let lines = answers(&buf);
    let mut init = lines.iter().find(|v| v["id"] == 1).unwrap()["result"].clone();
    assert_eq!(init["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    init["serverInfo"]["version"] = json!("[version]");
    insta::assert_json_snapshot!("initialize", init);
    let listed = lines.iter().find(|v| v["id"] == 2).unwrap()["result"].clone();
    assert_eq!(listed, json!({ "tools": tools::definitions() }));
    insta::assert_json_snapshot!("tools_list", listed);
}

#[test]
fn every_schema_is_a_closed_object_whose_required_keys_are_properties() {
    for d in tools::definitions() {
        let name = d["name"].as_str().unwrap();
        let schema = &d["inputSchema"];
        assert_eq!(schema["type"], "object", "{name}");
        assert_eq!(schema["additionalProperties"], false, "{name}");
        for r in schema["required"].as_array().unwrap() {
            assert!(schema["properties"].get(r.as_str().unwrap()).is_some(), "{name}: required {r} isn't a property");
        }
        assert!(!d["description"].as_str().unwrap().is_empty(), "{name}");
        assert!(d["annotations"]["title"].is_string(), "{name}");
    }
}

// ---- happy paths: the exact broker calls and the exact answer ----

#[test]
fn list_templates_asks_the_broker_once_and_lists_them() {
    let t = T::new();
    assert_eq!(t.ok("list_templates", json!({})),
        "Templates:\n- win11-agent — Windows 11 with the GpuVM agent\ncreate_disposable takes cpu and memoryGB (4 GB by default) for the size.");
    assert_eq!(t.sent(), [s("templates.list", json!({ "connection": "c1" }))]);
}

#[test]
fn list_templates_says_when_there_are_none() {
    let t = T::new();
    t.hook(|op, _, _| (op == "templates.list").then(|| Ok(Reply::of(json!({ "templates": [] })))));
    assert_eq!(t.ok("list_templates", json!({})),
        "Templates:\n(none: the person has to make a template with the GpuVM agent first)\ncreate_disposable takes cpu and memoryGB (4 GB by default) for the size.");
}

#[test]
fn create_disposable_sends_its_choices_and_waits_for_the_agent() {
    let t = T::new();
    let r = t.ok("create_disposable", json!({ "template": "win11-agent", "name": "t2", "cpu": 2, "memoryGB": 4, "gpu": true, "task": "Testing" }));
    assert_eq!(r, "Created disposable machine t2 from win11-agent; its agent is ready (screen 1920x1080). Next: screenshot.");
    assert_eq!(t.sent(), [
        l("machine.create", json!({ "connection": "c1", "template": "win11-agent", "name": "t2", "cpu": 2, "memoryGB": 4, "gpu": true, "task": "Testing" })),
        list(),
    ]);
    t.ok("create_disposable", json!({ "template": "win11-agent" }));
    assert_eq!(t.sent()[0], l("machine.create", json!({ "connection": "c1", "template": "win11-agent", "name": null, "cpu": null, "memoryGB": null, "gpu": false, "task": null })));
}

#[test]
fn create_disposable_errors() {
    let t = T::new();
    assert_eq!(t.err("create_disposable", json!({ "template": "nope" })), "There is no template named nope.");
    assert_eq!(t.err("create_disposable", json!({ "template": "win11-agent", "name": "work-pc" })), "A machine named work-pc already exists.");
    assert_eq!(t.err("create_disposable", json!({ "template": "win11-agent", "name": "a".repeat(41) })), "`name` may only have letters, digits and '-' (up to 40).");
    assert_eq!(t.err("create_disposable", json!({ "template": "win11-agent", "name": "a_b" })), "`name` may only have letters, digits and '-' (up to 40).");
    t.sent();
    t.hook(|op, _, _| (op == "machine.create").then(|| Ok(Reply::of(json!({})))));
    assert_eq!(t.err("create_disposable", json!({ "template": "win11-agent" })), "GpuVM didn't say which machine it created.");
}

#[test]
fn list_machines_flags_each_machine() {
    let t = T::held();
    assert_eq!(t.ok("list_machines", json!({})), "- work-pc: ready 1920x1080\n- t1: ready, disposable, taken by you 1920x1080");
    assert_eq!(t.sent(), [list()]);
    t.machine("work-pc", |m| { m.taken_by = Some("c9".into()); m.secure_desktop = true; });
    t.machine("t1", |m| { m.paused = true; m.paused_by = "control".into(); });
    assert_eq!(t.ok("list_machines", json!({})),
        "- work-pc: ready, taken by another agent (fake client), secure screen 1920x1080\n- t1: ready, disposable, paused: the person took control, taken by you 1920x1080");
    t.machine("t1", |m| m.paused_by = "human".into());
    assert!(t.ok("list_machines", json!({})).ends_with("- t1: ready, disposable, paused: waiting for the person (request_human), taken by you 1920x1080"));
    t.hook(|op, _, _| (op == "machines.list").then(|| Ok(Reply::of(json!([])))));
    assert_eq!(t.ok("list_machines", json!({})), "No machines. Create one with create_disposable.");
}

#[test]
fn take_machine_takes_waits_and_starts_an_off_machine() {
    let t = T::new();
    assert_eq!(t.ok("take_machine", json!({ "machine": "work-pc", "task": "Check the build" })),
        "You have work-pc; its agent is ready (screen 1920x1080). Next: screenshot.");
    assert_eq!(t.sent(), [list(), s("machine.take", json!({ "connection": "c1", "name": "work-pc", "task": "Check the build" })), list(), list()]);
    t.ok("release_machine", json!({ "machine": "work-pc" }));
    t.machine("work-pc", |m| m.off = true);
    t.sent();
    t.ok("take_machine", json!({ "machine": "work-pc" }));
    assert_eq!(t.sent(), [list(), s("machine.take", json!({ "connection": "c1", "name": "work-pc", "task": null })),
        on("work-pc", "machine.start", json!({})), list(), list()]);
}

#[test]
fn take_machine_asks_the_person_when_the_service_wants_approval() {
    let t = T::new();
    let asked = Arc::new(AtomicUsize::new(0));
    let a = asked.clone();
    t.hook(move |op, args, _| (op == "machine.take" && args.get("approval").is_none()).then(|| {
        a.fetch_add(1, Ordering::Relaxed);
        Err(BrokerError::new("needs_approval", "Using this machine needs the person's approval."))
    }));
    assert!(t.ok("take_machine", json!({ "machine": "work-pc", "task": "Fix it" })).starts_with("You have work-pc;"));
    let sent = t.sent();
    let id = request_id(&sent);
    assert_eq!(sent, [
        list(),
        s("machine.take", json!({ "connection": "c1", "name": "work-pc", "task": "Fix it" })),
        on("work-pc", "approval.request", json!({ "kind": "take", "title": "Use work-pc", "reason": "Fix it", "timeoutSec": 300 })),
        on("work-pc", "approval.get", json!({ "requestId": id })),
        s("machine.take", json!({ "connection": "c1", "name": "work-pc", "task": "Fix it", "approval": id })),
        list(), list(),
    ]);
    t.ok("release_machine", json!({ "machine": "work-pc" }));
    t.rec.fake.with(|s| s.approval_answer = "denied".into());
    assert_eq!(t.err("take_machine", json!({ "machine": "work-pc" })), "The person said no in GpuVM to: Use work-pc. Don't try again; ask them what to do instead.");
    assert_eq!(asked.load(Ordering::Relaxed), 2);
}

#[test]
fn take_machine_errors() {
    let t = T::new();
    t.machine("work-pc", |m| m.taken_by = Some("c9".into()));
    assert_eq!(t.err("take_machine", json!({ "machine": "work-pc" })), "work-pc is being used by another agent connection.");
    t.hook(|op, _, fake| (op == "machines.list").then(|| {
        let mut r = fake.call(op, json!({})).unwrap();
        r.data.as_array_mut().unwrap().push(json!({ "name": "plain", "state": "no-agent" }));
        Ok(r)
    }));
    assert_eq!(t.err("take_machine", json!({ "machine": "plain" })), "plain has no GpuVM agent installed; only machines with the agent can be used (create one from a template).");
    assert_eq!(t.err("take_machine", json!({ "machine": "ghost" })), "There is no machine named ghost.");
}

#[test]
fn take_machine_says_when_the_agent_is_not_ready_in_time() {
    let t = T::new();
    t.machine("work-pc", |m| m.stale_snapshot = true);
    t.hook(|op, _, fake| (op == "machines.list").then(|| {
        let mut r = fake.call(op, json!({})).unwrap();
        r.data[0]["events"] = json!({});
        Ok(r)
    }));
    assert_eq!(t.ok("take_machine", json!({ "machine": "work-pc", "waitSeconds": 0 })),
        "You have work-pc; not ready yet (state: ready); call take_machine again to keep waiting.");
}

#[test]
fn release_machine_releases_and_forgets_its_screenshots() {
    let t = T::held();
    assert_eq!(t.ok("release_machine", json!({ "machine": "t1" })), "Released t1.");
    assert_eq!(t.sent(), [on("t1", "machine.release", json!({})), list()]);
    assert!(!t.ok("list_machines", json!({})).contains("taken by you"));
    t.ok("take_machine", json!({ "machine": "t1" }));
    assert_eq!(t.err("click", json!({ "machine": "t1", "x": 1, "y": 1 })), "Take a screenshot of t1 first; coordinates are in its pixels.");
}

#[test]
fn screenshot_captures_at_the_default_size() {
    let t = T::held();
    let r = t.call("screenshot", json!({ "machine": "t1" }));
    assert_eq!(r["content"][0]["type"], "image");
    assert_eq!(r["content"][0]["mimeType"], "image/png");
    let png = base64::engine::general_purpose::STANDARD.decode(r["content"][0]["data"].as_str().unwrap()).unwrap();
    assert_eq!(&png[1..4], b"PNG");
    assert_eq!(r["content"][1], json!({ "type": "text", "text": "Screenshot 2 of t1: 1280x720 (desktop 1920x1080, scale 0.667). Actions use these pixels." }));
    assert_eq!(r["content"].as_array().unwrap().len(), 2);
    assert_eq!(t.sent(), [invoke("t1", "screen.capture", json!({ "maxW": 1280, "maxH": 720, "format": "webp" }), "screenshot", json!({})), list()]);
}

#[test]
fn screenshot_options_reach_the_guest() {
    let t = T::held();
    assert_eq!(t.ok("screenshot", json!({ "machine": "t1", "maxWidth": 640, "format": "png" })),
        "Screenshot 2 of t1: 640x360 (desktop 1920x1080, scale 0.333). Actions use these pixels.");
    assert_eq!(t.sent()[0], invoke("t1", "screen.capture", json!({ "maxW": 640, "maxH": 360, "format": "png" }), r#"screenshot {"format":"png","maxWidth":640}"#, json!({})));
    let z = t.call("screenshot", json!({ "machine": "t1", "zoom": [0, 0, 160, 90] }));
    assert_eq!(z["content"][0]["type"], "image");
    assert_eq!(text(&z), "Screenshot 3 of t1: zoom of desktop [0, 0, 480, 270] at 480x270 (scale 1.000). For looking only; act with the full screenshot's pixels.");
    assert_eq!(t.sent()[0], invoke("t1", "screen.capture", json!({ "maxW": 480, "maxH": 270, "format": "webp", "region": [0, 0, 480, 270] }),
        r#"screenshot {"zoom":[0,0,160,90]}"#, json!({})));
}

#[test]
fn screenshot_mime_type_follows_what_the_guest_sent() {
    let t = T::held();
    t.hook(|op, args, fake| (op == "agent.invoke" && args["method"] == "screen.capture").then(|| {
        let mut r = fake.call(op, args.clone())?;
        r.data["format"] = json!("webp");
        Ok(r)
    }));
    let r = t.call("screenshot", json!({ "machine": "t1" }));
    assert_eq!(r["content"][0]["mimeType"], "image/webp");
    assert!(r["content"][0]["data"].as_str().unwrap().len() > 1000);
}

#[test]
fn screenshot_errors() {
    let t = T::held();
    t.hook(|op, args, _| (op == "agent.invoke" && args["method"] == "screen.capture" && args["params"]["maxW"] == 64)
        .then(|| Ok(Reply { data: json!({ "w": 9000, "h": 10 }), blob: Some(vec![1]), meta: Value::Null })));
    assert_eq!(t.err("screenshot", json!({ "machine": "t1", "maxWidth": 64 })), "The machine sent a picture of an unexpected size (9000x10).");
    assert_eq!(t.err("screenshot", json!({ "machine": "t1", "format": "gif" })), "`format` must be webp or png.");
    assert_eq!(t.err("screenshot", json!({ "machine": "t1", "zoom": [0, 0, 10, 10], "screenshot": 99 })),
        "Screenshot 99 isn't known for t1 (too old, or of another machine); take a new one.");
    let fresh = T::new();
    fresh.ok("take_machine", json!({ "machine": "work-pc" }));
    assert_eq!(fresh.err("screenshot", json!({ "machine": "work-pc", "zoom": [0, 0, 10, 10] })), "Take a full screenshot first; zoom uses its pixels.");
    t.machine("t1", |m| m.secure_desktop = true);
    assert_eq!(t.err("screenshot", json!({ "machine": "t1" })),
        "t1 is showing a secure screen (a UAC prompt or the lock screen) that only the person can use; ask them with request_human.");
}

#[test]
fn delay_comes_before_the_capture_and_ends_on_cancel() {
    let t = T::held();
    let r = t.run("screenshot", json!({ "machine": "t1", "delayMs": 2000 }), &|| true, &|_| None);
    assert_eq!(text(&r), "Cancelled while waiting (delayMs).");
    assert!(!t.ops().contains(&"agent.invoke".to_string()), "nothing was captured before the delay");
}

#[test]
fn click_converts_screenshot_pixels_and_sends_one_action() {
    let t = T::held();
    assert_eq!(t.ok("click", json!({ "machine": "t1", "x": 640, "y": 360 })), "Done. (coordinates from screenshot 1)");
    assert_eq!(t.sent(), [list(),
        invoke("t1", "input.act", json!({ "actions": [{ "type": "click", "x": 960, "y": 540, "button": "left", "count": 1 }], "stopOnError": true }),
            r#"click {"x":640,"y":360}"#, json!({ "timeoutSec": 30 })),
        list()]);
    t.ok("click", json!({ "machine": "t1", "x": 0, "y": 0, "button": "right", "count": 2, "modifiers": "ctrl+shift", "intent": "Opening the menu" }));
    assert_eq!(t.sent()[1], invoke("t1", "input.act",
        json!({ "actions": [{ "type": "click", "x": 0, "y": 0, "button": "right", "count": 2, "mods": "ctrl+shift" }], "stopOnError": true }),
        r#"click {"button":"right","count":2,"modifiers":"ctrl+shift","x":0,"y":0}"#, json!({ "timeoutSec": 30, "intent": "Opening the menu" })));
}

#[test]
fn click_with_screenshot_after_returns_a_fresh_picture() {
    let t = T::held();
    let r = t.call("click", json!({ "machine": "t1", "x": 10, "y": 10, "screenshotAfter": true }));
    let c = r["content"].as_array().unwrap();
    assert_eq!(c[0], json!({ "type": "text", "text": "Done. (coordinates from screenshot 1)" }));
    assert_eq!(c[1]["type"], "image");
    assert_eq!(c[2]["text"], "Screenshot 2 of t1: 1280x720 (desktop 1920x1080, scale 0.667). Actions use these pixels.");
    assert_eq!(t.ops(), ["machines.list", "agent.invoke", "agent.invoke", "machines.list"]);
}

#[test]
fn type_and_key_send_text_and_keys_without_a_screenshot() {
    let t = T::held();
    assert_eq!(t.ok("type", json!({ "machine": "t1", "text": "héllo" })), "Done.");
    assert_eq!(t.sent(), [invoke("t1", "input.act", json!({ "actions": [{ "type": "type", "text": "héllo" }], "stopOnError": true }),
        r#"type {"text":"(5 characters)"}"#, json!({ "timeoutSec": 30 })), list()]);
    assert_eq!(t.ok("key", json!({ "machine": "t1", "keys": "Ctrl+A" })), "Done.");
    assert_eq!(t.sent()[0], invoke("t1", "input.act", json!({ "actions": [{ "type": "key", "keys": "ctrl+a", "repeat": 1 }], "stopOnError": true }),
        r#"key {"keys":"Ctrl+A"}"#, json!({ "timeoutSec": 30 })));
    t.ok("key", json!({ "machine": "t1", "keys": "backspace", "repeat": 3 }));
    assert_eq!(t.actions("t1").last().unwrap(), &json!({ "type": "key", "keys": "backspace", "repeat": 3 }));
    assert_eq!(t.err("type", json!({ "machine": "t1", "text": "x".repeat(5001) })), "Type at most 5000 characters at a time (use write_file for long text).");
    t.ok("type", json!({ "machine": "t1", "text": "x".repeat(5000) }));
}

#[test]
fn scroll_and_drag_send_desktop_pixels() {
    let t = T::held();
    assert_eq!(t.ok("scroll", json!({ "machine": "t1", "x": 10, "y": 10, "dy": 3 })), "Done. (coordinates from screenshot 1)");
    assert_eq!(t.sent()[1], invoke("t1", "input.act", json!({ "actions": [{ "type": "scroll", "x": 15, "y": 15, "dx": 0, "dy": 3 }], "stopOnError": true }),
        r#"scroll {"dy":3,"x":10,"y":10}"#, json!({ "timeoutSec": 30 })));
    assert_eq!(t.err("scroll", json!({ "machine": "t1", "x": 10, "y": 10, "dx": 0, "dy": 0 })), "Give `dx` or `dy` (wheel notches) to scroll.");
    assert_eq!(t.ok("drag", json!({ "machine": "t1", "x": 10, "y": 10, "toX": 20, "toY": 20 })), "Done. (coordinates from screenshot 1)");
    assert_eq!(t.actions("t1").last().unwrap(), &json!({ "type": "drag", "x": 15, "y": 15, "toX": 30, "toY": 30 }));
    t.ok("drag", json!({ "machine": "t1", "path": [[0, 0], [100, 0]], "durationMs": 500 }));
    assert_eq!(t.actions("t1").last().unwrap(), &json!({ "type": "drag", "strokes": [[0, 0, 150, 0]], "ms": 500 }));
}

#[test]
fn act_runs_every_action_in_order() {
    let t = T::held();
    let actions = json!([{ "type": "key", "keys": "ctrl+a" }, { "type": "wait", "ms": 200 }, { "type": "type", "text": "abc" },
        { "type": "key", "keys": "enter" }, { "type": "wait", "ms": 100 }]);
    assert_eq!(t.ok("act", json!({ "machine": "t1", "actions": actions })), "Done 5 of 5 actions.");
    let sent = t.sent();
    assert_eq!(sent[0], invoke("t1", "input.act", json!({ "actions": [
            { "type": "key", "keys": "ctrl+a", "repeat": 1 }, { "type": "wait", "ms": 200 }, { "type": "type", "text": "abc" },
            { "type": "key", "keys": "enter", "repeat": 1 }, { "type": "wait", "ms": 100 }], "stopOnError": true }),
        // The note shown to the person is cut at 160 characters.
        concat!(r#"act {"actions":[{"keys":"ctrl+a","type":"key"},{"ms":200,"type":"wait"},{"text":"(3 characters)","type":"type"},{"keys":"#,
            "\n… [8 characters cut] …\n", r#""type":"key"},{"ms":100,"type":"wait"}]}"#),
        json!({ "timeoutSec": 30 })));
    assert_eq!(t.ok("act", json!({ "machine": "t1", "actions": [{ "type": "click", "x": 10, "y": 10 }, { "type": "scroll", "x": 10, "y": 10, "dy": 30 }] })),
        "Done 2 of 2 actions. (coordinates from screenshot 1)");
    let last: Vec<Value> = t.actions("t1").into_iter().rev().take(2).collect();
    assert_eq!(last, [json!({ "type": "scroll", "x": 15, "y": 15, "dx": 0, "dy": 30 }), json!({ "type": "click", "x": 15, "y": 15, "button": "left", "count": 1 })]);
    t.hook(|op, args, _| (op == "agent.invoke" && args["method"] == "input.act").then(|| Ok(Reply::of(json!({ "done": 1 })))));
    assert_eq!(t.ok("act", json!({ "machine": "t1", "actions": [{ "type": "key", "keys": "a" }, { "type": "key", "keys": "b" }] })), "Done 1 of 2 actions.");
}

#[test]
fn input_errors_from_the_guest() {
    let t = T::held();
    t.machine("t1", |m| m.elevated_foreground = true);
    assert_eq!(t.err("key", json!({ "machine": "t1", "keys": "enter" })), "An administrator window is in front; ask the person with request_human.");
    t.machine("t1", |m| m.elevated_foreground = false);
    t.hook(|op, args, _| (op == "agent.invoke" && args["method"] == "input.act").then(|| Err(BrokerError::new("secure_desktop", "Secure desktop."))));
    assert_eq!(t.err("key", json!({ "machine": "t1", "keys": "a" })),
        "t1 is showing a secure screen (a UAC prompt or the lock screen) that only the person can use; ask them with request_human.");
}

#[test]
fn ui_tree_lists_controls_in_screenshot_pixels() {
    let t = T::held();
    assert_eq!(t.ok("ui_tree", json!({ "machine": "t1" })), [
        "Controls of the window in front (4 nodes; boxes [x, y, w, h] in the pixels of screenshot 1, 1280x720):",
        "1 window \"Untitled - Notepad\" [200, 100, 800, 467] centre (600, 333)",
        "2 edit \"Text editor\" [206, 153, 787, 400] centre (600, 353) (value)",
        "3 button \"Close\" [960, 100, 40, 27] centre (980, 113) (invoke)",
        "4 button \"Off screen\" (not visible) (invoke)",
    ].join("\n"));
    assert_eq!(t.sent(), [invoke("t1", "ui.tree", json!({ "scope": "foreground", "maxNodes": 150, "visibleOnly": true, "interactiveOnly": true }), "ui_tree", json!({})), list()]);
    t.ok("ui_tree", json!({ "machine": "t1", "maxNodes": 5, "interactiveOnly": false }));
    assert_eq!(t.sent()[0].args["params"], json!({ "scope": "foreground", "maxNodes": 5, "visibleOnly": true, "interactiveOnly": false }));
}

#[test]
fn ui_invoke_acts_on_a_control() {
    let t = T::held();
    assert_eq!(t.ok("ui_invoke", json!({ "machine": "t1", "id": 2, "action": "setValue", "value": "hola" })), "Done.");
    assert_eq!(t.sent(), [invoke("t1", "ui.invoke", json!({ "id": 2, "action": "setValue", "value": "hola" }),
        r#"ui_invoke {"action":"setValue","id":2,"value":"(4 characters)"}"#, json!({})), list()]);
    t.ok("ui_invoke", json!({ "machine": "t1", "id": " 3 ", "action": "invoke" }));
    assert_eq!(t.sent()[0].args["params"], json!({ "id": 3, "action": "invoke", "value": null }));
    assert_eq!(t.err("ui_invoke", json!({ "machine": "t1", "id": 99, "action": "invoke" })), "No such element.");
    assert_eq!(t.err("ui_invoke", json!({ "machine": "t1", "id": "x", "action": "invoke" })), "`id` must be a control id from ui_tree.");
    assert_eq!(t.err("ui_invoke", json!({ "machine": "t1", "id": 1, "action": "press" })), "`action` must be invoke, toggle, select, expand or setValue.");
    assert_eq!(t.err("ui_invoke", json!({ "machine": "t1", "id": 1, "action": "setValue" })), "setValue needs `value`.");
}

#[test]
fn run_sends_the_command_line_and_reports_output_and_exit_code() {
    let t = T::held();
    assert_eq!(t.ok("run", json!({ "machine": "t1", "command": "Get-Date" })),
        "Exit code 0\n--- stdout ---\npowershell.exe -NoProfile -NonInteractive -Command Get-Date\n");
    assert_eq!(t.sent(), [invoke("t1", "exec.run",
        json!({ "file": "powershell.exe", "args": ["-NoProfile", "-NonInteractive", "-Command", "Get-Date"], "cwd": null, "timeoutMs": 60000, "stdin": null }),
        r#"run {"command":"(8 characters)"}"#, json!({ "timeoutSec": 80 })), list()]);
    t.ok("run", json!({ "machine": "t1", "command": "dir", "shell": "cmd", "cwd": "C:\\Users\\agent", "timeoutSeconds": 5, "stdin": "y" }));
    assert_eq!(t.sent()[0].args["params"], json!({ "file": "cmd.exe", "args": ["/d", "/s", "/c", "dir"], "cwd": "C:\\Users\\agent", "timeoutMs": 5000, "stdin": "y" }));
    t.ok("run", json!({ "machine": "t1", "command": "git.exe", "shell": "none", "args": ["status", "-s"] }));
    assert_eq!(t.sent()[0].args["params"]["args"], json!(["status", "-s"]));
    t.hook(|op, args, _| (op == "agent.invoke" && args["method"] == "exec.run")
        .then(|| Ok(Reply::of(json!({ "exitCode": 3, "stdout": "tag-out\r\n", "stderr": "warn\r\n", "truncated": false })))));
    assert_eq!(t.ok("run", json!({ "machine": "t1", "command": "x" })), "Exit code 3\n--- stdout ---\ntag-out\n\n--- stderr ---\nwarn\n");
}

#[test]
fn run_errors() {
    let t = T::held();
    assert_eq!(t.err("run", json!({ "machine": "t1", "command": "x", "shell": "bash" })), "`shell` must be powershell, cmd or none.");
    assert_eq!(t.err("run", json!({ "machine": "t1", "command": "x", "args": [1] })), "`args` must be a list of strings.");
    assert_eq!(t.err("run", json!({ "machine": "t1", "command": "x", "args": ["a"] })), "`args` only goes with shell 'none'; put everything in `command` otherwise.");
    t.hook(|op, _, _| (op == "agent.invoke").then(|| Err(BrokerError::new("timeout", "t"))));
    assert_eq!(t.err("run", json!({ "machine": "t1", "command": "x" })), "It didn't finish in time; try again, or with a longer timeout.");
}

#[test]
fn run_in_the_background_answers_at_once_and_gives_its_result_once() {
    let t = T::held();
    let gate = Arc::new(Gate::default());
    let g = gate.clone();
    t.hook(move |op, args, _| {
        if op == "agent.invoke" && args["method"] == "exec.run" {
            g.wait();
            return Some(Ok(Reply::of(json!({ "exitCode": 0, "stdout": "bg-out\r\n", "stderr": "", "truncated": false }))));
        }
        None
    });
    assert_eq!(t.ok("run", json!({ "machine": "t1", "command": "Start-Job", "background": true })),
        "Started run-1 in the background on t1. Take screenshots or act meanwhile; run_result with runId run-1 gives its exit code and output.");
    assert!(t.ok("run_result", json!({ "machine": "t1", "runId": "run-1" })).starts_with("run-1 is still running ("));
    assert!(t.ok("screenshot", json!({ "machine": "t1" })).starts_with("Screenshot 2"), "a screenshot doesn't wait for the run");
    gate.open();
    assert_eq!(t.ok("run_result", json!({ "machine": "t1", "runId": "run-1", "waitSeconds": 30 })), "Exit code 0\n--- stdout ---\nbg-out\n");
    assert_eq!(t.err("run_result", json!({ "machine": "t1", "runId": "run-1" })), "There is no background run run-1 on t1 (each output is given once).");
    let bg = t.sent().into_iter().find(|c| c.op == "agent.invoke" && c.args["method"] == "exec.run").unwrap();
    assert_eq!(bg, s("agent.invoke", json!({ "connection": "c1", "name": "t1", "method": "exec.run", "timeoutSec": 80,
        "params": { "file": "powershell.exe", "args": ["-NoProfile", "-NonInteractive", "-Command", "Start-Job"], "cwd": null, "timeoutMs": 60000, "stdin": null },
        "note": r#"run {"background":true,"command":"(9 characters)"}"# })));
}

#[test]
fn write_then_read_keeps_the_text() {
    let t = T::held();
    assert_eq!(t.ok("write_file", json!({ "machine": "t1", "path": "Desktop\\a.txt", "content": "ñandú" })), "Wrote 7 bytes to Desktop\\a.txt.");
    assert_eq!(t.sent(), [invoke("t1", "files.write", json!({ "path": "Desktop\\a.txt", "blob": true }),
        r#"write_file {"content":"(5 characters)","path":"Desktop\\a.txt"}"#,
        json!({ "blob": base64::engine::general_purpose::STANDARD.encode("ñandú"), "timeoutSec": 60 })), list()]);
    assert_eq!(t.ok("read_file", json!({ "machine": "t1", "path": "Desktop/a.txt" })), "Desktop\\a.txt (7 bytes):\nñandú");
    assert_eq!(t.sent(), [invoke("t1", "files.read", json!({ "path": "Desktop\\a.txt", "offset": 0, "length": 4194304 }),
        r#"read_file {"path":"Desktop/a.txt"}"#, json!({})), list()]);
    assert_eq!(t.ok("read_file", json!({ "machine": "t1", "path": "C:\\Users\\agent\\Desktop\\a.txt" })), "C:\\Users\\agent\\Desktop\\a.txt (7 bytes):\nñandú");
}

#[test]
fn base64_writes_exact_bytes_and_images_read_back_as_images() {
    let t = T::held();
    let shot = t.call("screenshot", json!({ "machine": "t1", "format": "png" }));
    let png = base64::engine::general_purpose::STANDARD.decode(shot["content"][0]["data"].as_str().unwrap()).unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    assert_eq!(t.ok("write_file", json!({ "machine": "t1", "path": "Desktop\\shot.png", "content": b64, "encoding": "base64" })),
        format!("Wrote {} bytes to Desktop\\shot.png.", png.len()));
    assert_eq!(t.rec.fake.with(|s| s.machines.iter().find(|m| m.name == "t1").unwrap().files[r"C:\Users\agent\Desktop\shot.png"].clone()), png);
    let r = t.call("read_file", json!({ "machine": "t1", "path": "Desktop\\shot.png" }));
    assert_eq!(r["content"][0]["mimeType"], "image/png");
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(r["content"][0]["data"].as_str().unwrap()).unwrap(), png);
    assert_eq!(r["content"][1]["text"], format!("Desktop\\shot.png ({} bytes)", png.len()));
    assert_eq!(t.err("write_file", json!({ "machine": "t1", "path": "Desktop\\x", "content": "%%", "encoding": "base64" })), "`content` isn't valid base64.");
    assert_eq!(t.err("write_file", json!({ "machine": "t1", "path": "Desktop\\x", "content": "x", "encoding": "latin1" })), "`encoding` must be utf8 or base64.");
}

#[test]
fn read_file_marks_partial_and_binary_files() {
    let t = T::held();
    t.hook(|op, args, _| (op == "agent.invoke" && args["method"] == "files.read").then(|| {
        let blob = if args["params"]["path"] == "big.txt" { b"abc".to_vec() } else { vec![0, 1, 2, 0] };
        Ok(Reply { data: json!({ "size": if blob.len() == 3 { 10 } else { 4 } }), blob: Some(blob), meta: Value::Null })
    }));
    assert_eq!(t.ok("read_file", json!({ "machine": "t1", "path": "big.txt" })), "big.txt (10 bytes, first 3 shown):\nabc");
    assert_eq!(t.ok("read_file", json!({ "machine": "t1", "path": "bin.dat" })),
        "bin.dat is a binary file (4 bytes). Put it in Desktop\\Outbox and use offer_file to get it to this PC.");
}

#[test]
fn paths_outside_the_agents_home_never_reach_the_machine() {
    let t = T::held();
    let bad = "Use a path inside the agent's home folder, relative (like Desktop\\Outbox\\report.md) or full; no '..'.";
    for p in ["C:\\Windows\\win.ini", "..\\x", "Desktop\\..\\..\\x", ".\\x", "\\\\server\\share\\x", "\\x", "D:\\x", "C:\\Users\\agent\\x:ads", "C:\\Users\\agentx\\a"] {
        assert_eq!(t.err("read_file", json!({ "machine": "t1", "path": p })), bad, "{p}");
        assert_eq!(t.err("write_file", json!({ "machine": "t1", "path": p, "content": "x" })), bad, "{p}");
    }
    assert!(!t.ops().contains(&"agent.invoke".to_string()));
}

#[test]
fn send_file_asks_first_then_copies_and_checks_it_arrived() {
    let t = T::held();
    let host = host_file("send", &[7u8; 1000]);
    let hp = host.to_string_lossy().to_string();
    let name = host.file_name().unwrap().to_string_lossy().to_string();
    let r = t.ok("send_file", json!({ "machine": "t1", "hostPath": hp, "reason": "Install it" }));
    assert_eq!(r, format!("Copied to C:\\Users\\agent\\Desktop\\Received\\{name} in t1 (1000 bytes, checked)."));
    let sent = t.sent();
    let id = request_id(&sent);
    assert_eq!(sent, [
        list(),
        on("t1", "approval.request", json!({ "kind": "send", "reason": "Install it", "timeoutSec": 600, "path": hp })),
        on("t1", "approval.get", json!({ "requestId": id })),
        l("file.send", json!({ "connection": "c1", "name": "t1", "hostPath": hp, "approval": id })),
        s("agent.invoke", json!({ "connection": "c1", "name": "t1", "method": "files.read",
            "params": { "path": format!("C:\\Users\\agent\\Desktop\\Received\\{name}"), "offset": 0, "length": 1 },
            "note": format!("check C:\\Users\\agent\\Desktop\\Received\\{name} arrived") })),
        list(),
    ]);
    let _ = std::fs::remove_file(&host);
}

#[test]
fn a_refused_send_file_copies_nothing() {
    let t = T::held();
    t.rec.fake.with(|s| s.approval_answer = "denied".into());
    let host = host_file("refused", b"12345");
    let name = host.file_name().unwrap().to_string_lossy().to_string();
    assert_eq!(t.err("send_file", json!({ "machine": "t1", "hostPath": host.to_string_lossy() })),
        format!("The person said no in GpuVM to: Copy {name} (5 bytes) from this PC into t1. Don't try again; ask them what to do instead."));
    assert_eq!(t.ops(), ["machines.list", "approval.request", "approval.get", "machines.list"]);
    assert!(t.rec.fake.with(|s| s.machines.iter().find(|m| m.name == "t1").unwrap().files.is_empty()));
    let _ = std::fs::remove_file(&host);
}

#[test]
fn send_file_of_a_folder_counts_its_files() {
    let t = T::held();
    let dir = std::env::temp_dir().join(format!("gpuvm-contract-dir-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("a.txt"), b"12345").unwrap();
    std::fs::write(dir.join("sub").join("c.txt"), b"678").unwrap();
    let dn = dir.file_name().unwrap().to_string_lossy().to_string();
    t.rec.fake.with(|s| s.approval_answer = "denied".into());
    assert_eq!(t.err("send_file", json!({ "machine": "t1", "hostPath": dir.to_string_lossy() })),
        format!("The person said no in GpuVM to: Copy {dn} (2 files, 8 bytes) from this PC into t1. Don't try again; ask them what to do instead."));
    t.rec.fake.with(|s| s.approval_answer = "allowed".into());
    t.sent();
    assert_eq!(t.ok("send_file", json!({ "machine": "t1", "hostPath": dir.to_string_lossy() })), format!("Copied to C:\\Users\\agent\\Desktop\\Received\\{dn} in t1."));
    assert_eq!(t.ops(), ["machines.list", "approval.request", "approval.get", "file.send", "machines.list"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn send_file_errors() {
    let t = T::held();
    assert_eq!(t.err("send_file", json!({ "machine": "t1", "hostPath": "relative.txt" })), "`hostPath` must be a full path on this PC.");
    let missing = std::env::temp_dir().join("gpuvm-contract-missing.bin");
    assert_eq!(t.err("send_file", json!({ "machine": "t1", "hostPath": missing.to_string_lossy() })), format!("{} can't be read from this PC.", missing.display()));
    let host = host_file("short", b"123");
    t.hook(|op, args, fake| (op == "agent.invoke" && args["params"]["length"] == 1).then(|| {
        let mut r = fake.call(op, args.clone())?;
        r.data["size"] = json!(2);
        Ok(r)
    }));
    let name = host.file_name().unwrap().to_string_lossy().to_string();
    assert_eq!(t.err("send_file", json!({ "machine": "t1", "hostPath": host.to_string_lossy() })),
        format!("C:\\Users\\agent\\Desktop\\Received\\{name} reached t1 incomplete (2 of 3 bytes). Don't run it; tell the person."));
    let _ = std::fs::remove_file(&host);
}

#[test]
fn offer_file_offers_from_the_outbox_and_can_wait_for_the_answer() {
    let t = T::held();
    t.ok("write_file", json!({ "machine": "t1", "path": "Desktop\\Outbox\\r.md", "content": "report" }));
    t.sent();
    let r = t.ok("offer_file", json!({ "machine": "t1", "path": "Desktop\\Outbox\\r.md", "note": "The report" }));
    let id = t.rec.fake.with(|s| s.offers.keys().next().unwrap().clone());
    assert_eq!(r, format!("Offered Desktop\\Outbox\\r.md to the person (offer {id}). They approve it in GpuVM; check with offer_status."));
    assert_eq!(t.sent(), [list(), on("t1", "offer.create", json!({ "path": "Desktop\\Outbox\\r.md", "note": "The report" })), list()]);
    assert_eq!(t.ok("offer_status", json!({ "machine": "t1", "offerId": id })), format!("Offer {id} is still waiting for the person."));
    assert_eq!(t.sent(), [on("t1", "offer.get", json!({ "offerId": id })), list()]);
    let polls = Arc::new(AtomicUsize::new(0));
    let p = polls.clone();
    t.hook(move |op, args, fake| {
        if op == "offer.get" && p.fetch_add(1, Ordering::Relaxed) == 2 {
            let id = args["offerId"].as_str().unwrap().to_string();
            fake.with(|s| s.offers.get_mut(&id).unwrap().1 = "accepted".into());
        }
        None
    });
    let r = t.ok("offer_file", json!({ "machine": "t1", "path": "C:\\Users\\agent\\Desktop\\Outbox\\r.md", "note": "Again", "waitSeconds": 60 }));
    let second = t.rec.fake.with(|s| s.offers.iter().find(|(_, (_, st))| st == "accepted").map(|(k, _)| k.clone())).unwrap();
    assert_ne!(second, id);
    assert_eq!(r, format!("The person accepted offer {second} (r.md); it is saved in the person's Downloads\\GpuVM folder."));
    assert_eq!(t.ok("offer_status", json!({ "machine": "t1", "offerId": second })), r);
}

#[test]
fn offer_answers_for_every_state() {
    let t = T::held();
    for (state, extra, says) in [
        ("refused", json!({}), "The person refused offer o9."),
        ("copying", json!({}), "Offer o9 was accepted and is being copied."),
        ("expired", json!({}), "Offer o9 expired without an answer."),
        ("failed", json!({ "error": "Disk full" }), "Offer o9 failed: Disk full"),
        ("odd", json!({}), "Offer o9: odd"),
    ] {
        let mut d = extra.clone();
        d["state"] = json!(state);
        let answer = d.clone();
        let hook: Hook = Arc::new(move |op, _, _| (op == "offer.get").then(|| Ok(Reply::of(answer.clone()))));
        *t.rec.hooks.lock().unwrap() = vec![hook];
        assert_eq!(t.ok("offer_status", json!({ "machine": "t1", "offerId": "o9" })), says, "{state}");
    }
    t.rec.hooks.lock().unwrap().clear();
    assert_eq!(t.err("offer_status", json!({ "machine": "t1", "offerId": "o404" })), "There is no such offer.");
}

#[test]
fn offer_file_errors() {
    let t = T::held();
    let outbox = "Only files directly inside Desktop\\Outbox (in the agent's home) can be offered; write or copy the file there first.";
    for p in ["Desktop\\x.txt", "Desktop\\Outbox\\", "Desktop\\Outbox\\sub\\x.txt", "C:\\Users\\agent\\Documents\\x.txt"] {
        assert_eq!(t.err("offer_file", json!({ "machine": "t1", "path": p, "note": "n" })), outbox, "{p}");
    }
    assert!(!t.ops().contains(&"offer.create".to_string()));
}

#[test]
fn restore_points_on_a_normal_machine() {
    let t = T::both();
    assert_eq!(t.ok("restore_point_create", json!({ "machine": "work-pc", "label": "clean" })),
        "Restore point clean saved (the machine restarted for it); its agent is ready (screen 1920x1080). Next: screenshot.");
    assert_eq!(t.sent(), [list(), long_on("work-pc", "restore.create", json!({ "label": "clean" })), list(), list()]);
    assert_eq!(t.ok("restore_point_revert", json!({ "machine": "work-pc", "point": "clean", "reason": "Undo the install" })),
        "work-pc is back at clean (how it was before is kept as a new restore point); its agent is ready (screen 1920x1080). Next: screenshot.");
    let sent = t.sent();
    let id = request_id(&sent);
    assert_eq!(sent, [
        list(),
        on("work-pc", "approval.request", json!({ "kind": "revert", "title": "Go back to restore point clean", "reason": "Undo the install", "timeoutSec": 300 })),
        on("work-pc", "approval.get", json!({ "requestId": id })),
        long_on("work-pc", "restore.revert", json!({ "point": "clean", "approval": id })),
        list(), list(),
    ]);
    t.rec.fake.with(|s| s.approval_answer = "denied".into());
    assert_eq!(t.err("restore_point_revert", json!({ "machine": "work-pc", "point": "clean" })),
        "The person said no in GpuVM to: Go back to restore point clean. Don't try again; ask them what to do instead.");
    assert!(!t.ops().contains(&"restore.revert".to_string()));
}

#[test]
fn restore_points_are_refused_on_a_disposable_machine() {
    let t = T::held();
    let refused = "t1 is disposable: turning it off (which restore points need) deletes it. Use a normal machine the person gave you for restore points.";
    assert_eq!(t.err("restore_point_create", json!({ "machine": "t1" })), refused);
    assert_eq!(t.err("restore_point_revert", json!({ "machine": "t1", "point": "p", "reason": "r" })), refused);
    assert_eq!(t.ops(), ["machines.list", "machines.list", "machines.list", "machines.list"]);
    assert_eq!(t.err("restore_point_create", json!({ "machine": "t1", "label": "x".repeat(61) })), "`label` is 60 characters at most.");
}

#[test]
fn destroy_deletes_a_disposable_unless_an_offer_waits() {
    let t = T::held();
    t.ok("write_file", json!({ "machine": "t1", "path": "Desktop\\Outbox\\r.md", "content": "x" }));
    t.ok("offer_file", json!({ "machine": "t1", "path": "Desktop\\Outbox\\r.md", "note": "n" }));
    let id = t.rec.fake.with(|s| s.offers.keys().next().unwrap().clone());
    t.sent();
    assert_eq!(t.err("destroy", json!({ "machine": "t1" })),
        format!("Offer {id} is still waiting for the person; destroying t1 would lose that file. Wait with offer_status (waitSeconds), or call destroy again with force: true."));
    assert_eq!(t.sent(), [list(), on("t1", "offers.list", json!({}))]);
    assert_eq!(t.ok("destroy", json!({ "machine": "t1", "force": true })), "t1 is being shut down and deleted.");
    assert_eq!(t.sent(), [list(), long_on("t1", "machine.destroy", json!({}))]);
    assert_eq!(t.err("screenshot", json!({ "machine": "t1" })), "There is no machine named t1.");
    t.ok("take_machine", json!({ "machine": "work-pc" }));
    assert_eq!(t.err("destroy", json!({ "machine": "work-pc" })), "work-pc isn't disposable; only the person can delete it. Use release_machine when you're done.");
}

fn viewer_dir() -> std::sync::MutexGuard<'static, ()> {
    let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("gpuvm-contract-viewer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // The viewer's state file lives under LOCALAPPDATA: this process reads and writes a temporary one, never the person's.
    std::env::set_var("LOCALAPPDATA", &dir);
    assert!(crate::viewer::viewer_state_path().unwrap().starts_with(&dir));
    guard
}

#[test]
fn open_viewer_answers_once_the_person_sees_the_picture() {
    let _dir = viewer_dir();
    let t = T::held();
    t.hook(|op, args, _| {
        if op == "viewer.open" {
            crate::viewer::publish_state(args["name"].as_str().unwrap(), "picture");
        }
        None
    });
    assert_eq!(t.ok("open_viewer", json!({ "machine": "t1" })), "The person now sees t1 in GpuVM's viewer.");
    assert_eq!(t.sent(), [list(), on("t1", "viewer.open", json!({})), list()]);
    assert_eq!(t.ok("open_viewer", json!({ "machine": "t1" })), "GpuVM's viewer already shows t1 to the person.");
}

#[test]
fn a_picture_left_by_a_gpuvm_that_is_closed_is_not_one_the_person_sees() {
    let _dir = viewer_dir();
    let t = T::held();
    crate::viewer::publish_state("t1", "picture");
    // As tell::view does when it has to start GpuVM.
    t.hook(|op, args, _| (op == "viewer.open").then(|| {
        crate::viewer::forget_state(args["name"].as_str().unwrap());
        Ok(Reply::of(json!({ "open": true, "started": true })))
    }));
    assert_eq!(t.ok("open_viewer", json!({ "machine": "t1", "waitSeconds": 0 })), "Asked GpuVM to show t1; it hasn't reported the picture yet.");
}

#[test]
fn open_viewer_reports_failure_closing_and_slow_opens() {
    let _dir = viewer_dir();
    let t = T::held();
    let next = Arc::new(Mutex::new("failed"));
    let n = next.clone();
    t.hook(move |op, args, _| {
        if op == "viewer.open" {
            crate::viewer::publish_state(args["name"].as_str().unwrap(), *n.lock().unwrap());
        }
        None
    });
    assert_eq!(t.ok("open_viewer", json!({ "machine": "t1" })),
        "GpuVM couldn't open t1's viewer (the person sees why in GpuVM). Carry on without it, or ask the person.");
    *next.lock().unwrap() = "closed";
    assert_eq!(t.ok("open_viewer", json!({ "machine": "t1" })), "GpuVM's viewer for t1 closed before showing the picture.");
    *next.lock().unwrap() = "opening";
    assert_eq!(t.ok("open_viewer", json!({ "machine": "t1", "waitSeconds": 0 })),
        "GpuVM is still opening t1's viewer (it takes longer the first time); you can carry on, it will show the picture when ready.");
    std::fs::remove_file(crate::viewer::viewer_state_path().unwrap()).unwrap();
    let fresh = T::held();
    assert_eq!(fresh.ok("open_viewer", json!({ "machine": "t1", "waitSeconds": 0 })), "Asked GpuVM to show t1; it hasn't reported the picture yet.");
    assert_eq!(fresh.err("open_viewer", json!({ "machine": "work-pc" })), "Take work-pc first with take_machine.");
}

#[test]
fn wait_for_person_waits_until_the_machine_is_handed_back() {
    let t = T::held();
    assert_eq!(t.ok("wait_for_person", json!({ "machine": "t1" })), "t1 isn't paused: you have it.");
    assert_eq!(t.sent(), [list(), list()]);
    t.machine("t1", |m| { m.paused = true; m.paused_by = "control".into(); });
    let polls = Arc::new(AtomicUsize::new(0));
    let p = polls.clone();
    t.hook(move |op, _, fake| {
        if op == "machines.list" && p.fetch_add(1, Ordering::Relaxed) == 4 {
            fake.with(|s| s.machines.iter_mut().find(|m| m.name == "t1").unwrap().paused = false);
        }
        None
    });
    assert_eq!(t.ok("wait_for_person", json!({ "machine": "t1", "waitSeconds": 900 })),
        "The person handed t1 back. Take a fresh screenshot before acting: the screen may have changed.");
    assert_eq!(t.ops(), vec!["machines.list"; 5]);
    t.machine("t1", |m| m.paused = true);
    let r = t.run("wait_for_person", json!({ "machine": "t1", "waitSeconds": 5 }), &|| true, &|_| None);
    assert_eq!(text(&r), "The person still has t1 after 5 s. Wait again with wait_for_person, or carry on with another machine.");
}

#[test]
fn request_approval_waits_for_the_persons_answer() {
    let t = T::held();
    let r = t.ok("request_approval", json!({ "machine": "t1", "kind": "network", "title": "Open the network", "reason": "Download a tool" }));
    let sent = t.sent();
    let id = request_id(&sent);
    assert_eq!(r, format!("The person allowed it (request {id})."));
    assert_eq!(sent, [list(),
        on("t1", "approval.request", json!({ "kind": "network", "title": "Open the network", "reason": "Download a tool", "timeoutSec": 300 })),
        on("t1", "approval.get", json!({ "requestId": id })), list()]);
    t.rec.fake.with(|s| s.approval_answer = "denied".into());
    assert_eq!(t.err("request_approval", json!({ "machine": "t1", "kind": "admin", "title": "Install as admin", "reason": "r" })),
        "The person said no in GpuVM to: Install as admin. Don't try again; ask them what to do instead.");
    assert_eq!(t.err("request_approval", json!({ "machine": "t1", "kind": "delete", "title": "t", "reason": "r" })), "`kind` must be admin, network or other.");
    assert_eq!(t.err("request_approval", json!({ "machine": "work-pc", "kind": "admin", "title": "t", "reason": "r" })), "Take work-pc first with take_machine.");
}

#[test]
fn request_approval_times_out_and_withdraws() {
    let t = T::held();
    t.rec.fake.with(|s| s.approval_answer = "pending".into());
    let r = t.err("request_approval", json!({ "machine": "t1", "kind": "other", "title": "x", "reason": "y", "waitSeconds": 0 }));
    let sent = t.sent();
    let id = request_id(&sent);
    assert_eq!(r, format!("The person didn't answer in GpuVM in time, so the request ({id}) was withdrawn. Ask again later if you still need it, or tell the user."));
    assert_eq!(sent, [list(),
        on("t1", "approval.request", json!({ "kind": "other", "title": "x", "reason": "y", "timeoutSec": 60 })),
        on("t1", "approval.get", json!({ "requestId": id })),
        on("t1", "request.revoke", json!({ "requestId": id })),
        list()]);
    // Answered in the moment the withdrawal was refused: the answer counts.
    for (late, says) in [("allowed", None), ("denied", Some("The person said no in GpuVM to: x. Don't try again; ask them what to do instead.")),
        ("pending", Some("The person hasn't answered in GpuVM yet (request {id}); try again later.")),
        ("withdrawn", Some("The request ({id}) was withdrawn before the person answered it."))] {
        let t = T::held();
        t.rec.fake.with(|s| s.approval_answer = "pending".into());
        let late = late.to_string();
        let gets = Arc::new(AtomicUsize::new(0));
        let g = gets.clone();
        t.hook(move |op, args, _| match op {
            "request.revoke" => Some(Err(BrokerError::new("bad_request", "Already answered."))),
            "approval.get" if g.fetch_add(1, Ordering::Relaxed) == 1 => Some(Ok(Reply::of(json!({ "id": args["requestId"], "state": late })))),
            _ => None,
        });
        let r = t.call("request_approval", json!({ "machine": "t1", "kind": "other", "title": "x", "reason": "y", "waitSeconds": 0 }));
        let id = request_id(&t.sent());
        match says {
            None => assert_eq!(text(&r), format!("The person allowed it (request {id}).")),
            Some(m) => assert_eq!(text(&r), m.replace("{id}", &id)),
        }
    }
    let t = T::held();
    t.hook(|op, args, _| (op == "approval.get").then(|| Ok(Reply::of(json!({ "id": args["requestId"], "state": "expired" })))));
    assert_eq!(t.err("request_approval", json!({ "machine": "t1", "kind": "other", "title": "x", "reason": "y" })), "The request expired without an answer.");
    let t = T::held();
    t.hook(|op, args, _| (op == "approval.get").then(|| Ok(Reply::of(json!({ "id": args["requestId"], "state": "withdrawn" })))));
    let r = t.err("request_approval", json!({ "machine": "t1", "kind": "other", "title": "x", "reason": "y" }));
    assert_eq!(r, format!("The request ({}) was withdrawn before the person answered it.", request_id(&t.sent())), "the person stopped the session");
}

#[test]
fn request_human_pauses_and_cancel_request_takes_it_back() {
    let t = T::held();
    assert_eq!(t.ok("request_human", json!({ "machine": "t1", "message": "Accept the UAC prompt" })),
        "Asked the person. The agent on t1 is paused until they press \"Return to agent\"; calls will say so meanwhile.");
    assert_eq!(t.sent(), [on("t1", "human.request", json!({ "message": "Accept the UAC prompt" })), list()]);
    assert_eq!(t.ok("list_machines", json!({})), "- work-pc: ready 1920x1080\n- t1: ready, disposable, paused: waiting for the person (request_human), taken by you 1920x1080");
    assert_eq!(t.err("click", json!({ "machine": "t1", "x": 1, "y": 1 })),
        "t1 is waiting for the person to do what you asked with request_human; nothing can be done in it until they press \"Return to agent\". If you give up waiting, use cancel_request to get it back.");
    t.sent();
    let r = t.ok("cancel_request", json!({ "machine": "t1" }));
    assert!(r.starts_with("Withdrew your request; t1 is yours again. Take a fresh screenshot before acting: the person may have done part of it."), "{r}");
    assert_eq!(t.sent(), [on("t1", "request.revoke", json!({ "requestId": "h-t1" })), list()]);
    assert_eq!(t.ok("list_machines", json!({})), "- work-pc: ready 1920x1080\n- t1: ready, disposable, taken by you 1920x1080");
    assert_eq!(t.err("click", json!({ "machine": "t1", "x": 1, "y": 1 })), "Take a screenshot of t1 first; coordinates are in its pixels.");
    assert_eq!(t.err("cancel_request", json!({ "machine": "t1" })), "You have no request to the person pending on t1.");
}

#[test]
fn cancel_request_says_only_that_the_agent_has_it_again() {
    let t = T::held();
    t.ok("request_human", json!({ "machine": "t1", "message": "m" }));
    assert_eq!(t.ok("cancel_request", json!({ "machine": "t1" })),
        "Withdrew your request; t1 is yours again. Take a fresh screenshot before acting: the person may have done part of it.");
}

#[test]
fn request_human_can_wait_for_the_hand_back() {
    let t = T::held();
    let polls = Arc::new(AtomicUsize::new(0));
    let p = polls.clone();
    t.hook(move |op, _, fake| {
        if op == "machines.list" && p.fetch_add(1, Ordering::Relaxed) == 2 {
            fake.with(|s| s.machines.iter_mut().find(|m| m.name == "t1").unwrap().paused = false);
        }
        None
    });
    assert_eq!(t.ok("request_human", json!({ "machine": "t1", "message": "m", "waitSeconds": 1800 })),
        "The person handed t1 back. Take a fresh screenshot before acting: the screen may have changed.");
    let t = T::held();
    let r = t.run("request_human", json!({ "machine": "t1", "message": "m", "waitSeconds": 60 }), &|| true, &|_| None);
    assert_eq!(text(&r), "The person hasn't handed t1 back yet. Wait more with request_human, or give up with cancel_request (it gets the machine back so you can write your report or destroy it).");
    assert_eq!(t.ok("cancel_request", json!({ "machine": "t1" })).lines().next().unwrap(),
        "Withdrew your request; t1 is yours again. Take a fresh screenshot before acting: the person may have done part of it.");
}

#[test]
fn cancel_request_after_the_person_answered_or_took_over() {
    let t = T::held();
    t.ok("request_human", json!({ "machine": "t1", "message": "m" }));
    t.machine("t1", |m| { m.human_request = None; m.paused = false; });
    assert_eq!(t.err("cancel_request", json!({ "machine": "t1" })),
        "The person already answered your request and handed t1 back; take a fresh screenshot before acting.");
    t.ok("request_human", json!({ "machine": "t1", "message": "m" }));
    t.machine("t1", |m| { m.human_request = None; m.paused_by = "control".into(); });
    assert_eq!(t.err("cancel_request", json!({ "machine": "t1" })),
        "The person took control of t1 themselves, so the pause is theirs now; wait until they press \"Return to agent\".");
    t.machine("t1", |m| m.paused = false);
    t.ok("request_human", json!({ "machine": "t1", "message": "m" }));
    t.hook(|op, _, _| (op == "request.revoke").then(|| Err(BrokerError::new("bad_request", "Already answered."))));
    assert_eq!(t.err("cancel_request", json!({ "machine": "t1" })), "The person already answered your request on t1; check with list_machines or take a screenshot.");
    t.hook(|op, _, _| (op == "request.revoke").then(|| Ok(Reply::of(json!({ "resumed": false })))));
    t.rec.hooks.lock().unwrap().remove(0);
    t.ok("request_human", json!({ "machine": "t1", "message": "m" }));
    assert_eq!(t.ok("cancel_request", json!({ "machine": "t1" })), "Withdrew your request on t1; it is still paused for another reason.");
}

// ---- the person's control over the machine ----

#[test]
fn every_acting_tool_stops_while_the_person_has_control() {
    let took = "The person took control of {m}. Wait until they hand it back (\"Return to agent\" in GpuVM), then take a fresh screenshot before acting.";
    let calls = |m: &str| vec![
        ("screenshot", json!({ "machine": m })),
        ("click", json!({ "machine": m, "x": 1, "y": 1 })),
        ("type", json!({ "machine": m, "text": "a" })),
        ("key", json!({ "machine": m, "keys": "enter" })),
        ("scroll", json!({ "machine": m, "x": 1, "y": 1, "dy": 1 })),
        ("drag", json!({ "machine": m, "x": 1, "y": 1, "toX": 2, "toY": 2 })),
        ("act", json!({ "machine": m, "actions": [{ "type": "key", "keys": "a" }] })),
        ("ui_tree", json!({ "machine": m })),
        ("ui_invoke", json!({ "machine": m, "id": 1, "action": "invoke" })),
        ("run", json!({ "machine": m, "command": "x" })),
        ("read_file", json!({ "machine": m, "path": "a.txt" })),
        ("write_file", json!({ "machine": m, "path": "a.txt", "content": "x" })),
        ("offer_file", json!({ "machine": m, "path": "Desktop\\Outbox\\a.txt", "note": "n" })),
        ("destroy", json!({ "machine": m, "force": true })),
    ];
    let t = T::both();
    for (machine, normal) in [("t1", false), ("work-pc", true)] {
        t.machine(machine, |m| { m.paused = true; m.paused_by = "control".into(); });
        let mut all = calls(machine);
        if normal {
            all.retain(|(n, _)| *n != "destroy");
            all.push(("restore_point_create", json!({ "machine": machine })));
        }
        for (tool, args) in all {
            assert_eq!(t.err(tool, args), took.replace("{m}", machine), "{tool} on {machine}");
        }
    }
    let changed: Vec<String> = t.sent().into_iter().map(|c| c.op).filter(|op| op != "agent.invoke" && MUTATING.contains(&op.as_str())).collect();
    assert_eq!(changed, ["offer.create", "machine.destroy", "offer.create", "restore.create"], "each refused by the broker");
    assert!(t.ok("list_machines", json!({})).contains("- t1: ready, disposable, paused: the person took control, taken by you 1920x1080"));
}

#[test]
fn control_changes_are_noted_once_and_handing_back_lets_the_agent_go_on() {
    let t = T::held();
    t.ok("write_file", json!({ "machine": "t1", "path": "Desktop\\Outbox\\r.md", "content": "x" }));
    t.ok("offer_file", json!({ "machine": "t1", "path": "Desktop\\Outbox\\r.md", "note": "n" }));
    let id = t.rec.fake.with(|s| s.offers.keys().next().unwrap().clone());
    let waiting = format!("Offer {id} is still waiting for the person.");
    t.machine("t1", |m| { m.paused = true; m.paused_by = "control".into(); });
    assert_eq!(t.ok("offer_status", json!({ "machine": "t1", "offerId": id })),
        format!("{waiting}\nNote: the person took control of t1; wait with wait_for_person until they hand it back."));
    assert_eq!(t.ok("offer_status", json!({ "machine": "t1", "offerId": id })), waiting);
    t.machine("t1", |m| m.paused = false);
    assert_eq!(t.ok("offer_status", json!({ "machine": "t1", "offerId": id })),
        format!("{waiting}\nNote: the person handed t1 back; take a fresh screenshot before acting."));
    assert_eq!(t.ok("offer_status", json!({ "machine": "t1", "offerId": id })), waiting);
    assert_eq!(t.ok("wait_for_person", json!({ "machine": "t1" })), "t1 isn't paused: you have it.");
    assert_eq!(t.ok("take_machine", json!({ "machine": "t1" })), "You have t1; its agent is ready (screen 1920x1080). Next: screenshot.");
    assert_eq!(t.ok("list_machines", json!({})), "- work-pc: ready 1920x1080\n- t1: ready, disposable, taken by you 1920x1080");
}

#[test]
fn taking_back_its_own_disposable_asks_no_approval() {
    let t = T::held();
    assert_eq!(t.ok("release_machine", json!({ "machine": "t1" })), "Released t1.");
    assert!(!t.ok("list_machines", json!({})).contains("taken by you"));
    t.sent();
    assert_eq!(t.ok("take_machine", json!({ "machine": "t1" })), "You have t1; its agent is ready (screen 1920x1080). Next: screenshot.");
    assert_eq!(t.ops(), ["machines.list", "machine.take", "machines.list", "machines.list"]);
}

// ---- the same answers for unknown and unheld machines, from every tool ----

fn every_machine_call(m: &str, host: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("take_machine", json!({ "machine": m, "waitSeconds": 0 })),
        ("release_machine", json!({ "machine": m })),
        ("screenshot", json!({ "machine": m })),
        ("click", json!({ "machine": m, "x": 1, "y": 1 })),
        ("type", json!({ "machine": m, "text": "a" })),
        ("key", json!({ "machine": m, "keys": "enter" })),
        ("scroll", json!({ "machine": m, "x": 1, "y": 1, "dy": 1 })),
        ("drag", json!({ "machine": m, "x": 1, "y": 1, "toX": 2, "toY": 2 })),
        ("act", json!({ "machine": m, "actions": [{ "type": "key", "keys": "enter" }] })),
        ("ui_tree", json!({ "machine": m })),
        ("ui_invoke", json!({ "machine": m, "id": 1, "action": "invoke" })),
        ("run", json!({ "machine": m, "command": "dir" })),
        ("run_result", json!({ "machine": m, "runId": "run-1" })),
        ("read_file", json!({ "machine": m, "path": "Desktop\\a.txt" })),
        ("write_file", json!({ "machine": m, "path": "Desktop\\a.txt", "content": "a" })),
        ("send_file", json!({ "machine": m, "hostPath": host })),
        ("offer_file", json!({ "machine": m, "path": "Desktop\\Outbox\\a.txt", "note": "n" })),
        ("offer_status", json!({ "machine": m, "offerId": "o1" })),
        ("request_approval", json!({ "machine": m, "kind": "admin", "title": "t", "reason": "r" })),
        ("restore_point_create", json!({ "machine": m })),
        ("restore_point_revert", json!({ "machine": m, "point": "p" })),
        ("destroy", json!({ "machine": m })),
        ("open_viewer", json!({ "machine": m, "waitSeconds": 0 })),
        ("wait_for_person", json!({ "machine": m, "waitSeconds": 1 })),
        ("request_human", json!({ "machine": m, "message": "m" })),
        ("cancel_request", json!({ "machine": m })),
    ]
}

// Nothing that asks the person, copies, opens, deletes or restores may reach the broker for a machine the agent can't use.
const NEVER_UNHELD: &[&str] = &["approval.request", "file.send", "viewer.open", "machine.destroy", "restore.create", "restore.revert",
    "machine.start", "request.revoke"];

#[test]
fn an_unknown_machine_gets_the_same_answer_from_every_tool() {
    let t = T::new();
    let host = host_file("ghost", b"x");
    for (tool, args) in every_machine_call("ghost", &host.to_string_lossy()) {
        let expected = match tool {
            "click" | "scroll" | "drag" => "Take a screenshot of ghost first; coordinates are in its pixels.",
            "run_result" => "There is no background run run-1 on ghost (each output is given once).",
            "offer_status" => "There is no such offer.",
            "cancel_request" => "You have no request to the person pending on ghost.",
            _ => "There is no machine named ghost.",
        };
        assert_eq!(t.err(tool, args), expected, "{tool}");
    }
    let sent: Vec<String> = t.sent().into_iter().map(|c| c.op).filter(|op| NEVER_UNHELD.contains(&op.as_str()) || op == "machine.take").collect();
    assert!(sent.is_empty(), "{sent:?}");
    let _ = std::fs::remove_file(&host);
}

#[test]
fn a_machine_not_taken_gets_take_it_first_from_every_acting_tool() {
    let t = T::new();
    let host = host_file("unheld", b"x");
    let first = "Take work-pc first with take_machine.";
    for (tool, args) in every_machine_call("work-pc", &host.to_string_lossy()) {
        let expected = match tool {
            "take_machine" | "release_machine" => continue,
            "click" | "scroll" | "drag" => "Take a screenshot of work-pc first; coordinates are in its pixels.",
            "run_result" => "There is no background run run-1 on work-pc (each output is given once).",
            "offer_status" => "There is no such offer.",
            "cancel_request" => "You have no request to the person pending on work-pc.",
            _ => first,
        };
        assert_eq!(t.err(tool, args), expected, "{tool}");
    }
    let sent: Vec<String> = t.sent().into_iter().map(|c| c.op).filter(|op| NEVER_UNHELD.contains(&op.as_str())).collect();
    assert!(sent.is_empty(), "{sent:?}");
    let _ = std::fs::remove_file(&host);
}

// ---- argument validation, driven by each tool's schema ----

fn valid_args(tool: &str, host: &str) -> Value {
    let m = if matches!(tool, "restore_point_create" | "restore_point_revert") { "work-pc" } else { "t1" };
    match tool {
        "list_templates" | "list_machines" => json!({}),
        "create_disposable" => json!({ "template": "win11-agent", "name": "n1", "cpu": 2, "memoryGB": 4, "gpu": false, "task": "x" }),
        "take_machine" => json!({ "machine": "work-pc", "waitSeconds": 0, "task": "x" }),
        "release_machine" | "ui_tree" | "cancel_request" => json!({ "machine": m }),
        "screenshot" => json!({ "machine": m, "maxWidth": 640, "maxHeight": 640, "zoom": [0, 0, 10, 10], "screenshot": 1, "format": "png", "delayMs": 0 }),
        "click" => json!({ "machine": m, "intent": "i", "x": 1, "y": 1, "button": "left", "count": 1, "modifiers": "ctrl", "screenshot": 1, "screenshotAfter": false, "delayMs": 0 }),
        "type" => json!({ "machine": m, "intent": "i", "text": "a", "screenshotAfter": false, "delayMs": 0 }),
        "key" => json!({ "machine": m, "intent": "i", "keys": "enter", "repeat": 1, "screenshotAfter": false, "delayMs": 0 }),
        "scroll" => json!({ "machine": m, "intent": "i", "x": 1, "y": 1, "dx": 0, "dy": 1, "screenshot": 1, "screenshotAfter": false, "delayMs": 0 }),
        "drag" => json!({ "machine": m, "intent": "i", "x": 1, "y": 1, "toX": 2, "toY": 2, "button": "left", "durationMs": 100, "screenshot": 1, "screenshotAfter": false, "delayMs": 0 }),
        "act" => json!({ "machine": m, "intent": "i", "actions": [{ "type": "click", "x": 1, "y": 1 }], "screenshot": 1, "screenshotAfter": false, "delayMs": 0 }),
        "ui_invoke" => json!({ "machine": m, "intent": "i", "id": 3, "action": "invoke", "value": "v" }),
        "run" => json!({ "machine": m, "intent": "i", "command": "x", "shell": "powershell", "args": [], "cwd": "C:\\", "timeoutSeconds": 5, "stdin": "", "background": false }),
        "run_result" => json!({ "machine": m, "runId": "run-1", "waitSeconds": 0 }),
        "read_file" => json!({ "machine": m, "path": "Desktop\\a.txt" }),
        "write_file" => json!({ "machine": m, "intent": "i", "path": "Desktop\\a.txt", "content": "x", "encoding": "utf8" }),
        "send_file" => json!({ "machine": m, "hostPath": host, "reason": "r" }),
        "offer_file" => json!({ "machine": m, "path": "Desktop\\Outbox\\a.txt", "note": "n", "waitSeconds": 0 }),
        "offer_status" => json!({ "machine": m, "offerId": "o1" }),
        "restore_point_create" => json!({ "machine": m, "label": "l" }),
        "restore_point_revert" => json!({ "machine": m, "point": "p", "reason": "r" }),
        "destroy" => json!({ "machine": m, "force": false }),
        "open_viewer" => json!({ "machine": m, "waitSeconds": 0 }),
        "wait_for_person" => json!({ "machine": m, "waitSeconds": 1 }),
        "request_approval" => json!({ "machine": m, "kind": "admin", "title": "t", "reason": "r", "waitSeconds": 0 }),
        "request_human" => json!({ "machine": m, "message": "m", "waitSeconds": 0 }),
        other => panic!("no valid arguments for {other}"),
    }
}

// A drag reads x/y/toX/toY, or path, or strokes: each key is checked with the form that reads it.
fn valid_args_for(tool: &str, key: &str, host: &str) -> Value {
    match (tool, key) {
        ("drag", "path" | "durationMs") => json!({ "machine": "t1", "path": [[0, 0], [5, 5]], "durationMs": 100, "button": "left", "screenshot": 1 }),
        ("drag", "strokes") => json!({ "machine": "t1", "strokes": [[[0, 0], [5, 5]]], "durationMs": 100 }),
        _ => valid_args(tool, host),
    }
}

fn wrong_type(schema: &Value) -> Value {
    match &schema["type"] {
        Value::Array(_) => json!(true),
        t if t == "string" => json!(5),
        t if t == "boolean" => json!("yes"),
        _ => json!("x"),
    }
}

// Changes made before the argument was refused (each is also an ignored app-bug test below).
const ACTS_BEFORE_CHECKING: &[(&str, &str)] = &[("click", "screenshotAfter"), ("type", "screenshotAfter"), ("key", "screenshotAfter"),
    ("scroll", "screenshotAfter"), ("drag", "screenshotAfter"), ("act", "screenshotAfter"), ("open_viewer", "waitSeconds")];

struct Case {
    tool: String,
    key: String,
    args: Value,
}

fn check_refused(cases: Vec<Case>, what: &str) {
    let _dir = viewer_dir();
    let host = host_file("schema", b"x");
    let mut failures = Vec::new();
    for c in cases {
        let mut args = c.args;
        if args.get("hostPath").is_some_and(|h| h == "{host}") {
            args["hostPath"] = json!(host.to_string_lossy());
        }
        let t = T::both();
        let r = t.run(&c.tool, args.clone(), &|| true, &|_| None);
        let said = text(&r);
        let changed: Vec<String> = t.sent().into_iter().map(|s| s.op).filter(|op| MUTATING.contains(&op.as_str())).collect();
        let known = ACTS_BEFORE_CHECKING.contains(&(c.tool.as_str(), c.key.as_str()));
        if r["isError"] != true || !said.contains(c.key.as_str()) || (!changed.is_empty() && !known) {
            failures.push(format!("{} {}: {args} -> {said:?} after {changed:?}", c.tool, c.key));
        }
    }
    let _ = std::fs::remove_file(&host);
    assert!(failures.is_empty(), "{what}:\n{}", failures.join("\n"));
}

fn schema_cases(make: impl Fn(&str, &str, &Value, &Value) -> Vec<Value>) -> Vec<Case> {
    let mut cases = Vec::new();
    for d in tools::definitions() {
        let tool = d["name"].as_str().unwrap();
        for (key, prop) in d["inputSchema"]["properties"].as_object().unwrap() {
            let base = valid_args_for(tool, key, "{host}");
            for args in make(tool, key, prop, &base) {
                cases.push(Case { tool: tool.into(), key: key.clone(), args });
            }
        }
    }
    cases
}

#[test]
fn the_valid_arguments_used_below_are_accepted() {
    let _dir = viewer_dir();
    let host = host_file("valid", b"x");
    for d in tools::definitions() {
        let tool = d["name"].as_str().unwrap();
        let mut keys: Vec<&str> = d["inputSchema"]["properties"].as_object().unwrap().keys().map(String::as_str).collect();
        keys.push("");
        for key in keys {
            let args = valid_args_for(tool, key, &host.to_string_lossy());
            for k in args.as_object().unwrap().keys() {
                assert!(d["inputSchema"]["properties"].get(k).is_some(), "{tool}.{k} isn't in the schema");
            }
            let said = text(&T::both().run(tool, args, &|| true, &|_| None));
            assert!(!said.contains(" must ") && !said.contains("is required") && !said.contains("not both"), "{tool} ({key}): {said}");
        }
    }
    let _ = std::fs::remove_file(&host);
}

#[test]
fn a_missing_required_argument_is_refused_before_anything_happens() {
    let cases = schema_cases(|tool, key, _, base| {
        let d = tools::definitions().into_iter().find(|d| d["name"] == tool).unwrap();
        if !d["inputSchema"]["required"].as_array().unwrap().contains(&json!(key)) {
            return vec![];
        }
        let mut a = base.clone();
        a.as_object_mut().unwrap().remove(key);
        let mut null = base.clone();
        null[key] = Value::Null;
        let mut out = vec![a, null];
        // Spaces are text to type or write; any other required string must say something.
        if d["inputSchema"]["properties"][key]["type"] == "string" && !matches!(key, "text" | "content") {
            let mut blank = base.clone();
            blank[key] = json!("  ");
            out.push(blank);
        }
        out
    });
    assert!(cases.len() > 40, "{}", cases.len());
    check_refused(cases, "missing required arguments");
}

#[test]
fn an_argument_of_the_wrong_type_is_refused_before_anything_happens() {
    // `intent` is free text shown to the person: a non-string is left out rather than refused.
    let cases = schema_cases(|_, key, prop, base| {
        if key == "intent" {
            return vec![];
        }
        let mut a = base.clone();
        a[key] = wrong_type(prop);
        vec![a]
    });
    assert!(cases.len() > 100, "{}", cases.len());
    check_refused(cases, "wrong types");
}

#[test]
fn integers_outside_the_schemas_range_are_refused_and_its_ends_accepted() {
    let cases = schema_cases(|_, key, prop, base| {
        if prop["type"] != "integer" || prop["minimum"].is_null() || prop["maximum"].is_null() {
            return vec![];
        }
        let (lo, hi) = (prop["minimum"].as_i64().unwrap(), prop["maximum"].as_i64().unwrap());
        [json!(lo - 1), json!(hi + 1), json!(lo as f64 + 0.5)].into_iter().map(|v| { let mut a = base.clone(); a[key] = v; a }).collect()
    });
    assert!(cases.len() > 60, "{}", cases.len());
    check_refused(cases, "integers out of range");

    let _dir = viewer_dir();
    let host = host_file("ends", b"x");
    for d in tools::definitions() {
        let tool = d["name"].as_str().unwrap();
        for (key, prop) in d["inputSchema"]["properties"].as_object().unwrap() {
            if prop["type"] != "integer" || prop["minimum"].is_null() || prop["maximum"].is_null() {
                continue;
            }
            for end in [&prop["minimum"], &prop["maximum"]] {
                let mut args = valid_args_for(tool, key, &host.to_string_lossy());
                args[key] = end.clone();
                let said = text(&T::both().run(tool, args, &|| true, &|_| None));
                assert!(!said.contains(&format!("`{key}` must")), "{tool}.{key}={end}: {said}");
            }
        }
    }
    let _ = std::fs::remove_file(&host);
}

#[test]
fn a_value_outside_an_enum_is_refused() {
    let cases = schema_cases(|_, key, prop, base| {
        if !prop["enum"].is_array() {
            return vec![];
        }
        let mut a = base.clone();
        a[key] = json!("bogus");
        vec![a]
    });
    assert_eq!(cases.len(), 7);
    check_refused(cases, "values outside an enum");
}

#[test]
fn every_tool_refuses_arguments_that_are_not_an_object() {
    let t = T::new();
    for d in tools::definitions() {
        let tool = d["name"].as_str().unwrap();
        for bad in [json!([1]), json!("x"), Value::Null, json!(3)] {
            assert_eq!(text(&t.call(tool, bad.clone())), "Arguments must be a JSON object.", "{tool} {bad}");
        }
    }
    assert_eq!(t.err("nope", json!({})), "There is no tool named nope.");
    assert!(t.sent().is_empty());
}

#[test]
fn a_wrong_screenshot_after_is_refused_before_the_input_is_sent() {
    let t = T::held();
    let before = t.actions("t1").len();
    let e = t.err("click", json!({ "machine": "t1", "x": 1, "y": 1, "screenshotAfter": "yes" }));
    assert_eq!(e, "`screenshotAfter` must be true or false.");
    assert_eq!(t.actions("t1").len(), before, "the click must not reach the machine");
}

#[test]
fn a_wrong_wait_is_refused_before_the_viewer_opens() {
    let _dir = viewer_dir();
    let t = T::held();
    assert_eq!(t.err("open_viewer", json!({ "machine": "t1", "waitSeconds": 301 })), "`waitSeconds` must be a whole number from 0 to 300.");
    assert!(!t.ops().contains(&"viewer.open".to_string()));
}

#[test]
fn the_label_limit_is_in_the_schema() {
    let d = tools::definitions().into_iter().find(|d| d["name"] == "restore_point_create").unwrap();
    assert_eq!(d["inputSchema"]["properties"]["label"]["maxLength"], 60);
}

// ---- consent on the client side (MCP elicitation) ----

#[test]
fn confirmed_tools_ask_the_legacy_client_and_respect_the_answer() {
    let mut c = legacy_client();
    c.elicitation = true;
    let t = T::with(|s| s.elicitation = true, c);
    t.ok("create_disposable", json!({ "template": "win11-agent", "name": "t1" }));
    t.sent();
    let asked = Mutex::new(Vec::new());
    let ask = |m: &str| { asked.lock().unwrap().push(m.to_string()); Some(false) };
    let r = t.run("run", json!({ "machine": "t1", "command": "whoami" }), &|| false, &ask);
    assert_eq!(text(&r), "The person declined this. Don't retry it; ask them what to do instead.");
    assert_eq!(asked.lock().unwrap().as_slice(), ["Allow the agent to run `whoami` in t1?"]);
    assert!(!t.ops().contains(&"agent.invoke".to_string()));
    let r = t.run("write_file", json!({ "machine": "t1", "path": "a.txt", "content": "x" }), &|| false, &|_| None);
    assert!(text(&r).starts_with("The person asked GpuVM to confirm each write_file from this client, but this client can't show the question"), "{}", text(&r));
    let r = t.run("write_file", json!({ "machine": "t1", "path": "a.txt", "content": "x" }), &|| false, &|_| Some(true));
    assert_eq!(text(&r), "Wrote 1 bytes to a.txt.");
    let r = t.run("key", json!({ "machine": "t1", "keys": "a" }), &|| false, &|_| panic!("key isn't confirmed"));
    assert_eq!(text(&r), "Done.");
}

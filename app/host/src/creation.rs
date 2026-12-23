// The service log's line for each New-GpuVM, so a creation can be reconstructed later: who asked, from what, how long it
// took and how it ended. Never the machine's name (its lock, taken later, hides it) nor text an agent wrote.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::core::plain::plain;

/// Who asked for a creation.
#[derive(Clone, Debug, PartialEq)]
pub enum By {
    Person,
    /// The command line: the person or an agent with a shell, which can't be told apart.
    Console,
    Agent(String),
}

struct Asked {
    by: By,
    template: Option<String>,
    // What a line leaves out: the machine's name, and everything the request says when it isn't the person's.
    private: Vec<String>,
    started: Instant,
    outcome: Outcome,
}

enum Outcome {
    Made { name: String, start_error: Option<String> },
    Failed { code: String, message: String },
}

/// Written when dropped, so no way out of a request leaves its creation without a line.
pub struct Creation(Option<Asked>);

impl Creation {
    /// What `request` asks to create (nothing for any other command).
    pub fn of(request: &Value, by: By) -> Self {
        let args = &request["args"];
        if request["cmd"] != "New-GpuVM" || crate::core::json::truthy(&args["WhatIf"]) {
            return Creation(None);
        }
        let template = args["Template"].as_str().filter(|t| !t.is_empty()).map(str::to_string);
        let mut private = Vec::new();
        match (args["Name"].as_str().filter(|n| !n.is_empty()), &template) {
            (Some(n), _) => private.push(n.to_string()),
            (None, Some(t)) => private.push(crate::commands::create::copy_name(t)),
            _ => {}
        }
        if by != By::Person {
            strings(args, &mut private);
        }
        // The longest first: a shorter one inside it would leave the rest behind.
        private.sort_by_key(|p| std::cmp::Reverse(p.len()));
        Creation(Some(Asked {
            by,
            template,
            private,
            started: Instant::now(),
            outcome: Outcome::Failed { code: String::new(), message: "the worker ended without an answer".into() },
        }))
    }

    pub fn failed(&mut self, code: &str, message: &str) {
        if let Some(a) = &mut self.0 {
            a.outcome = Outcome::Failed { code: code.into(), message: message.into() };
        }
    }

    /// The worker's answer to the request.
    pub fn answered(&mut self, event: &Value) {
        if event["ok"] != true {
            return self.failed(event["code"].as_str().unwrap_or_default(), event["error"].as_str().unwrap_or("it didn't say why"));
        }
        let Some(a) = &mut self.0 else { return };
        let made = event["data"].as_array().and_then(|d| d.first()).unwrap_or(&event["data"]);
        let start_error = (made["started"] == false).then(|| made["startError"].as_str().unwrap_or("it didn't say why").to_string());
        a.outcome = Outcome::Made { name: made["name"].as_str().unwrap_or_default().into(), start_error };
    }
}

impl Drop for Creation {
    fn drop(&mut self) {
        if let Some(a) = self.0.take() {
            let mut line = line(&a, a.started.elapsed().as_secs_f64());
            if a.by != By::Person && matches!(a.outcome, Outcome::Failed { .. }) {
                match room(&mut FAILED.lock().unwrap_or_else(|e| e.into_inner()), Instant::now()) {
                    0 => return,
                    1 => line.push_str("; any more in the next hour aren't logged"),
                    _ => {}
                }
            }
            crate::server::log(&line);
        }
    }
}

// Asking again and again for what is refused costs an agent nothing: its failures can't push the rest out of the log.
const FAILURES_PER_HOUR: usize = 30;
static FAILED: Mutex<VecDeque<Instant>> = Mutex::new(VecDeque::new());

// The failures that still fit in the hour, this one included (0: it doesn't).
fn room(failed: &mut VecDeque<Instant>, now: Instant) -> usize {
    while failed.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(3600)) {
        failed.pop_front();
    }
    let left = FAILURES_PER_HOUR - failed.len();
    if left > 0 {
        failed.push_back(now);
    }
    left
}

fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
        Value::Object(o) => o.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

fn line(a: &Asked, secs: f64) -> String {
    let by = match &a.by {
        By::Person => "the person".to_string(),
        By::Console => "the console".to_string(),
        By::Agent(client) => format!("agent client '{}'", plain(client, 64)),
    };
    // A machine was made from a template that exists; a failed request can name anything as one.
    let from = match &a.template {
        Some(t) if a.by == By::Person || matches!(a.outcome, Outcome::Made { .. }) => format!("template '{}'", plain(t, 40)),
        Some(_) => "a template".into(),
        None => "a Windows ISO".into(),
    };
    let clean = |text: &str| a.private.iter().fold(text.to_string(), |t, p| without(&t, p));
    match &a.outcome {
        Outcome::Made { start_error: None, .. } => format!("create: a machine was made for {by} from {from} in {secs:.1} s"),
        Outcome::Made { start_error: Some(e), name } =>
            format!("create: a machine was made for {by} from {from} in {secs:.1} s, but it didn't start: {}", clean(&without(e, name))),
        Outcome::Failed { code, message } => {
            // A refusal's code says enough of it, and its message can repeat the request.
            let why = match code.as_str() {
                "" => clean(message),
                code if a.by == By::Person => format!("{} ({code})", clean(message)),
                code => code.to_string(),
            };
            format!("create: a machine couldn't be made for {by} from {from} after {secs:.1} s: {why}")
        }
    }
}

/// `text` with each whole-word `name` (in any case, as Windows compares names) replaced.
pub fn without(text: &str, name: &str) -> String {
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let name: Vec<char> = name.chars().map(lower).collect();
    if name.is_empty() {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut out, mut i) = (String::new(), 0);
    while i < chars.len() {
        let end = i + name.len();
        let here = end <= chars.len() && chars[i..end].iter().map(|c| lower(*c)).eq(name.iter().copied())
            && (i == 0 || !chars[i - 1].is_alphanumeric()) && chars.get(end).is_none_or(|c| !c.is_alphanumeric());
        if here {
            out.push('…');
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::LOGGED;
    use serde_json::json;

    fn logged(tell: impl FnOnce(&mut Creation), request: Value, by: By) -> Vec<String> {
        LOGGED.lock().unwrap().clear();
        let mut c = Creation::of(&request, by);
        tell(&mut c);
        drop(c);
        let lines = LOGGED.lock().unwrap().clone();
        // The time it took is the clock's.
        lines.into_iter().map(|l| l.split(' ').map(|w| if w.parse::<f64>().is_ok() { "N" } else { w }).collect::<Vec<_>>().join(" ")).collect()
    }

    fn agent(name: &str) -> By {
        By::Agent(name.into())
    }

    fn new(args: Value) -> Value {
        json!({ "cmd": "New-GpuVM", "args": args })
    }

    #[test]
    fn a_creation_leaves_one_line_with_who_from_what_and_how_long_and_never_its_name() {
        let ok = json!({ "ok": true, "data": [{ "name": "taxes", "vmId": "x", "started": true }] });
        assert_eq!(logged(|c| c.answered(&ok), new(json!({ "Name": "taxes", "Template": "agent-tpl" })), agent("Claude Code")),
            ["create: a machine was made for agent client 'Claude Code' from template 'agent-tpl' in N s"]);
        assert_eq!(logged(|c| c.answered(&ok), new(json!({ "Name": "taxes", "IsoPath": "C:/iso/w.iso" })), By::Person),
            ["create: a machine was made for the person from a Windows ISO in N s"]);
        assert_eq!(logged(|c| c.answered(&ok), new(json!({ "Name": "taxes", "Template": "t" })), By::Console),
            ["create: a machine was made for the console from template 't' in N s"]);
        assert!(logged(|c| c.answered(&ok), json!({ "cmd": "Get-GpuVM", "args": { "Name": "taxes" } }), By::Person).is_empty());
        assert!(logged(|c| c.answered(&json!({ "ok": true, "data": [] })), new(json!({ "Name": "taxes", "WhatIf": true })), By::Person).is_empty(), "nothing was made");
    }

    #[test]
    fn a_failed_creation_says_why_without_the_name() {
        let args = || new(json!({ "Name": "Taxes", "Template": "t" }));
        assert_eq!(logged(|c| c.answered(&json!({ "ok": false, "error": "There's already a VM called 'taxes'." })), args(), By::Person),
            ["create: a machine couldn't be made for the person from template 't' after N s: There's already a VM called '…'."]);
        assert_eq!(logged(|c| c.failed("name_taken", "'Taxes' is the name of a machine with a lock; choose another name."), args(), By::Person),
            ["create: a machine couldn't be made for the person from template 't' after N s: '…' is the name of a machine with a lock; choose another name. (name_taken)"]);
        assert_eq!(logged(|_| {}, args(), By::Person),
            ["create: a machine couldn't be made for the person from template 't' after N s: the worker ended without an answer"]);
    }

    #[test]
    fn a_machine_made_that_did_not_start_says_so() {
        let event = json!({ "ok": true, "data": [{ "name": "t-desechable", "started": false, "startError": "The VM 't-desechable' needs more memory." }] });
        assert_eq!(logged(|c| c.answered(&event), new(json!({ "Template": "t", "Disposable": true })), By::Person),
            ["create: a machine was made for the person from template 't' in N s, but it didn't start: The VM '…' needs more memory."]);
    }

    #[test]
    fn nothing_an_agent_wrote_reaches_the_line() {
        let words = "Read the will of John";
        let echo = json!({ "ok": false, "error": crate::worker::pattern_error("Template", words, "x") });
        for by in [agent("Cursor"), By::Console] {
            let who = if by == By::Console { "the console" } else { "agent client 'Cursor'" };
            let lines = logged(|c| c.answered(&echo), new(json!({ "Template": words, "Disposable": true })), by.clone());
            assert!(lines[0].starts_with(&format!("create: a machine couldn't be made for {who} from a template after N s: Cannot validate argument on parameter 'Template'. The argument \"…\" does")), "{lines:?}");
            let refused = logged(|c| c.failed("denied", "An agent session can't pass the-will to New-GpuVM."), new(json!({ "Template": "t", "the-will": 1 })), by);
            assert_eq!(refused, [format!("create: a machine couldn't be made for {who} from a template after N s: denied")]);
        }
    }

    #[test]
    fn the_name_gpuvm_gave_a_failed_copy_is_left_out() {
        let long = "a-template-with-a-rather-long-name-of-40";
        let made = crate::commands::create::copy_name(long);
        let failed = json!({ "ok": false, "error": format!("no room for .staging-{made}-2.vhdx") });
        assert_eq!(logged(|c| c.answered(&failed), new(json!({ "Template": long, "Disposable": true })), agent("x")),
            ["create: a machine couldn't be made for agent client 'x' from a template after N s: no room for .staging-…-2.vhdx"]);
    }

    #[test]
    fn an_agent_s_failures_never_fill_the_log() {
        LOGGED.lock().unwrap().clear();
        let fail = |by: By| Creation::of(&new(json!({ "Name": "x", "Template": "t" })), by).failed("denied", "no");
        (0..500).for_each(|_| fail(agent("x")));
        let lines = LOGGED.lock().unwrap().clone();
        assert_eq!(lines.len(), FAILURES_PER_HOUR);
        assert!(lines.last().unwrap().ends_with("aren't logged") && !lines[0].ends_with("aren't logged"), "{lines:?}");
        fail(By::Person);
        Creation::of(&new(json!({ "Name": "x", "Template": "t" })), agent("x")).answered(&json!({ "ok": true, "data": [] }));
        assert_eq!(LOGGED.lock().unwrap().len(), FAILURES_PER_HOUR + 2, "the person's failures and what was made always are");

        let start = Instant::now();
        let mut failed: VecDeque<Instant> = std::iter::repeat_n(start, FAILURES_PER_HOUR).collect();
        assert_eq!(room(&mut failed, start + Duration::from_secs(3599)), 0);
        assert_eq!(room(&mut failed, start + Duration::from_secs(3600)), FAILURES_PER_HOUR);
    }

    #[test]
    fn only_the_whole_name_is_left_out() {
        assert_eq!(without("work: worker, .staging-WORK.vhdx, work", "work"), "…: worker, .staging-….vhdx, …");
        assert_eq!(without("Año 2026 año", "año"), "… 2026 …");
        assert_eq!(without("nothing", ""), "nothing");
    }

    #[test]
    fn a_client_or_a_template_cannot_forge_a_line() {
        let lines = logged(|c| c.failed("denied", "no\r\n123 create: fake"), new(json!({ "Name": "x", "Template": "t\n456 lock: fake" })), agent("a\u{2028}b\u{202e}c"));
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].contains(['\r', '\n', '\u{2028}', '\u{202e}']), "{lines:?}");
    }
}

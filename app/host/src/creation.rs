// The service log's line for each New-GpuVM, so a creation can be reconstructed later: who asked, from what, how long it
// took and how it ended. Never the machine's name: its lock, taken later, hides it everywhere else.

use std::time::Instant;

use serde_json::Value;

use crate::core::plain::plain;

struct Asked {
    by: String,
    from: String,
    name: String,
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
    /// What `request` asks to create (nothing for any other command), for the agent `session` or the person.
    pub fn of(request: &Value, session: Option<String>) -> Self {
        let args = &request["args"];
        if request["cmd"] != "New-GpuVM" || crate::core::json::truthy(&args["WhatIf"]) {
            return Creation(None);
        }
        Creation(Some(Asked {
            by: session.map(|s| format!("agent client '{}'", plain(&s, 64))).unwrap_or_else(|| "the person".into()),
            from: args["Template"].as_str().filter(|t| !t.is_empty()).map(|t| format!("template '{}'", plain(t, 40))).unwrap_or_else(|| "a Windows ISO".into()),
            name: args["Name"].as_str().unwrap_or_default().to_string(),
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
            crate::server::log(&line(&a, a.started.elapsed().as_secs_f64()));
        }
    }
}

fn line(a: &Asked, secs: f64) -> String {
    match &a.outcome {
        Outcome::Made { start_error: None, .. } => format!("create: a machine was made for {} from {} in {secs:.1} s", a.by, a.from),
        Outcome::Made { start_error: Some(e), name } =>
            format!("create: a machine was made for {} from {} in {secs:.1} s, but it didn't start: {}", a.by, a.from, without(&without(e, &a.name), name)),
        Outcome::Failed { code, message } => {
            let code = if code.is_empty() { String::new() } else { format!(" ({code})") };
            format!("create: a machine couldn't be made for {} from {} after {secs:.1} s: {}{code}", a.by, a.from, without(message, &a.name))
        }
    }
}

// `text` with each whole-word `name` (in any case, as Windows compares names) replaced.
fn without(text: &str, name: &str) -> String {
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

    fn logged(tell: impl FnOnce(&mut Creation), request: Value, session: Option<&str>) -> Vec<String> {
        LOGGED.lock().unwrap().clear();
        let mut c = Creation::of(&request, session.map(str::to_string));
        tell(&mut c);
        drop(c);
        let lines = LOGGED.lock().unwrap().clone();
        // The time it took is the clock's.
        lines.into_iter().map(|l| l.split(' ').map(|w| if w.parse::<f64>().is_ok() { "N" } else { w }).collect::<Vec<_>>().join(" ")).collect()
    }

    fn new(args: Value) -> Value {
        json!({ "cmd": "New-GpuVM", "args": args })
    }

    #[test]
    fn a_creation_leaves_one_line_with_who_from_what_and_how_long_and_never_its_name() {
        let ok = json!({ "ok": true, "data": [{ "name": "taxes", "vmId": "x", "started": true }] });
        assert_eq!(logged(|c| c.answered(&ok), new(json!({ "Name": "taxes", "Template": "agent-tpl" })), Some("Claude Code")),
            ["create: a machine was made for agent client 'Claude Code' from template 'agent-tpl' in N s"]);
        assert_eq!(logged(|c| c.answered(&ok), new(json!({ "Name": "taxes", "IsoPath": "C:/iso/w.iso" })), None),
            ["create: a machine was made for the person from a Windows ISO in N s"]);
        assert!(logged(|c| c.answered(&ok), json!({ "cmd": "Get-GpuVM", "args": { "Name": "taxes" } }), None).is_empty());
        assert!(logged(|c| c.answered(&json!({ "ok": true, "data": [] })), new(json!({ "Name": "taxes", "WhatIf": true })), None).is_empty(), "nothing was made");
    }

    #[test]
    fn a_failed_creation_says_why_without_the_name() {
        let args = || new(json!({ "Name": "Taxes", "Template": "t" }));
        assert_eq!(logged(|c| c.answered(&json!({ "ok": false, "error": "There's already a VM called 'taxes'." })), args(), None),
            ["create: a machine couldn't be made for the person from template 't' after N s: There's already a VM called '…'."]);
        assert_eq!(logged(|c| c.failed("name_taken", "'Taxes' is the name of a machine with a lock; choose another name."), args(), Some("Cursor")),
            ["create: a machine couldn't be made for agent client 'Cursor' from template 't' after N s: '…' is the name of a machine with a lock; choose another name. (name_taken)"]);
        assert_eq!(logged(|_| {}, args(), None),
            ["create: a machine couldn't be made for the person from template 't' after N s: the worker ended without an answer"]);
    }

    #[test]
    fn a_machine_made_that_did_not_start_says_so() {
        let event = json!({ "ok": true, "data": [{ "name": "t-desechable", "started": false, "startError": "The VM 't-desechable' needs more memory." }] });
        assert_eq!(logged(|c| c.answered(&event), new(json!({ "Template": "t", "Disposable": true })), None),
            ["create: a machine was made for the person from template 't' in N s, but it didn't start: The VM '…' needs more memory."]);
    }

    #[test]
    fn only_the_whole_name_is_left_out() {
        assert_eq!(without("work: worker, .staging-WORK.vhdx, work", "work"), "…: worker, .staging-….vhdx, …");
        assert_eq!(without("Año 2026 año", "año"), "… 2026 …");
        assert_eq!(without("nothing", ""), "nothing");
    }

    #[test]
    fn a_client_or_a_template_cannot_forge_a_line() {
        let lines = logged(|c| c.failed("denied", "no\r\n123 create: fake"), new(json!({ "Name": "x", "Template": "t\n456 lock: fake" })), Some("a\u{2028}b\u{202e}c"));
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].contains(['\r', '\n', '\u{2028}', '\u{202e}']), "{lines:?}");
    }
}

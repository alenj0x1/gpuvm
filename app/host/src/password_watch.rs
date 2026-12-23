//! The service's own watch for template copies still waiting for their own Windows password: as soon as a copy's
//! agent says its Windows is ready, the change runs in a worker of the person who sealed the password (only their DPAPI
//! opens it), whether the app is open or not. The app's nudge and opening the copy reach the same change.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::commands::guest_password::{pending, ready_for_change};
use crate::core::state;

const EVERY: Duration = Duration::from_secs(20);
const RETRY: Duration = Duration::from_secs(300);

pub fn start() {
    std::thread::spawn(|| {
        let mut tries = HashMap::new();
        loop {
            std::thread::sleep(EVERY);
            check(&mut tries);
        }
    });
}

/// Who the change runs as: the person signed in at this PC's screen, when the password is theirs (a record from
/// before owners were kept is tried with them: a password sealed by someone else just fails to open).
pub fn runs_as<'a>(saved: &Value, console: Option<&'a (u32, String)>) -> Option<&'a (u32, String)> {
    let owner = saved["guest"]["owner"].as_str().filter(|o| !o.is_empty());
    console.filter(|(_, sid)| owner.is_none_or(|o| o.eq_ignore_ascii_case(sid)))
}

/// Whether to ask now: a copy waiting, not tried in the last minutes, whose Windows is ready.
pub fn due(saved: &Value, last: Option<Instant>, now: Instant, info: impl FnOnce() -> Option<Value>) -> bool {
    if !pending(saved) || last.is_some_and(|t| now.duration_since(t) < RETRY) {
        return false;
    }
    let user = saved["guest"]["user"].as_str().unwrap_or_default();
    info().is_some_and(|i| ready_for_change(&i, user))
}

fn check(tries: &mut HashMap<String, Instant>) {
    let machines = crate::agent::connected();
    tries.retain(|name, _| machines.iter().any(|(_, n, _)| n.eq_ignore_ascii_case(name)));
    for (vm_id, name, folder) in machines {
        let Some(root) = folder.parent().map(Path::to_path_buf) else { continue };
        let Ok(saved) = state::load(&root, &name) else { continue };
        let key = name.to_lowercase();
        let now = Instant::now();
        if !due(&saved, tries.get(&key).copied(), now, || crate::agent::system(&name, "sys.info", json!({}), Duration::from_secs(10)).ok()) {
            continue;
        }
        let console = crate::win::console_user();
        let Some((session, sid)) = runs_as(&saved, console.as_ref()) else { continue };
        tries.insert(key, now);
        match crate::server::run_as(*session, sid, "Reset-GpuVMGuestPassword", json!({ "Name": name, "IfPending": true })) {
            Ok(data) if data[0]["rotated"] == json!(true) => crate::server::log(&format!("password: VM {vm_id} has its own Windows password")),
            Ok(_) => {}
            Err(e) => crate::server::log(&format!("password: VM {vm_id}: {}", crate::creation::without(&crate::core::guest::text(&json!(e), 300), &name))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting(owner: Option<&str>) -> Value {
        let mut g = json!({ "user": "gpuvm", "password": "x", "rotate": true });
        if let Some(o) = owner {
            g["owner"] = json!(o);
        }
        json!({ "guest": g, "template": "t" })
    }

    fn ready() -> Option<Value> {
        Some(json!({ "user": r"WIN-1\gpuvm", "uptimeSec": 50, "setupDone": true }))
    }

    #[test]
    fn a_waiting_copy_is_asked_once_windows_is_ready_and_not_again_too_soon() {
        let now = Instant::now();
        assert!(due(&waiting(None), None, now, ready));
        assert!(!due(&waiting(None), None, now, || Some(json!({ "user": null, "uptimeSec": 50, "setupDone": true }))), "not ready yet");
        assert!(!due(&waiting(None), None, now, || None), "the agent didn't answer");
        assert!(!due(&waiting(None), Some(now), now + Duration::from_secs(60), ready), "tried a minute ago");
        assert!(due(&waiting(None), Some(now), now + RETRY, ready));
        let own = json!({ "guest": { "user": "gpuvm", "password": "x" }, "template": "t" });
        let mut asked = false;
        assert!(!due(&own, None, now, || { asked = true; ready() }));
        assert!(!asked, "a machine with its own password never asks its agent");
        let update = json!({ "guest": { "user": "gpuvm", "password": "x", "rotate": true }, "templateUpdate": { "template": "t" } });
        assert!(!due(&update, None, now, ready), "a template's update copy keeps its password");
    }

    #[test]
    fn the_change_runs_only_as_the_person_whose_password_it_is() {
        let console = (1, "S-1-5-21-1-2-3-1001".to_string());
        assert_eq!(runs_as(&waiting(Some("S-1-5-21-1-2-3-1001")), Some(&console)), Some(&console));
        assert_eq!(runs_as(&waiting(Some("S-1-5-21-1-2-3-1002")), Some(&console)), None, "someone else at the screen");
        assert_eq!(runs_as(&waiting(None), Some(&console)), Some(&console), "a record from before owners");
        assert_eq!(runs_as(&waiting(Some("S-1-5-21-1-2-3-1001")), None), None, "nobody signed in");
    }
}

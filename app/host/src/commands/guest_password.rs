// Each machine's own Windows password. A template's copies start with the template's account and password; as soon
// as a copy's Windows is ready it gets a new random one, changed inside Windows by the machine's agent (sys.password)
// and kept here sealed with DPAPI like every other password. The new one is sealed and saved before Windows changes,
// so an interrupted change is finished with the same password next time and the account is never left with one GpuVM
// lost. A fingerprint (HMAC under a key only the person's DPAPI opens) tells whether two machines share a password
// without opening either.

use std::path::Path;
use std::sync::Mutex;

use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::inside::{load_state, load_vm, name_arg};
use super::power::power_state;
use crate::core::{broker, secure, state};
use crate::worker::{only, Args, Ctx};

const METHOD: &str = "sys.password";
const KEY_FILE: &str = ".guest-key";
// Without the person's account signing in (an agent copy signs in as `agent`), a copy is changed once Windows has been
// up this long: its first-time setup is over and nothing of the person's is in it yet.
const UNATTENDED_AFTER_SEC: u64 = 600;

static ROTATING: Mutex<()> = Mutex::new(());

fn guest_key(root: &Path) -> Option<Zeroizing<Vec<u8>>> {
    let path = root.join(KEY_FILE);
    let unhex = |h: &str| (h.len() == 64).then(|| (0..32).filter_map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()).collect::<Vec<u8>>()).filter(|k| k.len() == 32);
    if let Ok(sealed) = std::fs::read_to_string(&path) {
        return secure::unprotect(sealed.trim()).ok().map(Zeroizing::new).and_then(|h| unhex(&h)).map(Zeroizing::new);
    }
    let key = Zeroizing::new(crate::wire::random::<32>().to_vec());
    let sealed = secure::protect(&Zeroizing::new(crate::wire::hex(&key))).ok()?;
    std::fs::write(&path, sealed).ok()?;
    Some(key)
}

/// A password's fingerprint: equal passwords give equal fingerprints, and it says nothing without the key.
pub fn fingerprint(key: &[u8], password: &str) -> String {
    crate::wire::hex(&crate::wire::hmac(key, password.as_bytes()))
}

/// The `guest` record GpuVM keeps: the account, its password sealed, the password's fingerprint and who sealed it (the
/// service's own checks act as that person, whose DPAPI alone opens it).
pub fn record(root: &Path, user: &str, password: &str) -> Result<Value, String> {
    let mut g = json!({ "user": user, "password": secure::protect(password)? });
    if let Ok(sid) = crate::win::own_sid() {
        g["owner"] = json!(sid);
    }
    if let Some(key) = guest_key(root) {
        g["fingerprint"] = json!(fingerprint(&key, password));
    }
    Ok(g)
}

fn fingerprint_of(guest: &Value, key: Option<&[u8]>) -> Option<String> {
    if let Some(f) = guest["fingerprint"].as_str().filter(|f| !f.is_empty()) {
        return Some(f.to_string());
    }
    let password = Zeroizing::new(secure::unprotect(guest["password"].as_str()?).ok()?);
    Some(fingerprint(key?, &password))
}

/// The `guest` record a template's copy starts with: the template's account, its password to be replaced.
pub fn for_copy(template_guest: &Value) -> Value {
    let mut guest = template_guest.clone();
    if let Some(g) = guest.as_object_mut() {
        g.shift_remove("next");
        g.shift_remove("rotatedAt");
        g.insert("rotate".into(), json!(true));
    }
    guest
}

/// Whether a machine still waits for its own password. Never a template's temporary update copy: its disk becomes
/// the template's next layer, which keeps the template's password.
pub fn pending(saved: &Value) -> bool {
    saved["guest"]["rotate"] == json!(true) && !saved["templateUpdate"].is_object()
}

/// The machines whose Windows password another machine also has (a template's source and its copies that never got
/// their own), or that a copy shares with its template.
pub fn shared_names<'a>(root: &Path, states: impl Iterator<Item = (&'a str, &'a Value)>) -> std::collections::HashSet<String> {
    let key = guest_key(root);
    let key = key.as_deref().map(|k| k.as_slice());
    let mut templates = std::collections::HashMap::<String, Option<String>>::new();
    let mut entries = Vec::new();
    for (name, saved) in states {
        if !saved["guest"].is_object() {
            continue;
        }
        let template = saved["template"].as_str().filter(|t| !t.is_empty()).and_then(|t| {
            templates.entry(t.to_lowercase())
                .or_insert_with(|| super::templates::read(root, t).ok().and_then(|t| fingerprint_of(&t.meta["guest"], key)))
                .clone()
        });
        entries.push((name.to_string(), fingerprint_of(&saved["guest"], key), template));
    }
    shared_among(&entries)
}

fn shared_among(entries: &[(String, Option<String>, Option<String>)]) -> std::collections::HashSet<String> {
    let mut count = std::collections::HashMap::<&str, usize>::new();
    for (_, fp, _) in entries {
        if let Some(f) = fp {
            *count.entry(f.as_str()).or_default() += 1;
        }
    }
    entries.iter()
        .filter(|(_, fp, template)| fp.as_deref().is_some_and(|f| count[f] > 1 || template.as_deref() == Some(f)))
        .map(|(n, _, _)| n.clone())
        .collect()
}

struct Change {
    user: String,
    old: Zeroizing<String>,
    new: Zeroizing<String>,
    sealed: String,
    fresh: bool,
}

// The change to make: the password an interrupted change already sealed, or a new one.
fn prepare(guest: &Value, seal: &dyn Fn(&str) -> Result<String, String>, open: &dyn Fn(&str) -> Result<String, String>) -> Result<Change, String> {
    let user = guest["user"].as_str().filter(|u| !u.is_empty()).ok_or("GpuVM doesn't have this machine's Windows account.")?.to_string();
    let old = Zeroizing::new(open(guest["password"].as_str().unwrap_or_default())?);
    if let Some(sealed) = guest["next"].as_str() {
        if let Ok(new) = open(sealed) {
            return Ok(Change { user, old, new: Zeroizing::new(new), sealed: sealed.to_string(), fresh: false });
        }
    }
    let new = Zeroizing::new(secure::windows_password());
    let sealed = seal(&new)?;
    Ok(Change { user, old, new, sealed, fresh: true })
}

fn commit(guest: &mut Value, sealed: &str, fingerprint: Option<String>, at: &str) {
    if let Some(g) = guest.as_object_mut() {
        g.insert("password".into(), json!(sealed));
        g.shift_remove("next");
        g.shift_remove("rotate");
        g.insert("rotatedAt".into(), json!(at));
        match fingerprint {
            Some(f) => g.insert("fingerprint".into(), json!(f)),
            None => g.shift_remove("fingerprint"),
        };
    }
}

fn abandon(guest: &mut Value) {
    if let Some(g) = guest.as_object_mut() {
        g.shift_remove("next");
        g.shift_remove("rotate");
    }
}

/// What the agent is asked: the passwords travel under `password`, which the service's log never writes.
fn request(c: &Change) -> Value {
    json!({ "user": c.user, "password": { "old": c.old.as_str(), "new": c.new.as_str() } })
}

fn ask_agent(name: &str, mut params: Value) -> Result<Value, String> {
    let reply = broker::agent(name, METHOD, params.clone(), 60);
    secure::wipe_value(&mut params);
    reply
}

fn update_guest(root: &Path, name: &str, f: impl FnOnce(&mut Value)) -> Result<(), String> {
    let mut saved = load_state(root, name)?;
    f(&mut saved["guest"]);
    state::save(root, name, &saved)
}

pub struct Rotated {
    pub user: String,
    pub auto_logon: bool,
}

/// Gives the running machine `name` a new Windows password.
pub fn rotate(root: &Path, name: &str, ctx: &mut Ctx) -> Result<Rotated, String> {
    let _one = ROTATING.lock().unwrap_or_else(|e| e.into_inner());
    let saved = load_state(root, name)?;
    if !saved["guest"].is_object() {
        return Err(format!("GpuVM doesn't have the Windows password for '{name}'."));
    }
    let change = prepare(&saved["guest"], &secure::protect, &secure::unprotect)?;
    if change.fresh {
        update_guest(root, name, |g| g["next"] = json!(change.sealed))?;
    }
    let print = guest_key(root).map(|k| fingerprint(&k, &change.new));
    match ask_agent(name, request(&change)) {
        Ok(reply) => {
            let at = super::transfer::now();
            update_guest(root, name, |g| commit(g, &change.sealed, print, &at))?;
            if let Some(e) = reply["autoLogonError"].as_str() {
                ctx.warning(&format!("The machine's automatic sign-in couldn't take the new password: {}", crate::core::guest::text(&json!(e), 200)));
            }
            Ok(Rotated { user: change.user, auto_logon: reply["autoLogon"] == json!(true) })
        }
        Err(e) if e.contains("wrong password") => {
            update_guest(root, name, abandon)?;
            Err(format!("The Windows password GpuVM has for '{name}' isn't the account's anymore. Save the right one first."))
        }
        Err(e) if e.contains("unknown method") => Err(format!("The GpuVM agent in '{name}' can't change its password yet. Restart the machine so GpuVM updates its agent, then try again.")),
        Err(e) => Err(e),
    }
}

/// A new copy's first start: its own password, or a warning (never a failure: the machine works with the template's).
pub fn rotate_if_pending(root: &Path, name: &str, ctx: &mut Ctx) {
    if !load_state(root, name).is_ok_and(|s| pending(&s)) {
        return;
    }
    ctx.progress("Giving the machine its own Windows password");
    if let Err(e) = rotate(root, name, ctx) {
        ctx.warning(&format!("Couldn't give the machine its own Windows password: {e}"));
    }
}

/// Whether a copy waiting for its own password can get it now, from what its agent says (sys.info): Windows' first-time
/// setup is done and the person's account is signed in (its profile loaded, so what Windows keeps under the password
/// follows it), or Windows has been up long enough that this account won't sign in on its own.
pub fn ready_for_change(info: &Value, user: &str) -> bool {
    let signed_in = info["user"].as_str().is_some_and(|u| u.rsplit('\\').next().is_some_and(|u| u.eq_ignore_ascii_case(user)));
    info["setupDone"] == json!(true) && (signed_in || info["uptimeSec"].as_u64().is_some_and(|s| s >= UNATTENDED_AFTER_SEC))
}

/// Get-GpuVMGuestPassword: the account and password GpuVM keeps for the machine, for the person in the app only.
pub fn get(args: &Args, _: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name"])?;
    let name = name_arg(args, "Name")?;
    let root = crate::core::paths::default_root()?;
    let saved = load_state(&root, name)?;
    let guest = &saved["guest"];
    let (Some(user), Some(sealed)) = (guest["user"].as_str(), guest["password"].as_str()) else {
        return Err(format!("GpuVM doesn't have the Windows password for '{name}'."));
    };
    Ok(vec![json!({ "name": name, "user": user, "password": secure::unprotect(sealed)? })])
}

/// Reset-GpuVMGuestPassword: a new Windows password for the running machine now. The answer never carries it.
/// -IfPending: only for a copy still waiting for its own and ready for it (the app asks as soon as one runs); it never
/// waits, so it answers `rotated: false` while that copy isn't ready.
pub fn reset(args: &Args, ctx: &mut Ctx) -> Result<Vec<Value>, String> {
    only(args, &["Name", "IfPending"])?;
    let name = name_arg(args, "Name")?;
    let root = crate::core::paths::default_root()?;
    let running = power_state(&load_vm(&root, name)?) == "Running";
    if args.get("IfPending").is_some_and(crate::core::json::truthy) {
        let saved = load_state(&root, name)?;
        let user = saved["guest"]["user"].as_str().unwrap_or_default().to_string();
        let ready = running && pending(&saved) && broker::agent(name, "sys.info", json!({}), 10).is_ok_and(|info| ready_for_change(&info, &user));
        if !ready {
            return Ok(vec![json!({ "name": name, "rotated": false })]);
        }
        return Ok(vec![answer(name, &rotate(&root, name, ctx)?)]);
    }
    if !running {
        return Err(format!("Start '{name}' first: its password is changed inside Windows."));
    }
    super::inside::wait_ready(&root, name, ctx, 600, "Waiting for Windows")?;
    ctx.progress("Changing the Windows password");
    Ok(vec![answer(name, &rotate(&root, name, ctx)?)])
}

fn answer(name: &str, done: &Rotated) -> Value {
    json!({ "name": name, "rotated": true, "user": done.user, "autoLogon": done.auto_logon })
}

/// Set-GpuVMGuestCredential's saving: checked against the account first when the machine runs and its agent can
/// check it (the person changed the password inside Windows and tells GpuVM the new one).
pub fn save(root: &Path, name: &str, user: &str, password: &str) -> Result<(), String> {
    if power_state(&load_vm(root, name)?) == "Running" {
        let check = json!({ "user": user, "password": { "check": password } });
        match ask_agent(name, check) {
            Ok(r) if r["valid"] == json!(false) => return Err("The password isn't right for the VM's account.".into()),
            Ok(_) => {}
            Err(e) if e.contains("unknown method") || e.contains("bad_request") || e.contains("local account") => {}
            Err(e) => return Err(format!("Couldn't check the password inside the VM (is it still starting?): {e}")),
        }
    }
    let mut saved = load_state(root, name)?;
    saved["guest"] = record(root, user, password)?;
    state::save(root, name, &saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seal(p: &str) -> Result<String, String> {
        Ok(format!("sealed:{p}"))
    }

    fn open(s: &str) -> Result<String, String> {
        s.strip_prefix("sealed:").map(str::to_string).ok_or_else(|| "The saved password can't be read.".into())
    }

    #[test]
    fn a_copy_starts_with_the_template_s_password_waiting_to_be_replaced() {
        let template = json!({ "user": "gpuvm", "password": "T", "fingerprint": "F", "rotatedAt": "2026-01-01", "next": "N" });
        let guest = for_copy(&template);
        assert_eq!(guest, json!({ "user": "gpuvm", "password": "T", "fingerprint": "F", "rotate": true }));
        assert!(pending(&json!({ "guest": guest })));
        assert!(!pending(&json!({ "guest": guest, "templateUpdate": { "template": "t", "run": "r" } })), "a template's update copy keeps its password");
        assert!(!pending(&json!({ "guest": { "user": "gpuvm", "password": "T" } })));
        assert_eq!(for_copy(&Value::Null), Value::Null);
    }

    #[test]
    fn a_fingerprint_tells_equal_passwords_without_showing_them() {
        let key = [7u8; 32];
        let a = fingerprint(&key, "kT7wQm3ZpX9vRbN4");
        assert_eq!(a, fingerprint(&key, "kT7wQm3ZpX9vRbN4"));
        assert_ne!(a, fingerprint(&key, "kT7wQm3ZpX9vRbN5"));
        assert_ne!(a, fingerprint(&[8u8; 32], "kT7wQm3ZpX9vRbN4"), "another key, another fingerprint");
        assert!(!a.contains("kT7w") && a.len() == 64);
    }

    #[test]
    fn a_record_from_before_fingerprints_is_compared_by_its_password() {
        let key = [3u8; 32];
        let sealed = |p: &str| json!({ "user": "u", "password": secure::protect(p).unwrap() });
        assert_eq!(fingerprint_of(&sealed("one"), Some(&key)), Some(fingerprint(&key, "one")));
        assert_eq!(fingerprint_of(&json!({ "fingerprint": "F" }), None), Some("F".into()));
        assert_eq!(fingerprint_of(&sealed("one"), None), None, "without the key nothing is claimed");
        assert_eq!(fingerprint_of(&json!({ "user": "u" }), Some(&key)), None);
    }

    #[test]
    fn the_source_and_its_copies_are_shared_until_each_has_its_own() {
        let e = |n: &str, fp: Option<&str>, t: Option<&str>| (n.to_string(), fp.map(str::to_string), t.map(str::to_string));
        let names = |v: &[(String, Option<String>, Option<String>)]| {
            let mut n: Vec<String> = shared_among(v).into_iter().collect();
            n.sort();
            n
        };
        // The source "base" made the template; "c1" still has its password, "c2" got its own.
        let list = [e("base", Some("A"), None), e("c1", Some("A"), Some("A")), e("c2", Some("B"), Some("A")), e("solo", Some("C"), None)];
        assert_eq!(names(&list), ["base", "c1"]);
        // Every copy has its own: the source isn't shared any more.
        assert_eq!(names(&[e("base", Some("A"), None), e("c1", Some("B"), Some("A"))]), Vec::<String>::new());
        // A copy whose template still has its password is shared with it, even alone.
        assert_eq!(names(&[e("c1", Some("A"), Some("A"))]), ["c1"]);
        // Unknown fingerprints never claim anything.
        assert_eq!(names(&[e("a", None, None), e("b", None, None)]), Vec::<String>::new());
    }

    #[test]
    fn a_saved_record_carries_its_fingerprint_and_never_the_password() {
        let root = std::env::temp_dir().join(format!("gpuvm-guestkey-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let r = record(&root, "gpuvm", "Secret-Pass-123").unwrap();
        assert!(!r.to_string().contains("Secret-Pass-123"));
        assert_eq!(r["owner"], json!(crate::win::own_sid().unwrap()), "who can open it");
        assert_eq!(secure::unprotect(r["password"].as_str().unwrap()).unwrap(), "Secret-Pass-123");
        let again = record(&root, "gpuvm", "Secret-Pass-123").unwrap();
        assert_eq!(r["fingerprint"], again["fingerprint"], "the same key is kept");
        let key_file = std::fs::read_to_string(root.join(KEY_FILE)).unwrap();
        assert!(secure::unprotect(&key_file).is_ok(), "the key is sealed");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_copy_changes_once_windows_is_set_up_and_the_account_is_in_or_after_a_while() {
        let info = |user: Value, up: u64, done: bool| json!({ "user": user, "uptimeSec": up, "setupDone": done });
        assert!(ready_for_change(&info(json!(r"WIN-1\gpuvm"), 40, true), "gpuvm"));
        assert!(!ready_for_change(&info(json!(r"WIN-1\gpuvm"), 40, false), "gpuvm"), "first-time setup still running");
        assert!(!ready_for_change(&info(json!("agent"), 40, true), "gpuvm"));
        assert!(!ready_for_change(&info(Value::Null, 120, true), "gpuvm"));
        assert!(ready_for_change(&info(json!("agent"), UNATTENDED_AFTER_SEC, true), "gpuvm"));
    }

    #[test]
    fn an_interrupted_change_finishes_with_the_password_already_sealed() {
        let fresh = prepare(&json!({ "user": "gpuvm", "password": "sealed:old" }), &seal, &open).unwrap();
        assert!(fresh.fresh && fresh.old.as_str() == "old" && fresh.new.len() == 32 && fresh.sealed == format!("sealed:{}", fresh.new.as_str()));
        let again = prepare(&json!({ "user": "gpuvm", "password": "sealed:old", "next": fresh.sealed }), &seal, &open).unwrap();
        assert!(!again.fresh);
        assert_eq!(again.new, fresh.new);
        let unreadable = prepare(&json!({ "user": "gpuvm", "password": "sealed:old", "next": "garbage" }), &seal, &open).unwrap();
        assert!(unreadable.fresh && unreadable.new != fresh.new);
        assert!(prepare(&json!({ "password": "sealed:old" }), &seal, &open).is_err());
        assert!(prepare(&json!({ "user": "gpuvm", "password": "garbage" }), &seal, &open).is_err());
    }

    #[test]
    fn each_change_makes_a_different_password() {
        let guest = json!({ "user": "gpuvm", "password": "sealed:old" });
        let a = prepare(&guest, &seal, &open).unwrap().new;
        let b = prepare(&guest, &seal, &open).unwrap().new;
        assert_ne!(a, b);
    }

    #[test]
    fn a_finished_change_keeps_only_the_new_sealed_password() {
        let mut guest = json!({ "user": "gpuvm", "password": "sealed:old", "fingerprint": "OLD", "next": "sealed:new", "rotate": true });
        commit(&mut guest, "sealed:new", Some("NEW".into()), "2026-11-29T00:00:00");
        assert_eq!(guest, json!({ "user": "gpuvm", "password": "sealed:new", "fingerprint": "NEW", "rotatedAt": "2026-11-29T00:00:00" }));
        let mut keyless = json!({ "user": "gpuvm", "password": "sealed:old", "fingerprint": "OLD" });
        commit(&mut keyless, "sealed:new", None, "t");
        assert!(keyless.get("fingerprint").is_none(), "an old fingerprint never stays with a new password");
        let mut wrong = json!({ "user": "gpuvm", "password": "sealed:old", "next": "sealed:new", "rotate": true });
        abandon(&mut wrong);
        assert_eq!(wrong, json!({ "user": "gpuvm", "password": "sealed:old" }));
    }

    #[test]
    fn the_request_keeps_both_passwords_under_the_key_logs_hide() {
        let c = Change { user: "gpuvm".into(), old: Zeroizing::new("OLD-secret".into()), new: Zeroizing::new("NEW-secret".into()), sealed: String::new(), fresh: true };
        let r = request(&c);
        assert_eq!(r.as_object().unwrap().keys().collect::<Vec<_>>(), ["user", "password"]);
        assert_eq!(r["password"], json!({ "old": "OLD-secret", "new": "NEW-secret" }));
    }

    #[test]
    fn a_new_password_s_answer_never_carries_it() {
        let a = answer("w", &Rotated { user: "gpuvm".into(), auto_logon: true });
        assert_eq!(a, json!({ "name": "w", "rotated": true, "user": "gpuvm", "autoLogon": true }));
    }

    #[test]
    fn the_real_password_seal_reads_back() {
        let p = secure::windows_password();
        let sealed = secure::protect(&p).unwrap();
        assert!(!sealed.contains(&p));
        assert_eq!(secure::unprotect(&sealed).unwrap(), p);
        let c = prepare(&json!({ "user": "gpuvm", "password": sealed }), &secure::protect, &secure::unprotect).unwrap();
        assert_eq!(c.old.as_str(), p);
        assert_eq!(secure::unprotect(&c.sealed).unwrap(), c.new.as_str());
    }
}

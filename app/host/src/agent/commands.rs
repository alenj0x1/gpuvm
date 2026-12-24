// The agent broker's commands: what each takes, who may send it, and what it does. `command` checks the arguments and
// the machine's lock; every function here checks who is asking.

use super::*;

type Answer = Result<Value, CmdError>;

/// A command's arguments, already known to be ones it takes.
struct Params<'a>(&'a Map<String, Value>);

impl<'a> Params<'a> {
    fn s(&self, key: &str) -> Option<&'a str> {
        self.0.get(key).and_then(Value::as_str).filter(|v| !v.is_empty())
    }

    fn need(&self, key: &str) -> Result<&'a str, CmdError> {
        need(self.s(key), key)
    }

    fn flag(&self, key: &str) -> bool {
        self.0.get(key) == Some(&json!(true))
    }

    fn yes_or_no(&self, key: &str) -> Result<bool, CmdError> {
        self.0.get(key).and_then(Value::as_bool).ok_or_else(|| refused("bad_request", format!("{key} (true or false) is required.")))
    }

    fn number(&self, key: &str) -> Option<u64> {
        self.0.get(key).and_then(Value::as_u64)
    }
}

struct Command {
    name: &'static str,
    takes: &'static [&'static str],
    run: fn(&Params, &mut Ctx) -> Answer,
}

const fn cmd(name: &'static str, takes: &'static [&'static str], run: fn(&Params, &mut Ctx) -> Answer) -> Command {
    Command { name, takes, run }
}

const COMMANDS: &[Command] = &[
    cmd("Get-GpuVMAgent", &["Name"], list_agents),
    cmd("Get-GpuVMAgentBroker", &[], broker_state),
    cmd("Invoke-GpuVMAgent", &["Name", "Method", "Params", "TimeoutSec", "Connection", "Blob", "Note", "Intent"], run_in_agent),
    cmd("Connect-GpuVMAgentClient", &["Client"], connect),
    cmd("Register-GpuVMAgentPipe", &["Connection"], register_pipe),
    cmd("Disconnect-GpuVMAgentClient", &["Connection"], disconnect),
    cmd("Get-GpuVMAgentClient", &["Connection"], list_clients),
    cmd("Get-GpuVMAgentCapture", &["Connection", "Action"], capture),
    cmd("Lock-GpuVMAgent", &["Name", "Connection", "Task", "Approval"], take),
    cmd("Unlock-GpuVMAgent", &["Name", "Connection"], release),
    cmd("Request-GpuVMHuman", &["Name", "Connection", "Message"], call_person),
    cmd("Suspend-GpuVMAgent", &["Name", "Connection", "Reason", "Message"], pause),
    cmd("Resume-GpuVMAgent", &["Name", "Connection"], resume),
    cmd("Stop-GpuVMAgentClient", &["Connection", "All"], stop_clients),
    cmd("New-GpuVMAgentRequest", &["Name", "Connection", "Kind", "Title", "Reason", "TimeoutSec", "Path", "SizeBytes", "Files"], ask),
    cmd("Get-GpuVMAgentRequest", &["Id"], list_requests),
    cmd("Resolve-GpuVMAgentRequest", &["Id", "Allow", "ForTask"], answer_request),
    cmd("Revoke-GpuVMAgentRequest", &["Id", "Connection"], withdraw_request),
    cmd("New-GpuVMAgentOffer", &["Name", "Path", "Note", "Connection"], offer_file),
    cmd("Get-GpuVMAgentOffer", &["Id", "Name"], list_offers),
    cmd("Resolve-GpuVMAgentOffer", &["Id", "Accept"], answer_offer),
    cmd("Wait-GpuVMAgentActivity", &["After", "TimeoutMs"], wait_activity),
    cmd("Get-GpuVMAgentHistory", &["Limit"], history),
    cmd("Get-GpuVMAgentSettings", &[], settings),
    cmd("Set-GpuVMAgentSettings", &["MaxSteps", "MaxMinutes", "ApprovalTimeoutSec"], change_limits),
    cmd("Set-GpuVMAgentClient", &["Name", "ClientApprovals"], change_client),
    cmd("Set-GpuVMAgentSecret", &["VmId", "Secret"], store_agent_secret),
    cmd("Remove-GpuVMAgentRegistration", &["VmId"], forget_agent),
];

pub fn is_command(name: &str) -> bool {
    COMMANDS.iter().any(|c| c.name == name)
}

pub fn command(name: &str, args: &Value, ctx: &mut Ctx) -> Answer {
    let empty = Map::new();
    let args = match args {
        Value::Object(o) => o,
        Value::Null => &empty,
        _ => return err("bad_request", "Arguments must be an object."),
    };
    let Some(command) = COMMANDS.iter().find(|c| c.name == name) else { return err("bad_request", format!("Unknown command {name}")) };
    if let Some(key) = args.keys().find(|k| !command.takes.contains(&k.as_str())) {
        return err("bad_request", format!("Argument not allowed: {key}"));
    }
    if let Some((root, machine)) = locked_target(name, args) {
        if acts_for_agent(ctx) && crate::lockgate::hidden_from_agents(&root, &machine) {
            let r = crate::lockgate::no_agent_machine(&machine);
            return err(r.code, r.message);
        }
        return err(crate::core::vault::outside::LOCKED, crate::core::vault::outside::locked_message(&machine));
    }
    (command.run)(&Params(args), ctx)
}

fn refused(code: &str, message: impl Into<String>) -> CmdError {
    CmdError { code: code.into(), message: message.into() }
}

fn list_agents(a: &Params, ctx: &mut Ctx) -> Answer {
    Ok(get_agents(a.s("Name"), acts_for_agent(ctx)))
}

fn broker_state(_a: &Params, _ctx: &mut Ctx) -> Answer {
    let mut v = lock(&broker().listener).clone();
    v["connected"] = json!(lock(&broker().conns).len());
    v["serviceId"] = json!(hv::fmt_guid(SERVICE_ID));
    Ok(v)
}

fn run_in_agent(a: &Params, ctx: &mut Ctx) -> Answer {
    invoke(a.0, ctx)
}

fn connect(a: &Params, ctx: &mut Ctx) -> Answer {
    if !ctx.admin {
        ctx.agent_pipe = true;
        mark_agent_pid(ctx.pid);
    }
    connect_client(a.0.get("Client").unwrap_or(&Value::Null), ctx)
}

fn register_pipe(a: &Params, ctx: &mut Ctx) -> Answer {
    if ctx.admin {
        return err("denied", "The service's own pipe isn't an agent's.");
    }
    ctx.agent_pipe = true;
    mark_agent_pid(ctx.pid);
    if let Some(c) = a.s("Connection") {
        own_client(c, ctx)?;
    }
    Ok(json!({ "agent": true }))
}

fn disconnect(a: &Params, ctx: &mut Ctx) -> Answer {
    let id = a.need("Connection")?;
    own_client(id, ctx)?;
    disconnect_client(id);
    ctx.owned.retain(|c| c != id);
    Ok(json!({}))
}

fn list_clients(a: &Params, ctx: &mut Ctx) -> Answer {
    match own_scope(ctx) {
        None => Ok(get_clients(a.s("Connection"))),
        Some(own) => match a.s("Connection") {
            Some(c) if own.iter().any(|o| o == c) => Ok(get_clients(Some(c))),
            Some(_) => err("not_found", "Unknown agent connection."),
            None => Ok(Value::Array(own.iter().filter_map(|c| get_clients(Some(c)).as_array().and_then(|a| a.first().cloned())).collect())),
        },
    }
}

fn capture(a: &Params, ctx: &mut Ctx) -> Answer {
    let id = a.need("Connection")?;
    if own_scope(ctx).is_some_and(|own| !own.iter().any(|o| o == id)) {
        return err("not_found", "Unknown agent connection.");
    }
    let action = a.number("Action").ok_or_else(|| refused("bad_request", "Action is required."))?;
    let clients = lock(&broker().clients);
    let c = clients.get(id).ok_or_else(|| refused("not_found", "Unknown agent connection."))?;
    let (_, format, data) = c.captures.iter().find(|(a, _, _)| *a == action)
        .ok_or_else(|| refused("not_found", "That screenshot is no longer kept."))?;
    Ok(json!({ "action": action, "format": format, "data": wire::base64(data) }))
}

// A session's own machine and connection.
fn session<'a>(a: &Params<'a>, ctx: &Ctx) -> Result<(&'a str, &'a str), CmdError> {
    let (name, id) = (a.need("Name")?, a.need("Connection")?);
    own_client(id, ctx)?;
    Ok((name, id))
}

fn machine_named(name: &str) -> Result<Reg, CmdError> {
    let reg = find_reg(name)?;
    let _ = owner_of_name(&reg.name);
    Ok(reg)
}

fn take(a: &Params, ctx: &mut Ctx) -> Answer {
    let (name, id) = session(a, ctx)?;
    if lock(&broker().clients).get(id).is_some_and(|c| c.killed) {
        return err("killed", "The person stopped this agent session.");
    }
    let reg = machine_named(name)?;
    let elsewhere = lock(&broker().machines).get(&reg.vm_id).and_then(|m| m.taken_by.as_deref()).is_some_and(|h| h != id);
    if ctx.is_agent_side() && !elsewhere {
        person_allowed_taking(&reg, id, a.s("Approval").unwrap_or(""))?;
    }
    // Clients are always locked before the machines, and never while they are.
    {
        let mut machines = lock(&broker().machines);
        let m = machines.entry(reg.vm_id.clone()).or_default();
        if m.taken_by.as_deref().is_some_and(|other| other != id) {
            return err("taken", format!("'{}' is in use by another agent session.", reg.name));
        }
        m.taken_by = Some(id.to_string());
    }
    if let Some(c) = lock(&broker().clients).get_mut(id) {
        if let Some(task) = a.s("Task") {
            c.task = Some(clean(task, 300));
        }
        if !c.machines.contains(&reg.name) {
            c.machines.push(reg.name.clone());
        }
    }
    vm_log(&reg, json!({ "event": "taken", "connection": id }));
    Ok(json!({ "name": reg.name, "connection": id }))
}

// One of the person's machines is taken only once the person allowed it: text a model read must not reach their other
// machines. A machine the session made, or was allowed before, needs no new approval; an approval is used once.
fn person_allowed_taking(reg: &Reg, id: &str, approval: &str) -> Result<(), CmdError> {
    let made_here = lock(&broker().made).get(&reg.vm_id).is_some_and(|c| c == id);
    if made_here || lock(&broker().clients).get(id).is_some_and(|c| c.takes.contains(&reg.vm_id)) {
        return Ok(());
    }
    let used = lock(&broker().requests).iter_mut()
        .find(|r| r.id == approval && r.connection == id && r.kind == "take" && r.vm_id == reg.vm_id && r.state == "allowed" && !r.used)
        .map(|r| r.used = true);
    if used.is_none() {
        return err("needs_approval", format!("Taking '{}' needs the person's approval: ask with New-GpuVMAgentRequest -Kind take.", reg.name));
    }
    if let Some(c) = lock(&broker().clients).get_mut(id) {
        c.takes.push(reg.vm_id.clone());
    }
    Ok(())
}

fn release(a: &Params, ctx: &mut Ctx) -> Answer {
    let (name, id) = session(a, ctx)?;
    let reg = machine_named(name)?;
    let mut machines = lock(&broker().machines);
    let m = machines.entry(reg.vm_id.clone()).or_default();
    if m.taken_by.as_deref() == Some(id) {
        m.taken_by = None;
        if m.paused.as_ref().is_some_and(|p| p["by"] == "agent" && p["connection"].as_str() == Some(id)) {
            m.paused = None;
        }
        drop(machines);
        end_task_grants(|r| r.connection == id && r.vm_id == reg.vm_id);
    }
    Ok(json!({}))
}

fn call_person(a: &Params, ctx: &mut Ctx) -> Answer {
    let (name, id) = session(a, ctx)?;
    let reg = machine_named(name)?;
    let message = clean(a.s("Message").unwrap_or(""), 500);
    let request = wire::hex(&wire::random::<8>());
    {
        let mut machines = lock(&broker().machines);
        let m = machines.entry(reg.vm_id.clone()).or_default();
        if m.taken_by.as_deref() != Some(id) {
            return err("not_taken", format!("Take '{}' first.", reg.name));
        }
        m.paused = Some(json!({ "by": "agent", "reason": "human", "message": message, "requestId": request, "since": now_ms(), "connection": id }));
    }
    vm_log(&reg, json!({ "event": "paused", "by": "agent", "connection": id, "message": message }));
    Ok(json!({ "requestId": request }))
}

fn pause(a: &Params, ctx: &mut Ctx) -> Answer {
    let reason = control_reason(a, ctx)?;
    let regs = targets(a.s("Name"), a.s("Connection"))?;
    for reg in &regs {
        let message = clean(a.s("Message").unwrap_or(""), 500);
        lock(&broker().machines).entry(reg.vm_id.clone()).or_default().paused =
            Some(json!({ "by": "person", "reason": reason, "message": message, "since": now_ms() }));
        if let Some(c) = conn_of(&reg.vm_id) {
            c.cancel_where("paused", "The person took control of this machine.", |p| p.client.is_some());
        }
        vm_log(reg, json!({ "event": "paused", "by": "person", "reason": reason, "via": ctx.label() }));
        if reason == "control" {
            let holder = lock(&broker().machines).get(&reg.vm_id).and_then(|m| m.taken_by.clone());
            if let Some(h) = holder {
                if let Some(c) = lock(&broker().clients).get_mut(&h) {
                    c.controls += 1;
                }
            }
        }
    }
    Ok(names_of(&regs))
}

fn resume(a: &Params, ctx: &mut Ctx) -> Answer {
    control_reason(a, ctx)?;
    let mut regs = targets(a.s("Name"), a.s("Connection"))?;
    // By session alone, Resume never gives back a machine the person took; that one is resumed by its Name.
    if a.s("Name").is_none() {
        let machines = lock(&broker().machines);
        regs.retain(|r| machines.get(&r.vm_id).and_then(|m| m.paused.as_ref()).is_none_or(|p| p["by"] != "person"));
    }
    for reg in &regs {
        {
            let mut machines = lock(&broker().machines);
            let m = machines.entry(reg.vm_id.clone()).or_default();
            m.paused = None;
            m.resumed_at = Some(now_ms());
        }
        vm_log(reg, json!({ "event": "resumed", "via": ctx.label() }));
    }
    Ok(names_of(&regs))
}

fn control_reason<'a>(a: &Params<'a>, ctx: &Ctx) -> Result<&'a str, CmdError> {
    person_only(ctx, "take or give back control")?;
    let reason = a.s("Reason").unwrap_or("person");
    if !["person", "control"].contains(&reason) {
        return err("bad_request", "Reason is person or control.");
    }
    Ok(reason)
}

fn names_of(regs: &[Reg]) -> Value {
    Value::Array(regs.iter().map(|r| json!({ "name": r.name })).collect())
}

fn stop_clients(a: &Params, ctx: &mut Ctx) -> Answer {
    person_only(ctx, "stop agent sessions")?;
    let target = a.s("Connection");
    let all = a.flag("All") || target == Some("*");
    if !all && target.is_none() {
        return err("bad_request", "Connection (an id or \"*\") is required.");
    }
    let stopped: Vec<String> = {
        let mut clients = lock(&broker().clients);
        clients.iter_mut().filter(|(id, _)| all || Some(id.as_str()) == target).map(|(id, c)| {
            c.killed = true;
            c.ended = Some("stopped");
            id.clone()
        }).collect()
    };
    for id in &stopped {
        release_and_cancel(id, "killed", "The person stopped this agent session.");
    }
    Ok(json!({ "stopped": stopped }))
}

fn ask(a: &Params, ctx: &mut Ctx) -> Answer {
    new_request(a.0, ctx)
}

fn list_requests(a: &Params, ctx: &mut Ctx) -> Answer {
    let mut list = lock(&broker().requests);
    expire(&mut list);
    let own = own_scope(ctx);
    Ok(Value::Array(list.iter().filter(|r| a.s("Id").is_none_or(|id| r.id == id) && own.as_ref().is_none_or(|o| o.contains(&r.connection)))
        .map(Request::to_json).collect()))
}

fn answer_request(a: &Params, ctx: &mut Ctx) -> Answer {
    person_only(ctx, "answer what an agent asks for")?;
    let id = a.need("Id")?;
    let allow = a.yes_or_no("Allow")?;
    let mut list = lock(&broker().requests);
    expire(&mut list);
    let r = list.iter_mut().find(|r| r.id == id).ok_or_else(|| refused("not_found", "No such request."))?;
    if r.state != "pending" {
        return err("bad_request", format!("This request is already {}.", r.state));
    }
    r.state = if allow { "allowed" } else { "denied" }.into();
    r.for_task = allow && a.flag("ForTask") && r.kind != "send";
    r.resolved = Some(now_ms());
    let out = r.to_json();
    let (vm, kind, state) = (r.vm_id.clone(), r.kind.clone(), r.state.clone());
    drop(list);
    if let Some(reg) = reg_by_id(&vm) {
        vm_log(&reg, json!({ "event": "request_resolved", "id": id, "kind": kind, "state": state, "via": ctx.label() }));
    }
    Ok(out)
}

fn withdraw_request(a: &Params, ctx: &mut Ctx) -> Answer {
    let (id, conn) = (a.need("Id")?, a.need("Connection")?);
    own_client(conn, ctx)?;
    {
        let mut list = lock(&broker().requests);
        expire(&mut list);
        if let Some(r) = list.iter_mut().find(|r| r.id == id) {
            if r.connection != conn {
                return err("denied", "Only the session that asked can withdraw a request.");
            }
            if r.state != "pending" {
                return err("bad_request", format!("This request is already {}.", r.state));
            }
            r.state = "withdrawn".into();
            r.resolved = Some(now_ms());
            let (out, vm) = (r.to_json(), r.vm_id.clone());
            drop(list);
            if let Some(reg) = reg_by_id(&vm) {
                vm_log(&reg, json!({ "event": "request_withdrawn", "id": id, "connection": conn }));
            }
            return Ok(out);
        }
    }
    let mut machines = lock(&broker().machines);
    let found = machines.iter_mut().find(|(_, m)| m.paused.as_ref().is_some_and(|p| p["requestId"].as_str() == Some(id)));
    let Some((vm, m)) = found else {
        return err("not_found", "No such request is waiting.");
    };
    let p = m.paused.as_ref().cloned().unwrap_or_default();
    if p["by"] != "agent" || p["reason"] != "human" || p["connection"].as_str() != Some(conn) {
        return err("denied", "Only the session that asked can withdraw a request.");
    }
    m.paused = None;
    m.resumed_at = Some(now_ms());
    let vm = vm.clone();
    drop(machines);
    if let Some(reg) = reg_by_id(&vm) {
        vm_log(&reg, json!({ "event": "resumed", "via": "request_withdrawn", "id": id, "connection": conn }));
    }
    Ok(json!({ "id": id, "state": "withdrawn", "resumed": true }))
}

fn offer_file(a: &Params, ctx: &mut Ctx) -> Answer {
    let (name, path) = (a.need("Name")?, a.need("Path")?);
    new_offer(name, path, a.s("Note").unwrap_or(""), a.s("Connection"), ctx)
}

fn list_offers(a: &Params, ctx: &mut Ctx) -> Answer {
    let regs = registrations();
    let filter_vm = a.s("Name").map(|n| reg_by_name(n).map(|r| r.vm_id).unwrap_or_default());
    let mut offers = lock(&broker().offers);
    expire_offers(offers.iter_mut());
    let own = own_scope(ctx);
    let list: Vec<Value> = offers.iter()
        .filter(|o| a.s("Id").is_none_or(|id| o.id == id) && filter_vm.as_ref().is_none_or(|vm| &o.vm_id == vm)
            && own.as_ref().is_none_or(|own| o.client.as_ref().is_some_and(|c| own.contains(c))))
        .map(|o| o.to_json(&regs.iter().find(|r| r.vm_id == o.vm_id).map(|r| r.name.clone()).unwrap_or_default()))
        .collect();
    Ok(Value::Array(list))
}

fn answer_offer(a: &Params, ctx: &mut Ctx) -> Answer {
    person_only(ctx, "approve files leaving a machine")?;
    let id = a.need("Id")?;
    let accept = a.yes_or_no("Accept")?;
    crate::offer::resolve(id, accept, ctx)
}

fn settings(_a: &Params, _ctx: &mut Ctx) -> Answer {
    Ok(settings_json())
}

fn change_limits(a: &Params, ctx: &mut Ctx) -> Answer {
    change_settings(ctx, |data| {
        for (key, field, min, max) in [("MaxSteps", "maxSteps", 0, 100_000u64), ("MaxMinutes", "maxMinutes", 0, 24 * 60), ("ApprovalTimeoutSec", "approvalTimeoutSec", MIN_APPROVAL_SEC, 24 * 3600)] {
            if let Some(v) = a.0.get(key) {
                let n = v.as_u64().filter(|n| (min..=max).contains(n)).ok_or_else(|| refused("bad_request", format!("{key} must be {min} to {max}.")))?;
                data[field] = json!(n);
            }
        }
        Ok(())
    })
}

fn change_client(a: &Params, ctx: &mut Ctx) -> Answer {
    change_settings(ctx, |data| {
        let name = clean(a.need("Name")?, 64);
        let on = a.yes_or_no("ClientApprovals")?;
        if !data["clients"].is_object() {
            data["clients"] = json!({});
        }
        data["clients"][name] = json!({ "clientApprovals": on });
        Ok(())
    })
}

fn change_settings(ctx: &Ctx, change: impl FnOnce(&mut Value) -> Result<(), CmdError>) -> Answer {
    person_only(ctx, "change the agents' settings")?;
    let mut data = read_settings();
    if !data.is_object() {
        data = json!({});
    }
    change(&mut data)?;
    write_settings(&data).map_err(|e| refused("internal", e))?;
    Ok(settings_json())
}

fn wait_activity(a: &Params, ctx: &mut Ctx) -> Answer {
    person_only(ctx, "follow what agents do")?;
    let after = a.number("After").unwrap_or(0);
    let ms = a.number("TimeoutMs").unwrap_or(10_000).min(crate::agent_log::WAIT_MAX_MS);
    Ok(crate::agent_log::wait(after, Duration::from_millis(ms)))
}

fn history(a: &Params, ctx: &mut Ctx) -> Answer {
    person_only(ctx, "read the agents' history")?;
    Ok(json!({ "sessions": crate::agent_log::read(a.number("Limit").unwrap_or(200).clamp(1, 1000) as usize) }))
}

fn store_agent_secret(a: &Params, ctx: &mut Ctx) -> Answer {
    if !ctx.admin {
        return err("denied", "Only the GpuVM service stores agent secrets.");
    }
    let vm = a.need("VmId")?;
    let vm_id = hv::parse_guid(vm).map(hv::fmt_guid).ok_or_else(|| refused("bad_request", "VmId isn't a VM id."))?;
    let mut secret = wire::unbase64(a.need("Secret")?).ok_or_else(|| refused("bad_request", "Secret must be base64."))?;
    let stored = store_secret(&vm_id, &secret);
    secret.iter_mut().for_each(|b| *b = 0);
    stored.map_err(|e| refused("internal", format!("The agent's secret couldn't be stored: {e}")))?;
    Ok(json!({ "vmId": vm_id }))
}

fn forget_agent(a: &Params, ctx: &mut Ctx) -> Answer {
    if !ctx.admin {
        return err("denied", "Only the GpuVM service removes agent registrations.");
    }
    let vm = a.need("VmId")?;
    // Only a folder named by a VM id: never settings.json or a path the caller made up.
    let vm_id = hv::parse_guid(vm).map(hv::fmt_guid).ok_or_else(|| refused("bad_request", "VmId isn't a VM id."))?;
    let removed = remove_registration(&vm_id).map_err(|e| refused("internal", format!("The agent's registration couldn't be removed: {e}")))?;
    Ok(json!({ "vmId": vm_id, "removed": removed }))
}

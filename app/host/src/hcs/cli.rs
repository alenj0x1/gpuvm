//! `gpuvm-host hcs ...`: drives HCS machines from an elevated shell (labs, diagnostics). Prints one JSON line.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use super::{disk, machine, ops};

const USAGE: &str = "usage: gpuvm-host hcs create <root> <name> <template-layer>|--in-place <memoryMB> <cpus> [--gpu nvidia|intel|default|none] [--service <guid>]...
       gpuvm-host hcs start|state|off|delete <root> <name>
       gpuvm-host hcs write <root> <name> <path-in-guest> <host-file>
       gpuvm-host hcs list <root>
       gpuvm-host hcs install-agent <root> <name> <gpuvm-agent.exe> | clear-agent <root> <name> | repair-off <root> <name>
       gpuvm-host hcs props <root> <name> [<query-json>]
       gpuvm-host hcs ask <machine> <method> [<params-json>] [--blob <file>] [--out <file>] [--timeout <s>]
       gpuvm-host hcs set <root> <name> [--memory-mb <n>] [--cpus <n>] [--gpu nvidia|intel|default] [--isolated true|false]
       gpuvm-host hcs vhd-new <path> --size-gb <n> | --parent <path>
       gpuvm-host hcs vhd-resize <path> <bytes> | vhd-info <path>
       gpuvm-host hcs vhd-convert <source.vhdx> <dest.vhdx>
       gpuvm-host hcs vhd-merge <child.vhdx> | vhd-set-parent <child.vhdx> <parent.vhdx> | vhd-compact <path>
       gpuvm-host hcs pause|resume <root> <name>
       gpuvm-host hcs rename <root> <name> <new-name>
       gpuvm-host hcs disk-add|disk-remove <root> <name> <path.vhdx>
       gpuvm-host hcs gpus | network-delete";

/// Sends one command to the host service's administrative pipe (SYSTEM and administrators only) and reads the reply.
fn admin_pipe(cmd: &str, args: Value) -> Result<Value, String> {
    use std::io::{BufRead, BufReader, Write};
    let pipe = std::fs::OpenOptions::new().read(true).write(true).open(crate::agent_pipe::PIPE)
        .map_err(|e| format!("GpuVM's service pipe: {e} (is the service running, and this shell elevated?)"))?;
    let mut w = &pipe;
    writeln!(w, "{}", json!({ "id": 1, "cmd": cmd, "args": args })).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(&pipe).read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| format!("reply: {e}"))
}

fn ask(args: &[String]) -> Result<Value, String> {
    let machine = arg(args, 1)?;
    let method = arg(args, 2)?;
    let mut params = json!({});
    let (mut blob, mut out, mut timeout) = (None, None, 60u64);
    let mut i = 3;
    if let Some(p) = args.get(3).filter(|a| !a.starts_with("--")) {
        params = serde_json::from_str(p).map_err(|e| format!("params: {e}"))?;
        i = 4;
    }
    while i < args.len() {
        match args[i].as_str() {
            "--blob" => { blob = Some(std::fs::read(arg(args, i + 1)?).map_err(|e| e.to_string())?); i += 2; }
            "--out" => { out = Some(PathBuf::from(arg(args, i + 1)?)); i += 2; }
            "--timeout" => { timeout = arg(args, i + 1)?.parse().map_err(|_| "timeout must be seconds")?; i += 2; }
            _ => return Err(USAGE.into()),
        }
    }
    let mut a = json!({ "Name": machine, "Method": method, "Params": params, "TimeoutSec": timeout });
    if let Some(b) = blob {
        a["Blob"] = json!(crate::wire::base64(&b));
    }
    let reply = admin_pipe("Invoke-GpuVMAgent", a)?;
    if reply["ok"] != json!(true) {
        return Err(format!("{} {}", reply["code"].as_str().unwrap_or(""), reply["error"].as_str().unwrap_or("the service refused the request")));
    }
    // The pipe answers {ok, data: [<the agent's reply>]}: hand back the agent's reply itself.
    let mut inner = reply["data"][0].clone();
    if let Some(path) = out {
        // Small results come inline as base64; larger ones the service leaves in a file of its own.
        let bytes = if let Some(b64) = inner["blob"].as_str() {
            crate::wire::unbase64(b64).ok_or("the reply's blob is not base64")?
        } else if let Some(saved) = inner["blobPath"].as_str() {
            std::fs::read(saved).map_err(|e| format!("{saved}: {e}"))?
        } else {
            return Err("the reply carries no file".into());
        };
        std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        inner["blob"] = json!(format!("saved to {}", path.display()));
    }
    Ok(inner)
}

fn arg(args: &[String], i: usize) -> Result<&str, String> {
    args.get(i).map(String::as_str).ok_or_else(|| USAGE.to_string())
}

pub const NO_GPU: &str = "none";

pub fn gpu_choice(choice: &str, gpus: &[String]) -> Result<Option<String>, String> {
    let vendor = match choice {
        "default" => return Ok(None),
        // A machine without a GPU (a host with none to share, or tests).
        "none" => return Ok(Some(NO_GPU.into())),
        "nvidia" => "VEN_10DE",
        "intel" => "VEN_8086",
        "amd" => "VEN_1002",
        other => return Err(format!("unknown GPU choice {other}")),
    };
    gpus.iter().find(|g| g.to_ascii_uppercase().contains(vendor)).cloned().map(Some).ok_or_else(|| format!("no shareable {choice} GPU"))
}

struct Command {
    name: &'static str,
    run: fn(&[String]) -> Result<Value, String>,
}

const fn cmd(name: &'static str, run: fn(&[String]) -> Result<Value, String>) -> Command {
    Command { name, run }
}

const COMMANDS: &[Command] = &[
    cmd("gpus", |_| Ok(json!({ "gpus": ops::partitionable_gpus() }))),
    cmd("ask", ask),
    cmd("vhd-new", vhd_new),
    cmd("vhd-convert", vhd_convert),
    cmd("vhd-merge", vhd_merge),
    cmd("vhd-set-parent", vhd_set_parent),
    cmd("vhd-compact", vhd_compact),
    cmd("vhd-resize", vhd_resize),
    cmd("vhd-info", vhd_info),
    cmd("endpoint-info", |a| super::net::endpoint_properties(arg(a, 1)?)),
    cmd("network-delete", network_delete),
    cmd("list", list),
    cmd("create", create),
    cmd("set", set),
    cmd("start", start),
    cmd("state", state),
    cmd("off", off),
    cmd("repair-off", repair_off),
    cmd("clear-agent", clear_agent),
    cmd("props", props),
    cmd("pause", |a| pause(a, true)),
    cmd("resume", |a| pause(a, false)),
    cmd("rename", rename),
    cmd("disk-add", disk_add),
    cmd("disk-remove", disk_remove),
    cmd("install-agent", install_agent),
    cmd("delete", delete),
    cmd("write", write),
];

fn run(args: &[String]) -> Result<Value, String> {
    let action = arg(args, 0)?;
    let command = COMMANDS.iter().find(|c| c.name == action).ok_or(USAGE)?;
    (command.run)(args)
}

fn path(args: &[String], i: usize) -> Result<PathBuf, String> {
    arg(args, i).map(PathBuf::from)
}

/// The machine a command names: `<action> <root> <name> ...`.
fn machine_of(args: &[String]) -> Result<machine::Machine, String> {
    machine::load(&path(args, 1)?, arg(args, 2)?)
}

fn vhd_new(args: &[String]) -> Result<Value, String> {
    let path = path(args, 1)?;
    match arg(args, 2)? {
        "--size-gb" => disk::create_dynamic(&path, arg(args, 3)?.parse::<u64>().map_err(|_| "size must be GB")? << 30)?,
        "--parent" => disk::create_differencing(&path, Path::new(arg(args, 3)?))?,
        _ => return Err(USAGE.into()),
    }
    Ok(json!({ "created": path }))
}

fn vhd_convert(args: &[String]) -> Result<Value, String> {
    let (source, dest) = (path(args, 1)?, path(args, 2)?);
    disk::flatten(&source, &dest)?;
    Ok(json!({ "created": dest }))
}

fn vhd_merge(args: &[String]) -> Result<Value, String> {
    let merged = disk::merge_into_parent(Path::new(arg(args, 1)?))?;
    Ok(json!({ "mergedInto": merged.parent, "childLeft": merged.child_left, "relinked": merged.relinked }))
}

fn vhd_set_parent(args: &[String]) -> Result<Value, String> {
    let (child, parent) = (arg(args, 1)?, arg(args, 2)?);
    disk::set_parent(Path::new(child), Path::new(parent))?;
    Ok(json!({ "parent": parent }))
}

fn vhd_compact(args: &[String]) -> Result<Value, String> {
    let path = path(args, 1)?;
    let before = disk::size_of(&path)?.1;
    disk::compact(&path)?;
    Ok(json!({ "before": before, "after": disk::size_of(&path)?.1 }))
}

fn vhd_resize(args: &[String]) -> Result<Value, String> {
    let path = path(args, 1)?;
    disk::resize(&path, arg(args, 2)?.parse().map_err(|_| "size must be bytes")?)?;
    Ok(json!({ "resized": path }))
}

fn vhd_info(args: &[String]) -> Result<Value, String> {
    let path = path(args, 1)?;
    let (size, file) = disk::size_of(&path)?;
    Ok(json!({ "path": path, "size": size, "fileSize": file, "parentPath": disk::parent_of(&path)? }))
}

fn network_delete(_args: &[String]) -> Result<Value, String> {
    super::net::delete_all_networks()?;
    Ok(json!({ "network": "deleted" }))
}

fn list(args: &[String]) -> Result<Value, String> {
    let root = path(args, 1)?;
    Ok(json!({ "machines": machine::list(&root).iter().map(|m| {
        let mut v = m.to_json();
        let state = machine::running(m).and_then(|s| s.state().ok().flatten());
        v["running"] = json!(state.is_some());
        v["paused"] = json!(state.as_deref() == Some("Paused"));
        v["hostAdapter"] = json!(if m.isolated { super::net::isolated_adapter(m.endpoint.as_deref()) } else { Some("vEthernet (GpuVM)".to_string()) });
        v
    }).collect::<Vec<_>>() }))
}

fn create(args: &[String]) -> Result<Value, String> {
    let (root, name) = (path(args, 1)?, arg(args, 2)?);
    let layer = path(args, 3)?;
    let memory: u64 = arg(args, 4)?.parse().map_err(|_| "memoryMB must be a number")?;
    let cpus: u32 = arg(args, 5)?.parse().map_err(|_| "cpus must be a number")?;
    let (mut gpu, mut services, mut own) = (None, Vec::new(), false);
    let mut i = 6;
    while i < args.len() {
        match args[i].as_str() {
            "--gpu" => { gpu = gpu_choice(arg(args, i + 1)?, &ops::partitionable_gpus())?; i += 2; }
            "--service" => { services.push(arg(args, i + 1)?.to_string()); i += 2; }
            "--own-disk" => { own = true; i += 1; }
            _ => return Err(USAGE.into()),
        }
    }
    // "--in-place" instead of a layer: the disk.vhdx already in the machine's folder.
    let source = if layer.as_os_str() == "--in-place" {
        machine::DiskSource::InPlace
    } else if own {
        machine::DiskSource::Own(&layer)
    } else {
        machine::DiskSource::Template(&layer)
    };
    let m = machine::create_from(&root, name, source, memory, cpus, gpu, services)?;
    Ok(m.to_json())
}

fn set(args: &[String]) -> Result<Value, String> {
    let mut m = machine_of(args)?;
    if machine::running(&m).is_some() {
        return Err(format!("{} is running; its settings change with it off", m.name));
    }
    let (mut memory, mut cpus, mut gpu, mut isolated) = (None, None, None, None);
    let mut i = 3;
    while i < args.len() {
        match args[i].as_str() {
            "--memory-mb" => { memory = Some(arg(args, i + 1)?.parse().map_err(|_| "memory must be MB")?); i += 2; }
            "--cpus" => { cpus = Some(arg(args, i + 1)?.parse().map_err(|_| "cpus must be a number")?); i += 2; }
            "--gpu" => { gpu = Some(gpu_choice(arg(args, i + 1)?, &ops::partitionable_gpus())?); i += 2; }
            "--isolated" => {
                isolated = Some(match arg(args, i + 1)? {
                    "true" => true,
                    "false" => false,
                    other => return Err(format!("--isolated is true or false, not {other}")),
                });
                i += 2;
            }
            _ => return Err(USAGE.into()),
        }
    }
    if let Some(w) = machine::set(&mut m, memory, cpus, gpu, isolated)? {
        eprintln!("{w}");
    }
    Ok(m.to_json())
}

fn start(args: &[String]) -> Result<Value, String> {
    let mut m = machine_of(args)?;
    let t = std::time::Instant::now();
    let started = machine::start(&mut m)?;
    let props = started.system.properties().unwrap_or(Value::Null);
    Ok(json!({ "started": true, "ms": t.elapsed().as_millis() as u64, "gpu": started.gpu.err().unwrap_or_else(|| "shared".into()),
        "runtimeId": props["RuntimeId"], "endpoint": started.endpoint.id, "isolated": m.isolated, "ip": m.ip }))
}

fn state(args: &[String]) -> Result<Value, String> {
    let m = machine_of(args)?;
    let state = ops::System::open(&m.system_id()).ok().and_then(|s| s.state().ok().flatten());
    Ok(json!({ "name": m.name, "state": state.unwrap_or_else(|| "Off".into()) }))
}

fn off(args: &[String]) -> Result<Value, String> {
    let mut m = machine_of(args)?;
    machine::power_off(&mut m)?;
    Ok(json!({ "off": true }))
}

fn repair_off(args: &[String]) -> Result<Value, String> {
    let mut m = machine_of(args)?;
    if machine::running(&m).is_some() {
        return Err(format!("{} is running; its boot configuration changes with it off", m.name));
    }
    let t = std::time::Instant::now();
    let changed = machine::boot_without_repair(&m)?;
    m.repair_off = true;
    m.save()?;
    Ok(json!({ "changed": changed, "ms": t.elapsed().as_millis() as u64 }))
}

fn clear_agent(args: &[String]) -> Result<Value, String> {
    machine::clear_agent(&machine_of(args)?)?;
    Ok(json!({ "cleared": true }))
}

fn props(args: &[String]) -> Result<Value, String> {
    let m = machine_of(args)?;
    let sys = ops::System::open(&m.system_id()).map_err(|_| format!("{} is off", m.name))?;
    let query: Value = serde_json::from_str(arg(args, 3).unwrap_or(r#"{"PropertyTypes":["Statistics"]}"#)).map_err(|e| format!("query: {e}"))?;
    sys.query(&query).map_err(|e| e.to_string())
}

fn pause(args: &[String], paused: bool) -> Result<Value, String> {
    machine::pause(&machine_of(args)?, paused)?;
    Ok(json!({ "paused": paused }))
}

fn rename(args: &[String]) -> Result<Value, String> {
    let m = machine::rename(&path(args, 1)?, arg(args, 2)?, arg(args, 3)?)?;
    Ok(m.to_json())
}

fn disk_add(args: &[String]) -> Result<Value, String> {
    let mut m = machine_of(args)?;
    let slot = machine::attach_disk(&mut m, Path::new(arg(args, 3)?))?;
    Ok(json!({ "slot": slot }))
}

fn disk_remove(args: &[String]) -> Result<Value, String> {
    let mut m = machine_of(args)?;
    machine::detach_disk(&mut m, Path::new(arg(args, 3)?))?;
    Ok(json!({ "removed": true }))
}

fn install_agent(args: &[String]) -> Result<Value, String> {
    let mut m = machine_of(args)?;
    let t = std::time::Instant::now();
    let vm_id = machine::install_agent(&mut m, Path::new(arg(args, 3)?))?;
    Ok(json!({ "vmId": vm_id, "ms": t.elapsed().as_millis() as u64 }))
}

fn delete(args: &[String]) -> Result<Value, String> {
    machine::delete(&machine_of(args)?)?;
    Ok(json!({ "deleted": true }))
}

fn write(args: &[String]) -> Result<Value, String> {
    let m = machine_of(args)?;
    if machine::running(&m).is_some() {
        return Err(format!("{} is running; offline writes need it off", m.name));
    }
    let inside = Path::new(arg(args, 3)?);
    let bytes = std::fs::read(arg(args, 4)?).map_err(|e| format!("read {}: {e}", arg(args, 4).unwrap_or("")))?;
    let attached = disk::attach(&m.disk(), false)?;
    let volume = attached.windows_volume(Duration::from_secs(15)).ok_or("no Windows volume on the machine's disk")?;
    machine::write_offline(Path::new(&volume), inside, &bytes)?;
    Ok(json!({ "written": inside, "bytes": bytes.len() }))
}

pub fn main(args: &[String]) -> Result<(), String> {
    let out = match run(args) {
        Ok(v) => json!({ "ok": true, "result": v }),
        Err(e) => json!({ "ok": false, "error": e }),
    };
    println!("{out}");
    if out["ok"] == json!(true) { Ok(()) } else { Err(out["error"].as_str().unwrap_or("failed").to_string()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_choice_matches_vendor_ids() {
        let gpus = vec![r"\\?\PCI#VEN_10DE&DEV_2882#x".to_string(), r"\\?\PCI#VEN_8086&DEV_4692#y".to_string()];
        assert_eq!(gpu_choice("nvidia", &gpus).unwrap().unwrap(), gpus[0]);
        assert_eq!(gpu_choice("intel", &gpus).unwrap().unwrap(), gpus[1]);
        assert_eq!(gpu_choice("default", &gpus).unwrap(), None);
        assert_eq!(gpu_choice("none", &gpus).unwrap().as_deref(), Some(NO_GPU));
        assert!(gpu_choice("amd", &gpus).is_err());
        assert!(gpu_choice("x", &gpus).is_err());
    }

    #[test]
    fn unknown_or_short_commands_print_usage() {
        assert!(run(&[]).unwrap_err().starts_with("usage"));
        for short in [&["start"][..], &["start", "root"], &["list"], &["what"], &["vhd-info"], &["vhd-new", "x.vhdx"], &["vhd-new", "x.vhdx", "--what"], &["vhd-convert", "x.vhdx"]] {
            let args: Vec<String> = short.iter().map(|a| a.to_string()).collect();
            assert_eq!(run(&args).unwrap_err(), USAGE, "{short:?}");
        }
    }
}

#[cfg(all(test, feature = "fake-platform"))]
mod machine_commands {
    use super::super::lifecycle_tests::{env, Env};
    use super::*;

    fn hcs(line: &[&str]) -> Result<Value, String> {
        run(&line.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    /// `hcs <action> <root> <name> <more>...`
    fn on(env: &Env, action: &str, name: &str, more: &[&str]) -> Result<Value, String> {
        hcs(&[&[action, env.root.to_str().unwrap(), name], more].concat())
    }

    #[test]
    fn a_machine_is_started_paused_changed_and_deleted() {
        let env = env();
        let m = env.machine("m1", true);
        assert_eq!(on(&env, "state", "m1", &[]).unwrap(), json!({ "name": "m1", "state": "Off" }));
        assert_eq!(on(&env, "props", "m1", &[]).unwrap_err(), "m1 is off");
        let started = on(&env, "start", "m1", &[]).unwrap();
        assert_eq!((&started["started"], &started["isolated"]), (&json!(true), &json!(true)));
        assert_eq!(on(&env, "pause", "m1", &[]).unwrap(), json!({ "paused": true }));
        let listed = hcs(&["list", env.root.to_str().unwrap()]).unwrap();
        assert_eq!((&listed["machines"][0]["name"], &listed["machines"][0]["running"], &listed["machines"][0]["paused"]), (&json!("m1"), &json!(true), &json!(true)));
        assert_eq!(on(&env, "resume", "m1", &[]).unwrap(), json!({ "paused": false }));
        assert_eq!(on(&env, "state", "m1", &[]).unwrap()["state"], "Running");

        // Refused before the options are read, and before any file is.
        assert_eq!(on(&env, "set", "m1", &["--what"]).unwrap_err(), "m1 is running; its settings change with it off");
        assert_eq!(on(&env, "repair-off", "m1", &[]).unwrap_err(), "m1 is running; its boot configuration changes with it off");
        assert_eq!(on(&env, "write", "m1", &[]).unwrap_err(), "m1 is running; offline writes need it off");

        assert_eq!(on(&env, "off", "m1", &[]).unwrap(), json!({ "off": true }));
        let set = on(&env, "set", "m1", &["--memory-mb", "2048", "--cpus", "1", "--gpu", "none", "--isolated", "false"]).unwrap();
        assert_eq!(set, env.load("m1").to_json());
        let now = env.load("m1");
        assert_eq!((now.memory_mb, now.cpus, now.gpu.as_deref(), now.isolated), (2048, 1, Some(NO_GPU), false));
        assert_eq!(on(&env, "delete", "m1", &[]).unwrap(), json!({ "deleted": true }));
        assert!(!m.dir.exists());
        assert_eq!(hcs(&["list", env.root.to_str().unwrap()]).unwrap(), json!({ "machines": [] }));
    }

    #[test]
    fn wrong_options_change_nothing() {
        let env = env();
        let m = env.machine("m1", true);
        for more in [&["--memory-mb", "2048", "--what"][..], &["--cpus"]] {
            assert_eq!(on(&env, "set", "m1", more).unwrap_err(), USAGE);
        }
        assert_eq!(on(&env, "set", "m1", &["--memory-mb", "lots"]).unwrap_err(), "memory must be MB");
        assert_eq!(on(&env, "set", "m1", &["--isolated", "maybe"]).unwrap_err(), "--isolated is true or false, not maybe");
        assert_eq!(env.load("m1").to_json(), m.to_json());

        assert_eq!(on(&env, "create", "m2", &["layer.vhdx", "much", "2"]).unwrap_err(), "memoryMB must be a number");
        assert_eq!(on(&env, "create", "m2", &["layer.vhdx", "2048", "some"]).unwrap_err(), "cpus must be a number");
        assert_eq!(on(&env, "create", "m2", &["layer.vhdx", "2048", "2", "--what"]).unwrap_err(), USAGE);
        assert!(!env.root.join("m2").exists());
        assert_eq!(on(&env, "what", "m1", &[]).unwrap_err(), USAGE);
        assert_eq!(on(&env, "rename", "m1", &[]).unwrap_err(), USAGE);
    }
}

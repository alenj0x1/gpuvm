// Only SYSTEM and elevated administrators may open it: they can already drive any machine, so it grants nothing new.


use std::io::{BufRead, BufReader, Read, Write};

use std::time::Duration;

use serde_json::{json, Value};


use crate::agent;
use crate::server::log;
use crate::win::{client_pid, end_client, failed, new_pipe, wait_client, Handle, SecurityDescriptor};

pub const PIPE: &str = r"\\.\pipe\gpuvm-agent";
const MAX_LINE: u64 = 24 << 20;

fn handle(pipe: &Handle) {
    // Agents are told apart by their process: without it, two of them could pass for the same one.
    let pid = match client_pid(pipe) {
        Ok(pid) => pid,
        Err(e) => {
            log(&format!("agent pipe: {e}"));
            return;
        }
    };
    let file = pipe.as_file();
    let mut out = &*file;
    let mut reader = BufReader::new(&*file);
    let mut ctx = agent::Ctx::new(pipe.raw(), pid, true);
    let mut line = String::new();
    loop {
        line.clear();
        if (&mut reader).take(MAX_LINE).read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut request = serde_json::from_str::<Value>(&line).unwrap_or(Value::Null);
        if let (Some(cmd), Some(args)) = (request["cmd"].as_str().map(str::to_string), request.get_mut("args")) {
            crate::worker::typed_args(&cmd, args);
        }
        let id = request["id"].clone();
        let reply = match request["cmd"].as_str() {
            Some(cmd) if agent::is_command(cmd) => {
                let _busy = crate::server::Busy::quick();
                agent::result_line(&id, agent::command(cmd, &request["args"], &mut ctx))
            }
            _ => json!({ "id": id, "type": "result", "ok": false, "error": "Invalid request.", "code": "bad_request" }),
        };
        if writeln!(out, "{reply}").and_then(|_| out.flush()).is_err() {
            return;
        }
    }
}

pub fn serve() {
    let sd = match SecurityDescriptor::from_sddl("D:P(A;;GA;;;SY)(A;;GA;;;BA)") {
        Ok(sd) => sd,
        Err(e) => {
            log(&failed("agent pipe SDDL", &e));
            return;
        }
    };
    let mut first = true;
    loop {
        let pipe = match new_pipe(PIPE, first, &sd) {
            Ok(pipe) => pipe,
            Err(e) => {
                log(&failed("CreateNamedPipeW gpuvm-agent", &e));
                std::thread::sleep(Duration::from_secs(if first { 5 } else { 1 }));
                continue;
            }
        };
        first = false;
        if !wait_client(&pipe) {
            continue;
        }
        std::thread::spawn(move || {
            handle(&pipe);
            end_client(&pipe);
        });
    }
}

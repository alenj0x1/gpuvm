// Only SYSTEM and elevated administrators may open it: they can already drive any machine, so it grants nothing new.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::io::FromRawHandle;
use std::time::Duration;

use serde_json::{json, Value};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Pipes::*;

use crate::agent;
use crate::server::log;
use crate::win::{failed, last_code, last_error, wide, Handle, SecurityDescriptor};

pub const PIPE: &str = r"\\.\pipe\gpuvm-agent";
const MAX_LINE: u64 = 24 << 20;

fn handle(pipe: HANDLE) {
    let mut pid = 0;
    // Agents are told apart by their process: without it, two of them could pass for the same one.
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) } == 0 {
        log(&last_error("agent pipe: GetNamedPipeClientProcessId"));
        return;
    }
    let file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_handle(pipe) });
    let mut out: &File = &file;
    let mut reader = BufReader::new(&*file);
    let mut ctx = agent::Ctx::new(pipe, pid, true);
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
    let name = wide(PIPE);
    let mut first = true;
    loop {
        let open = PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        let pipe = unsafe {
            CreateNamedPipeW(name.as_ptr(), open, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES, 65536, 65536, 0, sd.attributes().as_ptr())
        };
        if pipe == INVALID_HANDLE_VALUE {
            log(&last_error("CreateNamedPipeW gpuvm-agent"));
            std::thread::sleep(Duration::from_secs(if first { 5 } else { 1 }));
            continue;
        }
        first = false;
        let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) } != 0 || last_code() == ERROR_PIPE_CONNECTED;
        // SAFETY: just made, and nobody else closes it.
        let pipe = unsafe { Handle::own(pipe) };
        if !connected {
            continue;
        }
        std::thread::spawn(move || {
            let pipe = pipe;
            handle(pipe.raw());
            unsafe {
                FlushFileBuffers(pipe.raw());
                DisconnectNamedPipe(pipe.raw());
            }
        });
    }
}

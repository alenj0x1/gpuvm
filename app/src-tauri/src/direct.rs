use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// A development build runs the service's worker itself, from the checkout (prepare.mjs builds it).
pub fn spawn_worker() -> Result<std::process::Child, String> {
    let exe = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(r"..\host\target\release\gpuvm-host.exe");
    Command::new(&exe)
        .arg("worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Couldn't start {}: {e}", exe.display()))
}

// Programs of Windows that GpuVM runs.

use std::io;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

static STARTING: Mutex<()> = Mutex::new(());

/// Held while a program is started. `Command` lets a program inherit every inheritable handle of this process, and a
/// worker's ends of its pipes are, while the service starts it: a program that got them would keep the pipes open after
/// the worker ended, and the service would wait for its answer until that program ended too.
pub fn starting() -> MutexGuard<'static, ()> {
    STARTING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Without a window, with the standard handles the command says: never this process's, which in a worker are the
/// service's pipes.
pub fn start(command: &mut Command) -> io::Result<Child> {
    let _guard = starting();
    command.creation_flags(CREATE_NO_WINDOW).spawn()
}

pub fn output(command: &mut Command) -> io::Result<Output> {
    start(command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()))?.wait_with_output()
}

pub fn status(command: &mut Command) -> io::Result<ExitStatus> {
    start(command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()))?.wait()
}

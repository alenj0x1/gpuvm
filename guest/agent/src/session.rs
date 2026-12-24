use crate::token::*;
use crate::util::wide;
use crate::win::{inheritable, inheritable_pipe, run_in_job, ChildStdio, Owned, STARTING};
use std::fs::File;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Environment::*;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::Threading::*;

pub struct Helper {
    pub pid: u32,
    pub session: u32,
    /// DOMAIN\name of the token the service launched it with (never what the helper says about itself)
    pub user: String,
    pub process: std::sync::Arc<Owned>,
    pub job: Owned,
    pub to_helper: File,
    pub from_helper: File,
}

impl Helper {
    pub fn exited(&self) -> bool {
        self.process.wait(0)
    }
    pub fn kill(&self) {
        self.process.terminate();
    }
}

pub fn active_session() -> Option<u32> {
    // SAFETY: no arguments.
    let s = unsafe { WTSGetActiveConsoleSessionId() };
    (s != 0xFFFF_FFFF).then_some(s)
}

pub fn user_token(session: u32) -> Result<Owned, String> {
    let mut tok = HANDLE::default();
    // SAFETY: writes the token's handle, which outlives the call.
    unsafe { WTSQueryUserToken(session, &mut tok) }.map_err(|e| format!("no signed-in user in session {session} ({})", e.code().0 & 0xffff))?;
    // SAFETY: the token it just opened for this caller to close.
    let tok = unsafe { Owned::own(tok) };
    match token_elevated(&tok) {
        Some(false) => {}
        Some(true) => return Err("the signed-in user's token is elevated (UAC off?): the helper never runs elevated".into()),
        None => return Err("can't tell whether the signed-in user's token is elevated".into()),
    }
    match token_integrity(&tok) {
        Some(il) if il <= IL_MEDIUM => {}
        il => return Err(format!("the signed-in user's token has integrity {il:?}, above medium")),
    }
    let (agent, mode) = agent_mode();
    let sid = token_sid(&tok).ok_or("can't read the signed-in user's SID")?;
    helper_allowed(agent.as_deref(), &mode, &sid, token_elevation_type(&tok))?;
    Ok(tok)
}

/// A user's own environment variables.
struct Environment(*mut core::ffi::c_void);

impl Environment {
    fn of(tok: &Owned) -> Option<Environment> {
        let mut block = std::ptr::null_mut();
        // SAFETY: an open token; the block it writes is this value's to destroy.
        unsafe { CreateEnvironmentBlock(&mut block, Some(tok.raw()), false) }.ok()?;
        Some(Environment(block))
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        // SAFETY: a block CreateEnvironmentBlock made, destroyed once.
        let _ = unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

/// The job that ends the helper with the service, and lets what `exec.run` starts out of it.
fn helper_job() -> Result<Owned, String> {
    // SAFETY: no pointers; the job is owned from here on.
    let job = unsafe { CreateJobObjectW(None, PCWSTR::null()).map(|h| Owned::own(h)) }.map_err(|e| format!("job {e}"))?;
    let mut lim = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    lim.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
    // SAFETY: the structure this class takes, with its size.
    unsafe { SetInformationJobObject(job.raw(), JobObjectExtendedLimitInformation, (&raw const lim).cast(), std::mem::size_of_val(&lim) as u32) }
        .map_err(|e| format!("job limits {e}"))?;
    Ok(job)
}

pub fn launch(exe: &std::path::Path, session: u32) -> Result<Helper, String> {
    let tok = user_token(session)?;
    let user = token_user(&tok).0;
    // before the process: nothing that can fail comes between creating it, suspended, and putting it in the job
    let job = helper_job()?;
    // until the helper's own ends are closed here, when this function returns
    let _guard = STARTING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let pipe = || inheritable_pipe(1 << 20).map_err(|e| format!("CreatePipe {e}"));
    let (child_in, to_helper) = pipe()?;
    let (from_helper, child_out) = pipe()?;
    let _ = to_helper.stop_inheriting();
    let _ = from_helper.stop_inheriting();
    let nul_name = wide("NUL");
    // SAFETY: a NUL-terminated name and a structure that outlive the call; the handle is owned from here on.
    let nul = unsafe {
        CreateFileW(PCWSTR(nul_name.as_ptr()), FILE_GENERIC_WRITE.0, FILE_SHARE_READ | FILE_SHARE_WRITE, Some(&inheritable()), OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None)
            .map(|h| Owned::own(h))
    }
    .map_err(|e| format!("NUL {e}"))?;

    let mut stdio = ChildStdio::new(&child_in, &child_out, &nul)?;
    let mut si = stdio.startup_info();
    let mut desktop = wide("winsta0\\default");
    si.StartupInfo.lpDesktop = PWSTR(desktop.as_mut_ptr());

    // the user's own environment: with SYSTEM's, Edge never opened
    let env = Environment::of(&tok);
    let exe_w = wide(&exe.to_string_lossy());
    let mut cmd = wide(&format!("\"{}\" helper", exe.display()));
    let mut pi = PROCESS_INFORMATION::default();
    // Default process DACL: a restricted one broke Windows.Graphics.Capture with E_ACCESSDENIED (the process opens itself by id).
    // SAFETY: an open token, NUL-terminated texts (the command line and the desktop buffers of their own), an environment
    // in UTF-16 as its flag says, and an extended startup structure (its flag too) whose list `stdio` keeps; all of them
    // outlive the call.
    unsafe {
        CreateProcessAsUserW(
            Some(tok.raw()),
            PCWSTR(exe_w.as_ptr()),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            true,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_SUSPENDED | if env.is_some() { CREATE_UNICODE_ENVIRONMENT } else { PROCESS_CREATION_FLAGS(0) },
            env.as_ref().map(|e| e.0.cast_const()),
            PCWSTR::null(),
            (&raw const si).cast(),
            &mut pi,
        )
    }
    .map_err(|e| format!("CreateProcessAsUser {e}"))?;
    // SAFETY: the two handles of the process just created, for this caller to close.
    let (process, thread) = unsafe { (Owned::own(pi.hProcess), Owned::own(pi.hThread)) };
    run_in_job(&process, &thread, &job).map_err(|e| format!("job assign {e}"))?;
    Ok(Helper { pid: pi.dwProcessId, session, user, process: process.into(), job, to_helper: to_helper.into(), from_helper: from_helper.into() })
}

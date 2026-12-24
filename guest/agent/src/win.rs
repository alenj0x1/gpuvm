//! What the agent asks Windows in more than one place, behind types and functions that are safe to use.

use std::ffi::c_void;
use std::fs::File;
use std::mem::{size_of, size_of_val, ManuallyDrop};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::sync::{Mutex, PoisonError};

use windows::core::{Error, Result, BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSFreeMemory, WTSQuerySessionInformationW, WTS_CURRENT_SERVER_HANDLE, WTS_INFO_CLASS};
use windows::Win32::System::StationsAndDesktops::{GetUserObjectInformationW, UOI_NAME};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::EnumWindows;

/// A kernel handle, closed when dropped.
pub struct Owned(HANDLE);

impl Owned {
    /// # Safety
    /// `h` is null, INVALID_HANDLE_VALUE, or an open handle that CloseHandle closes and that nobody else closes.
    pub unsafe fn own(h: HANDLE) -> Owned {
        Owned(h)
    }

    /// Valid only while this value lives.
    pub fn raw(&self) -> HANDLE {
        self.0
    }

    /// No process started from now on inherits it.
    pub fn stop_inheriting(&self) -> Result<()> {
        // SAFETY: plain values; the handle is open while `self` lives.
        unsafe { SetHandleInformation(self.0, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)) }
    }

    /// Whether it is signaled (a process: whether it ended), waiting up to `ms`.
    pub fn wait(&self, ms: u32) -> bool {
        // SAFETY: plain values; the handle is open while `self` lives.
        unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
    }

    /// Ends the process this handle is of.
    pub fn terminate(&self) {
        // SAFETY: plain values; the handle is open while `self` lives, and any but a process's is refused.
        let _ = unsafe { TerminateProcess(self.0, 1) };
    }
}

// SAFETY: a kernel handle belongs to the process, not to the thread that opened it, and only its owner closes it.
unsafe impl Send for Owned {}
// SAFETY: the same; sharing it shares only its value.
unsafe impl Sync for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: a valid handle this value owns, closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

impl From<Owned> for File {
    fn from(h: Owned) -> File {
        let h = ManuallyDrop::new(h);
        // SAFETY: the handle was `h`'s alone, and `h` no longer closes it: the file does.
        unsafe { File::from_raw_handle(h.0 .0) }
    }
}

/// None when Windows refuses it (it ended, or it is protected).
pub fn open_process(pid: u32) -> Option<Owned> {
    // SAFETY: plain values; the handle is owned from here on.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map(|h| Owned::own(h)) }.ok()
}

/// Held while a program is started that inherits every inheritable handle (std's `Command`), and while `session::launch`
/// has the helper's ends of its pipes open and inheritable: a program that got them would keep the pipes open after the
/// helper ended, and the service would never see it go.
pub static STARTING: Mutex<()> = Mutex::new(());

/// `Command::spawn`, never while the helper's pipes can be inherited.
pub fn start(command: &mut Command) -> std::io::Result<Child> {
    let _guard = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    command.spawn()
}

/// A job without a name, with these limits.
pub fn job(limits: JOB_OBJECT_LIMIT) -> Result<Owned> {
    // SAFETY: no pointers; the job is owned from here on.
    let job = unsafe { Owned::own(CreateJobObjectW(None, PCWSTR::null())?) };
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = limits;
    // SAFETY: the structure this class takes, with its size.
    unsafe { SetInformationJobObject(job.raw(), JobObjectExtendedLimitInformation, (&raw const info).cast(), size_of_val(&info) as u32) }?;
    Ok(job)
}

/// A program and everything it starts, which can be ended together. Dropping it ends nothing.
pub struct Tree {
    pub child: Child,
    job: Owned,
}

impl Tree {
    pub fn end(&self) {
        // SAFETY: plain values; the job is open while `self` lives.
        let _ = unsafe { TerminateJobObject(self.job.raw(), 1) };
    }
}

/// `start`, in a job of its own: it is made suspended, so nothing it starts is out of it.
pub fn start_tree(command: &mut Command) -> std::io::Result<Tree> {
    let job = job(JOB_OBJECT_LIMIT_BREAKAWAY_OK)?;
    let mut child = start(command.creation_flags(CREATE_SUSPENDED.0))?;
    // SAFETY: plain values; both handles are open while their owners live.
    let run = unsafe { AssignProcessToJobObject(job.raw(), HANDLE(child.as_raw_handle())) }.and_then(|()| resume(child.id()));
    if let Err(e) = run {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e.into());
    }
    Ok(Tree { child, job })
}

/// Lets a process made suspended run. `Command` doesn't give its thread, so it is looked for; the process can't end, nor
/// its id be another's, while its handle is open.
fn resume(pid: u32) -> Result<()> {
    // SAFETY: plain values; the snapshot is owned from here on.
    let all = unsafe { Owned::own(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)?) };
    let mut entry = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
    let mut resumed = false;
    // SAFETY: an open snapshot, and a structure with its size that outlives the call.
    let mut more = unsafe { Thread32First(all.raw(), &mut entry) };
    while more.is_ok() {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: plain values; the thread is owned from here on.
            let thread = unsafe { Owned::own(OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID)?) };
            // SAFETY: plain values; the handle is open while `thread` lives.
            if unsafe { ResumeThread(thread.raw()) } == u32::MAX {
                return Err(Error::from_thread());
            }
            resumed = true;
        }
        // SAFETY: as in the first one.
        more = unsafe { Thread32Next(all.raw(), &mut entry) };
    }
    if resumed { Ok(()) } else { Err(ERROR_NOT_FOUND.into()) }
}

/// Puts a process made suspended in a job and lets it run, by its first thread. It is ended if either fails.
pub fn run_in_job(process: &Owned, thread: &Owned, job: &Owned) -> Result<()> {
    // SAFETY: plain values; the handles are open while their owners live.
    let run = || unsafe {
        AssignProcessToJobObject(job.raw(), process.raw())?;
        if ResumeThread(thread.raw()) == u32::MAX { Err(Error::from_thread()) } else { Ok(()) }
    };
    run().inspect_err(|_| process.terminate())
}

/// What makes a handle inheritable, with the default security.
pub fn inheritable() -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: TRUE }
}

/// A pipe's reading and writing ends, both inheritable.
pub fn inheritable_pipe(size: u32) -> Result<(Owned, Owned)> {
    let (mut r, mut w) = (HANDLE::default(), HANDLE::default());
    // SAFETY: the structure and both places it writes to outlive the call.
    unsafe { CreatePipe(&mut r, &mut w, Some(&inheritable()), size) }?;
    // SAFETY: two handles CreatePipe just opened for this caller alone.
    Ok(unsafe { (Owned::own(r), Owned::own(w)) })
}

/// A new process's standard handles, and the list that makes them the only ones it inherits.
pub struct ChildStdio {
    // The attribute list keeps pointing at the handles: both stay where they are until it is deleted.
    list: Vec<usize>,
    handles: Vec<HANDLE>,
}

impl ChildStdio {
    /// The three handles must be inheritable, and open until the process is created.
    pub fn new(stdin: &Owned, stdout: &Owned, stderr: &Owned) -> std::result::Result<ChildStdio, String> {
        let mut size = 0usize;
        // SAFETY: without a buffer it only says the size it needs.
        let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut size) };
        let mut list = vec![0usize; size.div_ceil(size_of::<usize>())];
        // SAFETY: the buffer holds the `size` bytes Windows asked for, aligned as a pointer.
        unsafe { InitializeProcThreadAttributeList(Some(LPPROC_THREAD_ATTRIBUTE_LIST(list.as_mut_ptr().cast())), 1, None, &mut size) }
            .map_err(|e| format!("attr list {e}"))?;
        let mut stdio = ChildStdio { list, handles: vec![stdin.raw(), stdout.raw(), stderr.raw()] };
        let handles: *const c_void = stdio.handles.as_ptr().cast();
        // SAFETY: a list with room for one attribute; the handles it points at live in `stdio`, which deletes it first.
        unsafe { UpdateProcThreadAttribute(stdio.attributes(), 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, Some(handles), size_of_val(&stdio.handles[..]), None, None) }
            .map_err(|e| format!("handle list {e}"))?;
        Ok(stdio)
    }

    fn attributes(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.list.as_mut_ptr().cast())
    }

    /// Valid only while this value lives.
    pub fn startup_info(&mut self) -> STARTUPINFOEXW {
        let mut si = STARTUPINFOEXW { lpAttributeList: self.attributes(), ..Default::default() };
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = self.handles[0];
        si.StartupInfo.hStdOutput = self.handles[1];
        si.StartupInfo.hStdError = self.handles[2];
        si
    }
}

impl Drop for ChildStdio {
    fn drop(&mut self) {
        // SAFETY: `new` only makes this value with an initialized list, deleted here once.
        unsafe { DeleteProcThreadAttributeList(self.attributes()) }
    }
}

/// Memory Windows allocated for the caller to free with LocalFree, freed when dropped. It can be null.
pub struct Local(*mut c_void);

impl Local {
    /// # Safety
    /// `p` is null, or memory that LocalFree frees and that nobody else frees.
    pub unsafe fn own(p: *mut c_void) -> Local {
        Local(p)
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: owned by this value and freed once; LocalFree takes a null.
        unsafe { LocalFree(Some(HLOCAL(self.0))) };
    }
}

/// Memory of the terminal server's functions, freed when dropped.
pub struct WtsMemory(*mut c_void);

impl WtsMemory {
    /// # Safety
    /// `p` is memory that WTSFreeMemory frees and that nobody else frees.
    pub unsafe fn own(p: *mut c_void) -> WtsMemory {
        WtsMemory(p)
    }

    /// Valid only while this value lives.
    pub fn as_ptr(&self) -> *const c_void {
        self.0
    }
}

impl Drop for WtsMemory {
    fn drop(&mut self) {
        // SAFETY: owned by this value and freed once.
        unsafe { WTSFreeMemory(self.0) }
    }
}

/// What Windows says of a session, and its size in bytes.
pub fn session_information(session: u32, class: WTS_INFO_CLASS) -> Option<(WtsMemory, usize)> {
    let mut p = PWSTR::null();
    let mut bytes = 0u32;
    // SAFETY: both places it writes to outlive the call.
    unsafe { WTSQuerySessionInformationW(Some(WTS_CURRENT_SERVER_HANDLE), session, class, &mut p, &mut bytes) }.ok()?;
    // SAFETY: a successful call leaves a block for this caller to free with WTSFreeMemory.
    (!p.is_null()).then(|| (unsafe { WtsMemory::own(p.0.cast()) }, bytes as usize))
}

/// A copy of a NUL-terminated text; None when it is null or isn't valid UTF-16.
///
/// # Safety
/// `p` is null, or points at text that ends in a NUL and doesn't change during the call.
pub unsafe fn text_of(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: not null, so what the caller promises.
    unsafe { p.to_string() }.ok()
}

/// Every top-level window of this thread's desktop, one by one.
pub fn each_window<F: FnMut(HWND)>(mut f: F) {
    unsafe extern "system" fn each<F: FnMut(HWND)>(h: HWND, f: LPARAM) -> BOOL {
        // SAFETY: the closure `each_window` passes, alive and used by nobody else until EnumWindows returns.
        let f = unsafe { &mut *(f.0 as *mut F) };
        f(h);
        TRUE
    }
    // SAFETY: `each::<F>` gets a pointer to an F, called only during this call and on this thread.
    let _ = unsafe { EnumWindows(Some(each::<F>), LPARAM(&raw mut f as isize)) };
}

/// The name of a desktop or a window station.
pub fn object_name(h: HANDLE) -> Option<String> {
    let mut name = [0u16; 64];
    // SAFETY: the buffer is valid for the size given, in bytes; a handle that isn't valid is refused.
    unsafe { GetUserObjectInformationW(h, UOI_NAME, Some(name.as_mut_ptr().cast()), size_of_val(&name) as u32, None) }.ok()?;
    Some(crate::util::wstr(&name))
}

/// The session this process runs in.
pub fn own_session() -> u32 {
    let mut session = 0u32;
    // SAFETY: writes one u32, which outlives the call.
    let _ = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    session
}

pub fn uptime_ms() -> u64 {
    // SAFETY: no arguments.
    unsafe { GetTickCount64() }
}

/// COM for the rest of this thread, in the process's multithreaded apartment.
pub fn start_com() {
    // SAFETY: no pointers; it is never uninitialized, so no COM object outlives it.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

/// Real pixels on every display, as the captures have them. Before any window or display call.
pub fn use_real_pixels() {
    // SAFETY: a constant Windows defines.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn a_pipe_carries_what_is_written_until_its_other_end_closes() {
        let (r, w) = inheritable_pipe(4096).unwrap();
        r.stop_inheriting().unwrap();
        File::from(w).write_all(b"hello").unwrap();
        let mut got = String::new();
        File::from(r).read_to_string(&mut got).unwrap();
        assert_eq!(got, "hello");
    }

    #[test]
    fn a_process_opens_by_its_id_and_an_invalid_one_does_not() {
        assert!(!open_process(std::process::id()).unwrap().raw().is_invalid());
        assert!(open_process(0).is_none());
    }

    #[test]
    fn a_child_s_standard_handles_are_the_ones_given() {
        let (r, w) = inheritable_pipe(4096).unwrap();
        let mut stdio = ChildStdio::new(&r, &w, &w).unwrap();
        let si = stdio.startup_info();
        assert_eq!((si.StartupInfo.hStdInput, si.StartupInfo.hStdOutput, si.StartupInfo.hStdError), (r.raw(), w.raw(), w.raw()));
        assert!(!si.lpAttributeList.is_invalid());
    }

    #[test]
    fn a_suspended_process_that_can_t_be_let_run_is_ended() {
        use std::os::windows::io::{AsHandle, IntoRawHandle};
        use std::os::windows::process::CommandExt;
        // SAFETY: a new job, for this test alone.
        let job = unsafe { Owned::own(windows::Win32::System::JobObjects::CreateJobObjectW(None, windows::core::PCWSTR::null()).unwrap()) };
        // SAFETY: a null, which stands for a job or a thread that isn't there.
        let none = unsafe { Owned::own(HANDLE::default()) };
        for job in [&none, &job] {
            let mut child = std::process::Command::new("cmd.exe").args(["/c", "exit 7"]).creation_flags(CREATE_SUSPENDED.0).spawn().unwrap();
            // SAFETY: a copy of the process's handle, for this value to close.
            let process = unsafe { Owned::own(HANDLE(child.as_handle().try_clone_to_owned().unwrap().into_raw_handle())) };
            assert!(run_in_job(&process, &none, job).is_err());
            assert_eq!(child.wait().unwrap().code(), Some(1), "ended, not left suspended");
        }
    }

    #[test]
    fn a_text_is_copied_up_to_its_nul() {
        let mut text = crate::util::wide("sesión");
        text.extend([65, 0]);
        // SAFETY: NUL-terminated, and a null.
        let got = unsafe { (text_of(PWSTR(text.as_mut_ptr())), text_of(PWSTR::null())) };
        assert_eq!(got, (Some("sesión".into()), None));
    }
}

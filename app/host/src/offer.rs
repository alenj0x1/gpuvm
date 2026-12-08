use std::fs::File;
use std::io::Write;
use std::os::windows::io::FromRawHandle;

use serde_json::Value;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};
use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath};

use crate::agent::{self, CmdError, Ctx, OfferJob};
use crate::server::log;
use crate::win::{check_access, last_error, wide, Handle, PathAccess};

// Runs as the pipe's client until dropped. If going back fails the service stops rather than keep their identity.
struct AsClient;

impl AsClient {
    fn new(pipe: HANDLE) -> Result<AsClient, String> {
        if unsafe { ImpersonateNamedPipeClient(pipe) } == 0 {
            return Err(last_error("ImpersonateNamedPipeClient"));
        }
        Ok(AsClient)
    }
}

impl Drop for AsClient {
    fn drop(&mut self) {
        if unsafe { RevertToSelf() } == 0 {
            log("RevertToSelf failed; the service stops");
            std::process::exit(1);
        }
    }
}

fn downloads_of_client() -> Result<String, String> {
    let mut token = std::ptr::null_mut();
    if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY | TOKEN_IMPERSONATE, 1, &mut token) } == 0 {
        return Err(last_error("OpenThreadToken"));
    }
    let token = Handle(token);
    let mut path: windows_sys::core::PWSTR = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, 0, token.0, &mut path) };
    if hr < 0 || path.is_null() {
        return Err(format!("Your Downloads folder couldn't be found ({hr:#x})."));
    }
    let len = (0..).take_while(|&i| unsafe { *path.add(i) } != 0).count();
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(path, len) });
    unsafe { CoTaskMemFree(path.cast()) };
    Ok(text)
}

fn make_dir(path: &str) -> Result<(), String> {
    if unsafe { CreateDirectoryW(wide(path).as_ptr(), std::ptr::null()) } == 0 && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        return Err(format!("{path} couldn't be created (error {}).", unsafe { GetLastError() }));
    }
    // No links: the folder must be where it says (a junction planted there would send the file elsewhere).
    check_access(path, PathAccess::WriteFolder)
}

fn create_new(dir: &str, file_name: &str) -> Result<(String, Handle), String> {
    let (stem, ext) = match file_name.rfind('.') {
        Some(i) if i > 0 => (&file_name[..i], &file_name[i..]),
        _ => (file_name, ""),
    };
    for n in 1..1000 {
        let name = if n == 1 { file_name.to_string() } else { format!("{stem} ({n}){ext}") };
        let path = format!("{dir}\\{name}");
        let h = unsafe {
            CreateFileW(wide(&path).as_ptr(), GENERIC_WRITE | DELETE, 0, std::ptr::null(), CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT, std::ptr::null_mut())
        };
        if h != INVALID_HANDLE_VALUE {
            return Ok((path, Handle(h)));
        }
        match unsafe { GetLastError() } {
            ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS => continue,
            code => return Err(format!("{path} couldn't be created (error {code}).")),
        }
    }
    Err("Too many files with that name already.".into())
}

fn mark_downloaded(path: &str, machine: &str) -> Result<(), String> {
    let stream = format!("{path}:Zone.Identifier");
    let h = unsafe {
        CreateFileW(wide(&stream).as_ptr(), GENERIC_WRITE, 0, std::ptr::null(), CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, std::ptr::null_mut())
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(last_error("CreateFileW Zone.Identifier"));
    }
    let mut f = unsafe { File::from_raw_handle(h) };
    // The machine's name only as text: it isn't a URL anyone can open.
    let host: String = machine.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    f.write_all(format!("[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=gpuvm://{host}/\r\n").as_bytes()).map_err(|e| e.to_string())
}

fn delete_on_close(h: &Handle) {
    let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    unsafe { SetFileInformationByHandle(h.0, FileDispositionInfo, &info as *const _ as *const _, std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32) };
}

// Bounded by size and time: a guest that trickles bytes can't keep an approved copy open for ever.
const GRACE_SECS: u64 = 30;
const MIN_RATE: u64 = 1 << 20;
const MAX_SECS: u64 = 60 * 60;

pub(crate) fn too_slow(elapsed: std::time::Duration, offset: u64) -> bool {
    let allowed = (GRACE_SECS + offset / MIN_RATE).min(MAX_SECS);
    elapsed.as_secs() > allowed
}

struct Owned(Handle);
unsafe impl Send for Owned {}

fn prepare(job: &OfferJob, ctx: &Ctx) -> Result<(String, Handle), String> {
    #[cfg(test)]
    if ctx.pipe.is_null() {
        return prepare_in(&tests::downloads(), job);
    }
    let _as = AsClient::new(ctx.pipe)?;
    prepare_in(&downloads_of_client()?, job)
}

fn prepare_in(downloads: &str, job: &OfferJob) -> Result<(String, Handle), String> {
    let machine = agent::safe_file_name(&job.machine).unwrap_or_else(|| "machine".into());
    let gpuvm = format!("{}\\GpuVM", downloads.trim_end_matches('\\'));
    make_dir(&gpuvm)?;
    let dir = format!("{gpuvm}\\{machine}");
    make_dir(&dir)?;
    let (path, created) = create_new(&dir, &job.file_name)?;
    // Opened without sharing: closed first, or the stream can't be opened next to it (error 32).
    drop(created);
    // A file that can't be marked as downloaded doesn't stay: unmarked, Windows would trust it.
    if let Err(e) = mark_downloaded(&path, &job.machine) {
        unsafe { DeleteFileW(wide(&path).as_ptr()) };
        return Err(e);
    }
    let h = unsafe {
        CreateFileW(wide(&path).as_ptr(), GENERIC_WRITE | DELETE, 0, std::ptr::null(), OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT, std::ptr::null_mut())
    };
    if h == INVALID_HANDLE_VALUE {
        let e = last_error("CreateFileW");
        unsafe { DeleteFileW(wide(&path).as_ptr()) };
        return Err(e);
    }
    let handle = Handle(h);
    // Still the file just made, not a link put there meanwhile.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(handle.0, &mut info) } == 0 || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        delete_on_close(&handle);
        return Err("The new file was replaced while it was being made.".into());
    }
    Ok((path, handle))
}

fn fill(job: &OfferJob, handle: &Handle) -> Result<u64, String> {
    let dup = unsafe {
        let mut d = std::ptr::null_mut();
        let me = windows_sys::Win32::System::Threading::GetCurrentProcess();
        if DuplicateHandle(me, handle.0, me, &mut d, 0, 0, DUPLICATE_SAME_ACCESS) == 0 {
            return Err(last_error("DuplicateHandle"));
        }
        d
    };
    let mut file = unsafe { File::from_raw_handle(dup) };
    copy(&mut |offset, length| job.read(offset, length), &mut file, job.size)
}

const CHANGED: &str = "The file changed after it was approved, so it wasn't saved.";

// The size the person approved is the size that is saved: a guest that reports one size to be approved and then
// sends another gets nothing saved.
type Reader<'a> = dyn FnMut(u64, u64) -> Result<(Option<u64>, Vec<u8>), String> + 'a;

fn copy(read: &mut Reader, file: &mut impl Write, approved: u64) -> Result<u64, String> {
    if approved > agent::MAX_OFFER {
        return Err("Files over 2 GB can't leave the machine this way.".into());
    }
    let started = std::time::Instant::now();
    let mut offset = 0u64;
    loop {
        let (total, bytes) = read(offset, agent::CHUNK)?;
        if bytes.len() as u64 > agent::CHUNK {
            return Err("The guest sent more than asked.".into());
        }
        if total.is_some_and(|t| t != approved) || offset + bytes.len() as u64 > approved {
            return Err(CHANGED.into());
        }
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        offset += bytes.len() as u64;
        if offset == approved {
            return Ok(offset);
        }
        if bytes.is_empty() {
            return Err(CHANGED.into());
        }
        if too_slow(started.elapsed(), offset) {
            return Err("The machine sent the file too slowly; the copy was stopped.".into());
        }
    }
}

pub fn resolve(id: &str, accept: bool, ctx: &Ctx) -> Result<Value, CmdError> {
    let Some(job) = agent::take_offer(id, accept)? else {
        return Ok(agent::finish_offer(id, "refused", None, None));
    };
    let (path, handle) = match prepare(&job, ctx) {
        Ok(p) => p,
        Err(e) => {
            agent::finish_offer(id, "failed", None, Some(e.clone()));
            return Err(CmdError { code: "internal".into(), message: format!("The file couldn't be copied: {e}") });
        }
    };
    let shown = agent::finish_offer(id, "copying", Some(path.clone()), None);
    let (id, owned) = (id.to_string(), Owned(handle));
    std::thread::spawn(move || {
        let owned = owned;
        match fill(&job, &owned.0) {
            Ok(_) => {
                drop(owned);
                agent::finish_offer(&id, "accepted", Some(path), None);
            }
            Err(e) => {
                delete_on_close(&owned.0);
                drop(owned);
                log(&format!("agent: offer {id} failed: {e}"));
                agent::finish_offer(&id, "failed", None, Some(e));
            }
        }
    });
    Ok(shown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    // The person's Downloads folder when the person's pipe is a test's null handle.
    pub(super) fn downloads() -> String {
        static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        let dir = DIR.get_or_init(|| {
            let d = std::env::temp_dir().join(format!("gpuvm-offer-downloads-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            d
        });
        dir.display().to_string()
    }

    #[test]
    fn a_trickling_guest_is_stopped() {
        assert!(!too_slow(Duration::from_secs(20), 0));
        assert!(too_slow(Duration::from_secs(31), 10));
        assert!(!too_slow(Duration::from_secs(40), 20 << 20));
        assert!(too_slow(Duration::from_secs(MAX_SECS + 1), u64::MAX));
    }

    // A guest serving `data`, saying the file's size is `said` (None: it doesn't say).
    fn guest(data: Vec<u8>, said: Option<u64>) -> impl FnMut(u64, u64) -> Result<(Option<u64>, Vec<u8>), String> {
        move |offset, length| {
            let start = (offset as usize).min(data.len());
            let end = (start + length as usize).min(data.len());
            Ok((said, data[start..end].to_vec()))
        }
    }

    #[test]
    fn only_the_approved_size_is_saved() {
        let ten = vec![7u8; 10];
        let mut out = Vec::new();
        assert_eq!(copy(&mut guest(ten.clone(), Some(10)), &mut out, 10), Ok(10));
        assert_eq!(out, ten);
        assert_eq!(copy(&mut guest(ten.clone(), None), &mut Vec::new(), 10), Ok(10));
        assert_eq!(copy(&mut guest(Vec::new(), Some(0)), &mut Vec::new(), 0), Ok(0));
        // Approved as 4 bytes, then sent as 10.
        assert_eq!(copy(&mut guest(ten.clone(), Some(10)), &mut Vec::new(), 4).unwrap_err(), CHANGED);
        assert_eq!(copy(&mut guest(ten.clone(), Some(4)), &mut Vec::new(), 4).unwrap_err(), CHANGED);
        let mut out = Vec::new();
        assert_eq!(copy(&mut guest(ten.clone(), None), &mut out, 4).unwrap_err(), CHANGED);
        assert!(out.is_empty(), "nothing past the approved size is written");
        // Smaller than approved.
        assert_eq!(copy(&mut guest(vec![1u8; 3], None), &mut Vec::new(), 4).unwrap_err(), CHANGED);
        assert_eq!(copy(&mut guest(vec![1u8; 3], Some(3)), &mut Vec::new(), 4).unwrap_err(), CHANGED);
        assert!(copy(&mut guest(Vec::new(), None), &mut Vec::new(), agent::MAX_OFFER + 1).is_err(), "over the limit");
    }

    struct LeaveNoDownloads;

    impl Drop for LeaveNoDownloads {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(downloads());
        }
    }

    fn person() -> Ctx {
        Ctx::new(std::ptr::null_mut(), 300, false)
    }

    fn resolve_offer(id: &str, accept: bool) -> Result<Value, CmdError> {
        agent::command("Resolve-GpuVMAgentOffer", &serde_json::json!({ "Id": id, "Accept": accept }), &mut person())
    }

    fn offer_state(id: &str) -> Value {
        agent::command("Get-GpuVMAgentOffer", &serde_json::json!({ "Id": id }), &mut person()).unwrap()[0].clone()
    }

    // The copy runs on its own thread once the person accepts; this waits for it to end.
    fn copied(id: &str) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let offer = offer_state(id);
            if offer["state"] != "copying" {
                return offer;
            }
            assert!(std::time::Instant::now() < deadline, "the copy never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn an_accepted_file_lands_in_the_person_s_downloads_marked_as_from_the_internet() {
        let _downloads = LeaveNoDownloads;
        let agents = agent::tests::TestAgents::new();
        agents.machine("Work1", "1f2e3d4c-5b6a-4978-8a6b-5c4d3e2f1a0b");
        let data = b"quarterly numbers\r\nline two".to_vec();
        let id = agent::tests::offered("1f2e3d4c-5b6a-4978-8a6b-5c4d3e2f1a0b", "report.txt", &data);
        assert_eq!(resolve_offer(&id, true).unwrap()["state"], "copying");
        let offer = copied(&id);
        assert_eq!(offer["state"], "accepted", "{offer}");
        let expected = format!(r"{}\GpuVM\Work1\report.txt", downloads());
        assert_eq!(offer["savedTo"], serde_json::json!(expected));
        assert_eq!(std::fs::read(&expected).unwrap(), data, "exactly the guest's bytes");
        let zone = std::fs::read_to_string(format!("{expected}:Zone.Identifier")).unwrap();
        assert!(zone.starts_with("[ZoneTransfer]\r\n") && zone.contains("\r\nZoneId=3\r\n"), "{zone}");
        assert!(zone.contains("ReferrerUrl=gpuvm://Work1/"), "{zone}");

        let again = agent::tests::offered("1f2e3d4c-5b6a-4978-8a6b-5c4d3e2f1a0b", "report.txt", b"second");
        resolve_offer(&again, true).unwrap();
        let beside = format!(r"{}\GpuVM\Work1\report (2).txt", downloads());
        assert_eq!(copied(&again)["savedTo"], serde_json::json!(beside), "a file of the same name is never overwritten");
        assert_eq!(std::fs::read(&expected).unwrap(), data);
        assert!(std::fs::read_to_string(format!("{beside}:Zone.Identifier")).unwrap().contains("ZoneId=3"));
    }

    #[test]
    fn a_refused_file_leaves_nothing_in_the_person_s_downloads() {
        let _downloads = LeaveNoDownloads;
        let agents = agent::tests::TestAgents::new();
        agents.machine("Work2", "2a3b4c5d-6e7f-4a8b-9c0d-1e2f3a4b5c6d");
        let id = agent::tests::offered("2a3b4c5d-6e7f-4a8b-9c0d-1e2f3a4b5c6d", "refused.txt", b"not wanted");
        let refused = resolve_offer(&id, false).unwrap();
        assert_eq!(refused["state"], "refused");
        assert!(refused["savedTo"].is_null());
        let folder = std::path::Path::new(&downloads()).join("GpuVM").join("Work2");
        assert!(!folder.exists(), "no folder is made for a refused file");
        assert_eq!(resolve_offer(&id, true).unwrap_err().code, "bad_request", "a refused file can't be accepted later");
        assert_eq!(offer_state(&id)["state"], "refused");
        assert!(!folder.exists());
    }
}

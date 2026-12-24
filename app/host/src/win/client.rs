// What the service does as whoever called it: as the client of a pipe, and in a person's own folders.

use std::marker::PhantomData;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Security::{ImpersonateLoggedOnUser, RevertToSelf};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;

use super::{last_error, text_of, Handle};

/// This thread runs as someone else, a pipe's client or whoever a token names, until this is dropped, also when what it does panics. If going back fails the
/// service stops rather than keep their identity.
pub struct AsClient(PhantomData<*const ()>);

impl AsClient {
    pub fn new(pipe: HANDLE) -> Result<AsClient, String> {
        // SAFETY: only this thread changes, until this value, which can't leave the thread, is dropped.
        if unsafe { ImpersonateNamedPipeClient(pipe) } == 0 {
            return Err(last_error("ImpersonateNamedPipeClient"));
        }
        Ok(AsClient(PhantomData))
    }

    pub fn of_token(token: &Handle) -> Result<AsClient, String> {
        // SAFETY: a token that is open during the call; only this thread changes, as above.
        if unsafe { ImpersonateLoggedOnUser(token.0) } == 0 {
            return Err(last_error("ImpersonateLoggedOnUser"));
        }
        Ok(AsClient(PhantomData))
    }
}

impl Drop for AsClient {
    fn drop(&mut self) {
        // SAFETY: no arguments; it only ends what `new` began on this same thread.
        if unsafe { RevertToSelf() } == 0 {
            crate::server::log("RevertToSelf failed; the service stops");
            std::process::exit(1);
        }
    }
}

/// Where one of Windows' known folders is, for whoever `token` names or for this process, or the failed HRESULT.
pub fn known_folder(id: &GUID, token: Option<&Handle>) -> Result<String, i32> {
    let mut path = std::ptr::null_mut();
    // SAFETY: an id, a token or null, and a pointer of ours for the text it allocates.
    let hr = unsafe { SHGetKnownFolderPath(id, 0, token.map_or(std::ptr::null_mut(), |t| t.0), &mut path) };
    // SAFETY: null, or the NUL-terminated text it just wrote.
    let text = unsafe { text_of(path) };
    let found = hr >= 0 && !path.is_null();
    // SAFETY: the text (or null) is the caller's to free, once and also after a failure; `text` is a copy.
    unsafe { CoTaskMemFree(path.cast()) };
    if found { Ok(text) } else { Err(hr) }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use windows_sys::Win32::Security::TOKEN_QUERY;
    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};
    use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};
    use windows_sys::Win32::UI::Shell::FOLDERID_Profile;

    use super::*;
    use crate::win::wide;

    fn impersonating() -> bool {
        let mut token = std::ptr::null_mut();
        // SAFETY: the current thread and a pointer of ours; the token is owned by Handle from here on.
        let ok = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) } != 0;
        drop(Handle(token));
        ok
    }

    #[test]
    fn the_thread_is_the_client_until_it_is_dropped_or_panics() {
        let name = format!(r"\\.\pipe\gpuvm-as-client-{}", std::process::id());
        // SAFETY: a NUL-terminated name and plain values; the pipe is owned by Handle from here on.
        let pipe = Handle(unsafe { CreateNamedPipeW(wide(&name).as_ptr(), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 64, 64, 0, std::ptr::null()) });
        let mut client = std::fs::File::options().read(true).write(true).open(&name).unwrap();
        client.write_all(b"x").unwrap();
        let mut server = std::fs::File::from(pipe);
        server.read_exact(&mut [0]).unwrap();
        let raw = std::os::windows::io::AsRawHandle::as_raw_handle(&server);

        assert!(!impersonating());
        let client = AsClient::new(raw).unwrap();
        assert!(impersonating());
        drop(client);
        assert!(!impersonating());
        let panicked = std::panic::catch_unwind(|| {
            let _as = AsClient::new(raw).unwrap();
            assert!(impersonating());
            std::panic::resume_unwind(Box::new(()));
        });
        assert!(panicked.is_err() && !impersonating());
    }

    #[test]
    fn a_handle_that_is_no_pipe_is_nobody() {
        assert_eq!(AsClient::new(std::ptr::null_mut()).err().as_deref(), Some("ImpersonateNamedPipeClient failed (error 6)"));
        assert!(!impersonating());
    }

    #[test]
    fn a_known_folder_is_found_and_an_unknown_one_says_why() {
        assert_eq!(known_folder(&FOLDERID_Profile, None).unwrap().to_lowercase(), std::env::var("USERPROFILE").unwrap().to_lowercase());
        assert_eq!(known_folder(&GUID::from_u128(1), None), Err(0x8007_0002_u32 as i32));
    }
}

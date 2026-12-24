// The named pipes GpuVM serves, one instance for each client.

use std::fs::File;
use std::io;
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::ops::Deref;
use std::os::windows::io::FromRawHandle;

use windows_sys::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{FlushFileBuffers, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::*;

use super::{last_code, last_error, wide, Handle, SecurityDescriptor};

/// Another instance of the pipe `name`, for programs of this PC that `sd` lets in. The first one claims the name, and
/// fails when another program already has it.
pub fn new_pipe(name: &str, first: bool, sd: &SecurityDescriptor) -> io::Result<Handle> {
    let open = PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
    let sa = sd.attributes();
    // SAFETY: a NUL-terminated name, and attributes that live through the call.
    let h = unsafe {
        CreateNamedPipeW(wide(name).as_ptr(), open, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES, 65536, 65536, 0, sa.as_ptr())
    };
    if h == INVALID_HANDLE_VALUE { Err(io::Error::last_os_error()) } else { Ok(Handle(h)) }
}

/// Waits for this instance's client; false when it left before it was heard.
pub fn wait_client(pipe: &Handle) -> bool {
    // SAFETY: an open pipe, made for synchronous use, so it takes no OVERLAPPED.
    unsafe { ConnectNamedPipe(pipe.0, std::ptr::null_mut()) != 0 || last_code() == ERROR_PIPE_CONNECTED }
}

pub fn client_pid(pipe: &Handle) -> Result<u32, String> {
    let mut pid = 0;
    // SAFETY: an open pipe, and a number of ours to fill.
    if unsafe { GetNamedPipeClientProcessId(pipe.0, &mut pid) } == 0 { Err(last_error("GetNamedPipeClientProcessId")) } else { Ok(pid) }
}

/// Lets the client read what was written to it and ends its connection.
pub fn end_client(pipe: &Handle) {
    // SAFETY: an open pipe.
    unsafe { FlushFileBuffers(pipe.0) };
    // SAFETY: the same.
    unsafe { DisconnectNamedPipe(pipe.0) };
}

/// A handle read and written as a file, which doesn't close it.
pub struct AsFile<'a>(ManuallyDrop<File>, PhantomData<&'a Handle>);

impl Handle {
    pub fn as_file(&self) -> AsFile<'_> {
        let h: HANDLE = self.0;
        // SAFETY: open while `self` is borrowed, and never closed by this file.
        AsFile(ManuallyDrop::new(unsafe { File::from_raw_handle(h) }), PhantomData)
    }
}

impl Deref for AsFile<'_> {
    type Target = File;

    fn deref(&self) -> &File {
        &self.0
    }
}

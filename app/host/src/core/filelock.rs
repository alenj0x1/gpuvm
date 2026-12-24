// A lock between GpuVM's processes: a file of its protected folder, open by one of them at a time. A mutex's name can be
// taken first by any program of this PC, which then keeps GpuVM waiting. Windows closes the file when its process ends,
// however it ends, and one a power cut left behind holds nothing.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, GENERIC_WRITE};
use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_DELETE_ON_CLOSE, OPEN_ALWAYS};

use crate::win::{code_of, create_file_for, Handle, SecurityDescriptor};

/// SYSTEM and Administrators only.
const PROTECTED: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";
/// How long a file that was just let go of can answer "access denied" while Windows deletes it.
const DELETING: Duration = Duration::from_secs(2);

/// Held until it is dropped, by the thread that took it: that thread can take the same one again.
pub struct FileLock {
    file: PathBuf,
    _thread: PhantomData<*const ()>,
}

thread_local! {
    /// The files this thread has open, with how many `FileLock`s of it use each.
    static HELD: RefCell<HashMap<PathBuf, (usize, Handle)>> = RefCell::new(HashMap::new());
}

impl FileLock {
    /// The lock called `name`; None when somebody else still has it after `wait`.
    pub fn take(name: &str, wait: Duration) -> io::Result<Option<FileLock>> {
        FileLock::take_at(&super::paths::data_root().join(name), PROTECTED, wait)
    }

    pub fn take_at(file: &Path, sddl: &str, wait: Duration) -> io::Result<Option<FileLock>> {
        HELD.with_borrow_mut(|held| {
            if let Some((count, _)) = held.get_mut(file) {
                *count += 1;
            } else {
                let Some(open) = open_alone(file, &SecurityDescriptor::from_sddl(sddl)?, wait)? else { return Ok(None) };
                held.insert(file.to_path_buf(), (1, open));
            }
            Ok(Some(FileLock { file: file.to_path_buf(), _thread: PhantomData }))
        })
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        HELD.with_borrow_mut(|held| {
            let Some((count, _)) = held.get_mut(&self.file) else { return };
            *count -= 1;
            if *count == 0 {
                held.remove(&self.file);
            }
        });
    }
}

fn open_alone(file: &Path, sd: &SecurityDescriptor, wait: Duration) -> io::Result<Option<Handle>> {
    let start = Instant::now();
    let mut denied = None;
    loop {
        let e = match create_file_for(sd, file, GENERIC_WRITE | DELETE, 0, OPEN_ALWAYS, FILE_FLAG_DELETE_ON_CLOSE) {
            Ok(h) => return Ok(Some(h)),
            Err(e) => e,
        };
        match code_of(&e) {
            ERROR_SHARING_VIOLATION => denied = None,
            // Longer than that, it isn't being deleted: this process can't have it.
            ERROR_ACCESS_DENIED if denied.get_or_insert_with(Instant::now).elapsed() < DELETING => {}
            _ => return Err(e),
        }
        if start.elapsed() >= wait {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_one_thread_s_at_a_time_and_that_thread_can_take_it_again() {
        let dir = std::env::temp_dir().join(format!("gpuvm-filelock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, other) = (dir.join("lock"), dir.join("other"));
        // One left behind by a power cut holds nothing.
        std::fs::write(&file, b"").unwrap();
        let sddl = format!("D:P(A;;FA;;;{})", crate::win::own_sid().unwrap());
        let take = |file: &Path, wait| FileLock::take_at(file, &sddl, Duration::from_millis(wait)).unwrap();
        let free = |file: &Path, wait| std::thread::scope(|s| s.spawn(|| take(file, wait).is_some()).join().unwrap());

        let first = take(&file, 0).unwrap();
        let again = take(&file, 0).unwrap();
        assert!(!free(&file, 50));
        assert!(free(&other, 0), "another name is another lock");
        drop(again);
        assert!(!free(&file, 50), "still held by the first");
        std::thread::scope(|s| {
            let waiting = s.spawn(|| take(&file, 5000).is_some());
            std::thread::sleep(Duration::from_millis(100));
            drop(first);
            assert!(waiting.join().unwrap());
        });
        assert!(!file.exists());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(FileLock::take_at(&file, &sddl, Duration::ZERO).is_err(), "without its folder it is an error, not a wait");
    }

    #[test]
    fn a_file_this_process_may_not_have_is_an_error_soon() {
        let dir = std::env::temp_dir().join(format!("gpuvm-filelock-denied-{}", std::process::id()));
        // A folder where the file goes: Windows answers "access denied", now and always.
        let file = dir.join("lock");
        std::fs::create_dir_all(&file).unwrap();
        let start = Instant::now();
        assert!(FileLock::take_at(&file, PROTECTED, Duration::from_secs(60)).is_err());
        assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

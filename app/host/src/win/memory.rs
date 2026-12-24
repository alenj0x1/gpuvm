// What Windows hands over in its own memory: owned while it is used, copied into Rust's types, freed once.

use windows_sys::Win32::Foundation::LocalFree;

/// Memory Windows allocated for the caller to free with LocalFree, freed when dropped. It can be null.
pub struct Local<T>(*mut T);

impl<T> Local<T> {
    /// # Safety
    /// `p` is null, or memory that LocalFree frees and that nobody else frees.
    pub unsafe fn new(p: *mut T) -> Local<T> {
        Local(p)
    }

    /// Valid only while this value lives.
    pub fn as_ptr(&self) -> *mut T {
        self.0
    }

    /// Where a call writes the memory it allocates; what this value held before is freed. Whoever writes there leaves
    /// what `new` asks for.
    pub fn out(&mut self) -> *mut *mut T {
        *self = Local::default();
        &mut self.0
    }
}

impl<T> Default for Local<T> {
    fn default() -> Local<T> {
        Local(std::ptr::null_mut())
    }
}

impl<T> Drop for Local<T> {
    fn drop(&mut self) {
        // SAFETY: owned by this value and freed once; LocalFree takes a null.
        unsafe { LocalFree(self.0.cast()) };
    }
}

/// A text Windows writes in memory for the caller to free with LocalFree.
#[derive(Default)]
pub struct LocalText(Local<u16>);

impl LocalText {
    /// Where a call writes the text it allocates. Whoever writes there leaves a null, or a NUL-terminated text that
    /// LocalFree frees and that nobody else frees.
    pub fn out(&mut self) -> *mut *mut u16 {
        self.0.out()
    }

    /// The text, empty when Windows wrote none.
    pub fn text(&self) -> String {
        // SAFETY: null, or the NUL-terminated text `out` asks for, which lives as long as this value.
        unsafe { text_of(self.0.as_ptr()) }
    }
}

/// A copy of a NUL-terminated text; a null is an empty one.
///
/// # Safety
/// `p` is null, or points at UTF-16 text that ends in a NUL and doesn't change during the call.
pub unsafe fn text_of(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: reads up to the NUL the caller promises.
    let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
    // SAFETY: the same text, up to its NUL.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::wide;

    fn allocated(text: &[u16]) -> *mut u16 {
        use windows_sys::Win32::System::Memory::{LocalAlloc, LPTR};
        // SAFETY: a block with room for the text, written before anyone reads it.
        unsafe {
            let p = LocalAlloc(LPTR, std::mem::size_of_val(text)) as *mut u16;
            assert!(!p.is_null());
            p.copy_from_nonoverlapping(text.as_ptr(), text.len());
            p
        }
    }

    #[test]
    fn a_text_is_copied_up_to_its_nul() {
        let mut buf = wide("máquina 1");
        buf.extend(wide("what follows"));
        // SAFETY: NUL-terminated texts, and a null.
        unsafe {
            assert_eq!(text_of(buf.as_ptr()), "máquina 1");
            assert_eq!(text_of([0u16].as_ptr()), "");
            assert_eq!(text_of(std::ptr::null()), "");
        }
    }

    #[test]
    fn a_text_windows_allocated_is_copied_and_a_second_one_replaces_it() {
        let mut text = LocalText::default();
        assert_eq!(text.text(), "", "nothing written");
        for said in ["GpuVM", "", "another"] {
            // SAFETY: a NUL-terminated text allocated for it to free.
            unsafe { *text.out() = allocated(&wide(said)) };
            assert_eq!(text.text(), said);
        }
        text.out();
        assert_eq!(text.text(), "", "a call that wrote nothing leaves no old text");
    }

    #[test]
    fn memory_of_windows_is_readable_until_it_is_dropped() {
        // SAFETY: allocated for this value alone, and read while it lives.
        unsafe {
            let owned = Local::new(allocated(&wide("ab")));
            assert_eq!((*owned.as_ptr(), *owned.as_ptr().add(2)), (b'a' as u16, 0));
        }
        drop(Local::<u16>::default());
    }
}

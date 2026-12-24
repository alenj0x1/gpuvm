// The failures the app acts on, not only shows: a machine deleted while a page still asks about it, a copy the person
// cancelled. Their words are written and recognized here alone; the app gets them as the answer's `code`, so the words
// can change without breaking it.

/// No machine has that name, or it isn't GpuVM's.
pub const NO_MACHINE: &str = "no_machine";
/// It was turned off or deleted while it was being opened.
pub const MACHINE_CLOSED: &str = "machine_closed";
/// The machine answered with another certificate than its own: its address already belongs to another machine.
pub const OTHER_CERTIFICATE: &str = "other_certificate";
pub const COPY_CANCELLED: &str = "copy_cancelled";

pub const CANCELLED: &str = "Copy cancelled.";
const NOT_FOUND: &str = "GpuVM was unable to find a virtual machine with name \"";
const UNMANAGED: &str = "wasn't created with GpuVM (gpuvm.json wasn't found).";
const NOT_CALLED: &str = "There's no machine called '";
const TURNED_OFF: &str = "is off. Open it from GpuVM to turn it on.";
const DELETED: &str = "no longer exists.";
const CERTIFICATE: &str = "showed another certificate than the one GpuVM keeps for this machine";

pub fn not_found(name: &str) -> String {
    format!("{NOT_FOUND}{name}\".")
}

pub fn not_called(name: &str) -> String {
    format!("{NOT_CALLED}{name}'.")
}

pub fn unmanaged(name: &str) -> String {
    format!("The VM '{name}' {UNMANAGED}")
}

pub fn turned_off(name: &str) -> String {
    format!("The VM '{name}' {TURNED_OFF}")
}

pub fn deleted(name: &str) -> String {
    format!("The VM '{name}' {DELETED}")
}

pub fn other_certificate(address: &str) -> String {
    format!("Sunshine at {address} {CERTIFICATE}; the login wasn't sent. If streaming was reinstalled in it, pair the viewer again.")
}

/// The code of a failure the app acts on. A step can add words around one, so those are looked for anywhere in it.
pub fn code(error: &str) -> Option<&'static str> {
    let vm = error.contains("The VM '");
    if error == CANCELLED {
        Some(COPY_CANCELLED)
    } else if error.contains(CERTIFICATE) {
        Some(OTHER_CERTIFICATE)
    } else if error.contains(NOT_FOUND) || error.starts_with(NOT_CALLED) || (vm && error.contains(UNMANAGED)) {
        Some(NO_MACHINE)
    } else if vm && (error.ends_with(TURNED_OFF) || error.ends_with(DELETED)) {
        Some(MACHINE_CLOSED)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_failure_the_app_acts_on_has_its_code() {
        for (error, expected) in [
            (not_found("vm"), NO_MACHINE), (not_called("vm"), NO_MACHINE), (unmanaged("vm"), NO_MACHINE),
            (turned_off("vm"), MACHINE_CLOSED), (deleted("vm"), MACHINE_CLOSED),
            (other_certificate("172.29.1.2"), OTHER_CERTIFICATE), (CANCELLED.to_string(), COPY_CANCELLED),
        ] {
            assert_eq!(code(&error), Some(expected), "{error}");
        }
        assert_eq!(code(&format!("{} (asking Sunshine for its paired clients)", other_certificate("172.29.1.2"))), Some(OTHER_CERTIFICATE));
    }

    #[test]
    fn any_other_failure_has_none() {
        for error in ["Access is denied. (os error 5)", "That prepared Windows no longer exists.", "Copy cancelled. x", "The viewer didn't ask to pair in time.", ""] {
            assert_eq!(code(error), None, "{error}");
        }
    }
}

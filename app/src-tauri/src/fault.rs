// The service's failures as the app reads them: the words, for the person, and the code of the ones the app acts on
// (host/src/fault.rs writes them). Nothing here or in its callers looks at the words.

use serde_json::Value;

pub const NO_MACHINE: &str = "no_machine";
pub const MACHINE_CLOSED: &str = "machine_closed";
pub const OTHER_CERTIFICATE: &str = "other_certificate";
pub const COPY_CANCELLED: &str = "copy_cancelled";

#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    code: Option<String>,
    pub message: String,
}

impl Fault {
    /// A failed answer of the service; `fallback` when it doesn't say why.
    pub fn of(answer: &Value, fallback: &str) -> Fault {
        Fault { code: answer["code"].as_str().map(String::from), message: answer["error"].as_str().unwrap_or(fallback).to_string() }
    }

    /// Turned off or deleted meanwhile by whoever did it: nothing went wrong.
    pub fn machine_gone(&self) -> bool {
        matches!(self.code.as_deref(), Some(NO_MACHINE | MACHINE_CLOSED))
    }

    /// Another machine answered at its address.
    pub fn other_machine(&self) -> bool {
        self.code.as_deref() == Some(OTHER_CERTIFICATE)
    }

    pub fn cancelled(&self) -> bool {
        self.code.as_deref() == Some(COPY_CANCELLED)
    }
}

impl From<String> for Fault {
    fn from(message: String) -> Fault {
        Fault { code: None, message }
    }
}

impl From<&str> for Fault {
    fn from(message: &str) -> Fault {
        message.to_string().into()
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_failure_is_read_by_its_code_and_not_by_its_words() {
        let of = |code: &str| Fault::of(&json!({ "ok": false, "code": code, "error": "x" }), "");
        assert!(of(NO_MACHINE).machine_gone() && of(MACHINE_CLOSED).machine_gone());
        assert!(!of(OTHER_CERTIFICATE).machine_gone() && of(OTHER_CERTIFICATE).other_machine());
        assert!(of(COPY_CANCELLED).cancelled() && !of("locked").cancelled());
        let words = Fault::of(&json!({ "ok": false, "error": "The VM 'work' no longer exists." }), "");
        assert!(!words.machine_gone());
        assert_eq!(Fault::of(&json!({ "ok": false }), "Couldn't open the machine.").to_string(), "Couldn't open the machine.");
    }

    // The service is another program: its codes are compared with these from its own source.
    #[test]
    fn the_codes_are_the_services() {
        let service = include_str!("../../host/src/fault.rs");
        for (name, code) in [("NO_MACHINE", NO_MACHINE), ("MACHINE_CLOSED", MACHINE_CLOSED), ("OTHER_CERTIFICATE", OTHER_CERTIFICATE), ("COPY_CANCELLED", COPY_CANCELLED)] {
            assert!(service.contains(&format!("pub const {name}: &str = \"{code}\";")), "{name}");
        }
    }
}

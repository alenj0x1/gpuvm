// Module commands ported to Rust, by their exact cmdlet name. A command not listed here still runs in bridge.ps1.

use crate::worker::Native;

const COMMANDS: &[(&str, Native)] = &[];

pub fn find(cmd: &str) -> Option<Native> {
    COMMANDS.iter().find(|(name, _)| *name == cmd).map(|(_, f)| *f)
}

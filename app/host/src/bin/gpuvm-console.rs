// Installed as gpuvm.com next to gpuvm.exe. A terminal runs a .com before an .exe of the same name, and waits for it as
// a console program: this one runs gpuvm.exe with the same arguments in the same terminal and hands back its exit code.

use std::ffi::OsString;

// --cli: whatever follows is a terminal command, so gpuvm.exe answers an unknown one with an error instead of opening the app.
fn forwarded(args: Vec<OsString>) -> Vec<OsString> {
    if args.first().is_some_and(|a| a == "--mcp") {
        return args;
    }
    std::iter::once(OsString::from("--cli")).chain(args).collect()
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("gpuvm.exe")));
    let Some(exe) = exe.filter(|e| e.exists()) else {
        eprintln!("gpuvm.exe isn't next to this program. Install GpuVM again.");
        std::process::exit(1);
    };
    match std::process::Command::new(exe).args(forwarded(args)).status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("Couldn't start gpuvm.exe: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn every_call_is_marked_as_a_terminal_command_but_the_mcp_server() {
        assert_eq!(forwarded(os(&[])), os(&["--cli"]));
        assert_eq!(forwarded(os(&["lsit"])), os(&["--cli", "lsit"]));
        assert_eq!(forwarded(os(&["-Json"])), os(&["--cli", "-Json"]));
        assert_eq!(forwarded(os(&["--consent", "x"])), os(&["--cli", "--consent", "x"]));
        assert_eq!(forwarded(os(&["--mcp", "--fake"])), os(&["--mcp", "--fake"]));
    }
}

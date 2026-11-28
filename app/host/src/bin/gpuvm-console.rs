// Installed as gpuvm.com next to gpuvm.exe. A terminal runs a .com before an .exe of the same name, and waits for it as
// a console program: this one runs gpuvm.exe with the same arguments in the same terminal and hands back its exit code.

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("gpuvm.exe")));
    let Some(exe) = exe.filter(|e| e.exists()) else {
        eprintln!("gpuvm.exe isn't next to this program. Install GpuVM again.");
        std::process::exit(1);
    };
    let mut command = std::process::Command::new(exe);
    if args.is_empty() {
        command.arg("help");
    } else {
        command.args(&args);
    }
    match command.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("Couldn't start gpuvm.exe: {e}");
            std::process::exit(1);
        }
    }
}

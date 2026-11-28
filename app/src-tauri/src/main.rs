#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let (Some("--consent"), Some(code)) = (args.get(1).map(String::as_str), args.get(2)) {
        std::process::exit(gpuvm_lib::consent(code));
    }
    if args.get(1).map(String::as_str) == Some("--mcp") {
        std::process::exit(gpuvm_lib::mcp(args.get(2).map(String::as_str) == Some("--fake")));
    }
    if args.get(1).map(String::as_str) == Some("--cli") {
        std::process::exit(gpuvm_lib::cli(&args[2..]));
    }
    if args.get(1).is_some_and(|a| gpuvm_lib::is_cli_command(a)) {
        std::process::exit(gpuvm_lib::cli(&args[1..]));
    }
    gpuvm_lib::run()
}

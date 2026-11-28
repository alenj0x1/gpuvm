import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const app = join(dirname(fileURLToPath(import.meta.url)), "..");
const powershell = join(process.env.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");

execFileSync(powershell, ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(app, "..", "guest", "agent", "build.ps1")], { stdio: "inherit" });

// Always into host/target (tauri.conf.json reads it there), whatever CARGO_TARGET_DIR says.
execFileSync("cargo", ["build", "--release", "--manifest-path", join(app, "host", "Cargo.toml"), "--target-dir", join(app, "host", "target")], { stdio: "inherit" });

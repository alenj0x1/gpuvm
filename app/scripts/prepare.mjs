import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { checkForks } from "./forks.mjs";

const app = join(dirname(fileURLToPath(import.meta.url)), "..");

try {
  checkForks(join(app, ".."));
} catch (e) {
  console.error(e.message);
  process.exit(1);
}
const windowsPowerShell = join(process.env.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0");

// Its own modules only: a PowerShell 7 that started the build leaves modules Windows PowerShell can't load.
execFileSync(join(windowsPowerShell, "powershell.exe"), ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(app, "..", "guest", "agent", "build.ps1")],
  { stdio: "inherit", env: { ...process.env, PSModulePath: join(windowsPowerShell, "Modules") } });

// The nvapi proxy DLSS needs in a machine (MSVC Build Tools); only its dist\ ships, its objects stay outside guest\.
execFileSync(join(process.env.SystemRoot ?? "C:\\Windows", "System32", "cmd.exe"), ["/d", "/c", join(app, "..", "guest", "nvapi", "build.cmd")], { stdio: "inherit" });

// The OpenGL/Vulkan bridge games mode puts in a machine's driver copy (64 and 32 bits).
execFileSync(join(process.env.SystemRoot ?? "C:\\Windows", "System32", "cmd.exe"), ["/d", "/c", join(app, "..", "guest", "glbridge", "build.cmd")], { stdio: "inherit" });

// Always into host/target (tauri.conf.json reads it there), whatever CARGO_TARGET_DIR says.
execFileSync("cargo", ["build", "--release", "--manifest-path", join(app, "host", "Cargo.toml"), "--target-dir", join(app, "host", "target")], { stdio: "inherit" });

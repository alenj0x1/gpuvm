// Builds the installer with no folder of this PC inside it. Compilers write the path of the source files into the
// programs they make, the person's user folder included, so Rust gets short names instead, and every program that goes
// into the installer is read afterwards. Extra arguments go to `tauri build`.
import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync, statSync } from "node:fs";
import { readdir } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const app = join(dirname(fileURLToPath(import.meta.url)), ".."), repo = join(app, ".."), shell = join(app, "src-tauri");

/** The forms a folder takes inside a program: \, / and escaped \\, each in UTF-8 and UTF-16. */
export function formsOf(folder) {
  const forms = [folder, folder.replaceAll("\\", "/"), folder.replaceAll("\\", "\\\\")];
  return [...new Set(forms)].flatMap((f) => [Buffer.from(f.toLowerCase(), "utf8"), Buffer.from(f.toLowerCase(), "utf16le")]);
}

/** ASCII letters in lower case, the rest as it is: Windows' paths come in any case. */
export function lower(bytes) {
  const out = Buffer.from(bytes);
  for (let i = 0; i < out.length; i++) if (out[i] >= 65 && out[i] <= 90) out[i] += 32;
  return out;
}

export async function filesIn(path) {
  if (!statSync(path).isDirectory()) return [path];
  return (await readdir(path, { recursive: true, withFileTypes: true })).filter((e) => e.isFile()).map((e) => join(e.parentPath, e.name));
}

export async function filesWith(folder, paths) {
  const forms = formsOf(folder), found = [];
  for (const file of (await Promise.all(paths.map(filesIn))).flat()) {
    const bytes = lower(readFileSync(file));
    if (forms.some((form) => bytes.includes(form))) found.push(file);
  }
  return found;
}

async function main(args) {
  const cargo = process.env.CARGO_HOME ?? join(homedir(), ".cargo");
  const flags = process.env.CARGO_ENCODED_RUSTFLAGS?.split("\x1f") ?? process.env.RUSTFLAGS?.split(" ").filter(Boolean) ?? [];
  // The last one that matches wins. prepare.mjs builds the service and the agent with the same flags.
  for (const [from, to] of [[homedir(), "home"], [cargo, "cargo"], [resolve(repo), "gpuvm"]]) flags.push(`--remap-path-prefix=${from}=${to}`);

  const tauri = join(app, "node_modules", "@tauri-apps", "cli", "tauri.js");
  const { status } = spawnSync(process.execPath, [tauri, "build", ...args], {
    cwd: app, stdio: "inherit", env: { ...process.env, CARGO_ENCODED_RUSTFLAGS: flags.join("\x1f") },
  });
  if (status !== 0) process.exit(status ?? 1);

  const at = args.indexOf("--profile"), profile = at < 0 ? "release" : args[at + 1];
  const target = JSON.parse(execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], { cwd: shell, encoding: "utf8" })).target_directory;
  const bundled = Object.keys(JSON.parse(readFileSync(join(shell, "tauri.conf.json"), "utf8")).bundle.resources).map((path) => join(shell, path));
  const found = await filesWith(homedir(), [join(target, profile, "gpuvm.exe"), ...bundled]);
  if (found.length) {
    console.error(`These files have the path of your user folder inside. Don't publish this installer:\n- ${found.join("\n- ")}`);
    process.exit(1);
  }
  console.log("installer: no program has the path of your user folder inside");
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main(process.argv.slice(2));

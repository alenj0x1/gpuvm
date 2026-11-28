// The viewer and Sunshine GpuVM ships are built from its own forks and pinned in streaming/forks.json (version and
// SHA-256 of every file); each fork's gpuvm\publish.ps1 copies its build here and updates its entry. The installer
// only packages exactly those builds.
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

export function forkProblems(root) {
  const forks = JSON.parse(readFileSync(join(root, "streaming", "forks.json"), "utf8"));
  const problems = [];
  for (const [name, fork] of Object.entries(forks)) {
    const dir = join(root, fork.folder);
    const fix = `build ${fork.repo} at ${fork.version} and run its gpuvm\\publish.ps1`;
    const versionFile = join(dir, "VERSION");
    const version = existsSync(versionFile) ? readFileSync(versionFile, "utf8").trim() : null;
    if (version !== fork.version) {
      problems.push(`${name}: ${fork.folder}\\VERSION is ${version ?? "missing"}, streaming/forks.json pins ${fork.version} (${fix}).`);
      continue;
    }
    for (const [key, sha256] of Object.entries(fork.sha256)) {
      const path = join(dir, key);
      const file = key.replaceAll("/", "\\");
      if (!existsSync(path)) {
        problems.push(`${name}: ${fork.folder}\\${file} is missing (${fix}).`);
        continue;
      }
      const actual = createHash("sha256").update(readFileSync(path)).digest("hex");
      if (actual !== sha256.toLowerCase()) {
        problems.push(`${name}: ${fork.folder}\\${file} has SHA-256 ${actual}, streaming/forks.json pins ${sha256} (${fix}).`);
      }
    }
  }
  return problems;
}

export function checkForks(root) {
  const problems = forkProblems(root);
  if (problems.length) {
    throw new Error(`GpuVM's bundled forks don't match streaming/forks.json:\n- ${problems.join("\n- ")}`);
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    checkForks(process.argv[2] ?? join(fileURLToPath(new URL("../..", import.meta.url))));
    console.log("forks: viewer and Sunshine match streaming/forks.json");
  } catch (e) {
    console.error(e.message);
    process.exit(1);
  }
}

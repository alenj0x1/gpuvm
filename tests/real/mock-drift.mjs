// Compares the real service's answers to the read commands the UI's fake service answers (app/tests/ui/fake) by
// shape: the keys at every level and the type of each value. A key only one side has, or a type that differs, is
// drift: the UI tests would pass against answers the service never gives, or miss what it does give.
//
//   node tests/real/mock-drift.mjs <real.json>
//
// real.json: { "ps:Get-GpuVMOverview": <answer>, "lock_ps:Get-GpuVMLockStatus": <answer>, ... }, as the service's
// console printed them. Prints the drift and exits 1 when there is any.
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";

const app = fileURLToPath(new URL("../../app/", import.meta.url));
const { createServer } = await import(pathToFileURL(createRequire(app + "package.json").resolve("vite")).href);

// Objects keyed by names (a client, a machine), not by fields: their values are compared under "{*}".
const MAPS = new Set(["ps:Get-GpuVMAgentSettings[].clients"]);

const kind = (v) => (v === null ? "null" : Array.isArray(v) ? "array" : typeof v);

/** path -> { types, seen: how many elements or objects were there (0: only empty lists or null) } */
function shapes(command, value) {
  const out = new Map();
  const walk = (path, v) => {
    const s = out.get(path) ?? { types: new Set(), seen: 0 };
    out.set(path, s);
    s.types.add(kind(v));
    if (Array.isArray(v)) { s.seen += v.length; v.forEach((e) => walk(`${path}[]`, e)); }
    else if (v && typeof v === "object") {
      s.seen += 1;
      for (const [k, e] of Object.entries(v)) walk(MAPS.has(path) ? `${path}{*}` : `${path}.${k}`, e);
    }
  };
  walk(command, value);
  return out;
}

const parent = (path) => path.replace(/(\[\]|\{\*\}|\.[^.[{]+)$/, "");

function diff(command, real, fake) {
  const r = shapes(command, real), f = shapes(command, fake);
  const problems = [];
  // Below a value one side only ever saw empty (an empty list, null), the other side's keys can't be compared; below
  // a key one side lacks, only that key is reported.
  const blind = (path, side) => {
    for (let p = parent(path); p.length >= command.length; p = parent(p)) {
      const s = side.get(p);
      if (!s || s.seen === 0) return true;
      if (p === command) break;
    }
    return false;
  };
  for (const [path, s] of r) {
    if (!f.has(path)) { if (!blind(path, f)) problems.push(`missing from the fake: ${path} (${[...s.types].join("|")})`); continue; }
    const a = [...s.types].filter((t) => t !== "null"), b = [...f.get(path).types].filter((t) => t !== "null");
    if (a.length && b.length && a.join() !== b.join()) problems.push(`type differs: ${path} is ${a.join("|")} in the service, ${b.join("|")} in the fake`);
  }
  for (const [path, s] of f) if (!r.has(path) && !blind(path, r)) problems.push(`the service never sends: ${path} (${[...s.types].join("|")} in the fake)`);
  return problems;
}

const real = JSON.parse(readFileSync(process.argv[2], "utf8").replace(/^﻿/, ""));
const server = await createServer({ configFile: false, root: app, logLevel: "error", server: { middlewareMode: true, hmr: false, ws: false }, appType: "custom" });
let problems = [];
try {
  const { createFake } = await server.ssrLoadModule("/tests/ui/fake/backend.ts");
  const fake = createFake();
  for (const [key, answer] of Object.entries(real)) {
    const [channel, cmd] = key.split(":");
    let got = await fake.invoke(channel, { cmd, args: {} });
    // The app's lock_ps hands the page the service's whole answer; the console prints only its data.
    if (channel === "lock_ps") got = got.data;
    problems = problems.concat(diff(key, answer, got));
  }
} finally {
  await server.close();
}
for (const p of problems) console.log(p);
console.log(problems.length ? `DRIFT ${problems.length}` : `NO DRIFT in ${Object.keys(real).length} commands`);
process.exit(problems.length ? 1 : 0);

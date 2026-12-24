import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { test, expect } from "@playwright/test";
import { createServer } from "vite";

// Every text the service and the app can send to the windows (a job's progress or error, a warning, a command's error)
// has Spanish and Chinese in src/i18n, or is in support/service-texts-allowlist.json with the reason it never reaches a person.
const app = fileURLToPath(new URL("../../..", import.meta.url));
const SOURCES = ["host/src", "src-tauri/src"];
// What collects a text: the call or field it is handed to, then the string literal (format! or not).
const LEAD = String.raw`(?:progress\(\s*&?format!\(|progress\(|Err\(\s*format!\(|Err\(|message:\s*format!\(|message:\s*|warn\w*\(\s*&?format!\(|ok_or_else\(\s*\|\|\s*format!\(|ok_or\(\s*format!\(|ok_or\(|(?:err|fail|refused?)\(\s*(?:"\w+"|[\w:]+),\s*(?:format!\()?|map_err\(\s*\|\w+\|\s*format!\(|map_err\(\s*\|_\|)`;
const TEXT = new RegExp(LEAD + String.raw`\s*"((?:[^"\\]|\\.)*)"`, "g");
// Rust's string escapes; format! braces stay as they are.
const unescape = (s: string) => s.replace(/\\(\\|")/g, "$1");
// A placeholder filled the ways a real message fills it: a number, a name, a path.
const FILLS = ["7", "win10", "C:\\GpuVM\\x"];
const fill = (text: string, value: string) => text.replace(/\{\{|\}\}|\{[^{}]*\}/g, (m) => (m === "{{" ? "{" : m === "}}" ? "}" : value));

type Allowed = { text: string; reason: string; examples?: string[] };
const allowlist: { reasons: Record<string, string>; skipSources: { path: string }[]; texts: Allowed[] } =
  JSON.parse(readFileSync(join(app, "tests/ui/support/service-texts-allowlist.json"), "utf8"));

function rustFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const p = join(dir, name);
    return statSync(p).isDirectory() ? rustFiles(p) : name.endsWith(".rs") ? [p] : [];
  });
}

// Test code, live labs and fakes are left out, and so is everything from a file's test module on. A #[cfg(test)] on
// anything else cuts nothing: it once hid the rest of server.rs from this check.
const TEST_MODULE = /^#\[cfg\((?:test|all\(test\b[^\]]*)\)\]\n(?:#\[.*\]\n)*(?:pub(?:\(\w+\))? )?mod \w+ \{/m;
function serviceTexts(): Map<string, string> {
  const found = new Map<string, string>();
  for (const root of SOURCES) {
    for (const file of rustFiles(join(app, root))) {
      const rel = relative(app, file).replaceAll("\\", "/");
      const name = rel.split("/").pop()!;
      if (name === "live.rs" || name === "tests.rs" || name.endsWith("_tests.rs") || name.includes("fake")) continue;
      if (allowlist.skipSources.some((s) => rel.startsWith(s.path))) continue;
      let text = readFileSync(file, "utf8").replaceAll("\r\n", "\n");
      const cut = text.search(TEST_MODULE);
      if (cut >= 0) text = text.slice(0, cut);
      for (const m of text.matchAll(TEXT)) {
        const s = unescape(m[1]);
        if (s.length < 8 || !/[A-Za-z]{3} [a-z]/.test(s) || found.has(s)) continue;
        found.set(s, `${rel}:${text.slice(0, m.index).split("\n").length}`);
      }
    }
  }
  return found;
}

for (const [lang, name] of [["es", "Spanish"], ["zh", "Chinese"]] as const) test(`every text the service can show a person has ${name}`, async () => {
  // No file watcher: it would walk the whole app folder, Rust build output included, before loading anything.
  const server = await createServer({ configFile: false, root: app, logLevel: "error", server: { middlewareMode: true, watch: null, ws: false }, appType: "custom" });
  try {
    const { setLang, translateModule } = await server.ssrLoadModule("/src/i18n/index.ts");
    // setLang marks the page with its language; Node has no page.
    globalThis.document ??= { documentElement: {} } as Document;
    setLang(lang);
    const translated = (message: string) => translateModule(message) !== message;
    const texts = serviceTexts();
    expect(texts.size, "the scan found the service's texts").toBeGreaterThan(500);
    const allowed = new Map(allowlist.texts.map((a) => [a.text, a]));

    const missing = [...texts].filter(([s]) => !allowed.has(s) && !FILLS.some((v) => translated(fill(s, v)))).map(([s, where]) => `${where}  ${s}`);
    expect.soft(missing, `texts with no ${name}: add them to src/i18n/${lang}, or to the allowlist with the reason no person sees them`).toEqual([]);

    const unknownReason = allowlist.texts.filter((a) => !(a.reason in allowlist.reasons)).map((a) => a.text);
    expect.soft(unknownReason, "allowlist entries whose reason isn't one of its reasons").toEqual([]);
    const gone = allowlist.texts.filter((a) => !texts.has(a.text)).map((a) => a.text);
    expect.soft(gone, "allowlist entries no longer in the code: remove them").toEqual([]);
    const nowTranslated = allowlist.texts.filter((a) => !a.examples && FILLS.some((v) => translated(fill(a.text, v)))).map((a) => a.text);
    expect.soft(nowTranslated, `allowlist entries that have ${name} now: remove them`).toEqual([]);
    const examples = allowlist.texts.flatMap((a) => a.examples ?? []).filter((e) => !translated(e));
    expect.soft(examples, `examples of fixed-value texts with no ${name}`).toEqual([]);
  } finally {
    await server.close();
  }
});

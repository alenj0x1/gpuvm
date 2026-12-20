import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../src/", import.meta.url));
const LANGS = ["es", "zh"];
const LABEL = { es: "Spanish", zh: "Chinese" };
const files = [];
(function walk(dir) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) { if (!LANGS.includes(name)) walk(p); }
    else if (/\.(tsx?|mts)$/.test(name) && !name.endsWith(".d.ts")) files.push(p);
  }
})(root);

function readCatalog(lang) {
  const catalog = new Map();
  const dir = join(root, "i18n", lang);
  for (const name of readdirSync(dir)) {
    let text = readFileSync(join(dir, name), "utf8");
    if (name.startsWith("module")) text = text.split("export const patterns")[0];
    for (const m of text.matchAll(/^\s*("(?:[^"\\]|\\.)*")\s*:\s*("(?:[^"\\]|\\.)*")\s*,?\s*$/gm)) {
      const key = JSON.parse(m[1]);
      if (catalog.has(key) && catalog.get(key).value !== JSON.parse(m[2])) console.log(`dup  ${lang}/${name}: ${m[1]} (also in ${catalog.get(key).file})`);
      catalog.set(key, { value: JSON.parse(m[2]), file: name });
    }
  }
  return catalog;
}
const catalogs = Object.fromEntries(LANGS.map((l) => [l, readCatalog(l)]));
const ES = catalogs.es;

const values = (s) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort().join(",");
const mismatched = {};
const unused = {};
const missing = {};
for (const lang of LANGS) {
  const catalog = catalogs[lang];
  mismatched[lang] = [...catalog].filter(([k, v]) => values(k.split("|")[0]) !== values(v.value)).map(([k, v]) => `${v.file}: ${JSON.stringify(k)} -> ${JSON.stringify(v.value)}`);
  missing[lang] = [];
}

const str = `(?:"((?:[^"\\\\]|\\\\.)*)"|'((?:[^'\\\\]|\\\\.)*)')`;
const callT = new RegExp(`\\bt\\(\\s*${str}`, "g");
const callTn = new RegExp(`\\btn\\([^,]+,\\s*${str}\\s*,\\s*${str}`, "g");
const used = new Set();
const hints = [];
for (const file of files) {
  const text = readFileSync(file, "utf8");
  const rel = relative(root, file).replaceAll("\\", "/");
  if (rel.startsWith("i18n/")) continue;
  const unq = (a, b) => (a !== undefined ? JSON.parse(`"${a}"`) : b.replace(/\\'/g, "'"));
  const note = (key) => {
    used.add(key);
    for (const lang of LANGS) if (!catalogs[lang].has(key)) missing[lang].push(`${rel}: ${JSON.stringify(key)}`);
  };
  for (const m of text.matchAll(callT)) note(unq(m[1], m[2]));
  for (const m of text.matchAll(callTn)) for (const key of [unq(m[1], m[2]), unq(m[3], m[4])]) note(key);
  text.split(/\r?\n/).forEach((line, i) => {
    const code = line.replace(/\/\/.*$/, "").replace(/\/\*.*?\*\//g, "");
    if (/^\s*(\*|\/\*)/.test(line) || line.includes("i18n-ignore")) return;
    if (/[áéíóúñÁÉÍÓÚÑ¿¡]/.test(code)) hints.push(`${rel}:${i + 1}: ${line.trim().slice(0, 110)}`);
  });
}

// Keys the Spanish catalog has that Chinese lacks (and the other way round).
const onlyEs = [...ES.keys()].filter((k) => !catalogs.zh.has(k));
const onlyZh = [...catalogs.zh.keys()].filter((k) => !ES.has(k));
for (const lang of LANGS) {
  const catalog = catalogs[lang];
  unused[lang] = [...catalog.keys()].filter((k) => !used.has(k) && !catalog.get(k).file.startsWith("module"));
}
console.log(`${ES.size} Spanish texts, ${catalogs.zh.size} Chinese texts, ${used.size} keys used in the code`);
for (const lang of LANGS) {
  const miss = [...new Set(missing[lang])];
  if (miss.length) console.log(`\nNo ${LABEL[lang]} (${miss.length}):\n  ` + miss.slice(0, 40).join("\n  ") + (miss.length > 40 ? "\n  ..." : ""));
  if (mismatched[lang].length) console.log(`\nDifferent {values} in ${LABEL[lang]} (${mismatched[lang].length}):\n  ` + mismatched[lang].slice(0, 40).join("\n  "));
  if (unused[lang].length) console.log(`\nUnused ${LABEL[lang]} (${unused[lang].length}):\n  ` + unused[lang].slice(0, 40).map((k) => JSON.stringify(k)).join("\n  "));
}
if (onlyEs.length) console.log(`\nIn Spanish but not in Chinese (${onlyEs.length}):\n  ` + onlyEs.slice(0, 40).map((k) => JSON.stringify(k)).join("\n  "));
if (onlyZh.length) console.log(`\nIn Chinese but not in Spanish (${onlyZh.length}):\n  ` + onlyZh.slice(0, 40).map((k) => JSON.stringify(k)).join("\n  "));
if (hints.length) console.log(`\nPossible Spanish left in the code (${hints.length}):\n  ` + hints.join("\n  "));
if (process.argv.includes("--strict") && (missing.es.length || missing.zh.length || onlyEs.length || mismatched.es.length || mismatched.zh.length)) process.exit(1);
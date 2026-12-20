export type Lang = "es" | "en" | "zh";
export type LangPref = "system" | Lang;
type Translated = Exclude<Lang, "en">;

type Catalog = Record<string, string>;
type Pattern = [RegExp, string];

function mergeCatalog(fragments: Record<string, unknown>): Catalog {
  return Object.assign({}, ...Object.values(fragments).filter((f): f is Catalog => !!f && typeof f === "object" && !Array.isArray(f)));
}
// Patterns from every ./<lang>/module*.ts file, module.ts first (the first pattern that matches wins).
function mergePatterns(files: Record<string, unknown>): Pattern[] {
  const tables = files as Record<string, Pattern[]>;
  return Object.keys(tables).sort((a, b) => (a.endsWith("/module.ts") ? -1 : b.endsWith("/module.ts") ? 1 : a.localeCompare(b))).flatMap((k) => tables[k] ?? []);
}
const ES: Catalog = mergeCatalog(import.meta.glob<Catalog>("./es/*.ts", { eager: true, import: "default" }));
const ZH: Catalog = mergeCatalog(import.meta.glob<Catalog>("./zh/*.ts", { eager: true, import: "default" }));
const MODULE_ES = mergePatterns(import.meta.glob<Pattern[]>("./es/module*.ts", { eager: true, import: "patterns" }));
const MODULE_ZH = mergePatterns(import.meta.glob<Pattern[]>("./zh/module*.ts", { eager: true, import: "patterns" }));
const CATALOG: Record<Translated, Catalog> = { es: ES, zh: ZH };
const MODULE: Record<Translated, Pattern[]> = { es: MODULE_ES, zh: MODULE_ZH };

let current: Lang = "es";

export function systemLang(): Lang {
  const langs = navigator.languages?.length ? navigator.languages : [navigator.language];
  const first = (langs[0] ?? "es").toLowerCase();
  if (first.startsWith("zh")) return "zh";
  return first.startsWith("es") ? "es" : "en";
}

export function resolveLang(pref: LangPref): Lang {
  return pref === "system" ? systemLang() : pref;
}

export function setLang(lang: Lang) {
  current = lang;
  document.documentElement.lang = lang === "zh" ? "zh-CN" : lang;
}

export function getLang(): Lang {
  return current;
}

export function locale(): string {
  if (current === "es") return "es";
  if (current === "zh") return "zh-CN";
  return "en-US";
}

const warned = new Set<string>();

function fill(text: string, vars?: Record<string, string | number>) {
  if (!vars) return text;
  return text.replace(/\{(\w+)\}/g, (m, k) => (k in vars ? String(vars[k]) : m));
}

const bare = (key: string) => { const bar = key.indexOf("|"); return bar < 0 ? key : key.slice(0, bar); };

export function t(en: string, vars?: Record<string, string | number>): string {
  if (current === "en") return fill(bare(en), vars);
  const text = CATALOG[current][en];
  if (text === undefined) {
    if (import.meta.env.DEV && !warned.has(en)) { warned.add(en); console.warn(`[i18n] no ${current}: ${JSON.stringify(en)}`); }
    return fill(bare(en), vars);
  }
  return fill(text, vars);
}

export function tn(n: number, one: string, many: string, vars?: Record<string, string | number>): string {
  return t(n === 1 ? one : many, { n: n.toLocaleString(locale()), ...vars });
}

export function translateModule(message: string): string {
  if (current === "en" || !message) return message;
  return translateOne(message, 0);
}

function translateOne(message: string, depth: number): string {
  if (current === "en") return message;
  const catalog = CATALOG[current];
  if (catalog[message] !== undefined) return catalog[message];
  for (const [pattern, text] of MODULE[current]) {
    const m = message.match(pattern);
    if (m) return text.replace(/\$(\d+)/g, (_, i) => { const v = m[Number(i)] ?? ""; return depth < 1 && /[a-z]{3}/i.test(v) && v.includes(" ") ? translateOne(v, depth + 1) : v; });
  }
  if (depth < 1) {
    const parts = message.split(/(?<=\.)\s+(?=[A-Z¿])|;\s+/);
    if (parts.length > 1) return parts.map((p) => translateOne(p, depth + 1)).join(message.includes("; ") && !message.includes(". ") ? "; " : " ");
  }
  return message;
}
import { IconAlertTriangle, IconRobot } from "@tabler/icons-react";
import { middlePath } from "./agentStore";
import { t } from "./i18n";

// Opening one of these runs code; the second kind can hold files that do.
const RUNS = new Set(["exe", "msi", "msix", "msixbundle", "appx", "appxbundle", "bat", "cmd", "com", "scr", "pif", "ps1", "psm1", "psd1", "vbs", "vbe", "vb",
  "js", "jse", "wsf", "wsh", "ws", "hta", "jar", "reg", "dll", "cpl", "msc", "application", "gadget",
  "lnk", "url", "chm", "msp", "appref-ms", "settingcontent-ms", "inf", "scf", "library-ms", "iqy", "xll",
  "docm", "xlsm", "pptm", "dotm", "xltm", "xlam", "ppam"]);
const HOLDS = new Set(["iso", "img", "vhd", "vhdx", "zip", "7z", "rar", "cab"]);

// Windows ignores trailing dots and spaces, so "setup.exe. " is an .exe.
const visibleEnd = (name: string) => name.replace(/[. ]+$/, "");

export function splitName(name: string): { base: string; ext: string } {
  const end = visibleEnd(name);
  const dot = end.lastIndexOf(".");
  // A long tail isn't an extension anyone recognizes: the name is shortened in the middle, keeping its end.
  if (dot <= 0 || end.length - dot > 16) return { base: name, ext: "" };
  return { base: name.slice(0, dot), ext: name.slice(dot) };
}

export function fileRisk(name: string): "runs" | "holds" | null {
  const end = visibleEnd(name).toLowerCase();
  const ext = end.slice(end.lastIndexOf(".") + 1);
  if (!end.includes(".")) return null;
  return RUNS.has(ext) ? "runs" : HOLDS.has(ext) ? "holds" : null;
}

/** A file name whose extension is always shown whole: only the middle of the rest is shortened. */
export function FileName({ name, max = 44 }: { name: string; max?: number }) {
  const { base, ext } = splitName(name);
  return (
    <span className="file-name" title={name}>
      <span className="file-name-base">{middlePath(base, Math.max(8, max - ext.length))}</span>
      {ext && <span className="file-name-ext">{ext}</span>}
    </span>
  );
}

export function FileRisk({ name }: { name: string }) {
  const risk = fileRisk(name);
  if (!risk) return null;
  return (
    <span className="file-risk">
      <span className="file-risk-icon"><IconAlertTriangle size={12} /></span>
      {risk === "runs" ? t("Can run programs on this PC") : t("May hold programs")}
    </span>
  );
}

/** Text an agent wrote, set apart from what GpuVM states. */
export function AgentSaid({ text }: { text: string | null | undefined }) {
  if (!text) return null;
  return (
    <span className="agent-said" title={text}>
      <span className="agent-said-label"><IconRobot size={12} />{t("In the agent's words")}</span>
      <span className="agent-said-text">{text}</span>
    </span>
  );
}

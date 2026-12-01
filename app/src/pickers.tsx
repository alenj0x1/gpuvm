import {
  IconAdjustments, IconAlertTriangle, IconApps, IconDeviceDesktop, IconDeviceDesktopOff, IconDeviceDesktopStar, IconBriefcase, IconCheck, IconDeviceGamepad2, IconDisc, IconDots, IconFolderOpen, IconMovie, IconWaveSawTool, IconWaveSine, IconRefresh, IconRobot, IconSearch, IconStar, IconStarFilled, IconTrash, IconX, IconChevronDown, IconColumns2,
} from "@tabler/icons-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { api } from "./api";
import type { AppInfo, CleanupLevel, CleanupLevelId, HostMonitor, IsoFile, MouseMode, ProfileSettings } from "./types";
import { CheckMark, Dropdown, Segmented, portalRoot, useScrollFade, type DropdownOption } from "./ui";
import { getLang, t, tn, translateModule } from "./i18n";

export const RESOLUTIONS = ["1280x720", "1920x1080", "2560x1440", "3840x2160"];
export const FPS = [30, 60, 120, 144];
export const MONITOR_FPS = 0;
// Getters, so labels follow the current language.
export const FPS_OPTIONS = [...FPS.map((f) => ({ value: f, label: `${f} FPS` })), { value: MONITOR_FPS, get label() { return t("Monitor"); } }];
export const fpsLabel = (fps: number | null | undefined) => (fps === MONITOR_FPS ? t("at the monitor's rate") : `${fps ?? 60} FPS`);
export const CODECS = [{ value: "auto", get label() { return t("Automatic|codec"); } }, { value: "H.264", label: "H.264" }, { value: "HEVC", label: "HEVC" }, { value: "AV1", label: "AV1" }];

export type StreamUse = "games" | "video" | "work";
export interface StreamUseInfo {
  id: StreamUse;
  label: string;
  icon: typeof IconMovie;
  description: string;
  client: { fps: number; vsync: boolean; framePacing: boolean; mouse: MouseMode };
}
// Getters, so texts follow the current language.
export const USES: StreamUseInfo[] = [
  { id: "games", get label() { return t("Games"); }, icon: IconDeviceGamepad2,
    get description() { return t("At your monitor's rate, with the fastest response and the picture always whole."); },
    client: { fps: MONITOR_FPS, vsync: true, framePacing: false, mouse: "capture" } },
  { id: "video", get label() { return t("Movies and video"); }, icon: IconMovie,
    get description() { return t("Even motion for movies and shows, with less network use."); },
    client: { fps: 60, vsync: true, framePacing: true, mouse: "absolute" } },
  { id: "work", get label() { return t("Work"); }, icon: IconBriefcase,
    get description() { return t("The whole monitor smooth, with a free mouse like remote desktop."); },
    client: { fps: MONITOR_FPS, vsync: true, framePacing: false, mouse: "absolute" } },
];

export const AGENT_USE = {
  id: "agent" as const, get label() { return t("Agent"); }, icon: IconRobot,
  get description() { return t("For AI agents. 1280x800, recorded while they work, on an isolated network."); },
  resolution: "1280x800",
  client: { fps: 60, vsync: true, framePacing: false, mouse: "absolute" as MouseMode },
};

export function streamUseOf(c: { fps: number; vsync: boolean; framePacing: boolean; mouse: MouseMode }) {
  return USES.find((u) => u.client.fps === c.fps && u.client.vsync === c.vsync && u.client.framePacing === c.framePacing && u.client.mouse === c.mouse)?.id ?? null;
}

export const profileLabel = (name: string) => name === "balanced" ? t("Balanced") : name === "max-performance" ? t("Maximum performance") : name;

const APP_ICONS = import.meta.glob<string>("./assets/apps/*.{png,svg}", { eager: true, query: "?url", import: "default" });

export function AppLogo({ id }: { id: string }) {
  const src = APP_ICONS[`./assets/apps/${id}.png`] ?? APP_ICONS[`./assets/apps/${id}.svg`];
  if (!src) return <IconApps size={20} />;
  return <img className="app-logo" src={src} alt="" width={20} height={20} draggable={false} />;
}

export function profileSummary(s: ProfileSettings, apps: AppInfo[] = [], hardwareOnly = false) {
  const parts = [
    tn(s.cpu, "{n} thread", "{n} threads"), `${s.memoryGB} GB`,
    s.diskType === "Fixed" ? t("{gb} GB fixed disk", { gb: s.diskGB }) : t("{gb} GB dynamic disk", { gb: s.diskGB }),
  ];
  if (s.resolution) {
    const vars = { p: s.resolution.split("x")[1], fps: fpsLabel(s.fps) };
    parts.push(s.displayMode === "windowed" ? t("{p}p {fps} windowed", vars) : `${vars.p}p ${vars.fps}`);
  }
  if (hardwareOnly) return parts.slice(0, 3).join(" · ");
  const cleanup = cleanupCache?.find((l) => l.id === s.cleanup);
  if (cleanup && s.cleanup !== "none") parts.push(t("Windows: {level}", { level: cleanup.name.toLowerCase() }));
  const names = s.apps.map((id) => apps.find((a) => a.id === id)?.name ?? id);
  if (names.length) parts.push(names.join(", "));
  return parts.join(" · ");
}

export const fileName = (path: string) => path.split("\\").pop() ?? path;

const fold = (s: string) => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

interface AppPickerProps {
  apps: AppInfo[];
  value: string[];
  onChange: (v: string[]) => void;
  scroll?: boolean;
  installed?: string[];
  onReinstall?: (app: AppInfo) => void;
  onUninstall?: (app: AppInfo) => void;
  locked?: boolean;
}

export function AppPicker({ apps, value, onChange, scroll = true, installed = [], onReinstall, onUninstall, locked }: AppPickerProps) {
  const [query, setQuery] = useState("");
  const [menu, setMenu] = useState<{ app: AppInfo; x: number; y: number } | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!menu) return;
    // pointerdown in capture, so a tile or button that stops the click still closes it.
    const close = (e: PointerEvent) => { if (!menuRef.current?.contains(e.target as Node)) setMenu(null); };
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") setMenu(null); };
    const away = () => setMenu(null);
    window.addEventListener("pointerdown", close, true);
    window.addEventListener("keydown", key);
    window.addEventListener("resize", away);
    window.addEventListener("scroll", away, true);
    return () => {
      window.removeEventListener("pointerdown", close, true); window.removeEventListener("keydown", key);
      window.removeEventListener("resize", away); window.removeEventListener("scroll", away, true);
    };
  }, [menu]);
  const openMenu = (app: AppInfo, target: HTMLElement, point?: { x: number; y: number }) => {
    const box = target.getBoundingClientRect();
    const width = 200;
    const x = Math.min(point?.x ?? box.right - width, window.innerWidth - width - 8);
    const below = (point?.y ?? box.bottom) + 6;
    const y = below + 96 > window.innerHeight ? Math.max(8, (point?.y ?? box.top) - 96 - 6) : below;
    setMenu({ app, x: Math.max(8, x), y });
  };
  const [category, setCategory] = useState<string | null>(null);
  const categories = useMemo(() => {
    const seen = new Map<string, string>();
    for (const a of apps) if (a.category && !seen.has(a.category)) seen.set(a.category, translateModule(a.categoryName ?? a.category));
    return [...seen];
  }, [apps, getLang()]);
  const q = fold(query.trim());
  const shown = apps.filter((a) => q
    ? fold(`${a.name} ${a.categoryName ?? ""} ${translateModule(a.categoryName ?? "")}`).includes(q)
    : !category || a.category === category);
  const [gridRef, gridFade] = useScrollFade<HTMLDivElement>();
  const [tabsRef, tabFade] = useScrollFade<HTMLDivElement>("x");
  return (
    <div className="app-picker">
      <div className="app-picker-bar">
        <label className="search-box">
          <IconSearch size={16} />
          <input className="text-input" value={query} placeholder={t("Search")} aria-label={t("Search apps")}
            onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => { if (e.key === "Escape" && query) { e.stopPropagation(); setQuery(""); } }} />
          {query && <button type="button" className="search-clear" aria-label={t("Clear search")} onClick={() => setQuery("")}><IconX size={14} /></button>}
        </label>
        {categories.length > 1 && !q && (
          <div ref={tabsRef} className={`segmented app-tabs ${tabFade}`} role="tablist">
            <button type="button" role="tab" aria-selected={!category} className={!category ? "on" : ""} onClick={() => setCategory(null)}>{t("All")}</button>
            {categories.map(([id, label]) => (
              <button type="button" role="tab" key={id} aria-selected={category === id} className={category === id ? "on" : ""} onClick={() => setCategory(id)}>{label}</button>
            ))}
          </div>
        )}
      </div>
      <div ref={gridRef} className={`app-grid ${scroll ? `capped ${gridFade}` : ""}`} role="group">
        {shown.map((a) => {
          if (installed.includes(a.id)) {
            const open = menu?.app.id === a.id;
            return (
              <button type="button" key={a.id} className={`choice installed ${open ? "open" : ""}`} aria-haspopup="menu" aria-expanded={open}
                disabled={locked} title={t("{name} is installed", { name: a.name })} aria-label={t("{name}, installed", { name: a.name })}
                onClick={(e) => (open ? setMenu(null) : openMenu(a, e.currentTarget))}
                onContextMenu={(e) => { e.preventDefault(); if (!locked) openMenu(a, e.currentTarget, { x: e.clientX, y: e.clientY }); }}>
                <span className="check done"><IconCheck size={14} stroke={2} /></span>
                <span className="choice-icon"><AppLogo id={a.id} /></span>
                <span className="grow"><span className="title">{a.name}</span></span>
                <IconDots size={16} className="choice-more" />
              </button>
            );
          }
          const on = value.includes(a.id);
          return (
            <button type="button" role="checkbox" aria-checked={on} key={a.id} className={`choice ${on ? "on" : ""}`}
              onClick={() => onChange(on ? value.filter((x) => x !== a.id) : [...value, a.id])}>
              <span className="check box">{on && <CheckMark />}</span>
              <span className="choice-icon"><AppLogo id={a.id} /></span>
              <span className="grow"><span className="title">{a.name}</span></span>
            </button>
          );
        })}
        {!shown.length && <p className="app-none">{t("No app is called “{query}”", { query: query.trim() })}</p>}
      </div>
      {/* At app level: the scrolling content's fade mask would clip it. */}
      {menu && createPortal(
        <div ref={menuRef} className="menu floating" role="menu" style={{ left: menu.x, top: menu.y }}>
          <button role="menuitem" onClick={() => { setMenu(null); onReinstall?.(menu.app); }}><IconRefresh size={16} />{t("Reinstall")}</button>
          <button role="menuitem" className="danger" onClick={() => { setMenu(null); onUninstall?.(menu.app); }}><IconTrash size={16} />{t("Uninstall")}</button>
        </div>,
        document.body,
      )}
    </div>
  );
}

let cleanupCache: CleanupLevel[] | null = null;
export function useCleanupLevels() {
  const [levels, setLevels] = useState<CleanupLevel[]>(cleanupCache ?? []);
  useEffect(() => {
    if (!cleanupCache) api.cleanupLevels().then((l) => { cleanupCache = l; setLevels(l); }).catch(() => {});
  }, []);
  return levels;
}

export function CleanupPicker({ levels, value, onChange }: { levels: CleanupLevel[]; value: CleanupLevelId; onChange: (v: CleanupLevelId) => void }) {
  const rank = Math.max(0, levels.findIndex((l) => l.id === value));
  const items = levels.slice(0, rank + 1).flatMap((l) => l.items);
  return (
    <div className="cleanup-picker">
      <div className="segment-row">
        <Segmented value={value} onChange={onChange} options={levels.map((l) => ({ value: l.id, label: translateModule(l.name) }))} />
      </div>
      {items.length ? (
        <ul className="cleanup-items">
          {items.map((i) => <li key={i.id}><IconCheck size={14} />{translateModule(i.description)}</li>)}
        </ul>
      ) : <span className="hint">{t("Windows as it comes, with its stock apps and settings.")}</span>}
      {items.length > 0 && <span className="hint">{t("Microsoft Defender, Windows Update, SmartScreen and the firewall are left alone.")}</span>}
    </div>
  );
}

export function IsoPicker({ isos, value, onChange, onBrowse, allowNone }: {
  isos: IsoFile[] | null; value: string | null; onChange: (v: string | null) => void; onBrowse: () => void; allowNone?: boolean;
}) {
  return (
    <div className="choice-list" role="radiogroup">
      {isos === null && <div className="skeleton" style={{ height: 52 }} />}
      {allowNone && (
        <button type="button" role="radio" aria-checked={value === null} className={`choice ${value === null ? "on" : ""}`} onClick={() => onChange(null)}>
          <span className="check">{value === null && <CheckMark />}</span>
          <span className="grow"><span className="title">{t("Choose when creating the machine")}</span></span>
        </button>
      )}
      {isos?.map((f) => (
        <button type="button" role="radio" aria-checked={value === f.path} key={f.path} disabled={f.missing}
          className={`choice ${value === f.path ? "on" : ""} ${f.missing ? "missing" : ""}`} onClick={() => onChange(f.path)} title={f.path}>
          <span className="check">{value === f.path && <CheckMark />}</span>
          {f.missing ? <IconAlertTriangle size={18} className="choice-icon" /> : <IconDisc size={18} className="choice-icon" />}
          <span className="grow">
            <span className="title">{f.name}</span>
            <span className="desc">{isoDetail(f)}</span>
          </span>
        </button>
      ))}
      <button type="button" className="choice" onClick={onBrowse}>
        <span className="check plain"><IconFolderOpen size={16} /></span>
        <span className="grow"><span className="title">{isos?.length ? t("Find another ISO") : t("Choose ISO")}</span></span>
      </button>
    </div>
  );
}

export function isoDetail(f: IsoFile) {
  if (f.missing) return t("No longer at this path");
  const parts = [];
  if (f.sizeGB > 0) parts.push(`${f.sizeGB} GB`);
  if (f.usedBy?.length) parts.push(t("Used in {names}", { names: f.usedBy.join(", ") }));
  else if (!f.remembered) parts.push(f.path.includes("\\Desktop\\") ? t("On the desktop") : t("In Downloads"));
  return parts.join(" · ");
}

export function useMonitors() {
  const [monitors, setMonitors] = useState<HostMonitor[]>([]);
  useEffect(() => { api.monitors().then(setMonitors).catch(() => {}); }, []);
  return monitors;
}


export function MonitorPicker({ monitors, value, onChange, inherited }: {
  monitors: HostMonitor[]; value: string; onChange: (v: string) => void;
  inherited?: string;
}) {
  const primary = monitors.find((m) => m.primary) ?? monitors[0];
  const known = value === "default" || value === "primary" || monitors.some((m) => m.id === value);
  const detail = (m: HostMonitor) => `${m.width}×${m.height} · ${m.hz} Hz`;
  const inheritedName = inherited === undefined ? "" : inherited === "primary" ? primary?.name ?? "" : monitors.find((m) => m.id === inherited)?.name ?? "";
  const options: DropdownOption<string>[] = [
    ...(inherited !== undefined ? [{ value: "default", label: t("Default"), detail: inheritedName ? t("As in Settings, {name}", { name: inheritedName }) : t("As in Settings"), icon: <IconAdjustments size={17} /> }] : []),
    { value: "primary", label: t("Main"), detail: primary ? t("Windows' main one, now {name}", { name: primary.name }) : t("Windows' main one"), icon: <IconDeviceDesktopStar size={17} /> },
    ...monitors.map((m) => ({ value: m.id, label: m.name, detail: detail(m), icon: <IconDeviceDesktop size={17} /> })),
    ...(known ? [] : [{ value, label: t("Disconnected"), detail: t("Opens on the main one"), icon: <IconDeviceDesktopOff size={17} /> }]),
  ];
  return <Dropdown label={t("Monitor")} value={value} options={options} onChange={onChange} />;
}

/** The monitors a machine opens on: each one checked is a screen of the machine, and the starred one is the main
 * screen (its picture, panel and sound). Up to `max` screens. */
export function ScreensPicker({ monitors, main, second, inherited, max, onChange }: {
  monitors: HostMonitor[]; main: string; second: string | null; inherited: string; max: 1 | 2;
  onChange: (v: { main: string; second: string | null }) => void;
}) {
  const [open, setOpen] = useState<{ x: number; y: number; width: number } | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const mainId = resolveMonitor(monitors, main, inherited)?.id ?? "";
  const secondId = max > 1 && second && second !== mainId && monitors.some((m) => m.id === second) ? second : null;
  const name = (id: string | null) => monitors.find((m) => m.id === id)?.name ?? "";
  const detail = (m: HostMonitor) => `${m.width}×${m.height} · ${m.hz} Hz`;
  const mainMonitor = monitors.find((m) => m.id === mainId);
  const show = () => {
    const r = button.current!.getBoundingClientRect();
    const width = Math.max(r.width, 340);
    const x = r.left + width > window.innerWidth - 8 ? Math.max(8, r.right - width) : r.left;
    const need = monitors.length * 48 + 12;
    const below = window.innerHeight - r.bottom - 18 >= need || window.innerHeight - r.bottom >= r.top;
    setOpen({ x, y: below ? r.bottom + 6 : -(window.innerHeight - r.top + 6), width });
  };
  useEffect(() => {
    if (!open) return;
    const outside = (e: Event) => {
      const n = e.target as Node;
      if (!list.current?.contains(n) && !button.current?.contains(n)) setOpen(null);
    };
    const close = () => setOpen(null);
    window.addEventListener("pointerdown", outside, true);
    window.addEventListener("resize", close);
    window.addEventListener("scroll", close, true);
    return () => {
      window.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("scroll", close, true);
    };
  }, [open]);
  // A click on a monitor turns its screen on or off; the main screen goes off only when another takes its place.
  const toggle = (id: string) => {
    if (id === mainId) {
      if (secondId) onChange({ main: secondId, second: null });
    } else if (id === secondId) {
      onChange({ main, second: null });
    } else if (max === 1) {
      onChange({ main: id, second: null });
    } else if (!secondId) {
      onChange({ main, second: id });
    }
  };
  const makeMain = (id: string) => {
    if (id === mainId) return;
    onChange({ main: id, second: mainId });
  };
  const two = !!secondId;
  return (
    <>
      <button ref={button} type="button" className={`dropdown${open ? " open" : ""}`} aria-haspopup="listbox" aria-expanded={!!open}
        aria-label={t("Monitors")} onClick={() => (open ? setOpen(null) : show())}
        onKeyDown={(e) => { if (e.key === "Escape") setOpen(null); }}>
        <span className="dropdown-icon">{two ? <IconColumns2 size={17} /> : <IconDeviceDesktop size={17} />}</span>
        <span className="dropdown-text">
          <span className="dropdown-label">{two ? t("{a} and {b}", { a: name(mainId), b: name(secondId) }) : name(mainId)}</span>
          <span className="dropdown-detail">{two ? t("Main screen on {name}", { name: name(mainId) }) : mainMonitor ? detail(mainMonitor) : ""}</span>
        </span>
        <IconChevronDown size={16} className="dropdown-chevron" />
      </button>
      {open && createPortal(
        <div ref={list} className="dropdown-list screens-list" role="listbox" aria-multiselectable="true" aria-label={t("Monitors")}
          style={{ left: open.x, width: open.width, ...(open.y >= 0 ? { top: open.y } : { bottom: -open.y }) }}>
          {monitors.map((m) => {
            const on = m.id === mainId || m.id === secondId;
            const isMain = m.id === mainId;
            const full = !on && max > 1 && !!secondId;
            return (
              <div key={m.id} className={`screens-row${on ? " on" : ""}`}>
                <button type="button" role="option" aria-selected={on} disabled={full || (isMain && !secondId)} className="screens-pick" onClick={() => toggle(m.id)}>
                  <span className="check box">{on && <CheckMark />}</span>
                  <span className="dropdown-text">
                    <span className="dropdown-label">{m.name}</span>
                    <span className="dropdown-detail">{detail(m)}</span>
                  </span>
                </button>
                {on && max > 1 && (
                  <button type="button" className={`screens-main${isMain ? " is" : ""}`} aria-pressed={isMain} disabled={isMain}
                    title={isMain ? t("Main screen") : t("Make main")} onClick={() => makeMain(m.id)}>
                    {isMain ? <IconStarFilled size={14} /> : <IconStar size={14} />}
                    <span>{isMain ? t("Main") : t("Make main")}</span>
                  </button>
                )}
              </div>
            );
          })}
        </div>,
        portalRoot(button.current),
      )}
    </>
  );
}

export function resolveMonitor(monitors: HostMonitor[], value: string, inherited: string): HostMonitor | undefined {
  const id = value === "default" ? inherited : value;
  return monitors.find((m) => m.id === id) ?? monitors.find((m) => m.primary) ?? monitors[0];
}

const COMMON_FPS = [240, 165, 144, 120, 90, 60, 30];

export function FpsPicker({ value, monitor, onChange }: { value: number; monitor: HostMonitor | undefined; onChange: (fps: number) => void }) {
  const hz = monitor?.hz ?? 60;
  const listed = COMMON_FPS.filter((f) => f < hz);
  const inList = value === MONITOR_FPS || listed.includes(value);
  const [custom, setCustom] = useState(!inList);
  const [text, setText] = useState(inList ? "" : String(value));
  // A value set from outside (a use, Descartar) decides the mode; the one this picker just sent while custom does not.
  const sent = useRef<number | null>(null);
  useEffect(() => {
    if (sent.current === value) return;
    sent.current = null;
    setCustom(!inList);
    if (!inList) setText(String(value));
  }, [inList, value]);
  const emit = (fps: number) => { sent.current = fps; onChange(fps); };
  // Focus only on picking Personalizado: focusing on open scrolled the page down to it.
  const [picked, setPicked] = useState(false);

  const options: DropdownOption<string>[] = [
    { value: "monitor", label: t("{hz} FPS, like the monitor", { hz }), detail: monitor ? t("Smoothest on {name}", { name: monitor.name }) : t("Smoothest on your monitor"), icon: <IconDeviceDesktop size={17} />, tone: "accent" as const },
    ...[...listed.filter((f) => hz % f === 0), ...listed.filter((f) => hz % f !== 0)].map((f) => hz % f === 0
      ? { value: String(f), label: `${f} FPS`, detail: f === 60 ? t("Even, for movies and video") : f <= 30 ? t("Even, the lightest load on the GPU") : t("Even, less load on the GPU"),
        icon: f === 60 ? <IconMovie size={17} /> : <IconWaveSine size={17} />, tone: "ok" as const }
      : { value: String(f), label: `${f} FPS`, detail: t("May stutter"), icon: <IconWaveSawTool size={17} />, tone: "warn" as const }),
    { value: "custom", label: t("Custom"), detail: t("10 to 480, may not look even"), icon: <IconAdjustments size={17} /> },
  ];
  const chosen = custom ? "custom" : value === MONITOR_FPS ? "monitor" : String(value);
  const typed = Number(text);
  const valid = /^\d+$/.test(text) && typed >= 10 && typed <= 480;

  return (
    <div className="fps-picker">
      <Dropdown label={t("Frames per second")} value={chosen} options={options} onChange={(v) => {
        if (v === "custom") {
          const start = value === MONITOR_FPS ? hz : value;
          setCustom(true); setPicked(true); setText(String(start)); emit(start); return;
        }
        setCustom(false);
        onChange(v === "monitor" ? MONITOR_FPS : Number(v));
      }} />
      {custom && (
        <div className="fps-custom">
          <label className="fps-input">
            <input className="text-input" inputMode="numeric" value={text} aria-label={t("Custom FPS")} autoFocus={picked}
              onChange={(e) => {
                const typedText = e.target.value.replace(/\D/g, "").slice(0, 3);
                setText(typedText);
                const n = Number(typedText);
                if (typedText && n >= 10 && n <= 480) emit(n);
              }} />
            <span>FPS</span>
          </label>
          {!valid && <span className="error-text">{t("Enter a value from 10 to 480")}</span>}
        </div>
      )}
    </div>
  );
}

// Why the GPU choice is off on this PC: an update fixes it, or GpuVM can't confirm the fix.
export function gpuBlockedText(kind: string | null) {
  return kind === "outdated" ? t("Update Windows to share the GPU. It lacks the July 2026 security fix.")
    : t("GPU off. GpuVM can't confirm this Windows has the July 2026 security fix.");
}

import { useEffect, useRef } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  IconActivity, IconAd, IconCheck, IconPointFilled, IconBolt, IconBrandWindows, IconEyeOff, IconTrash, IconBrandBing, IconBrandOnedrive, IconBrandTeams, IconBug, IconCards, IconHistory, IconLayoutDashboard, IconMap,
  IconMovie, IconNews, IconPlayerPlay, IconPuzzle, IconSparkles, IconSpeakerphone, type Icon,
} from "@tabler/icons-react";
import { t, translateModule } from "./i18n";
import { animFps, frameClock, onAnimBudget, paceFrame, themeEpoch } from "./animBudget";

export const CLEANUP_LOOK: Record<string, { pieces: { icon: Icon; color: string }[]; readonly name: string; readonly line: string; readonly done: string }> = {
  "telemetry-minimum": { pieces: [{ icon: IconActivity, color: "#c2410c" }], get name() { return t("Diagnostic data"); }, get line() { return t("Windows sends usage data to Microsoft"); }, get done() { return t("Windows sends the minimum to Microsoft"); } },
  advertising: { pieces: [{ icon: IconAd, color: "#b45309" }], get name() { return t("Advertising ID"); }, get line() { return t("Ads built from your data"); }, get done() { return t("No ads built from your data"); } },
  "activity-history": { pieces: [{ icon: IconHistory, color: "#c2410c" }], get name() { return t("Activity history"); }, get line() { return t("Your activity is sent to the cloud"); }, get done() { return t("Your activity stays on the machine"); } },
  suggestions: { pieces: [{ icon: IconSpeakerphone, color: "#be185d" }], get name() { return t("Promoted apps"); }, get line() { return t("Suggestions and apps that install themselves"); }, get done() { return t("No suggestions or self-installing apps"); } },
  "web-search": { pieces: [{ icon: IconBrandBing, color: "#0e7490" }], get name() { return t("Bing in Start"); }, get line() { return t("Your PC searches go to the web"); }, get done() { return t("Your searches stay on the PC"); } },
  "copilot-recall": { pieces: [{ icon: IconSparkles, color: "#7c3aed" }], get name() { return t("Copilot and Recall"); }, get line() { return t("AI assistant and screenshots"); }, get done() { return t("No assistant or screenshots"); } },
  "store-apps": {
    pieces: [{ icon: IconNews, color: "#dc2626" }, { icon: IconCards, color: "#15803d" }, { icon: IconMovie, color: "#7e22ce" }, { icon: IconBrandTeams, color: "#4f46e5" }],
    get name() { return t("Preinstalled apps"); }, get line() { return t("News, Weather, Solitaire, Clipchamp, Teams…"); }, get done() { return t("Windows arrives without preinstalled apps"); },
  },
  onedrive: { pieces: [{ icon: IconBrandOnedrive, color: "#1d4ed8" }], get name() { return t("OneDrive"); }, get line() { return t("Installs and reinstalls itself"); }, get done() { return t("Removed, won't reinstall"); } },
  widgets: { pieces: [{ icon: IconLayoutDashboard, color: "#0369a1" }], get name() { return t("Widgets"); }, get line() { return t("News and interests on the taskbar"); }, get done() { return t("The taskbar stays clean"); } },
  "telemetry-services": { pieces: [{ icon: IconBug, color: "#c2410c" }], get name() { return t("Error reporting"); }, get line() { return t("Services that report to Microsoft"); }, get done() { return t("Errors aren't reported to Microsoft"); } },
  "unneeded-services": { pieces: [{ icon: IconMap, color: "#475569" }], get name() { return t("Unused services"); }, get line() { return t("Maps, location, fax, demo mode"); }, get done() { return t("Maps, location, fax and demo mode off"); } },
  "background-apps": { pieces: [{ icon: IconPlayerPlay, color: "#475569" }], get name() { return t("Background apps"); }, get line() { return t("Store apps always running"); }, get done() { return t("Store apps only run when you open them"); } },
};
const UNKNOWN = { icon: IconPuzzle, color: "#525252" };

export const LEVEL_LOOK: Record<string, { icon: React.ReactNode; readonly tagline: string }> = {
  none: { icon: <IconBrandWindows size={18} />, get tagline() { return t("As it comes"); } },
  privacy: { icon: <IconEyeOff size={18} />, get tagline() { return t("Less data to Microsoft"); } },
  apps: { icon: <IconTrash size={18} />, get tagline() { return t("Removes the preinstalled"); } },
  minimal: { icon: <IconBolt size={18} />, get tagline() { return t("Only the essentials"); } },
};

interface Piece { item: string; color: string; image: HTMLImageElement; tint?: { color: string; canvas: HTMLCanvasElement } }

// Per second: a piece fades out in about a tenth of a second, at any frame rate.
const FADE_RATE = 30;

export function CleanupFlow({ items, removed }: { items: string[]; removed: Set<string> }) {
  const ref = useRef<HTMLCanvasElement>(null);
  const gone = useRef(removed);
  gone.current = removed;
  const key = items.join(",");

  useEffect(() => {
    const canvas = ref.current;
    if (!canvas) return;
    const pieces: Piece[] = items.flatMap((id) => (CLEANUP_LOOK[id]?.pieces ?? [UNKNOWN]).map((p) => {
      const image = new Image();
      image.src = `data:image/svg+xml;utf8,${encodeURIComponent(renderToStaticMarkup(<p.icon size={48} color="#ffffff" stroke={2} />))}`;
      return { item: id, color: p.color, image };
    }));
    if (!pieces.length) return;
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const tinted = (piece: Piece, color: string) => {
      if (piece.tint?.color === color) return piece.tint.canvas;
      if (!piece.image.complete || !piece.image.naturalWidth) return null;
      const c = document.createElement("canvas");
      c.width = c.height = 48;
      const t = c.getContext("2d")!;
      t.drawImage(piece.image, 0, 0, 48, 48);
      t.globalCompositeOperation = "source-in";
      t.fillStyle = color;
      t.fillRect(0, 0, 48, 48);
      piece.tint = { color, canvas: c };
      return c;
    };
    const noise = (a: number, b: number) => Math.abs(Math.sin(a * 12.9898 + b * 78.233) * 43758.5453) % 1;
    const start = performance.now();
    const fade = new Map<string, number>();
    const clock = frameClock();
    let w = canvas.clientWidth, h = canvas.clientHeight, visible = true, drawnAt = 0, last = start, epoch = -1;
    let ink = "", surface = "", accent = "", pieceBg = "";

    const draw = (now: number) => {
      const t = reduced ? 3 : (now - start) / 1000;
      const dt = Math.min(0.1, Math.max(0, now - last) / 1000);
      last = now;
      if (!w || !h) return;
      const d = window.devicePixelRatio || 1;
      if (canvas.width !== Math.round(w * d) || canvas.height !== Math.round(h * d)) { canvas.width = Math.round(w * d); canvas.height = Math.round(h * d); }
      if (epoch !== themeEpoch()) {
        epoch = themeEpoch();
        const css = getComputedStyle(canvas);
        ink = css.getPropertyValue("--text").trim() || "#ebe8e1";
        surface = css.getPropertyValue("--surface-2").trim() || "#1f1f1f";
        accent = css.getPropertyValue("--accent").trim() || "#7d9cf0";
        pieceBg = css.getPropertyValue("--pick-bg").trim() || "#262626";
      }
      const step = reduced ? 1 : 1 - Math.exp(-FADE_RATE * dt);
      for (const piece of pieces) {
        const target = gone.current.has(piece.item) ? 1 : 0;
        const f = fade.get(piece.item) ?? target;
        fade.set(piece.item, f + (target - f) * step);
      }
      const g = canvas.getContext("2d")!;
      g.setTransform(d, 0, 0, d, 0, 0);
      g.clearRect(0, 0, w, h);
      const cx = w / 2, cy = h / 2, s = 22, gap = 3, core = 3 * s + 2 * gap;
      const lanes: [string, number][] = [];
      for (let i = -1; i <= 1; i++) for (const side of ["L", "R", "T", "B"]) lanes.push([side, (side === "L" || side === "R" ? cy : cx) + i * (s + gap) - s / 2]);
      lanes.forEach(([side, pos], li) => {
        const len = (side === "L" || side === "R" ? cx : cy) - core / 2 - gap;
        const speed = 16 + (li % 4) * 4;
        const count = Math.max(1, Math.floor((len + s) / (s + gap)));
        const loop = count * (s + gap);
        for (let k = 0; k < count; k++) {
          const travelled = (t * speed + k * (s + gap)) % loop;
          const progress = travelled / len;
          if (progress > 1) continue;
          const v = noise(li, k);
          const piece = v < 0.45 ? pieces[Math.floor((v / 0.45) * pieces.length)] : null;
          let x: number, y: number;
          if (side === "L") { x = travelled - s; y = pos; } else if (side === "R") { x = w - travelled; y = pos; }
          else if (side === "T") { x = pos; y = travelled - s; } else { x = pos; y = h - travelled; }
          g.beginPath();
          g.roundRect(x, y, s, s, 5);
          if (!piece) { g.globalAlpha = 0.06; g.fillStyle = ink; g.fill(); continue; }
          const alpha = 1 - (fade.get(piece.item) ?? 0) * Math.min(1, Math.max(0, (progress - 0.3) / 0.2));
          if (alpha <= 0.01) continue;
          g.globalAlpha = alpha;
          g.fillStyle = pieceBg;
          g.fill();
          const icon = tinted(piece, accent);
          if (icon) g.drawImage(icon, x + 4, y + 4, s - 8, s - 8);
        }
      });
      g.globalAlpha = 1;
      g.beginPath();
      g.roundRect(cx - core / 2, cy - core / 2, core, core, 14);
      g.fillStyle = surface;
      g.fill();
      g.strokeStyle = ink;
      g.globalAlpha = 0.18;
      g.stroke();
      g.globalAlpha = 1;
      g.fillStyle = accent;
      for (const [a, b] of [[-17, -17], [2, -17], [-17, 2], [2, 2]]) { g.beginPath(); g.roundRect(cx + a, cy + b, 15, 15, 3); g.fill(); }
    };
    const loop = (now: number) => {
      const cap = animFps();
      if (cap === 0 || !visible || document.hidden) return;
      const due = paceFrame(now, drawnAt, cap);
      if (due !== null) { drawnAt = due; draw(now); }
      clock.next(loop, drawnAt, cap);
    };
    const restart = () => {
      clock.stop();
      if (!visible || document.hidden || animFps() === 0) return;
      if (reduced) requestAnimationFrame(draw);
      else { last = performance.now(); clock.next(loop, drawnAt, animFps()); }
    };
    const io = new IntersectionObserver(([e]) => { visible = e.isIntersecting; restart(); });
    io.observe(canvas);
    const resize = new ResizeObserver(() => { w = canvas.clientWidth; h = canvas.clientHeight; if (reduced || !clock.running()) restart(); });
    resize.observe(canvas);
    const theme = new MutationObserver(() => { if (reduced) restart(); });
    theme.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme", "data-accent"] });
    const offBudget = onAnimBudget(restart);
    document.addEventListener("visibilitychange", restart);
    restart();
    return () => { clock.stop(); io.disconnect(); resize.disconnect(); theme.disconnect(); offBudget(); document.removeEventListener("visibilitychange", restart); };
  }, [key]);

  return <canvas ref={ref} className="cleanup-flow" aria-hidden="true" />;
}

export function CleanupItems({ items, removed }: { items: { id: string; description: string }[]; removed: Set<string> }) {
  return (
    <ul className="cleanup-items">
      {items.map((i) => {
        const drop = removed.has(i.id);
        const look = CLEANUP_LOOK[i.id];
        return (
          <li key={i.id} className={drop ? "drop" : "keep"} title={translateModule(i.description)}>
            {drop ? <IconCheck size={14} /> : <IconPointFilled size={14} />}
            <span><span className="ci-name">{look?.name ?? translateModule(i.description)}</span>{look && <span className="ci-line">{drop ? look.done : look.line}</span>}</span>
          </li>
        );
      })}
    </ul>
  );
}

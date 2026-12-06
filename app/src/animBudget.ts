import { inTauri } from "./api";
import { readPrefs } from "./prefs";

type Cover = { picture: boolean; hidden: boolean };
// A viewer's picture over the page, and the main window out of sight (minimized, in the tray or under other windows).
let cover: Cover = { picture: false, hidden: false };
let focused = typeof document !== "undefined" ? document.hasFocus() : true;
let user = readPrefs();
const listeners = new Set<() => void>();
const changed = () => listeners.forEach((l) => l());

if (typeof window !== "undefined") {
  let ask = () => {};
  window.addEventListener("focus", () => { focused = true; changed(); ask(); });
  window.addEventListener("blur", () => { focused = false; changed(); });
  const reread = () => { user = readPrefs(); changed(); };
  window.addEventListener("gpuvm-prefs", reread);
  window.addEventListener("storage", (e) => { if (e.key === "gpuvm.prefs") reread(); });
  if (inTauri) {
    // Listening first, then asking: a change announced before an answer arrives is newer than that answer.
    let heard = 0;
    const take = (c: Cover) => { cover = { picture: !!c.picture, hidden: !!c.hidden }; changed(); };
    import("@tauri-apps/api/event")
      .then(({ listen }) => listen<Cover>("viewer-cover", (e) => { heard++; take(e.payload); }))
      .then(() => import("@tauri-apps/api/core"))
      .then(({ invoke }) => {
        ask = () => {
          const before = heard;
          invoke<Cover>("viewer_covered").then((c) => { if (heard === before) take(c); }).catch(() => {});
        };
        ask();
      })
      .catch(() => {});
  }
}

export function animFps(): number | undefined {
  // A window in front can always be seen, whatever the last word about it was.
  if (cover.picture || (cover.hidden && !focused)) return 0;
  const caps = [(window as { __gpuvmFps?: number }).__gpuvmFps, user.animFps || undefined, focused ? undefined : 30]
    .filter((c): c is number => !!c);
  return caps.length ? Math.min(...caps) : undefined;
}

/** Keeps the phase, so 60 on a 75 or 144 Hz monitor gives 60 (gating on the gap since the last frame gave 37-50). */
export function paceFrame(now: number, drawnAt: number, cap: number | undefined): number | null {
  if (!cap) return now;
  const every = 1000 / cap;
  if (now - drawnAt < every - 1) return null;
  return Math.max(drawnAt + every, now - every);
}

// WebView2 holds back the timers of a window it thinks is covered: a timer that comes back far too late means waiting
// on every frame again for a while, so the animation never stalls.
let timersHeldUntil = 0;

/** Waits for the frame where a capped draw is due: a timer sleeps through the refreshes `paceFrame` would skip. */
export function frameClock() {
  let raf = 0, timer = 0;
  const stop = () => {
    cancelAnimationFrame(raf);
    clearTimeout(timer);
    raf = timer = 0;
  };
  const next = (draw: FrameRequestCallback, drawnAt: number, cap: number | undefined) => {
    stop();
    const cb = (t: number) => { stop(); draw(t); };
    // A page that gets no frames for a while (the compositor held back) still draws, on a timer.
    const frame = () => {
      raf = requestAnimationFrame(cb);
      timer = window.setTimeout(() => cb(performance.now()), 250);
    };
    const now = performance.now();
    const wait = cap && now > timersHeldUntil ? drawnAt + 1000 / cap - now - 2 : 0;
    if (wait > 4) {
      const at = now + wait;
      timer = window.setTimeout(() => {
        if (performance.now() - at > 250) timersHeldUntil = performance.now() + 10_000;
        frame();
      }, wait);
    } else frame();
  };
  return { next, stop, running: () => raf !== 0 || timer !== 0 };
}

let styleEpoch = 0;
if (typeof window !== "undefined" && typeof MutationObserver !== "undefined") {
  const bump = () => { styleEpoch++; };
  new MutationObserver(bump).observe(document.documentElement, { attributes: true, subtree: true, attributeFilter: ["data-theme", "data-accent"] });
  window.addEventListener("gpuvm-palette", bump);
}

/** Changes whenever the theme or the accent may have changed: colours read from CSS stay valid until then. */
export function themeEpoch(): number {
  return styleEpoch;
}

export function animDpr(): number {
  const q = Math.min(100, Math.max(25, user.animQuality || 100)) / 100;
  return (window.devicePixelRatio || 1) * q;
}

export function onAnimBudget(cb: () => void): () => void {
  listeners.add(cb);
  return () => { listeners.delete(cb); };
}

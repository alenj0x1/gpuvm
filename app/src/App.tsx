import { useCallback, useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { IconAlertTriangle, IconHome, IconLoader2, IconLock, IconPlugConnected, IconPlus, IconPower, IconRefresh, IconRobot, IconSettings, IconShieldLock, IconStack2, IconToggleRight } from "@tabler/icons-react";
import { Preferences } from "./Preferences";
import { Library, type LibraryTab } from "./Library";
import { EmptyHome, Home, HomeSkeleton } from "./Home";
import { Logo } from "./Logo";
import { TripleSpark } from "./Chart";
import type { HostInfo, JobEvent, Platform, Sample, VmOverview } from "./types";
import { readPrefs } from "./prefs";
import { api, inTauri, lock, onJob, relaunchAsAdmin, repairService, service, startJob as runJob } from "./api";
import { MachineIcon, renamePatternVariant } from "./machineIcon";
import { renameSceneStyle } from "./Scene";
import { renameDecor } from "./decor/store";
import { machinesIn, moveToSpace, renameInSpaces, reorderSpaces, showSpace, useShownSpace, useSpaces } from "./spaces";
import { ambientInfo } from "./ambient";
import { carriesMachine, carriesSpace, dragging, dragMachine, dragSpace, flashMachine, glide, onDragFinish } from "./dragMachine";
import { MAX_SAMPLES } from "./Chart";
import { VmView, type JobInfo } from "./VmView";
import { CreateDialog } from "./CreateDialog";
import { TitleBar } from "./TitleBar";
import { ViewerStage, ZOOM_MS, type ViewerPhase } from "./ViewerStage";
import { closeGoneViewers, leaveViewer, showViewer } from "./viewerStore";
import { Toasts, humanError, logError, stateText, useToasts, useScrollFade } from "./ui";
import { t, translateModule } from "./i18n";
import { AgentsView } from "./Agents";
import { waitingText } from "./jobWords";
import { LockFlowHost, LockedPage } from "./Lock";
import { refreshAgents, useAgents } from "./agentStore";

const NEW_VM = "__new__";
// Route of the preferences screen in the URL hash, shaped so it doesn't look like a VM name.
const PREFS = ":settings";
const LIBRARY = ":library";
const HOME = ":home";
const AGENTS = ":agents";

function AgentsNavItem({ active, onClick }: { active: boolean; onClick: () => void }) {
  const snap = useAgents();
  const waiting = snap.requests.length + snap.offers.filter((o) => o.state === "pending").length;
  const working = snap.clients.some((c) => c.state === "working");
  const needs = waiting > 0;
  return (
    <button className={`side-item side-home ${active ? "active" : ""}`} onClick={onClick} title={t("Agents")}>
      <span className="add-icon"><IconRobot size={16} /></span><span className="name">{t("Agents")}</span>
      {needs ? <span className="side-meta side-count" title={t("Waiting for you")}>{waiting}</span>
        : working ? <span className="side-meta"><span className="ag-dot side-working" /></span> : null}
    </button>
  );
}
const libraryTab = (route: string): LibraryTab | null => {
  if (!route.startsWith(LIBRARY)) return null;
  const tab = route.slice(LIBRARY.length + 1);
  return tab === "templates" || tab === "disks" || tab === "shared" || tab === "isos" ? tab : "profiles";
};

interface RunningJob extends JobInfo {
  vm: string;
  name: string;
  after?: () => void;
  failed?: () => void;
}

export function App({ embedded = false }: { embedded?: boolean } = {}) {
  const [sideRef, sideFade] = useScrollFade<HTMLElement>();
  const [vms, setVms] = useState<VmOverview[] | null>(null);
  const [host, setHost] = useState<HostInfo | null>(null);
  const [blocked, setBlocked] = useState<"stopping" | "stopped" | "missing" | "admin" | null>(null);
  const [stopWait, setStopWait] = useState<string[]>([]);
  const [repair, setRepair] = useState<{ busy: boolean; error: string | null }>({ busy: false, error: null });
  const [platform, setPlatform] = useState<Platform | null>(null);
  const [platformStep, setPlatformStep] = useState<{ busy: boolean; error: string | null }>({ busy: false, error: null });
  // Read again once the service answers (it may be stopped or missing when the app opens).
  useEffect(() => { if (!blocked) api.platform().then(setPlatform).catch(() => {}); }, [blocked]);
  // Machines made with Hyper-V before 1.2 move to GpuVM's engine once the platform is ready (each only once).
  const movedChecked = useRef(false);
  useEffect(() => {
    if (!platform?.ready || movedChecked.current || !inTauri) return;
    movedChecked.current = true;
    api.moveHyperVMachines().then((list) => {
      for (const m of list) {
        if (m.moved) push("ok", t("{name} now runs on GpuVM's engine, without Hyper-V.", { name: m.name }));
        else if (m.reason) push("warning", t("{name} couldn't move from Hyper-V yet: {reason}", { name: m.name, reason: humanError(m.reason) }));
        for (const note of m.notes ?? []) push("warning", `${m.name}: ${humanError(note)}`);
      }
      if (list.some((m) => m.moved)) void refresh();
    }).catch(() => {});
  }, [platform?.ready]);
  // "Restart now" takes the place of "Turn on": it waits a moment, so a second click meant for "Turn on" can't restart.
  const [restartReady, setRestartReady] = useState(false);
  useEffect(() => {
    if (!platform?.restartPending) { setRestartReady(false); return; }
    const timer = setTimeout(() => setRestartReady(true), 2000);
    return () => clearTimeout(timer);
  }, [platform?.restartPending]);
  const [readError, setReadError] = useState<string | null>(null);
  const [selected, setSelected] = useState(() => embedded ? HOME : decodeURIComponent(location.hash.slice(1)));
  const [collapsed, setCollapsed] = useState(() => { try { return localStorage.getItem("gpuvm.collapsed") === "1"; } catch { return false; } });
  const [creating, setCreating] = useState(false);
  const [createTemplate, setCreateTemplate] = useState<string | null>(null);
  const [createSpace, setCreateSpace] = useState<string | null>(null);
  const spaces = useSpaces();
  const shownSpaceId = useShownSpace();
  const [preview, setPreview] = useState<{ name: string; space: string; before: string | null } | null>(null);
  const [spaceOrder, setSpaceOrder] = useState<string[] | null>(null);
  const previewRef = useRef(preview); previewRef.current = preview;
  const spaceOrderRef = useRef(spaceOrder); spaceOrderRef.current = spaceOrder;
  useEffect(() => onDragFinish(() => {
    if (previewRef.current || spaceOrderRef.current) glide(() => { setPreview(null); setSpaceOrder(null); });
  }), []);
  const [createError, setCreateError] = useState<string | null>(null);
  const [jobs, setJobs] = useState<Record<string, RunningJob>>({});
  const [pending, setPending] = useState<Record<string, string>>({});
  const history = useRef<Record<string, Sample[]>>({});
  const renamed = useRef<{ from: string; to: string } | null>(null);
  const lastJson = useRef("");
  const lockedSeen = useRef(new Set<string>());
  const passwordAsked = useRef<Record<string, number>>({});
  const { toasts, push, dismiss } = useToasts();
  const creatingRef = useRef(creating);
  creatingRef.current = creating;
  const jobsRef = useRef(jobs);
  jobsRef.current = jobs;

  const refresh = useCallback(async () => {
    try {
      const list = await api.overview();
      for (const vm of list) {
        const prev = history.current[vm.name] ?? [];
        history.current[vm.name] = vm.state === "Running"
          ? [...prev, { cpu: vm.cpuPercent, gpu: vm.gpuPercent, mem: vm.memoryDemandGB }].slice(-MAX_SAMPLES)
          : [];
      }
      // Once a machine shows up locked, the app forgets what it kept of it (viewer state, last capture, recordings).
      const lockedNow = new Set(list.filter((v) => v.locked).map((v) => v.name));
      for (const name of lockedNow) if (!lockedSeen.current.has(name)) void lock.forget(name);
      lockedSeen.current = lockedNow;
      const json = JSON.stringify(list);
      if (json !== lastJson.current) { lastJson.current = json; setVms(list); }
      // The service changes a new copy's Windows password on its own once its Windows is ready; this only nudges it
      // sooner while the app is open: on its own connection (no job shown), at most once a minute per machine.
      const now = Date.now();
      for (const vm of list) {
        if (!vm.guestPasswordPending || now - (passwordAsked.current[vm.name] ?? 0) < 60_000) continue;
        passwordAsked.current[vm.name] = now;
        void runJob(`password-${vm.name}-${now}`, "Reset-GpuVMGuestPassword", { Name: vm.name, IfPending: true }).catch(() => {});
      }
      // Only from a list the module did give: a failed read never closes anything.
      void closeGoneViewers(list.map((v) => v.name));
      setBlocked(null);
      setReadError(null);
    } catch (e) {
      // Recognized in the module's own (English) words, before they are translated. A service stopped or stopping is
      // a state the person can choose in Settings, not an error for app.log.
      const raw = String(e);
      if (/GpuVM service is stopped/.test(raw)) setBlocked("stopped");
      else if (/GpuVM service is stopping/.test(raw)) setBlocked("stopping");
      else {
        const msg = humanError(e);
        if (/GpuVM service isn't installed/.test(raw)) setBlocked("missing");
        else if (raw.includes("administrator")) setBlocked("admin");
        else setReadError(msg);
      }
      setVms((v) => v ?? []);
    }
  }, []);

  const vmsRef = useRef(vms);
  vmsRef.current = vms;
  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout>;
    const loop = async () => {
      if (!document.hidden) await refresh();
      if (!alive) return;
      const anyRunning = vmsRef.current?.some((v) => v.state !== "Off");
      timer = setTimeout(loop, document.hidden ? 10000 : anyRunning ? 2000 : 6000);
    };
    loop();
    const wake = () => { if (!document.hidden) { clearTimeout(timer); loop(); } };
    document.addEventListener("visibilitychange", wake);
    return () => { alive = false; clearTimeout(timer); document.removeEventListener("visibilitychange", wake); };
  }, [refresh]);

  // A stop waits for the jobs running in the service, minutes at times: named while it waits, read again once it's done.
  useEffect(() => {
    if (blocked !== "stopping") return;
    let alive = true;
    const read = () => service.status().then((s) => {
      if (!alive) return;
      setStopWait(s.waiting ?? []);
      if (s.state !== "stopping") { clearInterval(id); refresh(); }
    }).catch(() => {});
    const id = setInterval(read, 2000);
    read();
    return () => { alive = false; clearInterval(id); };
  }, [blocked, refresh]);

  const disposableOff = (vms ?? []).filter((v) => v.disposable && v.state === "Off").map((v) => v.name).join("|");
  useEffect(() => {
    api.sweepDisposable().then((gone) => {
      if (!gone.length) return;
      refresh();
      push("ok", gone.length === 1 ? t("{name} was deleted when it shut down.", { name: gone[0] }) : t("{n} disposable machines were deleted when they shut down.", { n: gone.length }));
    }).catch(() => {});
  }, [disposableOff]);

  const disposableOn = (vms ?? []).some((v) => v.disposable && v.state === "Running");
  useEffect(() => {
    if (!disposableOn) return;
    const id = setInterval(() => { api.sweepDisposable().catch(() => {}); }, 30000);
    return () => clearInterval(id);
  }, [disposableOn]);

  // From the app, not the service: the temporary copy needs the person's DPAPI-protected passwords.
  useEffect(() => {
    const check = () => api.templates()
      .then((list) => { if (list.some((t) => t.stale && !t.updating)) return runJob("template-update", "Update-GpuVMTemplate", { Stale: true, Confirm: false }); })
      .catch(() => {});
    // Not right after the app opens: that is when the person starts a machine and needs the memory.
    const first = window.setTimeout(check, 600_000);
    const id = window.setInterval(check, 3_600_000);
    return () => { clearTimeout(first); clearInterval(id); };
  }, []);

  useEffect(() => { api.hostInfo().then((h) => setHost(h[0] ?? null)).catch(() => {}); }, []);
  useEffect(() => { if (!embedded) window.history.replaceState(null, "", selected ? `#${encodeURIComponent(selected)}` : " "); }, [selected, embedded]);
  useEffect(() => {
    if (embedded) return;
    const onHash = () => setSelected(decodeURIComponent(location.hash.slice(1)));
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, [embedded]);
  useEffect(() => { try { localStorage.setItem("gpuvm.collapsed", collapsed ? "1" : "0"); } catch {} }, [collapsed]);
  const [sideWidth, setSideWidth] = useState(() => { try { return Math.min(360, Math.max(200, Number(localStorage.getItem("gpuvm.sideWidth")) || 248)); } catch { return 248; } });
  const [resizing, setResizing] = useState(false);
  const press = useRef<{ x: number; moved: boolean; onLine: boolean } | null>(null);
  useEffect(() => { try { localStorage.setItem("gpuvm.sideWidth", String(sideWidth)); } catch {} }, [sideWidth]);
  const startResize = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    press.current = { x: e.clientX, moved: false, onLine: (e.target as HTMLElement).classList.contains("side-handle") };
  };
  const resize = (e: React.PointerEvent<HTMLDivElement>) => {
    const p = press.current;
    if (!p || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
    if (!p.moved && Math.abs(e.clientX - p.x) < 4) return;
    if (!p.moved) { p.moved = true; setResizing(true); }
    const x = e.clientX;
    if (x < 150) setCollapsed(true);
    else { setCollapsed(false); setSideWidth(Math.round(Math.min(360, Math.max(200, x)))); }
  };
  useEffect(() => {
    if (renamed.current && vms?.some((v) => v.name === renamed.current!.to)) renamed.current = null;
    if (renamed.current?.to === selected) return;
    if (selected !== PREFS && selected !== HOME && selected !== AGENTS && !libraryTab(selected) && vms && vms.length && !vms.some((v) => v.name === selected)) setSelected(HOME);
  }, [vms, selected]);

  // until is null while a job on the machine runs: that wait has no deadline, it ends with the job.
  const waitingView = useRef<{ name: string; until: number | null } | null>(null);
  const openForAgent = (name: string) => {
    const vm = vmsRef.current?.find((v) => v.name.toLowerCase() === name.toLowerCase());
    if (!vm || vm.state !== "Running") {
      const w = waitingView.current;
      if (!w || w.name !== name || w.until === null) waitingView.current = { name, until: Date.now() + 180000 };
      return;
    }
    const busy = Object.values(jobsRef.current).filter((j) => j.vm === vm.name);
    if (busy.length) {
      // A start on its way shows the picture itself; any other job (a cleanup, apps) is waited for, however long it runs.
      waitingView.current = busy.some((j) => j.cmd === "Connect-GpuVM") ? null : { name, until: null };
      return;
    }
    waitingView.current = null;
    // Entering it again would cover the picture for a moment and bring it back after the person sent it Home.
    if (viewingRef.current?.vm === vm.name && viewingRef.current.phase === "live") { showViewer(vm.name).catch(() => {}); return; }
    setSelected(vm.name);
    startJobRef.current?.(vm.name, "Connect-GpuVM", { Name: vm.name });
  };
  const openFromNotification = (name: string) => {
    const vm = vmsRef.current?.find((v) => v.name === name);
    if (!vm) return;
    setSelected(vm.name);
    if (vm.locked) return;
    if (Object.values(jobsRef.current).some((j) => j.vm === vm.name)) return;
    startJobRef.current?.(vm.name, "Connect-GpuVM", { Name: vm.name });
  };
  useEffect(() => {
    const w = waitingView.current;
    if (!w) return;
    if (w.until !== null && Date.now() > w.until) { waitingView.current = null; return; }
    openForAgent(w.name);
  }, [vms, jobs]); // eslint-disable-line react-hooks/exhaustive-deps
  const loaded = vms !== null;
  useEffect(() => {
    if (!inTauri || !loaded) return;
    import("@tauri-apps/api/core").then(({ invoke }) => invoke<string | null>("pending_agent_view")).then((name) => { if (name) openForAgent(name); }).catch(() => {});
  }, [loaded]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!inTauri) return;
    const offs: Promise<() => void>[] = [];
    import("@tauri-apps/api/event").then(({ listen }) => {
      offs.push(listen<string>("open-route", (e) => { if (e.payload === AGENTS) setSelected(AGENTS); }));
      offs.push(listen("agents-changed", () => { refreshAgents(); }));
      offs.push(listen<string>("agent-view", (e) => {
        import("@tauri-apps/api/core").then(({ invoke }) => invoke("agent_view_taken")).catch(() => {});
        openForAgent(e.payload);
      }));
      offs.push(listen<string>("open-viewer", (e) => openFromNotification(e.payload)));
    });
    return () => { offs.forEach((p) => p.then((off) => off())); };
  }, []);

  const [, repaint] = useState(0);
  useEffect(() => {
    const onPattern = () => repaint((n) => n + 1);
    window.addEventListener("gpuvm-pattern", onPattern);
    return () => window.removeEventListener("gpuvm-pattern", onPattern);
  }, []);

  useEffect(() => {
    let off: (() => void) | undefined;
    let cancelled = false;
    // Side effects (toasts, opening the dialog) stay outside the state updaters, which must be pure.
    onJob((e: JobEvent) => {
      const job = jobsRef.current[e.jobId];
      if (!job) return;
      if (e.type === "progress") {
        setJobs((all) => all[e.jobId] ? { ...all, [e.jobId]: { ...all[e.jobId], message: e.message!, log: [...all[e.jobId].log, e.message!] } } : all);
        return;
      }
      if (e.type === "warning") { push("warning", translateModule(e.message!)); return; }
      setJobs(({ [e.jobId]: _, ...rest }) => rest);
      if (!e.ok) job.failed?.();
      if (e.ok) job.after?.();
      else if (job.vm === NEW_VM) {
        setCreateError(humanError(e.error));
        if (!creatingRef.current) { push("error", t("Couldn't create {name}.", { name: job.name })); setCreating(true); }
      } else push("error", humanError(e.error));
      refresh();
    }).then((fn) => { if (cancelled) fn(); else off = fn; });
    return () => { cancelled = true; off?.(); };
  }, [push, refresh]);

  const [viewing, setViewing] = useState<{ vm: string; phase: ViewerPhase } | null>(null);
  const viewingRef = useRef(viewing);
  viewingRef.current = viewing;
  // The machine whose viewer presented a picture: from then on it can be on screen (revealed late) before the job ends.
  const [pictureVm, setPictureVm] = useState<string | null>(null);

  const enterMachine = useCallback((vm: string, reveal: () => Promise<unknown>, fallback?: () => void) => {
    setViewing({ vm, phase: "entering" });
    window.setTimeout(() => {
      // Sent Home meanwhile: the picture stays hidden.
      if (viewingRef.current?.vm !== vm || viewingRef.current.phase !== "entering") return;
      reveal()
        .then(() => setViewing((v) => (v?.vm === vm && v.phase === "entering" ? { vm, phase: "live" } : v)))
        .catch(() => {
          if (viewingRef.current?.vm !== vm || viewingRef.current.phase !== "entering") return;
          setViewing(null);
          fallback?.();
        });
    }, ZOOM_MS);
  }, []);
  const staleViewer = useRef(new Set<string>());

  const startJob = useCallback((vm: string, cmd: string, args: Record<string, unknown>, after?: () => void, failed?: () => void) => {
    if (cmd === "Connect-GpuVM") {
      const fresh = staleViewer.current.delete(vm);
      if (inTauri && !args.Pair && !fresh) {
        const reopen = () => {
          staleViewer.current.add(vm);
          startJobRef.current?.(vm, cmd, args, after, failed);
        };
        import("@tauri-apps/api/core")
          .then(({ invoke }) => invoke<boolean>("viewer_is_open", { vm }))
          .catch(() => false)
          .then((alive) => {
            if (alive) enterMachine(vm, () => showViewer(vm).then(() => after?.()), reopen);
            else reopen();
          });
        return;
      }
      setViewing({ vm, phase: "opening" });
      const done = after, fail = failed;
      after = () => {
        if (viewingRef.current?.vm === vm && viewingRef.current.phase === "opening") {
          enterMachine(vm, () => import("@tauri-apps/api/core").then(({ invoke }) => invoke("viewer_reveal", { vm })),
            () => push("error", translateModule("The viewer closed before showing the picture.")));
        } else leaveViewer(vm, readPrefs().viewerHome !== "disconnect");
        done?.();
      };
      failed = () => { setViewing((v) => (v?.vm === vm ? null : v)); fail?.(); };
    }
    if (cmd === "Connect-GpuVM" && !args.Monitor && !vmsRef.current?.find((v) => v.name === vm)?.client?.monitor) {
      args = { ...args, Monitor: readPrefs().monitor };
    }
    const jobId = `${cmd}-${Date.now()}`;
    const first = cmd === "Connect-GpuVM" ? t("Preparing") : cmd === "New-GpuVM" ? t("Checking this PC") : cmd === "Invoke-GpuVMPower" ? t("Shutting down") : t("Working");
    const job = { vm, cmd, message: first, log: [first], after, failed, name: String(args.Name ?? "") };
    // Also registered in the ref so events arriving before the next render are not lost.
    jobsRef.current = { ...jobsRef.current, [jobId]: job };
    setJobs((all) => ({ ...all, [jobId]: job }));
    runJob(jobId, cmd, args).catch((e) => {
      setJobs(({ [jobId]: _, ...rest }) => rest);
      failed?.();
      push("error", humanError(e));
    });
  }, [push]);

  const startJobRef = useRef(startJob);
  startJobRef.current = startJob;

  useEffect(() => {
    if (!inTauri) return;
    let off: (() => void) | undefined;
    let cancelled = false;
    import("@tauri-apps/api/event").then(({ listen }) => listen<{ from: string; to: string }>("viewer-switch", (e) => {
      const { from, to } = e.payload;
      import("@tauri-apps/api/core").then(({ invoke }) => invoke("viewer_send", { vm: from, msg: { type: "hide" } }).catch((err) => logError(`Hiding ${from} to switch to ${to}: ${humanError(err)}`)));
      setViewing({ vm: from, phase: "leaving" });
      window.setTimeout(() => startJob(to, "Connect-GpuVM", { Name: to }, () => {
        import("@tauri-apps/api/core").then(({ invoke }) => invoke("viewer_send", { vm: from, msg: { type: "quit" } }).catch((err) => logError(`Closing ${from} after switching to ${to}: ${humanError(err)}`)));
      }), ZOOM_MS);
    })).then((fn) => { if (cancelled) fn(); else off = fn; });
    return () => { cancelled = true; off?.(); };
  }, [startJob]);

  const leaveToHome = useCallback(async (vm: string) => {
    setSelected(HOME);
    setViewing({ vm, phase: "leaving" });
    leaveViewer(vm, readPrefs().viewerHome !== "disconnect");
    window.setTimeout(() => setViewing((v) => (v?.vm === vm && v.phase === "leaving" ? null : v)), ZOOM_MS);
  }, []);
  useEffect(() => {
    if (!inTauri) return;
    const offs: Promise<() => void>[] = [];
    import("@tauri-apps/api/event").then(({ listen }) => {
      offs.push(listen<{ vm: string }>("viewer-home", (e) => leaveToHome(e.payload.vm)));
      offs.push(listen<{ vm: string; msg: { type: string } }>("viewer", (e) => {
        if (e.payload.msg.type === "first-frame") setPictureVm(e.payload.vm);
        if (e.payload.msg.type === "closed" || e.payload.msg.type === "opened") setPictureVm((p) => (p === e.payload.vm ? null : p));
        if (e.payload.msg.type === "closed" && viewingRef.current?.vm === e.payload.vm && viewingRef.current.phase === "live") setViewing(null);
        // Home hides a picture on screen whatever the page is doing, even while it is still opening the machine.
        if (e.payload.msg.type === "home") {
          const v = viewingRef.current;
          if (v && v.vm !== e.payload.vm) leaveViewer(e.payload.vm, readPrefs().viewerHome !== "disconnect");
          else if (v?.phase !== "leaving") leaveToHome(e.payload.vm);
        }
      }));
    });
    return () => { offs.forEach((o) => o.then((f) => f())); };
  }, [leaveToHome]);

  const run = useCallback(async (vm: string, label: string, task: () => Promise<unknown>) => {
    setPending((p) => ({ ...p, [vm]: label }));
    try { await task(); await refresh(); return true; }
    catch (e) { push("error", humanError(e)); return false; }
    finally { setPending(({ [vm]: _, ...rest }) => rest); }
  }, [push, refresh]);

  const busyFor = (vm: string): JobInfo | null => {
    const job = Object.values(jobs).find((j) => j.vm === vm);
    if (job) return job;
    return pending[vm] ? { cmd: "", message: `${translateModule(pending[vm])}…`, log: [] } : null;
  };
  const createJob = Object.values(jobs).find((j) => j.vm === NEW_VM) ?? null;
  const current = vms?.find((v) => v.name === selected)
    ?? (renamed.current?.to === selected ? vms?.find((v) => v.name === renamed.current!.from) : undefined) ?? null;
  const onRenamed = (from: string, to: string) => {
    renamed.current = { from, to };
    history.current[to] = history.current[from] ?? [];
    delete history.current[from];
    renameSceneStyle(from, to);
    renamePatternVariant(from, to);
    renameDecor(from, to);
    renameInSpaces(from, to);
    setSelected(to);
  };

  if (blocked === "stopping" || blocked === "stopped" || blocked === "missing") {
    const stopping = blocked === "stopping";
    const stopped = blocked !== "missing";
    const fix = async () => {
      setRepair({ busy: true, error: null });
      try { await (stopped ? service.start() : repairService()); setRepair({ busy: false, error: null }); refresh(); }
      catch (e) { setRepair({ busy: false, error: humanError(e) }); }
    };
    return (
      <div className="app single">
        <TitleBar />
        <div className="empty">
          <Logo className="empty-logo" size={96} />
          <h2>{stopping ? t("The GpuVM service is stopping") : stopped ? t("The GpuVM service is stopped") : t("The GpuVM service is missing")}</h2>
          <p>{stopping
            ? waitingText(stopWait)
            : stopped ? t("It's the part of GpuVM that runs the machines. It's set to manual in Settings.") : t("It's the part of GpuVM that runs the machines. Repairing it asks for administrator permission once.")}</p>
          <button className="primary" onClick={fix} disabled={repair.busy || stopping}>
            {stopped ? <><IconPlugConnected size={17} />{repair.busy ? t("Starting…") : t("Start service")}</> : <><IconShieldLock size={17} />{repair.busy ? t("Repairing…") : t("Repair")}</>}
          </button>
          {repair.error && <span className="error-text">{repair.error}</span>}
        </div>
      </div>
    );
  }

  // Machines run on Windows' Virtual Machine Platform: turned on here, finished by a restart.
  if (!blocked && platform && !platform.ready) {
    const restart = platform.restartPending;
    const act = async () => {
      setPlatformStep({ busy: true, error: null });
      try {
        if (restart) {
          await api.restartHost();
          // Windows restarts in a few seconds; if that was cancelled, the button comes back.
          setTimeout(() => setPlatformStep({ busy: false, error: null }), 20000);
          return;
        }
        const done = await api.enablePlatform();
        setPlatform((p) => p && { ...p, restartPending: done.restartNeeded, canEnable: false, ready: !done.restartNeeded && p.ready });
        api.platform().then(setPlatform).catch(() => {});
        setPlatformStep({ busy: false, error: null });
      } catch (e) { setPlatformStep({ busy: false, error: humanError(e) }); }
    };
    return (
      <div className="app single">
        <TitleBar />
        <div className="empty">
          <Logo className="empty-logo" size={96} />
          <h2>{restart ? t("Restart to finish") : platform.canEnable ? t("Turn on Virtual Machine Platform") : t("Virtual Machine Platform isn't available")}</h2>
          <p>{restart
            ? t("Windows turns on Virtual Machine Platform when the PC starts again. Save your work first.")
            : platform.canEnable
              ? t("GpuVM runs machines on Windows' Virtual Machine Platform, which finishes turning on when the PC restarts.")
              : t("This version of Windows can't run virtual machines. GpuVM needs Windows 10 or 11 with virtualization on in the BIOS.")}</p>
          {(restart || platform.canEnable) && (
            <button className="primary" onClick={act} disabled={platformStep.busy || (restart && !restartReady)}>
              {restart ? <><IconPower size={17} />{platformStep.busy ? t("Restarting…") : t("Restart now")}</> : <><IconToggleRight size={17} />{platformStep.busy ? t("Turning on…") : t("Turn on")}</>}
            </button>
          )}
          {platformStep.error && <span className="error-text">{platformStep.error}</span>}
        </div>
      </div>
    );
  }

  if (blocked === "admin") {
    return (
      <div className="app single">
        <TitleBar />
        <div className="empty">
          <Logo className="empty-logo" size={96} />
          <h2>{t("GpuVM needs administrator permission")}</h2>
          <p>{t("Windows only lets an administrator create and control virtual machines.")}</p>
          <button className="primary" onClick={relaunchAsAdmin}><IconShieldLock size={17} />{t("Open as administrator")}</button>
        </div>
      </div>
    );
  }

  if (viewing) {
    const vm = vms?.find((v) => v.name === viewing.vm) ?? null;
    return (
      <div className={`app viewing ${viewing.phase}`}>
        <TitleBar>
          <button className="titlebar-back" onClick={() => leaveToHome(viewing.vm)} disabled={viewing.phase === "leaving" || (viewing.phase === "opening" && pictureVm !== viewing.vm)}>
            <IconHome size={15} />{t("Home")}
          </button>
          <span className="titlebar-machine"><MachineIcon name={viewing.vm} size={20} radius={6} />{viewing.vm}</span>
        </TitleBar>
        <ViewerStage vm={vm} phase={viewing.phase} step={busyFor(viewing.vm)?.message} />
        <Toasts toasts={toasts} dismiss={dismiss} />
      </div>
    );
  }

  return (
    <div className={`app ${collapsed ? "collapsed" : ""}${resizing ? " resizing" : ""}`} style={{ "--side-w": `${collapsed ? 64 : sideWidth}px` } as React.CSSProperties}>
      <TitleBar />
      <aside className="side">
        <div className="side-head">
          <span className="side-logo"><Logo size={28} /></span>
          <strong className="wordmark">gpuvm</strong>
        </div>
        {/* Gaps between groups take the drop too, or the cursor flickers to "not allowed" while crossing them. */}
        <nav ref={sideRef} className={`side-list ${sideFade}`}
          onDragOver={(e) => { if (carriesMachine(e) || carriesSpace(e)) { e.preventDefault(); e.dataTransfer.dropEffect = "move"; } }}
          onDrop={(e) => {
            if (!carriesMachine(e) && !carriesSpace(e)) return;
            e.preventDefault();
            const order = spaceOrderRef.current, p = previewRef.current;
            flushSync(() => {
              if (order && carriesSpace(e)) reorderSpaces(order);
              if (p && carriesMachine(e)) {
                const group = (e.currentTarget as HTMLElement).querySelector<HTMLElement>(`[data-space="${CSS.escape(p.space)}"]`);
                const shown = [...(group?.querySelectorAll<HTMLElement>("[data-vm]") ?? [])].map((el) => el.dataset.vm!).filter((n) => n !== p.name);
                moveToSpace(p.name, p.space, p.before, shown);
              }
              setPreview(null); setSpaceOrder(null);
            });
            if (p) flashMachine(p.name);
          }}>
          {(
            <button className={`side-item side-home ${selected === HOME ? "active" : ""}`} onClick={() => setSelected(HOME)} title={t("Home")}>
              <span className="add-icon"><IconHome size={16} /></span><span className="name">{t("Home")}</span>
            </button>
          )}
          <button className={`side-item side-home ${libraryTab(selected) ? "active" : ""}`} onClick={() => setSelected(LIBRARY)} title={t("Profiles, disks and ISOs")}>
            <span className="add-icon"><IconStack2 size={16} /></span><span className="name">{t("Library")}</span>
          </button>
          <AgentsNavItem active={selected === AGENTS} onClick={() => setSelected(AGENTS)} />
          {(() => {
            const order = spaceOrder ? [...spaces].sort((a, b) => spaceOrder.indexOf(a.id) - spaceOrder.indexOf(b.id)) : spaces;
            const groups = (spaces.length > 1 && vms ? order : [null]).map((sp) => {
              const space = sp ?? spaces[0];
              let list = vms ? (sp ? machinesIn(sp, vms, spaces) : machinesIn(spaces[0], vms, spaces)) : null;
              if (list && preview && vms) {
                const moving = vms.find((v) => v.name === preview.name);
                list = list.filter((v) => v.name !== preview.name);
                if (moving && preview.space === space.id) {
                  const k = preview.before ? list.findIndex((v) => v.name === preview.before) : -1;
                  list.splice(k < 0 ? list.length : k, 0, moving);
                }
              }
              return { sp, spaceId: space.id, list };
            });
            return groups.map(({ sp, spaceId, list }) => {
            const names = list?.map((v) => v.name) ?? [];
            const Icon = sp ? ambientInfo(sp.ambient).icon : null;
            return (
              <div key={sp?.id ?? "all"} className="side-group" data-space={spaceId}
                onDragOver={(e) => {
                  if (carriesSpace(e) && sp && dragging.space) {
                    e.preventDefault(); e.dataTransfer.dropEffect = "move";
                    if (dragging.space === sp.id) return;
                    const r = e.currentTarget.getBoundingClientRect();
                    const ids = groups.map((g) => g.spaceId).filter((id) => id !== dragging.space);
                    const k = ids.indexOf(sp.id) + (e.clientY < r.top + r.height / 2 ? 0 : 1);
                    ids.splice(k, 0, dragging.space);
                    if (ids.join() !== groups.map((g) => g.spaceId).join()) glide(() => setSpaceOrder(ids));
                    return;
                  }
                  const name = dragging.machine;
                  if (!carriesMachine(e) || !name) return;
                  e.preventDefault(); e.dataTransfer.dropEffect = "move";
                  const row = (e.target as HTMLElement).closest<HTMLElement>("[data-vm]");
                  if (row?.dataset.vm === name) return;
                  let before: string | null;
                  if (row) {
                    const r = row.getBoundingClientRect();
                    const rest = names.filter((n) => n !== name);
                    before = e.clientY < r.top + r.height / 2 ? row.dataset.vm! : rest[rest.indexOf(row.dataset.vm!) + 1] ?? null;
                  } else {
                    if (names.includes(name)) return;
                    before = null;
                  }
                  const cur = previewRef.current;
                  if (cur && cur.name === name && cur.space === spaceId && cur.before === before) return;
                  glide(() => setPreview({ name, space: spaceId, before }), name);
                }}
>
                {sp ? (
                  <button type="button" data-space-row={sp.id} draggable onDragStart={(e) => dragSpace(e, sp.id)}
                    className={`side-label side-space${spaceOrder && dragging.space === sp.id ? " dragged" : ""}${selected === HOME && shownSpaceId === sp.id ? " on" : ""}`} title={t("View {name}", { name: sp.name })}
                    onClick={() => { showSpace(sp.id); setSelected(HOME); }}>
                    {Icon && <Icon size={13} />}<span className="ellipsis">{sp.name}</span>
                  </button>
                ) : <span className="side-label">{t("Machines")}</span>}
                {vms === null && [0, 1, 2].map((i) => (
                  <div key={i} className="side-item side-skeleton" aria-hidden="true">
                    <span className="skeleton icon" />
                    <span className="name"><span className="skeleton line" /></span>
                  </div>
                ))}
                {list?.map((vm) => {
                  if (vm.locked) return (
                    <button key={vm.id} data-vm={vm.name} draggable onDragStart={(e) => dragMachine(e, vm.name)}
                      className={`side-item side-locked ${vm.name === selected ? "active" : ""}${preview?.name === vm.name ? " dragged" : ""}`} onClick={() => setSelected(vm.name)}
                      title={`${vm.name}, ${stateText(vm.state)}`}>
                      <span className="side-icon"><MachineIcon name={vm.name} size={28} radius={8} gray /><span className="side-lock-badge"><IconLock size={9} stroke={2.4} /></span></span>
                      <span className="name">{vm.name}</span>
                      <span className="side-meta side-locked-meta">{stateText(vm.state)}<IconLock size={14} /></span>
                    </button>
                  );
                  const busy = busyFor(vm.name);
                  return (
                    <button key={vm.id} data-vm={vm.name} draggable onDragStart={(e) => dragMachine(e, vm.name)}
                      className={`side-item ${vm.name === selected ? "active" : ""}${preview?.name === vm.name ? " dragged" : ""}`} onClick={() => setSelected(vm.name)}
                      title={`${vm.name}, ${busy?.message ? translateModule(busy.message) : stateText(vm.state)}`}>
                      <span className="side-icon"><MachineIcon name={vm.name} size={28} radius={8} /><span className={`dot badge ${vm.state}`} /></span>
                      <span className="name">{vm.name}</span>
                      {busy ? <IconLoader2 size={15} className="spin side-meta" />
                        : vm.state === "Running" ? <span className="side-meta" title={t("Processor {cpu} %, memory {mem} GB, GPU {gpu} %", { cpu: vm.cpuPercent, mem: vm.memoryDemandGB, gpu: vm.gpuPercent })}>
                          <TripleSpark samples={history.current[vm.name] ?? []} memGB={vm.memoryAssignedGB} /></span> : null}
                    </button>
                  );
                })}
              </div>
            );
          });
          })()}
          {createJob && (
            <button className="side-item" onClick={() => setCreating(true)} title={t("View progress")}>
              <span className="add-icon"><IconLoader2 size={16} className="spin" /></span>
              <span className="name">{createJob.name}<span className="sub">{translateModule(createJob.message)}</span></span>
            </button>
          )}
          <button className="side-item side-add" onClick={() => { setCreateError(null); setCreateSpace(null); setCreating(true); }} title={t("Create machine")}>
            <span className="add-icon"><IconPlus size={16} /></span><span className="name">{t("Create machine")}</span>
          </button>
        </nav>
        <button className={`side-item side-home side-foot ${selected === PREFS ? "active" : ""}`} onClick={() => setSelected(PREFS)} title={t("Settings")}>
          <span className="add-icon"><IconSettings size={16} /></span><span className="name">{t("Settings")}</span>
        </button>
      </aside>
      <div className="side-edge" role="separator" aria-orientation="vertical" aria-label={t("Sidebar width")}
        onPointerDown={startResize} onPointerMove={resize}
        onPointerUp={() => { const p = press.current; press.current = null; setResizing(false); if (p && !p.moved && p.onLine) setCollapsed((c) => !c); }}
        onPointerCancel={() => { press.current = null; setResizing(false); }}>
        <button type="button" className="side-handle" aria-label={collapsed ? t("Expand sidebar") : t("Collapse sidebar")} title={collapsed ? t("Expand sidebar") : t("Collapse sidebar")}
          onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); setCollapsed((c) => !c); } }} />
      </div>

      <div className="content">
        {readError && (
          <div className="notice error-notice">
            <IconAlertTriangle size={20} />
            <div className="grow">{t("Couldn't read the machines: {error}", { error: readError })}</div>
            <button className="btn" onClick={refresh}><IconRefresh size={16} />{t("Retry")}</button>
          </div>
        )}
        {vms === null ? (
          <HomeSkeleton />
        ) : selected === HOME && vms.length > 0 ? (
          <Home vms={vms} busyFor={busyFor} startJob={startJob} onOpenVm={setSelected} onRoute={setSelected} onCreate={(space) => { setCreateError(null); setCreateSpace(space ?? null); setCreating(true); }} />
        ) : selected === PREFS ? (
          <Preferences />
        ) : selected === AGENTS ? (
          <AgentsView onOpenVm={setSelected} onViewMachine={openFromNotification} />
        ) : libraryTab(selected) ? (
          <Library tab={libraryTab(selected)!} onTab={(tab) => setSelected(`${LIBRARY}:${tab}`)} host={host} startJob={startJob}
            busy={(name) => !!busyFor(name)} progress={(key) => busyFor(key)?.message ?? null} notify={push} onOpenVm={setSelected}
            onCreateFromTemplate={(template) => { setCreateTemplate(template); setCreating(true); }} />
        ) : current?.locked ? (
          <LockedPage key={current.id} vm={current} onUnlocked={refresh} onRemoved={() => { setSelected(""); refresh(); }} />
        ) : current ? (
          <VmView key={current.id} vm={current} vms={vms ?? []} host={host} samples={history.current[current.name] ?? []} busy={busyFor(current.name)}
            startJob={startJob} run={run} onRemoved={() => setSelected("")} onRenamed={onRenamed} />
        ) : vms.length > 0 ? (
          <Home vms={vms} busyFor={busyFor} startJob={startJob} onOpenVm={setSelected} onRoute={setSelected} onCreate={(space) => { setCreateError(null); setCreateSpace(space ?? null); setCreating(true); }} />
        ) : (
          <EmptyHome gpuName={host?.gpuName ?? null} onRoute={setSelected} onCreate={(space) => { setCreateError(null); setCreateSpace(space ?? null); setCreating(true); }} />
        )}
      </div>

      {creating && (
        <CreateDialog host={host} existing={vms ?? []} job={createJob} error={createError} template={createTemplate}
          space={createSpace ?? (selected === HOME ? shownSpaceId : current ? null : shownSpaceId)}
          onClose={() => { setCreating(false); setCreateTemplate(null); }}
          onCreate={({ name, iso, template, file, disposable, profile, user, password, apps, cleanup, resources, space, agents, gpu }) => {
            setCreateError(null);
            if (space) moveToSpace(name, space);
            const hw = resources ? { vm: { cpu: { count: resources.cpu }, memoryGB: resources.memoryGB, disk: { sizeGB: resources.diskGB } } } : {};
            const args = file
              ? { Path: file, Name: name, Profile: profile, ...(resources ? { Override: hw } : {}), Credential: { user, password }, Start: true, Gpu: gpu }
              : template
              ? { Name: name, Template: template, Profile: profile, ...(resources ? { Override: hw } : {}), Start: true, ...(disposable ? { Disposable: true } : {}), Gpu: gpu }
              : { Name: name, IsoPath: iso, Profile: profile, Override: { ...hw, guest: { apps, cleanup } }, Credential: { user, password }, Start: true, Gpu: gpu };
            const withAgents = agents ? { ...args, Use: "agent", AgentUser: agents.user } : args;
            startJob(NEW_VM, file ? "Import-GpuVM" : "New-GpuVM", withAgents, () => {
              setCreating(false);
              setCreateTemplate(null);
              refresh().then(() => setSelected(name));
              push("ok", template || file ? t("{name} is ready.", { name }) : t("{name} is ready. Windows finishes setting itself up in a few minutes.", { name }));
            });
          }} />
      )}
      <LockFlowHost onChanged={refresh} />
      <Toasts toasts={toasts} dismiss={dismiss} />
    </div>
  );
}

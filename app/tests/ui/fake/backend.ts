import { emit } from "@tauri-apps/api/event";
import catalog from "../../../../apps/catalog.json";
import { defaultWorld, type World } from "./world";

type Args = Record<string, unknown>;
type Answer = unknown | Promise<unknown>;

export interface FakeConfig {
  /** The Tauri window this page plays: main, status-notch, agent-dock, prompt, viewer-panel… */
  label?: string;
  /** Changes on top of the default world, applied before the app starts. */
  world?: Partial<World>;
  /** Jobs run to their end at once (auto) or wait for the test (hold). */
  jobs?: "auto" | "hold";
  /** Answers for app commands, by command name, before the app starts. */
  answers?: Record<string, unknown>;
  /** Overrides the test registered before the page opened (`app.answer`, `app.fail`, `app.hang`). */
  overrides?: { cmd: string; kind: Override["kind"]; value?: unknown; once: boolean }[];
}

export interface Call { cmd: string; args: Args }
export interface HeldJob { jobId: string; cmd: string; args: Args }
export interface Override { kind: "return" | "fail" | "never"; value?: unknown; once: boolean }

/** A refusal with the service's error code, as lock.rs and agent.rs answer. */
class ServiceError extends Error {
  constructor(readonly code: string, message: string, readonly waitMs?: number) { super(message); }
}
function fail(code: string, message: string, waitMs?: number): never { throw new ServiceError(code, message, waitMs); }

const APP_NAMES: Record<string, string> = Object.fromEntries(Object.entries(catalog.apps).map(([id, a]) => [id, (a as { name: string }).name]));

/** Tauri commands whose answer does not matter to what a page shows: the fake answers with these. */
const APP_DEFAULTS: Record<string, unknown> = {
  log_ui_error: null, pending_agent_view: null, agent_view_taken: null, viewer_is_open: false, viewer_reveal: null, viewer_send: null,
  viewer_list: [], viewer_gone: null, viewer_show: null, viewer_home: null, viewer_covered: { covered: false }, viewer_panel_vm: null,
  viewer_panel_resize: 340, viewer_panel_close: null, viewer_disconnect: null,viewer_drop_state: null, viewer_drop_hide: null, capture_state: { last: null, recordingSince: null },
  capture_folders: { shots: null, videos: null }, capture_open: null, capture_reveal: null, capture_open_folder: null, agent_recordings: [],
  agent_settings_changed: null, agent_dock_request: null, agent_dock_answer: null, agent_dock_resume: null, status_state: null, status_resize: null,
  status_action: null, card_answer: null, clipboard_items: [], clipboard_auto: null, clipboard_send: null, clipboard_clear: null,
  transfer_list: [], transfer_start: "transfer-1", transfer_cancel: null, mcp_exe_path: "C:\\Program Files\\GpuVM\\gpuvm-mcp.exe",
  claude_code_state: { cli: false, added: false, current: false, allowed: false }, connect_claude_code: { cli: true, added: true, current: true, allowed: true },
  copy_secret: null, forget_locked_machine: null, lock_save_key: null, repair_service: null, save_diagnostics: "C:\\Users\\you\\Downloads\\GpuVM-report.txt",
  start_service: null, stop_service: null, set_service_startup: null, relaunch_as_admin: null, set_close_to_tray: null, set_language: null,
  set_stop_vms_on_quit: null, set_notices_after_quit: null, set_agent_prefs: null, set_status_prefs: null, set_service_mode: null, set_capture_prefs: null,
};

export function createFake(config: FakeConfig = {}) {
  const world: World = { ...defaultWorld(), ...(config.world ?? {}) };
  const calls: Call[] = [];
  const unhandled: Call[] = [];
  const overrides = new Map<string, Override[]>();
  const held: HeldJob[] = [];
  const listeners: Record<string, number> = {};
  let jobMode = config.jobs ?? "auto";
  const answers: Record<string, unknown> = { ...APP_DEFAULTS, ...(config.answers ?? {}) };

  const vm = (name: unknown) => {
    const found = world.vms.find((v) => v.name === name);
    if (!found) throw new Error(`The VM '${String(name)}' doesn't exist.`);
    return found;
  };
  const lockedNow = (name: string) => !!world.lock.passwords[name] && !world.lock.open.includes(name);

  const ps: Record<string, (a: Args) => unknown[]> = {
    "Get-GpuVMPlatform": () => [world.platform],
    "Enable-GpuVMPlatform": () => {
      world.platform = { ...world.platform, platform: "Enabled", ready: false, restartPending: true, canEnable: false };
      return [{ enabled: true, restartNeeded: true }];
    },
    "Restart-GpuVMHost": () => [],
    "Move-GpuVMHyperVMachine": () => [],
    "Get-GpuVMOverview": () => world.vms.map((v) => (lockedNow(v.name) ? { name: v.name, state: "Locked", locked: true, icon: "variant-0" } : v)),
    "Get-GpuVMHome": () => [{
      ...world.home,
      machines: world.vms.map((v) => (lockedNow(v.name) ? { name: v.name, state: "Locked", locked: true }
        : { name: v.name, state: v.state, memoryGB: v.options?.memoryGB ?? 2, needGB: (v.options?.memoryGB ?? 2) + 0.3, fits: v.fits, fitGB: v.fitGB })),
    }],
    "Get-GpuVMHostInfo": () => [world.host],
    "Get-GpuVMIsoList": () => world.isos,
    "Add-GpuVMIso": (a) => {
      const path = String(a.Path);
      world.isos = [{ path, name: path.split("\\").pop()!, sizeGB: 5.8, modified: "", remembered: true, missing: false, lastUsed: null, usedBy: [] }, ...world.isos.filter((i) => i.path !== path)];
      return [];
    },
    "Remove-GpuVMIso": (a) => { world.isos = world.isos.map((i) => (i.path === a.Path ? { ...i, remembered: false, usedBy: [] } : i)); return []; },
    "Get-GpuVMProfile": () => world.profiles,
    "Save-GpuVMProfile": (a) => {
      const base = world.profiles.find((p) => p.Name === a.Extends)?.Settings ?? world.profiles[0].Settings!;
      const entry = { Name: String(a.Name), Extends: String(a.Extends), Description: String(a.Description ?? ""), BuiltIn: false, Settings: { ...base, ...(a.Settings as object) } };
      world.profiles = [...world.profiles.filter((p) => p.Name !== a.Name && p.Name !== a.Previous), entry];
      return [entry];
    },
    "Remove-GpuVMProfile": (a) => { world.profiles = world.profiles.filter((p) => p.Name !== a.Name); return []; },
    "Get-GpuVMApp": () => Object.entries(catalog.apps).map(([id, a]) => {
      const app = a as { name: string; signer?: string; category: string; uninstall?: { interactive?: boolean } };
      return { id, name: app.name, signer: app.signer ?? null, category: app.category, categoryName: (catalog.categories as Record<string, string>)[app.category], interactiveUninstall: !!app.uninstall?.interactive };
    }),
    "Get-GpuVMInstalledApp": (a) => (world.installed[String(a.Name)] ?? []).map((id) => ({ id, name: APP_NAMES[id] ?? id })),
    "Get-GpuVMCleanup": () => [
      { id: "none", name: "Normal", items: [] },
      { id: "privacy", name: "Privacy", items: [{ id: "advertising", description: "No advertising ID." }] },
      { id: "apps", name: "No extra apps", items: [{ id: "onedrive", description: "Removes OneDrive." }] },
      { id: "minimal", name: "Minimal", items: [{ id: "background-apps", description: "Store apps don't run in the background." }] },
    ],
    "Get-GpuVMMonitor": () => [
      { id: "mon-a", name: "QMS20", primary: false, x: -1920, y: 0, width: 1920, height: 1080, hz: 60 },
      { id: "mon-b", name: "KG241Y", primary: true, x: 0, y: 0, width: 1920, height: 1080, hz: 144 },
    ],
    "Get-GpuVMTemplate": () => world.templates,
    "Remove-GpuVMTemplate": (a) => { world.templates = world.templates.filter((t) => t.name !== a.Name); return []; },
    "Get-GpuVMSharedDisk": () => world.shared,
    "New-GpuVMSharedDisk": (a) => {
      const disk = { name: String(a.Name), purpose: a.Purpose as "games" | "general", sizeGB: Number(a.SizeGB), fileGB: 0.1, vm: null, vmRunning: false, createdAt: "2026-12-07T10:00:00Z" };
      world.shared = [...world.shared, disk];
      return [disk];
    },
    "Remove-GpuVMSharedDisk": (a) => { world.shared = world.shared.filter((d) => d.name !== a.Name); return []; },
    "Get-GpuVMDisk": () => world.disks,
    "Remove-GpuVMDisk": (a) => { world.disks = world.disks.filter((d) => d.name !== a.Name); return []; },
    "Get-GpuVMBase": () => world.bases,
    "Remove-GpuVMBase": (a) => { world.bases = world.bases.filter((b) => b.key !== a.Key); return []; },
    "Invoke-GpuVMPower": (a) => {
      const v = vm(a.Name);
      const action = String(a.Action);
      v.state = ["Start", "Resume", "Restart"].includes(action) ? "Running" : action === "Pause" ? "Paused" : "Off";
      return [{ name: v.name, state: v.state }];
    },
    "Set-GpuVMNetworkIsolation": (a) => { vm(a.Name).options!.networkIsolation = a.Enabled === true; return []; },
    "Set-GpuVMGames": (a) => { const v = vm(a.Name); v.options!.games = { ...v.options!.games!, ...(a.Games as object) }; return [{ name: v.name, games: v.options!.games }]; },
    "Set-GpuVMGpu": (a) => { setGpu(String(a.Name), a.Shared === true); return [{ name: a.Name, gpuShared: a.Shared === true }]; },
    "Set-GpuVM": () => [],
    "Set-GpuVMStreamingClient": (a) => {
      const v = vm(a.Name);
      const c = { ...v.client! };
      if (a.Monitor !== undefined) { if (a.Monitor === "default") delete c.monitor; else c.monitor = String(a.Monitor); }
      if (a.SecondMonitor !== undefined) { if (a.SecondMonitor === "none") delete c.secondMonitor; else c.secondMonitor = String(a.SecondMonitor); }
      if (a.Resolution !== undefined) c.resolution = String(a.Resolution);
      if (a.Fps !== undefined) c.fps = Number(a.Fps);
      if (a.DisplayMode !== undefined) c.displayMode = a.DisplayMode as typeof c.displayMode;
      if (a.VSync !== undefined) c.vsync = a.VSync === true;
      if (a.FramePacing !== undefined) c.framePacing = a.FramePacing === true;
      if (a.Mouse !== undefined) c.mouse = a.Mouse as typeof c.mouse;
      if (a.Codec !== undefined) c.codec = String(a.Codec);
      if (a.BitrateKbps !== undefined) c.bitrateKbps = Number(a.BitrateKbps);
      v.client = c;
      return [];
    },
    "Get-GpuVMExplorerSelection": (a) => [{ name: a.Name, paths: [], names: [] }],
    "Send-GpuVMClipboard": () => [],
    "Rename-GpuVM": (a) => { rename(String(a.Name), String(a.NewName)); return []; },
    "Remove-GpuVM": (a) => { world.vms = world.vms.filter((v) => v.name !== a.Name); delete world.lock.passwords[String(a.Name)]; return []; },
    "Set-GpuVMGuestCredential": (a) => { vm(a.Name).guestCredential = true; return []; },
    "Get-GpuVMGuestPassword": (a) => [{ name: a.Name, user: "gpuvm", password: world.guestPasswords[String(a.Name)] ?? "kT7wQm3ZpX9vRbN4sHc2YdLf8GjA6uEe" }],
    "Get-GpuVMRestorePoint": (a) => [world.restorePoints[String(a.Name)] ?? { max: 10, changesGB: null, restoredFrom: null, points: [] }],
    "Remove-GpuVMDisposable": () => [],
    "Set-GpuVMDisposable": (a) => { vm(a.Name).disposable = false; return [{ name: a.Name, disposable: false }]; },
    "Get-GpuVMImportInfo": (a) => [{ path: a.Path, name: "win10", freeName: "win10-2", edition: "Windows 10 Pro", user: "gpuvm", installedApps: [], exportedAt: "2026-11-16T20:05:00-05:00", diskGB: 61.4, fileGB: 61.4, freeGB: 232 }],
    "Get-GpuVMAgentClient": () => world.agents.clients,
    "Get-GpuVMAgentRequest": () => world.agents.requests,
    "Get-GpuVMAgentOffer": (a) => world.agents.offers.filter((o) => !a.Name || o.machine === a.Name),
    "Get-GpuVMAgentSettings": () => [world.agents.settings],
    "Get-GpuVMAgentBroker": () => [world.agents.broker],
    "Get-GpuVMAgent": () => world.agents.machines,
    "Get-GpuVMAgentHistory": () => [{ sessions: world.agents.history }],
    "Get-GpuVMAgentCapture": () => [],
    "Suspend-GpuVMAgent": (a) => suspendOrResume("Suspend-GpuVMAgent", a),
    "Resume-GpuVMAgent": (a) => suspendOrResume("Resume-GpuVMAgent", a),
    "Stop-GpuVMAgentClient": (a) => {
      agentArgs("Stop-GpuVMAgentClient", a);
      const target = text(a, "Connection");
      const all = a.All === true || target === "*";
      if (!all && !target) fail("bad_request", "Connection (an id or \"*\") is required.");
      const stopped = clients().filter((c) => all || c.id === target);
      for (const c of stopped) {
        Object.assign(c, { state: "stopped", reason: null, machine: null, machines: [], resumedAt: null });
        for (const m of agentMachines()) {
          if ((m.takenBy as { connection?: string } | null)?.connection === c.id) m.takenBy = null;
          if ((m.paused as { by?: string; connection?: string } | null)?.by === "agent" && (m.paused as { connection?: string }).connection === c.id) m.paused = null;
        }
        for (const r of world.agents.requests) if (r.connection === c.id && r.state === "pending") r.state = "withdrawn";
      }
      return [{ stopped: stopped.map((c) => c.id) }];
    },
    "Set-GpuVMAgentClient": (a) => {
      agentArgs("Set-GpuVMAgentClient", a);
      const name = text(a, "Name") ?? fail("bad_request", "Name is required.");
      if (typeof a.ClientApprovals !== "boolean") fail("bad_request", "ClientApprovals (true or false) is required.");
      const settings = world.agents.settings as { clients?: Record<string, unknown> };
      settings.clients = { ...(settings.clients ?? {}), [name.slice(0, 64)]: { clientApprovals: a.ClientApprovals } };
      return [world.agents.settings];
    },
    "Set-GpuVMAgentSettings": (a) => {
      agentArgs("Set-GpuVMAgentSettings", a);
      const fields = [["MaxSteps", "maxSteps", 0, 100000], ["MaxMinutes", "maxMinutes", 0, 1440], ["ApprovalTimeoutSec", "approvalTimeoutSec", 10, 86400]] as const;
      const next: Record<string, unknown> = { ...world.agents.settings };
      for (const [key, field, min, max] of fields) {
        if (!(key in a)) continue;
        const n = a[key];
        if (typeof n !== "number" || !Number.isInteger(n) || n < min || n > max) throw new Error(`${key} must be ${min} to ${max}.`);
        next[field] = n;
      }
      world.agents.settings = next as World["agents"]["settings"];
      return [world.agents.settings];
    },
    "Resolve-GpuVMAgentRequest": (a) => { world.agents.requests = world.agents.requests.filter((r) => r.id !== a.Id); return []; },
    "Resolve-GpuVMAgentOffer": () => [],
    "Set-GpuVMAgentUser": (a) => { const v = vm(a.Name); v.agentUser = a.User === "own" ? "own" : "agent"; return []; },
    "Set-GpuVMUse": (a) => { const v = vm(a.Name); v.forAgents = a.Use === "agent"; v.use = a.Use === "agent" ? "agent" : null; return []; },
  };

  // agent.rs: the arguments each agent command takes.
  const AGENT_ARGS: Record<string, string[]> = {
    "Suspend-GpuVMAgent": ["Name", "Connection", "Reason", "Message"], "Resume-GpuVMAgent": ["Name", "Connection"], "Stop-GpuVMAgentClient": ["Connection", "All"],
    "Set-GpuVMAgentSettings": ["MaxSteps", "MaxMinutes", "ApprovalTimeoutSec"], "Set-GpuVMAgentClient": ["Name", "ClientApprovals"],
  };
  function agentArgs(cmd: string, a: Args) {
    const extra = Object.keys(a).find((k) => !AGENT_ARGS[cmd].includes(k));
    if (extra) fail("bad_request", `Argument not allowed: ${extra}`);
  }
  type Client = Record<string, unknown> & { id: string; state?: string; machine?: string | null; machines?: string[] };
  const clients = () => world.agents.clients as Client[];
  const agentMachines = () => world.agents.machines as Record<string, unknown>[];
  /** The machines a session holds, the first one being the one Get-GpuVMAgentClient reports. */
  const heldBy = (c: Client) => (c.state === "stopped" ? [] : c.machines ?? (c.machine ? [c.machine] : []));
  const holder = (machine: string) => clients().find((c) => heldBy(c).includes(machine));
  const isAgentMachine = (name: string) => agentMachines().some((m) => m.name === name && m.state !== "no-agent")
    || world.vms.some((v) => v.name === name && (v.forAgents || v.use === "agent")) || !!holder(name);

  /** agent.rs targets: by Name (held by Connection, if given), or every machine a Connection ("*": any) holds. */
  function agentTargets(name: string | undefined, connection: string | undefined): string[] {
    if (name) {
      if (!isAgentMachine(name)) fail("not_found", `No agent machine called '${name}'.`);
      if (connection && connection !== "*" && holder(name)?.id !== connection) fail("not_found", `'${name}' isn't held by that agent session.`);
      return [name];
    }
    if (!connection) fail("bad_request", "Name or Connection is required.");
    return [...new Set(clients().filter((c) => connection === "*" || c.id === connection).flatMap(heldBy))];
  }

  /** Suspend pauses each machine for the person (Reason person or control); Resume takes the pause off. */
  function suspendOrResume(cmd: "Suspend-GpuVMAgent" | "Resume-GpuVMAgent", a: Args) {
    agentArgs(cmd, a);
    const reason = text(a, "Reason") ?? "person";
    if (!["person", "control"].includes(reason)) fail("bad_request", "Reason is person or control.");
    let names = agentTargets(text(a, "Name"), text(a, "Connection"));
    const entry = (name: string) => agentMachines().find((m) => m.name === name);
    const pausedByPerson = (name: string) => {
      const paused = entry(name)?.paused as { by?: string } | null | undefined;
      if (paused) return paused.by === "person";
      const c = holder(name);
      return !!c && heldBy(c)[0] === name && (c.state === "paused" || c.state === "control");
    };
    // By session alone, Resume never gives back a machine the person took; that one is resumed by its Name.
    if (cmd === "Resume-GpuVMAgent" && !text(a, "Name")) names = names.filter((n) => !pausedByPerson(n));
    const now = Date.now();
    for (const name of names) {
      const m = entry(name);
      const c = holder(name);
      const first = !!c && heldBy(c)[0] === name;
      if (cmd === "Suspend-GpuVMAgent") {
        const message = (text(a, "Message") ?? "").slice(0, 500);
        if (m) m.paused = { by: "person", reason, message, since: now };
        if (first) Object.assign(c, { state: reason === "control" ? "control" : "paused", reason: message });
      } else {
        if (m) m.paused = null;
        if (first) Object.assign(c, { state: "working", reason: null, resumedAt: now });
      }
    }
    return names.map((name) => ({ name }));
  }

  function setGpu(name: string, shared: boolean) {
    if (shared && world.host.gpuBlocked) throw new Error(world.host.gpuBlocked);
    const v = vm(name);
    v.options!.gpuShared = shared;
    v.hasGpu = shared;
    if (!shared) { v.gpuPercent = 0; v.driverInSync = null; }
  }

  function rename(from: string, to: string) {
    const v = vm(from);
    if (v.state !== "Off") throw new Error(`Turn off the VM '${from}' to rename it.`);
    if (world.vms.some((o) => o !== v && o.name.toLowerCase() === to.toLowerCase())) throw new Error(`There's already a VM called '${to}'.`);
    v.name = to;
  }

  /** The steps a job reports and what it changes when it ends well. */
  function jobPlan(cmd: string, a: Args): { steps: string[]; effect: (progress: (m: string) => void) => unknown[] } {
    switch (cmd) {
      case "Enable-GpuVMLock": return { steps: [], effect: (progress) => enableLock(a, progress) };
      case "Disable-GpuVMLock": return { steps: [], effect: (progress) => disableLock(a, progress) };
      case "Connect-GpuVM": return { steps: ["Starting", "Waiting for Windows"], effect: () => { vm(a.Name).state = "Running"; return []; } };
      case "Invoke-GpuVMPower": return { steps: ["Installing updates"], effect: () => { vm(a.Name).state = "Off"; return []; } };
      case "Rename-GpuVM": return { steps: [`Renaming the machine to '${a.NewName}'`], effect: () => { rename(String(a.Name), String(a.NewName)); return []; } };
      case "Set-GpuVMGames": return { steps: ["Shutting down", "Setting up Windows for games", "Starting"], effect: () => ps["Set-GpuVMGames"](a) };
      case "Set-GpuVMGpu": return { steps: ["Shutting down", "Starting"], effect: () => { setGpu(String(a.Name), a.Shared === true); return []; } };
      case "Set-GpuVMCleanup": return { steps: ["Cleaning up Windows"], effect: () => { vm(a.Name).options!.cleanup = a.Level as never; return []; } };
      case "Sync-GpuVMDriver": return { steps: ["Driver copied"], effect: () => { vm(a.Name).driverInSync = true; return []; } };
      case "Install-GpuVMApp": return { steps: ["Waiting for Windows"], effect: () => { const n = String(a.Name); world.installed[n] = [...new Set([...(world.installed[n] ?? []), ...((a.App as string[]) ?? [])])]; return []; } };
      case "Uninstall-GpuVMApp": return { steps: ["Waiting for Windows"], effect: () => { const n = String(a.Name); world.installed[n] = (world.installed[n] ?? []).filter((id) => !((a.App as string[]) ?? []).includes(id)); return []; } };
      case "New-GpuVM": return { steps: ["Creating the disk", "Starting"], effect: () => {
        world.vms.push({ ...world.vms[world.vms.length - 1], id: `id-${a.Name}`, name: String(a.Name), state: "Running", disposable: !!a.Disposable,
          ...(a.Use === "agent" ? { forAgents: true, agent: { installed: true, connected: false, version: "0.1.0", user: a.AgentUser === "own" ? "own" : "agent" } } : {}) });
        return [];
      } };
      case "New-GpuVMTemplate": return { steps: ["Copying the disk"], effect: () => {
        world.templates = [...world.templates, { name: String(a.Name), fromVM: String(a.VMName), createdAt: "2026-12-07T10:00:00Z", edition: "Windows 10 Pro", sizeGB: 200, fileGB: 61.4, cleanup: "none", usedBy: [] }];
        return [];
      } };
      case "Reset-GpuVMGuestPassword": return { steps: ["Changing the Windows password"], effect: () => { world.guestPasswords[String(a.Name)] = "newpassword0000000000000000000000"; return [{ name: a.Name, user: "gpuvm", autoLogon: true }]; } };
      case "Set-GpuVMUse": case "Set-GpuVMAgentUser": return { steps: [], effect: () => ps[cmd](a) };
      case "Connect-GpuVMSharedDisk": return { steps: ["Connecting"], effect: () => { world.shared = world.shared.map((d) => (d.name === a.Name ? { ...d, vm: String(a.VMName), vmRunning: true } : d)); return []; } };
      case "Disconnect-GpuVMSharedDisk": return { steps: ["Removing the disk"], effect: () => { world.shared = world.shared.map((d) => (d.name === a.Name ? { ...d, vm: null, vmRunning: false } : d)); return []; } };
      default: return { steps: ["Working"], effect: () => [] };
    }
  }

  async function finishJob(job: HeldJob, outcome: { ok: true } | { ok: false; error: string; code?: string }) {
    const at = held.indexOf(job);
    if (at >= 0) held.splice(at, 1);
    if (!outcome.ok) return emit("job", { jobId: job.jobId, type: "result", ok: false, error: outcome.error, ...(outcome.code ? { code: outcome.code } : {}) });
    const plan = jobPlan(job.cmd, job.args);
    for (const message of plan.steps) await emit("job", { jobId: job.jobId, type: "progress", message });
    const progress: string[] = [];
    let result: Record<string, unknown>;
    try {
      result = { ok: true, data: plan.effect((m) => progress.push(m)) };
    } catch (e) {
      const code = e instanceof ServiceError ? { code: e.code, ...(e.waitMs ? { waitMs: e.waitMs } : {}) } : {};
      result = { ok: false, error: (e as Error).message, ...code };
    }
    for (const message of progress) await emit("job", { jobId: job.jobId, type: "progress", message });
    await emit("job", { jobId: job.jobId, type: "result", ...result });
  }

  // lock.rs: the arguments each lock command takes, its checks and its error codes and texts.
  const LOCK_ARGS: Record<string, string[]> = {
    "Lock-GpuVM": ["Name", "All", "TimeoutSec"], "Unlock-GpuVM": ["Name", "Password", "RecoveryKey", "Start"],
    "Enable-GpuVMLock": ["Name", "Password", "Icon", "Start", "ShutdownIfRunning"], "Disable-GpuVMLock": ["Name", "Password", "RecoveryKey"],
    "Set-GpuVMLockPassword": ["Name", "Password", "RecoveryKey", "NewPassword"], "Get-GpuVMLockStatus": ["Name"], "Set-GpuVMLockSettings": ["IdleMinutes"],
    "Start-GpuVMWipeFreeSpace": ["Drive"], "Get-GpuVMWipeFreeSpace": [], "Stop-GpuVMWipeFreeSpace": [], "Get-GpuVMCapture": ["Name"],
    "Export-GpuVMCapture": ["Name", "File", "Destination"],
  };
  const text = (a: Args, key: string) => (typeof a[key] === "string" && a[key] !== "" ? (a[key] as string) : undefined);
  const truthy = (v: unknown) => v !== undefined && v !== null && v !== false && v !== 0 && v !== "" && !(Array.isArray(v) && !v.length);
  const nameArg = (a: Args) => text(a, "Name") ?? fail("bad_request", "Name is required.");
  const hasVault = (name: string) => name in world.lock.passwords;
  const noVault = () => fail("no_lock", "This machine has no lock.");

  /** kdf::normalize_recovery_key: 48 digits in eight blocks, each a multiple of 11 below 720896. */
  function recoveryDigits(key: string): string | null {
    const digits = key.replace(/[\s-]/g, "");
    if (!/^\d{48}$/.test(digits)) return null;
    const blocks = digits.match(/\d{6}/g)!.map(Number);
    return blocks.every((n) => n % 11 === 0 && n / 11 < 65536) ? digits : null;
  }

  function credential(a: Args): { password: string } | { key: string } {
    const password = text(a, "Password");
    const key = text(a, "RecoveryKey");
    if (password && key) fail("bad_request", "Give the password or the recovery key, not both.");
    if (password) return { password };
    if (key) return { key };
    return fail("bad_request", "The password (or the recovery key) is required.");
  }

  function checkNewPassword(password: string) {
    if ([...password].length < 8) fail("bad_password", "The password needs at least 8 characters.");
    if (new TextEncoder().encode(password).length > 1024) fail("bad_password", "The password is too long.");
  }

  /** Vault::unlock / change_password / remove: no lock, the wait after wrong tries, a malformed key, then the check. */
  function authenticate(name: string, cred: { password: string } | { key: string }) {
    if (!hasVault(name)) noVault();
    const wait = world.lock.waits[name];
    if (wait) fail("throttled", `Too many wrong attempts; try again in ${Math.max(1, Math.floor(wait / 1000))} s.`, wait);
    if ("password" in cred) {
      if (cred.password !== world.lock.passwords[name]) fail("wrong_password", "The password is wrong.");
      return;
    }
    const digits = recoveryDigits(cred.key);
    if (!digits) fail("bad_recovery_key", "That isn't a recovery key: it has 48 digits in eight groups of six.");
    if (digits !== (world.lock.recoveryKeys[name] ?? "").replace(/-/g, "")) fail("wrong_recovery_key", "The recovery key is wrong.");
  }

  function openVault(a: Args) {
    const name = nameArg(a);
    if (!hasVault(name)) noVault();
    if (lockedNow(name)) fail("locked", `'${name}' is locked: unlock it in GpuVM first.`);
    return name;
  }

  function lockMachine(name: string) {
    const outside = { sharedDisks: world.shared.filter((d) => d.vm === name).map((d) => d.name), downloads: true };
    return { name, state: lockedNow(name) ? "locked" : "unlocked", icon: world.lock.icons[name] ?? null, waitMs: world.lock.waits[name] ?? null, outside };
  }

  function lockArgs(cmd: string, a: Args) {
    const extra = Object.keys(a).find((k) => !(LOCK_ARGS[cmd] ?? []).includes(k));
    if (extra) fail("bad_request", `Argument not allowed: ${extra}`);
  }

  function lockCommand(cmd: string, a: Args): unknown[] {
    lockArgs(cmd, a);
    switch (cmd) {
      case "Get-GpuVMLockStatus": {
        const name = text(a, "Name");
        const machines = name ? [hasVault(name) ? lockMachine(name) : { name, state: "plain" }] : Object.keys(world.lock.passwords).map(lockMachine);
        return [{ edition: world.lock.supported ? { supported: true, product: "Windows 11 Pro", reason: null } : { supported: false, product: "Windows 11 Home", reason: "This edition of Windows has no BitLocker, which the lock uses: it needs Windows Pro, Enterprise or Education." },
          settings: { idleMinutes: world.lock.idleMinutes, minPasswordChars: 8 }, machines, wipe: { running: false } }];
      }
      case "Set-GpuVMLockSettings": {
        if (!("IdleMinutes" in a)) return [{ idleMinutes: world.lock.idleMinutes, minPasswordChars: 8 }];
        const m = a.IdleMinutes;
        if (typeof m !== "number" || !Number.isInteger(m) || m < 0 || m > 1440) fail("bad_request", "IdleMinutes is 0 (off) to 1440.");
        world.lock.idleMinutes = m as number;
        return [{ idleMinutes: world.lock.idleMinutes, minPasswordChars: 8 }];
      }
      case "Unlock-GpuVM": {
        const name = nameArg(a);
        authenticate(name, credential(a));
        if (!world.lock.open.includes(name)) world.lock.open = [...world.lock.open, name];
        return [{ name, state: "unlocked", start: truthy(a.Start) }];
      }
      case "Lock-GpuVM": {
        if (truthy(a.All)) {
          for (const v of world.vms) if (world.lock.open.includes(v.name)) v.state = "Off";
          world.lock.open = [];
          return Object.keys(world.lock.passwords).map((name) => ({ name, state: "locked" }));
        }
        const name = nameArg(a);
        if (!hasVault(name)) noVault();
        world.lock.open = world.lock.open.filter((n) => n !== name);
        const v = world.vms.find((m) => m.name === name);
        if (v) v.state = "Off";
        return [{ name, state: "locked" }];
      }
      case "Set-GpuVMLockPassword": {
        const name = nameArg(a);
        const cred = credential(a);
        const next = text(a, "NewPassword") ?? fail("bad_request", "NewPassword is required.");
        checkNewPassword(next);
        authenticate(name, cred);
        world.lock.passwords[name] = next;
        return [{ name, changed: true }];
      }
      case "Get-GpuVMCapture": {
        const name = openVault(a);
        return [...(world.lock.captures[name] ?? [])].sort((x, y) => y.at - x.at).map((c) => ({ name, ...c }));
      }
      case "Export-GpuVMCapture": {
        const name = openVault(a);
        const file = text(a, "File");
        const fileOk = !!file && file.length <= 120 && !/[\\/:]/.test(file) && (file.endsWith(".png") || file.endsWith(".mp4"));
        if (!fileOk) fail("bad_request", "File is a capture's name from Get-GpuVMCapture.");
        const destination = text(a, "Destination") ?? fail("bad_request", "Destination is required.");
        if (!/^[A-Za-z]:\\/.test(destination) || destination.includes("\\\\") || destination.includes("/") || destination.split("\\").some((p) => p === ".." || p === ".")) {
          fail("bad_request", `${destination} isn't a folder on a disk of this PC.`);
        }
        const capture = (world.lock.captures[name] ?? []).find((c) => c.file === file) ?? fail("not_found", "That capture isn't there.");
        const path = `${destination.replace(/\\$/, "")}\\${file}`;
        if (world.lock.pcFiles.includes(path)) fail("exists", `There's already a file named ${file} there.`);
        world.lock.pcFiles = [...world.lock.pcFiles, path];
        return [{ name, path, bytes: capture.bytes }];
      }
      case "Get-GpuVMWipeFreeSpace": case "Start-GpuVMWipeFreeSpace": case "Stop-GpuVMWipeFreeSpace": return [{ running: false }];
    }
    unhandled.push({ cmd: `lock_ps:${cmd}`, args: a });
    return fail("bad_request", `The fake service has no answer for ${cmd}`);
  }

  /** lock.rs enable: checks, then moves the machine into its vault and locks it unless Start; the key is shown once. */
  function enableLock(a: Args, progress: (m: string) => void): unknown[] {
    lockArgs("Enable-GpuVMLock", a);
    const name = nameArg(a);
    const password = text(a, "Password") ?? fail("bad_request", "Password is required.");
    checkNewPassword(password);
    if (!world.lock.supported) fail("not_supported", "This edition of Windows has no BitLocker (product type 0x65); the lock needs Pro, Enterprise or Education.");
    const v = world.vms.find((m) => m.name === name) ?? fail("not_found", `There's no machine called '${name}'.`);
    if (v.disposable) fail("bad_request", `'${name}' is disposable: it deletes itself when it is turned off, so it has nothing to lock.`);
    if (v.state === "Running") {
      if (!truthy(a.ShutdownIfRunning)) fail("running", `'${name}' is running: shut it down first.`);
      progress("Shutting the machine down");
      v.state = "Off";
    }
    if (hasVault(name)) fail("already_locked", "This machine already has a lock.");
    progress("Moving the machine into its vault");
    const recoveryKey = world.lock.nextRecoveryKey;
    world.lock.passwords[name] = password;
    world.lock.recoveryKeys[name] = recoveryKey;
    const icon = text(a, "Icon");
    if (icon) world.lock.icons[name] = icon;
    let state = "unlocked";
    if (truthy(a.Start)) {
      world.lock.open = [...world.lock.open.filter((n) => n !== name), name];
    } else {
      progress("Locking it");
      world.lock.open = world.lock.open.filter((n) => n !== name);
      state = "locked";
    }
    return [{ name, state, recoveryKey, wipe: { offered: true, drive: world.lock.drive } }];
  }

  /** lock.rs disable: the password or the key takes the machine out of its vault; it can't be running. */
  function disableLock(a: Args, progress: (m: string) => void): unknown[] {
    lockArgs("Disable-GpuVMLock", a);
    const name = nameArg(a);
    const cred = credential(a);
    if (!hasVault(name)) noVault();
    if (world.vms.find((m) => m.name === name)?.state === "Running") fail("running", "The machine is running; shut it down first.");
    authenticate(name, cred);
    progress("Moving the machine out of its vault");
    for (const list of [world.lock.passwords, world.lock.recoveryKeys, world.lock.icons, world.lock.waits, world.lock.captures]) delete (list as Record<string, unknown>)[name];
    world.lock.open = world.lock.open.filter((n) => n !== name);
    return [{ name, state: "plain" }];
  }

  function lockPs(cmd: string, a: Args) {
    try {
      return { ok: true, data: lockCommand(cmd, a), error: null, code: null, waitMs: null };
    } catch (e) {
      if (!(e instanceof ServiceError)) throw e;
      return { ok: false, data: null, error: e.message, code: e.code, waitMs: e.waitMs ?? null };
    }
  }

  /** One-time overrides answer first, in the order they were set; then the latest standing one. */
  function takeOverride(key: string): Override | undefined {
    const list = overrides.get(key);
    if (!list?.length) return undefined;
    const once = list.findIndex((o) => o.once);
    if (once >= 0) return list.splice(once, 1)[0];
    return list[list.length - 1];
  }

  function addOverride(cmd: string, kind: Override["kind"], value: unknown, once: boolean) {
    // A standing override replaces whatever was set before it for that command.
    overrides.set(cmd, once ? [...(overrides.get(cmd) ?? []), { kind, value, once }] : [{ kind, value, once }]);
  }
  for (const o of config.overrides ?? []) addOverride(o.cmd, o.kind, o.value, o.once);

  function answerOverride(o: Override): Answer {
    if (o.kind === "never") return new Promise(() => {});
    if (o.kind === "fail") return Promise.reject(o.value);
    return o.value;
  }

  function invoke(cmd: string, args: Args): Answer {
    if (cmd === "ps" || cmd === "lock_ps" || cmd === "job") {
      const inner = String(args.cmd);
      const innerArgs = (args.args ?? {}) as Args;
      calls.push({ cmd: `${cmd}:${inner}`, args: innerArgs });
      const o = takeOverride(`${cmd}:${inner}`);
      if (o) return answerOverride(o);
      if (`${cmd}:${inner}` in answers) return answers[`${cmd}:${inner}`];
      if (cmd === "lock_ps") return lockPs(inner, innerArgs);
      if (world.psError) return Promise.reject(world.psError);
      if (cmd === "job") {
        const job = { jobId: String(args.jobId), cmd: inner, args: innerArgs };
        held.push(job);
        if (jobMode === "auto") setTimeout(() => { void finishJob(job, { ok: true }); }, 0);
        return null;
      }
      const handler = ps[inner];
      if (!handler) {
        unhandled.push({ cmd: `ps:${inner}`, args: innerArgs });
        return Promise.reject(`The fake service has no answer for ${inner}`);
      }
      try { return handler(innerArgs); } catch (e) { return Promise.reject((e as Error).message); }
    }
    calls.push({ cmd, args });
    const o = takeOverride(cmd);
    if (o) return answerOverride(o);
    if (cmd === "admin_prompts") return world.adminPrompts;
    if (cmd === "service_status") return world.service;
    if (cmd in answers) return answers[cmd];
    if (cmd.startsWith("plugin:")) return pluginAnswer(cmd);
    unhandled.push({ cmd, args });
    return Promise.reject(`The fake app has no answer for ${cmd}`);
  }

  function pluginAnswer(cmd: string): unknown {
    if (/\|is_(maximized|minimized|fullscreen)$/.test(cmd)) return false;
    if (/\|is_(visible|focused|enabled|decorated|resizable)$/.test(cmd)) return true;
    if (/\|(inner|outer)_size$/.test(cmd)) return { width: 1280, height: 800 };
    if (/\|(inner|outer)_position$/.test(cmd)) return { x: 0, y: 0 };
    if (/\|scale_factor$/.test(cmd)) return 1;
    if (cmd === "plugin:app|version") return "1.6.0";
    if (cmd.startsWith("plugin:dialog|")) return null;
    return null;
  }

  return {
    world,
    invoke,
    calls: () => calls.map((c) => ({ cmd: c.cmd, args: JSON.parse(JSON.stringify(c.args ?? {})) as Args })),
    unhandled: () => unhandled.map((c) => c.cmd),
    /** The next call (or every call) to `cmd` answers this way: `ps:Get-GpuVMOverview`, `job:New-GpuVM` or an app command. */
    override: (cmd: string, kind: Override["kind"], value?: unknown, once = true) => addOverride(cmd, kind, value, once),
    /** A command the page sent that the fake doesn't answer itself, e.g. `plugin:event|emit_to`. */
    record: (cmd: string, args: Args) => { calls.push({ cmd, args }); },
    emit: (event: string, payload: unknown) => emit(event, payload),
    listening: (event: string, change: number) => { listeners[event] = (listeners[event] ?? 0) + change; },
    listeners: (event: string) => listeners[event] ?? 0,
    setJobs: (mode: "auto" | "hold") => { jobMode = mode; },
    heldJobs: () => held.map((j) => ({ jobId: j.jobId, cmd: j.cmd, args: j.args })),
    finishJob: async (cmd: string, outcome: { ok: true } | { ok: false; error: string; code?: string } = { ok: true }) => {
      const job = held.find((j) => j.cmd === cmd || j.jobId === cmd);
      if (!job) throw new Error(`No held job for ${cmd}`);
      await finishJob(job, outcome);
    },
    jobProgress: async (cmd: string, message: string) => {
      const job = held.find((j) => j.cmd === cmd || j.jobId === cmd);
      if (!job) throw new Error(`No held job for ${cmd}`);
      await emit("job", { jobId: job.jobId, type: "progress", message });
    },
    set: (patch: Partial<World>) => { Object.assign(world, patch); },
  };
}

export type Fake = ReturnType<typeof createFake>;

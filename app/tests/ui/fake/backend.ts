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
}

export interface Call { cmd: string; args: Args }
export interface HeldJob { jobId: string; cmd: string; args: Args }
interface Override { kind: "return" | "fail" | "never"; value?: unknown; once: boolean }

const APP_NAMES: Record<string, string> = Object.fromEntries(Object.entries(catalog.apps).map(([id, a]) => [id, (a as { name: string }).name]));

/** Tauri commands whose answer does not matter to what a page shows: the fake answers with these. */
const APP_DEFAULTS: Record<string, unknown> = {
  log_ui_error: null, pending_agent_view: null, agent_view_taken: null, viewer_is_open: false, viewer_reveal: null, viewer_send: null,
  viewer_list: [], viewer_gone: null, viewer_show: null, viewer_home: null, viewer_covered: { covered: false }, viewer_panel_vm: null,
  viewer_panel_resize: 340, viewer_panel_close: null, viewer_drop_state: null, viewer_drop_hide: null, capture_state: { last: null, recordingSince: null },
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
    "Enable-GpuVMPlatform": () => [{ enabled: true, restartNeeded: true }],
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
    "Suspend-GpuVMAgent": () => [],
    "Resume-GpuVMAgent": () => [],
    "Stop-GpuVMAgentClient": () => [],
    "Set-GpuVMAgentClient": () => [],
    "Set-GpuVMAgentSettings": (a) => { world.agents.settings = { ...world.agents.settings, ...a }; return []; },
    "Resolve-GpuVMAgentRequest": (a) => { world.agents.requests = world.agents.requests.filter((r) => r.id !== a.Id); return []; },
    "Resolve-GpuVMAgentOffer": () => [],
    "Set-GpuVMAgentUser": (a) => { const v = vm(a.Name); v.agentUser = a.User === "own" ? "own" : "agent"; return []; },
    "Set-GpuVMUse": (a) => { const v = vm(a.Name); v.forAgents = a.Use === "agent"; v.use = a.Use === "agent" ? "agent" : null; return []; },
  };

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
  function jobPlan(cmd: string, a: Args): { steps: string[]; effect: () => unknown[] } {
    switch (cmd) {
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
    let data: unknown[];
    try { data = plan.effect(); } catch (e) { return emit("job", { jobId: job.jobId, type: "result", ok: false, error: (e as Error).message }); }
    await emit("job", { jobId: job.jobId, type: "result", ok: true, data });
  }

  function lockPs(cmd: string, a: Args) {
    const name = String(a.Name ?? "");
    const ok = (data: unknown[] = []) => ({ ok: true, data });
    const fail = (code: string, error: string) => ({ ok: false, data: [], code, error });
    switch (cmd) {
      case "Get-GpuVMLockStatus": {
        const one = (n: string) => ({ name: n, state: lockedNow(n) ? "locked" : "unlocked", icon: "variant-0", waitMs: null, outside: { sharedDisks: [], downloads: true } });
        const machines = a.Name ? [world.lock.passwords[name] ? one(name) : { name, state: "plain" }] : Object.keys(world.lock.passwords).map(one);
        return ok([{ edition: world.lock.supported ? { supported: true, product: "Windows 11 Pro", reason: null } : { supported: false, product: "Windows 11 Home", reason: "This edition of Windows has no BitLocker." },
          settings: { idleMinutes: world.lock.idleMinutes, minPasswordChars: 8 }, machines, wipe: { running: false } }]);
      }
      case "Set-GpuVMLockSettings": world.lock.idleMinutes = Number(a.IdleMinutes); return ok([{ idleMinutes: world.lock.idleMinutes, minPasswordChars: 8 }]);
      case "Unlock-GpuVM":
        if (a.Password !== world.lock.passwords[name]) return fail("wrong_password", "Wrong password.");
        world.lock.open = [...world.lock.open, name];
        return ok([{ name, state: "unlocked", start: false }]);
      case "Lock-GpuVM": world.lock.open = world.lock.open.filter((n) => n !== name); return ok([{ name, state: "locked" }]);
      case "Get-GpuVMCapture": return ok([]);
      case "Get-GpuVMWipeFreeSpace": case "Start-GpuVMWipeFreeSpace": case "Stop-GpuVMWipeFreeSpace": return ok([{ running: false }]);
    }
    unhandled.push({ cmd: `lock_ps:${cmd}`, args: a });
    return fail("bad_request", `The fake service has no answer for ${cmd}`);
  }

  function takeOverride(key: string): Override | undefined {
    const list = overrides.get(key);
    if (!list?.length) return undefined;
    const o = list[0];
    if (o.once) list.shift();
    return o;
  }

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
    if (cmd.startsWith("plugin:")) return pluginAnswer(cmd);
    if (cmd in answers) return answers[cmd];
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
    override: (cmd: string, kind: Override["kind"], value?: unknown, once = true) => {
      overrides.set(cmd, [...(overrides.get(cmd) ?? []), { kind, value, once }]);
    },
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

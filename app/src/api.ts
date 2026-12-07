import type { AppInfo, InstalledApp, BaseInfo, CleanupLevel, HomeInfo, SharedDiskInfo, TemplateInfo, DiskInfo, DisplayMode, GamesMode, HostInfo, IsoFile, JobEvent, Platform, ProfileInfo, ProfileSettings, StreamSettings, VmOverview, AdminPrompt, HostMonitor, RestorePointList, ImportInfo, LockReply, LockStatus, VaultCapture, WipeStatus } from "./types";
import * as mock from "./mock";
import { t } from "./i18n";

export const inTauri = "__TAURI_INTERNALS__" in window;

async function ps<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T[]> {
  if (!inTauri) return mock.ps(cmd, args) as Promise<T[]>;
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T[]>("ps", { cmd, args });
}

/** A locked machine comes as its name and icon only: the rest gets empty values, so no view reads a missing field. */
export function lockedMachine(name: string, icon: string | null = null): VmOverview {
  return {
    id: `locked:${name}`, name, state: "Locked", locked: true, icon, managed: false, profile: null, edition: null, generation: 2, processorCount: 0,
    cpuPercent: 0, memoryStartupGB: 0, memoryAssignedGB: 0, memoryDemandGB: 0, uptimeSeconds: 0, hasGpu: false, gpuName: null, gpuPercent: 0,
    driverInSync: null, fits: true, fitGB: 0, missingGB: 0, streaming: false, paired: false, guestCredential: false, address: null, client: null, options: null,
  };
}

const isLocked = (v: { locked?: unknown; state?: unknown }) => v.locked === true || v.state === "Locked";

export const api = {
  overview: () => ps<VmOverview>("Get-GpuVMOverview").then((list) => list.map((v) => (isLocked(v) ? lockedMachine(v.name, v.icon ?? null) : v))),
  platform: () => ps<Platform>("Get-GpuVMPlatform").then((r) => r[0]),
  moveHyperVMachines: () => ps<{ name: string; moved: boolean; reason: string | null; notes: string[] }>("Move-GpuVMHyperVMachine", { Confirm: false }),
  enablePlatform: () => ps<{ enabled: boolean; restartNeeded: boolean }>("Enable-GpuVMPlatform", { Confirm: false }).then((r) => r[0]),
  restartHost: () => ps("Restart-GpuVMHost", { Confirm: false }),
  adminPrompts: () => adminPromptsNow(),
  home: () => ps<HomeInfo>("Get-GpuVMHome").then((r) => r[0] && {
    ...r[0],
    machines: (r[0].machines ?? []).map((m) => (isLocked(m) ? { name: m.name, state: "Locked", locked: true, memoryGB: 0, needGB: 0, fits: true, fitGB: 0 } : m)),
  }),
  isos: () => ps<IsoFile>("Get-GpuVMIsoList"),
  hostInfo: () => ps<HostInfo>("Get-GpuVMHostInfo"),
  profiles: () => ps<ProfileInfo>("Get-GpuVMProfile"),
  power: (name: string, action: string) => ps("Invoke-GpuVMPower", { Name: name, Action: action }),
  saveGuestPassword: (name: string, user: string, password: string) =>
    ps("Set-GpuVMGuestCredential", { Name: name, Credential: { user, password } }),
  guestPassword: (name: string) => ps<{ name: string; user: string; password: string }>("Get-GpuVMGuestPassword", { Name: name }).then((r) => r[0]),
  copySecret: async (text: string) => {
    if (!inTauri) return navigator.clipboard.writeText(text);
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("copy_secret", { text });
  },
  applyOptions: (name: string, override: Record<string, unknown>) => ps("Set-GpuVM", { Name: name, Override: override }),
  // DisplayMode and stream settings go only when changed, so a mode the app doesn't show (borderless) is kept.
  setClient: (name: string, resolution: string, fps: number, displayMode?: DisplayMode, stream: StreamSettings = {}) =>
    ps("Set-GpuVMStreamingClient", {
      Name: name, Resolution: resolution, Fps: fps, ...(displayMode ? { DisplayMode: displayMode } : {}),
      ...(stream.vsync !== undefined ? { VSync: stream.vsync } : {}),
      ...(stream.framePacing !== undefined ? { FramePacing: stream.framePacing } : {}),
      ...(stream.mouse ? { Mouse: stream.mouse } : {}),
      ...(stream.codec ? { Codec: stream.codec } : {}),
      ...(stream.bitrateKbps !== undefined ? { BitrateKbps: stream.bitrateKbps } : {}),
    }),
  monitors: () => ps<HostMonitor>("Get-GpuVMMonitor"),
  explorerSelection: (name: string) => ps<{ name: string; paths: string[]; names: string[] }>("Get-GpuVMExplorerSelection", { Name: name }).then((r) => r[0]),
  setMonitor: (name: string, monitor: string) => ps("Set-GpuVMStreamingClient", { Name: name, Monitor: monitor }),
  setSecondMonitor: (name: string, monitor: string | null) => ps("Set-GpuVMStreamingClient", { Name: name, SecondMonitor: monitor ?? "none" }),
  rename: (name: string, newName: string) => ps("Rename-GpuVM", { Name: name, NewName: newName, Confirm: false }),
  remove: (name: string, deleteDisk: boolean) => ps("Remove-GpuVM", { Name: name, DeleteDisk: deleteDisk, Confirm: false }),
  apps: () => ps<AppInfo>("Get-GpuVMApp"),
  installedApps: (name: string) => ps<InstalledApp>("Get-GpuVMInstalledApp", { Name: name }),
  cleanupLevels: () => ps<CleanupLevel>("Get-GpuVMCleanup"),
  pasteToVm: (name: string) => ps("Send-GpuVMClipboard", { Name: name }),
  setNetworkIsolation: (name: string, enabled: boolean) => ps("Set-GpuVMNetworkIsolation", { Name: name, Enabled: enabled }),
  setGpu: (name: string, shared: boolean) => ps("Set-GpuVMGpu", { Name: name, Shared: shared }),
  setGames: (name: string, games: Partial<GamesMode>) => ps("Set-GpuVMGames", { Name: name, Games: games }),
  saveProfile: (name: string, description: string, extendsName: string, settings: Partial<ProfileSettings>, previous?: string) =>
    ps<ProfileInfo>("Save-GpuVMProfile", { Name: name, Description: description, Extends: extendsName, Settings: settings, ...(previous ? { Previous: previous } : {}) }),
  removeProfile: (name: string) => ps("Remove-GpuVMProfile", { Name: name }),
  disks: () => ps<DiskInfo>("Get-GpuVMDisk"),
  templates: () => ps<TemplateInfo>("Get-GpuVMTemplate"),
  removeTemplate: (name: string) => ps("Remove-GpuVMTemplate", { Name: name, Confirm: false }),
  sharedDisks: () => ps<SharedDiskInfo>("Get-GpuVMSharedDisk"),
  newSharedDisk: (name: string, sizeGB: number, purpose: string) => ps<SharedDiskInfo>("New-GpuVMSharedDisk", { Name: name, SizeGB: sizeGB, Purpose: purpose }),
  removeSharedDisk: (name: string) => ps("Remove-GpuVMSharedDisk", { Name: name, Confirm: false }),
  removeDisk: (name: string) => ps("Remove-GpuVMDisk", { Name: name, Confirm: false }),
  bases: () => ps<BaseInfo>("Get-GpuVMBase"),
  removeBase: (key: string) => ps("Remove-GpuVMBase", { Key: key, Confirm: false }),
  addIso: (path: string) => ps("Add-GpuVMIso", { Path: path }),
  removeIso: (path: string) => ps("Remove-GpuVMIso", { Path: path }),
  restorePoints: (name: string) => ps<RestorePointList>("Get-GpuVMRestorePoint", { Name: name }).then((r) => r[0]),
  sweepDisposable: () => ps<string>("Remove-GpuVMDisposable", { Confirm: false }),
  importInfo: (path: string) => ps<ImportInfo>("Get-GpuVMImportInfo", { Path: path }).then((r) => r[0]),
  keepDisposable: (name: string) => ps("Set-GpuVMDisposable", { Name: name, Keep: true }),
};

type Raw = Record<string, unknown>;
/** Makes the poll re-read the settings at once: its cached copy would put the old value back on the sliders. */
async function settingsChanged<T>(result: T): Promise<T> {
  if (inTauri) await import("@tauri-apps/api/core").then(({ invoke }) => invoke("agent_settings_changed")).catch(() => {});
  return result;
}

export const agents = {
  clients: () => ps<Raw>("Get-GpuVMAgentClient"),
  requests: () => ps<Raw>("Get-GpuVMAgentRequest"),
  offers: (machine?: string) => ps<Raw>("Get-GpuVMAgentOffer", machine ? { Name: machine } : {}),
  settings: () => ps<{ clients?: Record<string, { clientApprovals?: boolean }> }>("Get-GpuVMAgentSettings").then((r) => r[0] ?? null),
  broker: () => ps<{ listening: boolean; error?: string | null }>("Get-GpuVMAgentBroker").then((r) => r[0] ?? null),
  recordings: async (): Promise<Record<string, unknown>[]> => {
    if (!inTauri) return mock.agentRecordings();
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<Record<string, unknown>[]>("agent_recordings");
  },
  /** Only opens files GpuVM saved this run (capture.rs). */
  openRecording: async (path: string) => {
    if (!inTauri) return;
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("capture_open", { path });
  },
  capture: (connection: string, action: number) => ps<{ format: string; data: string }>("Get-GpuVMAgentCapture", { Connection: connection, Action: action }).then((r) => r[0] ?? null),
  pause: (connection: string, reason: "person" | "control" = "person") =>
    ps("Suspend-GpuVMAgent", { Connection: connection, Reason: reason, Message: reason === "control" ? "You took control" : "Paused by you" }),
  resume: (connection: string, machine: string) => ps("Resume-GpuVMAgent", connection ? { Name: machine, Connection: connection } : { Name: machine }),
  stop: (connection: string) => ps("Stop-GpuVMAgentClient", connection === "*" ? { All: true } : { Connection: connection }),
  setClientApprovals: (clientName: string, on: boolean) => ps("Set-GpuVMAgentClient", { Name: clientName, ClientApprovals: on }),
  /** Only when the person moves it: never written at startup. */
  machines: () => ps<Record<string, unknown>>("Get-GpuVMAgent"),
  setApprovalTimeout: (seconds: number) => ps("Set-GpuVMAgentSettings", { ApprovalTimeoutSec: seconds }).then(settingsChanged),
  history: (limit = 200) => (inTauri
    ? ps<{ sessions?: Record<string, unknown>[] }>("Get-GpuVMAgentHistory", { Limit: limit }).then((r) => r[0]?.sessions ?? [])
    : Promise.resolve(mock.agentHistory())),
  setSessionLimit: (minutes: number) => ps("Set-GpuVMAgentSettings", { MaxMinutes: minutes, MaxSteps: 0 }).then(settingsChanged),
  answer: (id: string, allow: boolean, forTask = false) => ps("Resolve-GpuVMAgentRequest", { Id: id, Allow: allow, ...(forTask ? { ForTask: true } : {}) }),
  resolveOffer: (id: string, accept: boolean) => ps("Resolve-GpuVMAgentOffer", { Id: id, Accept: accept }),
  setUser: (machine: string, user: "agent" | "own") => ps("Set-GpuVMAgentUser", { Name: machine, User: user }),
  setUse: (machine: string, use: "agent" | null) => ps("Set-GpuVMUse", { Name: machine, Use: use ?? "none" }),
};

async function lockCall<T>(cmd: string, args: Record<string, unknown> = {}): Promise<LockReply<T>> {
  if (!inTauri) return mock.lockCall(cmd, args) as Promise<LockReply<T>>;
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<LockReply<T>>("lock_ps", { cmd, args });
}

/** Enabling and removing a lock move the whole disk: they run as a job, with its steps and no time limit. */
async function lockJob(cmd: string, args: Record<string, unknown>, onStep: (message: string) => void): Promise<LockReply> {
  const jobId = `lock-${cmd}-${Date.now()}`;
  return new Promise<LockReply>((resolve) => {
    let off: (() => void) | undefined;
    let done = false;
    const finish = (reply: LockReply) => { if (done) return; done = true; off?.(); resolve(reply); };
    onJob((e) => {
      if (e.jobId !== jobId) return;
      if (e.type === "progress" && e.message) onStep(e.message);
      if (e.type === "result") {
        const r = e as JobEvent & { code?: string; waitMs?: number };
        finish({ ok: !!r.ok, data: Array.isArray(r.data) ? r.data : [], error: r.error ?? null, code: r.code ?? null, waitMs: r.waitMs ?? null });
      }
    }).then((fn) => { off = fn; if (done) fn(); return startJob(jobId, cmd, args); })
      .catch((e) => finish({ ok: false, data: [], error: String(e), code: "failed" }));
  });
}

export type LockSecret = { Password: string } | { RecoveryKey: string };

export const lock = {
  status: (name?: string) => lockCall<LockStatus>("Get-GpuVMLockStatus", name ? { Name: name } : {}),
  setIdleMinutes: (minutes: number) => lockCall("Set-GpuVMLockSettings", { IdleMinutes: minutes }),
  unlock: (name: string, secret: LockSecret) => lockCall("Unlock-GpuVM", { Name: name, ...secret }),
  lockNow: (name: string) => lockCall("Lock-GpuVM", { Name: name }),
  changePassword: (name: string, secret: LockSecret, newPassword: string) => lockCall("Set-GpuVMLockPassword", { Name: name, ...secret, NewPassword: newPassword }),
  enable: (name: string, password: string, icon: string, shutdown: boolean, onStep: (m: string) => void) =>
    lockJob("Enable-GpuVMLock", { Name: name, Password: password, Icon: icon, ...(shutdown ? { ShutdownIfRunning: true } : {}) }, onStep) as Promise<LockReply<{ state: string; recoveryKey: string; wipe: { offered: boolean; drive: string } }>>,
  disable: (name: string, secret: LockSecret, onStep: (m: string) => void) => lockJob("Disable-GpuVMLock", { Name: name, ...secret }, onStep),
  startWipe: (drive?: string) => lockCall<WipeStatus>("Start-GpuVMWipeFreeSpace", drive ? { Drive: drive } : {}),
  wipe: () => lockCall<WipeStatus>("Get-GpuVMWipeFreeSpace"),
  stopWipe: () => lockCall<WipeStatus>("Stop-GpuVMWipeFreeSpace"),
  captures: (name: string) => lockCall<VaultCapture>("Get-GpuVMCapture", { Name: name }),
  exportCapture: (name: string, file: string, destination: string) => lockCall("Export-GpuVMCapture", { Name: name, File: file, Destination: destination }),
  pickFolder: async (): Promise<string | null> => {
    if (!inTauri) return "C:\\Users\\Usuario\\Pictures";
    const { open } = await import("@tauri-apps/plugin-dialog");
    const path = await open({ directory: true, multiple: false });
    return typeof path === "string" ? path : null;
  },
  /** The app forgets what it kept of a machine that is now locked (viewer state, last capture, recordings). */
  forget: async (name: string) => {
    if (!inTauri) return;
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("forget_locked_machine", { vm: name }).catch(() => {});
  },
  /** Asks where to save the recovery key and writes it there as a text file. */
  saveKey: async (name: string, key: string): Promise<string | null> => {
    if (!inTauri) return `C:\\Users\\Usuario\\Documents\\${name}-recovery-key.txt`;
    const { save } = await import("@tauri-apps/plugin-dialog");
    const path = await save({ defaultPath: `${name}-${t("recovery-key")}.txt`, filters: [{ name: t("Text"), extensions: ["txt"] }] });
    if (typeof path !== "string") return null;
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("lock_save_key", { path, name, key });
    return path;
  },
};

export function vmNameError(name: string, vms: { name: string }[], current?: string): string {
  if (!name) return t("Enter a name");
  if (!/^[\w-]{1,40}$/.test(name)) return name.length > 40 ? t("Up to 40 characters") : t("Use letters, numbers or hyphens, no spaces");
  const taken = vms.some((v) => v.name.toLowerCase() === name.toLowerCase() && v.name.toLowerCase() !== current?.toLowerCase());
  return taken ? t("There's already a machine with that name") : "";
}

export async function startJob(jobId: string, cmd: string, args: Record<string, unknown>) {
  if (!inTauri) return mock.job(jobId, cmd, args);
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("job", { jobId, cmd, args });
}

export async function onJob(handler: (e: JobEvent) => void): Promise<() => void> {
  if (!inTauri) return mock.onJob(handler);
  const { listen } = await import("@tauri-apps/api/event");
  return listen<JobEvent>("job", (e) => handler(e.payload));
}

export async function adminPromptsNow(): Promise<AdminPrompt[]> {
  if (!inTauri) return mock.adminPrompts();
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<AdminPrompt[]>("admin_prompts");
}


export async function repairService() {
  if (!inTauri) return;
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("repair_service");
}

export interface ServiceStatus { state: "running" | "starting" | "stopping" | "stopped" | "missing"; withWindows: boolean; waiting?: string[] }

export const diagnostics = {
  save: async (): Promise<string> => {
    if (!inTauri) return "C:\\Users\\you\\Downloads\\GpuVM-report.txt";
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<string>("save_diagnostics");
  },
};

export const service = {
  status: async (): Promise<ServiceStatus> => {
    if (!inTauri) return mock.scenario === "servicestopping" ? { state: "stopping", withWindows: false, waiting: ["Update-GpuVMTemplate"] } : { state: "running", withWindows: false };
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<ServiceStatus>("service_status");
  },
  start: async () => {
    if (!inTauri) return;
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("start_service");
  },
  stop: async () => {
    if (!inTauri) return;
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("stop_service");
  },
  setStartup: async (withWindows: boolean) => {
    if (!inTauri) return;
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("set_service_startup", { withWindows });
  },
};

export async function relaunchAsAdmin() {
  if (!inTauri) return;
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("relaunch_as_admin");
}

export async function pickIso(): Promise<string | null> {
  if (!inTauri) return "D:\\ISOs\\Win11_24H2_Spanish_x64.iso";
  const { open } = await import("@tauri-apps/plugin-dialog");
  const file = await open({ multiple: false, filters: [{ name: t("Windows image"), extensions: ["iso"] }] });
  return typeof file === "string" ? file : null;
}

export async function pickExportFile(name: string): Promise<string | null> {
  if (!inTauri) return `C:\\Users\\Usuario\\Documents\\${name}.gpuvm`;
  const { save } = await import("@tauri-apps/plugin-dialog");
  const file = await save({ defaultPath: `${name}.gpuvm`, filters: [{ name: t("GpuVM machine"), extensions: ["gpuvm"] }] });
  return typeof file === "string" ? file : null;
}

export async function pickMachineFile(): Promise<string | null> {
  if (!inTauri) return "C:\\Users\\Usuario\\Documents\\win10.gpuvm";
  const { open } = await import("@tauri-apps/plugin-dialog");
  const file = await open({ multiple: false, filters: [{ name: t("GpuVM machine"), extensions: ["gpuvm"] }] });
  return typeof file === "string" ? file : null;
}

export async function pickFolder(): Promise<string | null> {
  if (!inTauri) return "D:\\SteamLibrary";
  const { open } = await import("@tauri-apps/plugin-dialog");
  const folder = await open({ directory: true, multiple: false });
  return typeof folder === "string" ? folder : null;
}

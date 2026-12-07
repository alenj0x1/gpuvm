import type { BaseInfo, DiskInfo, HomeInfo, HostInfo, IsoFile, Platform, ProfileInfo, ProfileSettings, RestorePointList, SharedDiskInfo, TemplateInfo, VmOverview } from "../../../src/types";

/** Everything the fake service knows. A test starts from `defaultWorld()` and changes only what it needs. */
export interface World {
  platform: Platform;
  host: HostInfo;
  vms: VmOverview[];
  profiles: ProfileInfo[];
  isos: IsoFile[];
  templates: TemplateInfo[];
  shared: SharedDiskInfo[];
  disks: DiskInfo[];
  bases: BaseInfo[];
  installed: Record<string, string[]>;
  restorePoints: Record<string, RestorePointList>;
  home: Omit<HomeInfo, "machines">;
  agents: { clients: Record<string, unknown>[]; requests: Record<string, unknown>[]; offers: Record<string, unknown>[]; machines: Record<string, unknown>[];
    settings: Record<string, unknown>; broker: { listening: boolean; error?: string | null }; history: Record<string, unknown>[] };
  adminPrompts: { name: string; id: number; app: string | null; publisher: string | null }[];
  service: { state: "running" | "starting" | "stopping" | "stopped" | "missing"; withWindows: boolean; waiting?: string[] };
  /** Every `ps` call fails with this message, the way the app sees a stopped or missing service. */
  psError: string | null;
  lock: {
    supported: boolean; idleMinutes: number; passwords: Record<string, string>; open: string[];
    /** Each locked machine's recovery key, and the one the next Enable-GpuVMLock creates. */
    recoveryKeys: Record<string, string>; nextRecoveryKey: string;
    /** The drive the machines live on, offered for the wipe after a lock. */
    drive: string;
    icons: Record<string, string>;
    /** A wait the service imposes after too many wrong tries, in ms, by machine. */
    waits: Record<string, number>;
    /** The captures kept in each locked machine's vault. */
    captures: Record<string, { file: string; bytes: number; at: number }[]>;
    /** Files that exist on the PC, so an export to the same name fails as it does there. */
    pcFiles: string[];
  };
  guestPasswords: Record<string, string>;
}

const games = { on: false, directGpu: true, cpuAwake: true, dlss: true, nvidiaUpdates: true, openGl: true };
const budget = (sizeGB: number, usedGB: number) => ({ drive: "C:", freeGB: 232, promisedGB: 86, marginGB: 20, availableGB: 126, sizeGB, usedGB, maxGB: 326, others: [] });

/** Keys the service sends that the UI doesn't read, so the fake answers in the service's shape. */
const serviceOnly = { backend: "hcs", adminPrompt: null };
const clientServiceOnly = { captureSystemKeys: "fullscreen" };

export function machine(name: string, over: Partial<VmOverview> = {}): VmOverview {
  const running = (over.state ?? "Off") === "Running";
  const vm: VmOverview = {
    ...serviceOnly,
    id: `id-${name}`, name, state: "Off", managed: true, profile: "balanced", edition: "Windows 11 Pro", generation: 2, processorCount: 8,
    cpuPercent: running ? 30 : 0, memoryStartupGB: 8, memoryAssignedGB: running ? 8 : 0, memoryDemandGB: running ? 5 : 0, uptimeSeconds: running ? 600 : 0,
    hasGpu: true, gpuName: "NVIDIA GeForce RTX 4060", gpuPercent: running ? 40 : 0, driverInSync: true, fits: true, fitGB: 6, missingGB: 0,
    streaming: true, paired: true, guestCredential: true, guestPasswordShared: false, guestPasswordPending: false, disposable: false, use: null, agentUser: null,
    address: running ? "172.29.111.201" : null,
    client: { ...clientServiceOnly, app: "Desktop", resolution: "1920x1080", fps: 60, bitrateKbps: 0, codec: "auto", vsync: true, framePacing: false, mouse: "capture" },
    options: { cpu: 8, memoryGB: 8, diskGB: 128, diskType: "Dynamic", diskFreeGB: 232, networkIsolation: true, cleanup: "none", diskBudget: budget(128, 40), gpuShared: true, games: { ...games }, gpuBlocked: null, gpuBlockedKind: null },
    ...over,
  };
  return vm;
}

const settings = (cpu: number, diskGB: number, diskType: "Dynamic" | "Fixed"): ProfileSettings =>
  ({ cpu, memoryGB: 8, diskGB, diskType, iso: null, apps: [], cleanup: "none", resolution: "1920x1080", fps: 0, displayMode: "fullscreen", vsync: true, framePacing: false, mouse: "capture" });

export function defaultWorld(): World {
  return {
    platform: { backend: "hcs", platform: "Enabled", ready: true, restartPending: false, canEnable: false },
    host: { logicalProcessors: 12, memoryGB: 16, gpuName: "NVIDIA GeForce RTX 4060", gpuBlocked: null, gpuBlockedKind: null,
      disk: { drive: "C:", freeGB: 232, promisedGB: 86, marginGB: 20, availableGB: 126, sizeGB: null, usedGB: null, maxGB: 126, others: [] } },
    vms: [
      machine("win10", { state: "Running", profile: "max-performance", edition: "Windows 10 Pro", options: { ...machine("x").options!, diskGB: 200, diskType: "Fixed", diskBudget: budget(200, 61) } }),
      machine("win11-pruebas", { restorePoints: 2 }),
    ],
    profiles: [
      { Name: "balanced", Extends: "base", Description: "Good performance while leaving headroom for the host.", BuiltIn: true, Settings: settings(8, 128, "Dynamic") },
      { Name: "base", Extends: null, Description: "Values shared by all profiles.", BuiltIn: true, Settings: settings(6, 128, "Dynamic") },
      { Name: "max-performance", Extends: "balanced", Description: "Maximum performance.", BuiltIn: true, Settings: settings(8, 96, "Fixed") },
    ],
    isos: [
      { path: "C:\\ISOs\\Win10_22H2_x64.iso", name: "Win10_22H2_x64.iso", sizeGB: 5.4, modified: "2026-10-26T22:32:08", remembered: true, missing: false, lastUsed: "2026-10-26T23:10:00", usedBy: ["win10"] },
    ],
    templates: [
      { name: "juegos-base", fromVM: "win10", createdAt: "2026-10-28T20:00:00Z", edition: "Windows 10 Pro", sizeGB: 200, fileGB: 61.4, cleanup: "privacy", usedBy: [] },
    ],
    shared: [
      { name: "juegos", purpose: "games", sizeGB: 500, fileGB: 132.6, vm: "win10", vmRunning: true, createdAt: "2026-10-28T20:00:00Z" },
    ],
    disks: [
      { name: "win10", path: "C:\\GpuVM\\win10\\win10.vhdx", sizeGB: 200, fileGB: 200, type: "Fixed", vm: "win10", restorable: false, profile: "max-performance", edition: "Windows 10 Pro", createdAt: "2026-10-26T22:40:00", hostFreeGB: 232 },
      { name: "win11-pruebas", path: "C:\\GpuVM\\win11-pruebas\\win11-pruebas.vhdx", sizeGB: 128, fileGB: 31.4, type: "Dynamic", vm: "win11-pruebas", restorable: false, profile: "balanced", edition: "Windows 11 Pro", createdAt: "2026-10-27T09:00:00", hostFreeGB: 232 },
    ],
    bases: [{ key: "3f9c2a71b8e04d15", edition: "Windows 11 Pro", language: "es-MX", createdAt: "2026-11-08T18:00:00", fileGB: 11.8 }],
    installed: { win10: ["steam", "discord"], "win11-pruebas": [] },
    restorePoints: {},
    home: { lastOpened: { name: "win10", at: "2026-12-01T10:00:00Z" }, host: { memoryTotalGB: 16, memoryFreeGB: 8, diskFreeGB: 212, topProcesses: [] }, attention: [] },
    agents: { clients: [], requests: [], offers: [], machines: [], settings: { maxSteps: 0, maxMinutes: 0, approvalTimeoutSec: 600, clients: {} }, broker: { listening: true, error: null }, history: [] },
    adminPrompts: [],
    service: { state: "running", withWindows: false },
    psError: null,
    lock: { supported: true, idleMinutes: 30, passwords: {}, open: [], recoveryKeys: {}, nextRecoveryKey: "111111-222222-333333-444444-555555-666666-099990-011011",
      drive: "C:", icons: {}, waits: {}, captures: {}, pcFiles: [] },
    guestPasswords: {},
  };
}

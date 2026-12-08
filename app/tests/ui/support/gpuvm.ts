import { test as base, expect, type Page } from "@playwright/test";
import type { FakeConfig, Fake, Override } from "../fake/backend";
import type { World } from "../fake/world";

type Args = Record<string, unknown>;

/** The page plus the fake service behind it. Every test ends with no page error, no error logged by the app and no command the fake didn't know. */
export class GpuVM {
  readonly errors: string[] = [];
  private allowed: RegExp[] = [];
  private opened = false;
  /** Overrides set before `open`: the fake applies them as it starts. */
  private early: NonNullable<FakeConfig["overrides"]> = [];

  constructor(readonly page: Page) {
    page.on("pageerror", (e) => this.errors.push(`pageerror: ${e.message}`));
    page.on("console", (m) => {
      if (m.type() === "error" && !m.text().startsWith("Failed to load resource")) this.errors.push(`console: ${m.text()}`);
    });
    page.on("response", (r) => { if (r.status() >= 400) this.errors.push(`http ${r.status()}: ${new URL(r.url()).pathname}`); });
  }

  /** Opens a window of the app. `world` replaces parts of the default world; `prefs` is what the person saved in Settings. */
  async open(options: FakeConfig & { prefs?: Record<string, unknown> } = {}) {
    const { prefs, ...rest } = options;
    const config: FakeConfig = { ...rest, overrides: [...(rest.overrides ?? []), ...this.early] };
    const label = config.label ?? "main";
    this.opened = true;
    await this.page.addInitScript(([cfg, saved, lbl]) => {
      (window as unknown as { __GPUVM_TEST__: unknown }).__GPUVM_TEST__ = cfg;
      (window as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
        metadata: { currentWindow: { label: lbl }, currentWebview: { windowLabel: lbl, label: lbl } },
      };
      if (saved) localStorage.setItem("gpuvm.prefs", JSON.stringify({ version: 2, ...saved }));
    }, [config, prefs ?? null, label] as const);
    await this.page.clock.install();
    await this.page.route("**/favicon.ico", (r) => r.fulfill({ status: 204 }));
    await this.page.goto("/tests/ui/harness/index.html");
    await this.page.waitForFunction(() => "__fake" in window && !!document.getElementById("root")?.childElementCount, null, { timeout: 20_000 });
  }

  /** Moves the page's clock ahead: its timers (polls, waits) that fall due run at once, in order. */
  tick(ms: number) { return this.page.clock.fastForward(ms); }

  /** An error the test itself causes: the app logs it, and that is expected. */
  allowError(pattern: RegExp) { this.allowed.push(pattern); }

  calls(prefix?: string): Promise<{ cmd: string; args: Args }[]> {
    return this.page.evaluate((p) => {
      const list = (window as unknown as { __fake: Fake }).__fake.calls();
      return p ? list.filter((c) => c.cmd === p || c.cmd.startsWith(`${p}`)) : list;
    }, prefix ?? null);
  }

  /** Waits until the app sent `cmd` with args that include `args`, and returns that call. */
  async sent(cmd: string, args: Args = {}) {
    let found: { cmd: string; args: Args } | undefined;
    try {
      await expect.poll(async () => {
        found = (await this.calls(cmd)).find((c) => c.cmd === cmd && matches(c.args, args));
        return !!found;
      }).toBe(true);
    } catch {
      const recent = (await this.calls()).filter((c) => c.cmd.startsWith(cmd) || !/^ps:Get-|^plugin:|^viewer_list$|^viewer_covered$/.test(c.cmd)).slice(-15);
      throw new Error(`The app didn't send ${cmd} ${JSON.stringify(args)}. Last commands it sent:\n${recent.map((c) => `  ${c.cmd} ${JSON.stringify(c.args)}`).join("\n")}`);
    }
    return found!;
  }

  /** How many times the app sent `cmd`, now. */
  async count(cmd: string) { return (await this.calls(cmd)).filter((c) => c.cmd === cmd).length; }

  /** Sends a Tauri event once the page listens to it: an event sent earlier is lost, in the app too. */
  async emit(event: string, payload: unknown) {
    await expect.poll(() => this.page.evaluate((e) => (window as unknown as { __fake: Fake }).__fake.listeners(e), event),
      { message: `the page should listen to '${event}'` }).toBeGreaterThan(0);
    await this.page.evaluate(([e, p]) => (window as unknown as { __fake: Fake }).__fake.emit(e, p), [event, payload] as const);
  }

  /** The next call to `cmd` fails with `message` (or every call, with `once` false). */
  fail(cmd: string, message: string, once = true) { return this.override(cmd, "fail", message, once); }

  /** The next call to `cmd` answers `value` (or every call, with `once` false). Set before `open`, it holds from the start. */
  answer(cmd: string, value: unknown, once = true) { return this.override(cmd, "return", value, once); }

  /** The next call to `cmd` never answers. */
  hang(cmd: string, once = true) { return this.override(cmd, "never", undefined, once); }

  private async override(cmd: string, kind: Override["kind"], value: unknown, once: boolean) {
    if (!this.opened) { this.early.push({ cmd, kind, value, once }); return; }
    await this.page.evaluate(([c, k, v, o]) => (window as unknown as { __fake: Fake }).__fake.override(c, k, v, o), [cmd, kind, value, once] as const);
  }

  world<T>(read: (w: World) => T): Promise<T> {
    return this.page.evaluate(`(${read.toString()})(window.__fake.world)`) as Promise<T>;
  }

  set(patch: Partial<World>) {
    return this.page.evaluate((p) => (window as unknown as { __fake: Fake }).__fake.set(p), patch);
  }

  /** Runs `change` on the fake world in the page, e.g. `w => { w.vms[0].state = "Off" }`. */
  change(change: (w: World) => void) {
    return this.page.evaluate(`(${change.toString()})(window.__fake.world)`);
  }

  holdJobs() { return this.page.evaluate(() => (window as unknown as { __fake: Fake }).__fake.setJobs("hold")); }
  heldJobs() { return this.page.evaluate(() => (window as unknown as { __fake: Fake }).__fake.heldJobs()); }
  finishJob(cmd: string, outcome: { ok: true } | { ok: false; error: string; code?: string } = { ok: true }) {
    return this.page.evaluate(([c, o]) => (window as unknown as { __fake: Fake }).__fake.finishJob(c, o), [cmd, outcome] as const);
  }
  jobProgress(cmd: string, message: string) {
    return this.page.evaluate(([c, m]) => (window as unknown as { __fake: Fake }).__fake.jobProgress(c, m), [cmd, message] as const);
  }

  async verifyClean() {
    const unhandled = await this.page.evaluate(() => (window as unknown as { __fake?: Fake }).__fake?.unhandled() ?? []);
    const logged = (await this.calls("log_ui_error")).map((c) => `log_ui_error: ${String(c.args.message)}`);
    const problems = [...this.errors, ...logged].filter((e) => !this.allowed.some((p) => p.test(e)));
    expect(unhandled, "commands the fake service has no answer for").toEqual([]);
    expect(problems, "errors in the page").toEqual([]);
  }
}

function matches(actual: unknown, expected: unknown): boolean {
  if (expected === null || typeof expected !== "object") return actual === expected;
  if (Array.isArray(expected)) return Array.isArray(actual) && expected.length === actual.length && expected.every((e, i) => matches(actual[i], e));
  if (actual === null || typeof actual !== "object") return false;
  return Object.entries(expected).every(([k, v]) => matches((actual as Args)[k], v));
}

export const test = base.extend<{ app: GpuVM }>({
  app: async ({ page }, use) => {
    const app = new GpuVM(page);
    await use(app);
    await app.verifyClean();
  },
});

export { expect };

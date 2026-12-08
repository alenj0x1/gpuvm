import type { Page } from "@playwright/test";
import { test, expect, type GpuVM } from "../support/gpuvm";
import type { FakeConfig } from "../fake/backend";
import { defaultWorld } from "../fake/world";

const sideRow = (page: Page, name: string) => page.locator("aside.side").getByRole("button", { name: new RegExp(`^${name}( |$)`) });
async function openMachine(app: GpuVM, page: Page, name: string, options: FakeConfig = {}) {
  await app.open(options);
  await sideRow(page, name).click();
  await expect(page.getByRole("heading", { level: 1, name })).toBeVisible();
}
const stat = (page: Page, label: string) => page.locator(".stats .stat").filter({ has: page.locator(".label", { hasText: new RegExp(`^${label}$`) }) });
async function expectStat(page: Page, label: string, value: string, sub: string) {
  await expect(stat(page, label).locator(".value")).toHaveText(value);
  await expect(stat(page, label).locator(".sub")).toHaveText(sub);
}

test.describe("the machine page", () => {
  test("a running machine shows its resources in use", async ({ app, page }) => {
    await openMachine(app, page, "win10");
    await expect(page.locator(".head .state-pill")).toHaveText("Encendida");
    await expectStat(page, "Procesador", "8 hilos", "30 % en uso");
    await expectStat(page, "Memoria", "8 GB", "5 GB en uso");
    await expectStat(page, "GPU", "40 %", "NVIDIA GeForce RTX 4060");
    await expectStat(page, "Tiempo encendida", "10 min", "172.29.111.201");
  });

  test("an Off machine shows what it will use", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas");
    await expect(page.locator(".head .state-pill")).toHaveText("Apagada");
    await expectStat(page, "Procesador", "8 hilos", "Sin uso");
    await expectStat(page, "Memoria", "8 GB", "Fija al encender");
    await expectStat(page, "GPU", "Compartida con tu PC", "NVIDIA GeForce RTX 4060");
    await expectStat(page, "Tiempo encendida", "—", "Sin red");
  });

  test("a machine made with 3 threads and 5 GB shows them", async ({ app, page }) => {
    const vms = defaultWorld().vms;
    Object.assign(vms[1], { processorCount: 3, memoryStartupGB: 5 });
    await openMachine(app, page, "win11-pruebas", { world: { vms } });
    await expect(stat(page, "Procesador").locator(".value")).toHaveText("3 hilos");
    await expect(stat(page, "Memoria").locator(".value")).toHaveText("5 GB");
  });

  test("a running machine without an address yet says it is waiting for the network", async ({ app, page }) => {
    const vms = defaultWorld().vms;
    vms[0].address = null;
    await openMachine(app, page, "win10", { world: { vms } });
    await expect(stat(page, "Tiempo encendida").locator(".sub")).toHaveText("Esperando red");
  });

  test("only the open machine's row is selected in the sidebar", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas");
    await expect(sideRow(page, "win11-pruebas")).toHaveClass(/active/);
    await expect(sideRow(page, "win10")).not.toHaveClass(/active/);
    await sideRow(page, "win10").click();
    await expect(page.getByRole("tab", { name: "Máquina", selected: true })).toBeVisible();
    await expect(sideRow(page, "win10")).toHaveClass(/active/);
    await expect(sideRow(page, "win11-pruebas")).not.toHaveClass(/active/);
  });

  test("a locked machine opens its lock page, not the machine page", async ({ app, page }) => {
    const world = defaultWorld();
    world.lock.passwords["win11-pruebas"] = "clave-larga";
    await app.open({ world: { lock: world.lock } });
    await sideRow(page, "win11-pruebas").click();
    await expect(page.getByRole("heading", { level: 1, name: "win11-pruebas está bloqueada" })).toBeVisible();
    await expect(sideRow(page, "win11-pruebas")).toHaveClass(/active/);
    await expect(page.getByText("Tiempo encendida")).toHaveCount(0);
    await expect(page.getByRole("tab", { name: "Máquina" })).toHaveCount(0);
  });

  test("each tab brings its own section into view", async ({ app, page }) => {
    await openMachine(app, page, "win10");
    const sections: [string, RegExp][] = [
      ["Windows", /^Contraseña de Windows/], ["Imagen y control", /^Resolución$/], ["Personalizar", /^Color$/], ["Máquina", /^Procesador/],
    ];
    for (const [tab, title] of sections) {
      await page.getByRole("tab", { name: tab }).click();
      await expect(page.getByRole("tab", { name: tab, selected: true })).toBeVisible();
      await expect(page.locator(".vm-sections .opt-title").filter({ hasText: title }).first()).toBeInViewport();
    }
  });

  test("a machine for agents has the Agent tab with its history", async ({ app, page }) => {
    const vms = defaultWorld().vms;
    Object.assign(vms[1], { forAgents: true, use: "agent", agent: { installed: true, connected: false, version: "0.1.0", user: "agent" } });
    await openMachine(app, page, "win11-pruebas", { world: { vms } });
    await page.getByRole("tab", { name: "Agente" }).click();
    await expect(page.getByRole("tab", { name: "Agente", selected: true })).toBeVisible();
    await expect(page.getByText("Historial", { exact: true })).toBeInViewport();
  });

  test("a machine whose NVIDIA driver differs offers to update it with the Sync-GpuVMDriver job", async ({ app, page }) => {
    const vms = defaultWorld().vms;
    vms[0].driverInSync = false;
    await openMachine(app, page, "win10", { world: { vms } });
    await page.locator(".notice").getByRole("button", { name: "Apagar y actualizar" }).click();
    expect((await app.sent("job:Sync-GpuVMDriver")).args).toEqual({ Name: "win10", Confirm: false, ShutdownIfRunning: true });
  });
});

/** The icon's look: the color and opacity of each of its squares. */
const cells = (scope: import("@playwright/test").Locator) => scope.locator("svg.machine-icon rect").evaluateAll((rs) => rs.map((r) => `${r.getAttribute("fill")}/${r.getAttribute("fill-opacity")}`));

test.describe("customizing the machine", () => {
  test("Otro ícono gives the machine another icon, in the sidebar too, and keeps it", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas");
    const icon = page.getByRole("button", { name: "Otro ícono" });
    const before = await cells(icon);
    await icon.click();
    await expect.poll(() => cells(icon)).not.toEqual(before);
    expect(await page.evaluate(() => localStorage.getItem("gpuvm.pattern.win11-pruebas"))).toBe("1");
    await expect.poll(() => cells(sideRow(page, "win11-pruebas"))).toEqual(await cells(icon));
  });

  test("a color swatch colors the icon, is kept, and the accent color can be picked back", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas");
    await page.getByRole("tab", { name: "Personalizar" }).click();
    const colors = page.getByRole("radiogroup", { name: "Color de la máquina" });
    await expect(colors.getByRole("radio", { name: "Color de énfasis" })).toHaveAttribute("aria-checked", "true");
    await colors.getByRole("radio", { name: "Azul" }).click();
    await expect(colors.getByRole("radio", { name: "Azul" })).toHaveAttribute("aria-checked", "true");
    await expect(colors.getByRole("radio", { name: "Color de énfasis" })).toHaveAttribute("aria-checked", "false");
    const square = page.getByRole("button", { name: "Otro ícono" }).locator("rect");
    await expect(square.first()).toHaveAttribute("fill", "#2f5bd3");
    await app.tick(300);
    expect(await page.evaluate(() => JSON.parse(localStorage.getItem("gpuvm.decor.win11-pruebas") ?? "{}").color)).toBe("blue");
    await colors.getByRole("radio", { name: "Color de énfasis" }).click();
    await expect(colors.getByRole("radio", { name: "Color de énfasis" })).toHaveAttribute("aria-checked", "true");
    await expect(square.first()).not.toHaveAttribute("fill", "#2f5bd3");
    await app.tick(300);
    expect(await page.evaluate(() => JSON.parse(localStorage.getItem("gpuvm.decor.win11-pruebas") ?? "{}").color)).toBeNull();
  });
});

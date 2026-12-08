import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";
import { defaultWorld, machine } from "../fake/world";

const side = (page: Page) => page.locator("aside");
const home = (page: Page) => page.locator(".content .home");

/** The share of the cube canvas's pixels that something was drawn on. */
const drawn = (page: Page) => page.locator(".home-space canvas.machine-cube").first().evaluate((c: HTMLCanvasElement) => {
  const data = c.getContext("2d")!.getImageData(0, 0, c.width, c.height).data;
  let painted = 0;
  for (let i = 3; i < data.length; i += 4) if (data[i] > 0) painted++;
  return painted / (c.width * c.height);
});

test.describe("Home", () => {
  test("the sidebar has Home, Library, Agents, Settings and every machine", async ({ app, page }) => {
    await app.open();
    for (const name of ["Inicio", "Biblioteca", "Agentes", "Ajustes", "Crear máquina"]) await expect(side(page).getByRole("button", { name, exact: true })).toBeVisible();
    await expect(side(page).locator("[data-vm]")).toHaveCount(2);
    await expect(side(page).locator('[data-vm="win10"]')).toHaveAttribute("title", "win10, Encendida");
    await expect(side(page).locator('[data-vm="win11-pruebas"]')).toHaveAttribute("title", "win11-pruebas, Apagada");
  });

  test("Home opens from another page and its sidebar item is the selected one", async ({ app, page }) => {
    await app.open();
    await side(page).getByRole("button", { name: "Ajustes" }).click();
    await expect(page.getByRole("tablist", { name: "Secciones de Ajustes" })).toBeVisible();
    await side(page).getByRole("button", { name: "Inicio" }).click();
    await expect(home(page).getByText("Memoria libre para máquinas")).toBeVisible();
    await expect(side(page).getByRole("button", { name: "Inicio" })).toHaveClass(/active/);
    await expect(side(page).getByRole("button", { name: "Ajustes" })).not.toHaveClass(/active/);
    await expect(page.locator(".toast.error, .error-notice, .error-text")).toHaveCount(0);
  });

  test("the running machine is the one shown, with its use and an Open button", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    const panel = page.locator(".home-panel");
    await expect(panel.getByRole("heading", { level: 1, name: "win10" })).toBeVisible();
    await expect(panel.locator(".state-pill")).toHaveText("Encendida");
    await expect(panel.locator(".home-meter").filter({ hasText: "Procesador" })).toContainText("30 %");
    await expect(panel.locator(".home-meter").filter({ hasText: "Memoria" })).toContainText("5 GB de 8 GB");
    await expect(panel.locator(".home-meter").filter({ hasText: "GPU" })).toContainText("40 %");
    await expect(panel.locator(".home-memory")).toContainText("8 GB de 16 GB");
    await expect(panel.locator(".home-memory .hint")).toHaveText("Cabe win11-pruebas.");
    await panel.getByRole("button", { name: "Abrir" }).click();
    await app.sent("job:Connect-GpuVM", { Name: "win10" });
  });

  test("with every machine off, the last one opened is shown and starts with one click", async ({ app, page }) => {
    const w = defaultWorld();
    await app.open({ jobs: "hold", world: { vms: [machine("win10"), machine("win11-pruebas")], home: { ...w.home, lastOpened: { name: "win11-pruebas", at: "2026-12-06T10:00:00Z" } } } });
    const panel = page.locator(".home-panel");
    await expect(panel.getByRole("heading", { level: 1, name: "win11-pruebas" })).toBeVisible();
    await expect(panel.locator(".state-pill")).toHaveText("Apagada");
    await expect(panel.locator(".home-meter").filter({ hasText: "Procesador" })).toContainText("8 hilos");
    await panel.getByRole("button", { name: "Encender y abrir" }).click();
    await app.sent("job:Connect-GpuVM", { Name: "win11-pruebas" });
  });

  test("View machine and a machine card open that machine's page", async ({ app, page }) => {
    await app.open();
    await page.locator(".home-panel").getByRole("button", { name: "Ver máquina" }).click();
    await expect(page.getByRole("tab", { name: "Máquina", selected: true })).toBeVisible();
    await expect(page.getByRole("heading", { level: 1, name: "win10" })).toBeVisible();
    await side(page).getByRole("button", { name: "Inicio" }).click();
    await home(page).getByRole("button", { name: "Ver win11-pruebas" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "win11-pruebas" })).toBeVisible();
    await expect(side(page).locator('[data-vm="win11-pruebas"]')).toHaveClass(/active/);
  });

  test("the machine cube is drawn", async ({ app, page }) => {
    await app.open();
    await expect(page.locator(".home-space canvas.machine-cube").first()).toBeVisible();
    await expect.poll(() => drawn(page)).toBeGreaterThan(0.05);
  });

  test("a machine that doesn't fit offers to open with the memory there is", async ({ app, page }) => {
    await app.open({ jobs: "hold", world: { vms: [defaultWorld().vms[0], machine("win11-pruebas", { fits: false, fitGB: 6 })] } });
    const card = home(page).locator(".home-machine").filter({ hasText: "win11-pruebas" });
    await expect(page.locator(".home-memory .hint")).toHaveText("win11-pruebas necesita 0,3 GB más.");
    await card.getByRole("button", { name: "Abrir con 6 GB" }).click();
    await app.sent("job:Connect-GpuVM", { Name: "win11-pruebas", MemoryGB: 6 });
  });

  test("a machine that can't fit even with less memory says how much is missing", async ({ app, page }) => {
    await app.open({ world: { vms: [defaultWorld().vms[0], machine("win11-pruebas", { fits: false, fitGB: 2 })] } });
    const card = home(page).locator(".home-machine").filter({ hasText: "win11-pruebas" });
    await expect(card.getByText("Faltan 0,3 GB")).toBeVisible();
    await expect(card.getByRole("button", { name: /Encender|Abrir/ })).toHaveCount(0);
  });

  test("with many machines off, the memory hint counts them", async ({ app, page }) => {
    const vms = [defaultWorld().vms[0], machine("a1"), machine("a2"), machine("a3"), machine("b1", { fits: false }), machine("b2", { fits: false })];
    await app.open({ world: { vms } });
    await expect(page.locator(".home-memory .hint")).toHaveText("Caben 3 máquinas más. 2 necesitan más memoria libre.");
  });

  test("the Library card counts each kind and opens its tab", async ({ app, page }) => {
    await app.open();
    const lib = page.locator(".home-library");
    const items: [string, string][] = [["3 Perfiles", "Perfiles"], ["1 Plantillas", "Plantillas"], ["1 Discos compartidos", "Discos compartidos"], ["1 ISOs", "ISOs"]];
    for (const [button, tab] of items) {
      await lib.getByRole("button", { name: button }).click();
      await expect(page.getByRole("tab", { name: tab, selected: true })).toBeVisible();
      await side(page).getByRole("button", { name: "Inicio" }).click();
    }
    await lib.getByRole("button", { name: "Crear máquina" }).click();
    await expect(page.getByRole("dialog", { name: "Crear máquina" })).toBeVisible();
  });

  test("with no machines it invites to create the first one and links what is ready", async ({ app, page }) => {
    await app.open({ world: { vms: [] } });
    await expect(page.getByRole("heading", { level: 1, name: "Crea tu primera máquina" })).toBeVisible();
    await expect(page.getByText("Windows 10 u 11 con tu RTX 4060, lista para abrir en un clic.")).toBeVisible();
    await expect(side(page).locator("[data-vm]")).toHaveCount(0);
    await page.getByRole("button", { name: "1 plantilla" }).click();
    await expect(page.getByRole("tab", { name: "Plantillas", selected: true })).toBeVisible();
    await side(page).getByRole("button", { name: "Inicio" }).click();
    await page.getByRole("button", { name: "3 perfiles listos" }).click();
    await expect(page.getByRole("tab", { name: "Perfiles", selected: true })).toBeVisible();
    await side(page).getByRole("button", { name: "Inicio" }).click();
    await page.locator(".content").getByRole("button", { name: "Crear máquina" }).click();
    await expect(page.getByRole("dialog", { name: "Crear máquina" })).toBeVisible();
  });

  test("the title bar minimizes, maximizes and closes the window", async ({ app, page }) => {
    await app.open();
    const bar = page.locator(".titlebar");
    await bar.getByRole("button", { name: "Minimizar" }).click();
    await app.sent("plugin:window|minimize");
    await bar.getByRole("button", { name: "Maximizar" }).click();
    await app.sent("plugin:window|toggle_maximize");
    await bar.getByRole("button", { name: "Cerrar" }).click();
    await app.sent("plugin:window|close");
  });

  test("a maximized window offers Restore, which un-maximizes it", async ({ app, page }) => {
    await app.open();
    await app.sent("plugin:window|is_maximized");
    await app.answer("plugin:window|is_maximized", true);
    await app.emit("tauri://resize", { width: 1280, height: 800 });
    const restore = page.locator(".titlebar").getByRole("button", { name: "Restaurar" });
    await expect(restore).toBeVisible();
    await expect(page.locator("html")).toHaveClass(/maximized/);
    await restore.click();
    await app.sent("plugin:window|toggle_maximize");
    await app.emit("tauri://resize", { width: 1000, height: 700 });
    await expect(page.locator(".titlebar").getByRole("button", { name: "Maximizar" })).toBeVisible();
  });
});

test.describe("Home's notices", () => {
  const attention = [
    { vm: "win10", kind: "driver", text: "Its Windows doesn't have the GPU driver yet", label: "Update driver", cmd: "Sync-GpuVMDriver", args: { Name: "win10", Confirm: false, ShutdownIfRunning: true } },
    { vm: "win11-pruebas", kind: "pairing", text: "The viewer isn't paired with it yet", label: "Pair", cmd: "Connect-GpuVM", args: { Name: "win11-pruebas", Pair: true } },
    { vm: "win11-pruebas", kind: "password", text: "Its Windows password is missing, so things inside it can't be fixed", label: "Save password", cmd: null, args: null },
    { vm: null, kind: "disk", text: "31 GB left on the machines' disk", label: "See disks", cmd: null, args: null },
  ];
  const world = () => ({ home: { ...defaultWorld().home, attention } });
  const row = (page: Page, text: string | RegExp) => page.locator(".home-attention-row").filter({ hasText: text });

  test("each notice shows its machine, what's wrong and its action", async ({ app, page }) => {
    await app.open({ world: world() });
    await expect(page.locator(".home-attention-row")).toHaveCount(4);
    await expect(row(page, "Actualizar driver")).toContainText("win10");
    await expect(row(page, "Emparejar")).toContainText("El visor todavía no está emparejado con ella");
    await expect(row(page, "Guardar contraseña")).toContainText("Falta su contraseña de Windows para arreglar cosas dentro de ella");
    await expect(row(page, "Ver discos")).toContainText("Equipo");
  });

  test("a notice with a command starts its job, shows its progress and reads Home again when it ends", async ({ app, page }) => {
    await app.open({ jobs: "hold", world: world() });
    await row(page, "win10").getByRole("button", { name: "Actualizar driver" }).click();
    const call = await app.sent("job:Sync-GpuVMDriver");
    expect(call.args).toEqual({ Name: "win10", Confirm: false, ShutdownIfRunning: true });
    await app.jobProgress("Sync-GpuVMDriver", "Updating the GPU driver");
    await expect(row(page, "win10").locator(".home-attention-progress")).toHaveText("Actualizando el driver de la GPU");
    await expect(row(page, "win10").getByRole("button")).toBeDisabled();
    const reads = await app.count("ps:Get-GpuVMHome");
    await app.change((w) => { w.home.attention = w.home.attention.filter((a) => a.kind !== "driver"); });
    await app.finishJob("Sync-GpuVMDriver");
    await expect.poll(() => app.count("ps:Get-GpuVMHome")).toBeGreaterThan(reads);
    await expect(page.locator(".home-attention-row")).toHaveCount(3);
  });

  test("Pair connects the machine to pair its viewer", async ({ app, page }) => {
    await app.open({ jobs: "hold", world: world() });
    await row(page, "Emparejar").getByRole("button", { name: "Emparejar" }).click();
    const call = await app.sent("job:Connect-GpuVM");
    expect(call.args).toEqual({ Name: "win11-pruebas", Pair: true, Monitor: "primary" });
  });

  test("a notice without a command opens its machine, and the disk notice opens Machine disks", async ({ app, page }) => {
    await app.open({ world: world() });
    await row(page, "Guardar contraseña").getByRole("button", { name: "Guardar contraseña" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "win11-pruebas" })).toBeVisible();
    await side(page).getByRole("button", { name: "Inicio" }).click();
    await row(page, "Ver discos").getByRole("button", { name: "Ver discos" }).click();
    await expect(page.getByRole("tab", { name: "Discos de máquinas", selected: true })).toBeVisible();
  });
});

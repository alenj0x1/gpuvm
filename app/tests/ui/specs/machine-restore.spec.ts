import type { Page } from "@playwright/test";
import { test, expect, type GpuVM } from "../support/gpuvm";
import type { FakeConfig } from "../fake/backend";
import { defaultWorld } from "../fake/world";
import type { RestorePoint, RestorePointList } from "../../../src/types";

async function openMachine(app: GpuVM, page: Page, name: string, options: FakeConfig = {}) {
  await app.open(options);
  await page.locator("aside.side").getByRole("button", { name: new RegExp(`^${name}( |$)`) }).click();
  await expect(page.getByRole("heading", { level: 1, name })).toBeVisible();
}
const point = (id: string, label: string, createdAt: string, extra: Partial<RestorePoint> = {}): RestorePoint =>
  ({ id, label, createdAt, sizeGB: 2.5, missing: false, current: false, ...extra });
const POINTS: RestorePointList = {
  max: 10, changesGB: 0.8, restoredFrom: null,
  points: [point("rp-1", "Antes de Steam", "2026-12-01T15:00:00Z"), point("rp-2", "Recién instalada", "2026-12-05T15:00:00Z", { current: true, sizeGB: 1.2 })],
};
const withPoints = (list: RestorePointList = POINTS): FakeConfig["world"] => ({ restorePoints: { "win11-pruebas": list } });
const pointRow = (page: Page, label: string) => page.locator(".point-row").filter({ has: page.locator(".opt-title", { hasText: label }) });
const header = (page: Page) => page.locator(".opt-row").filter({ has: page.locator(".opt-title", { hasText: /^Puntos de restauración$/ }) });

test.describe("restore points", () => {
  test("the points show newest first with their size", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas", { world: withPoints() });
    await app.sent("ps:Get-GpuVMRestorePoint", { Name: "win11-pruebas" });
    await expect(page.locator(".point-row .opt-title")).toHaveText(["Recién instalada", "Antes de Steam"]);
    await expect(pointRow(page, "Antes de Steam")).toContainText("Ocupa 2,5 GB");
  });

  test("Crear punto sends the New-GpuVMRestorePoint job, shows its step and the new point after", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas", { world: withPoints(), jobs: "hold" });
    await header(page).getByRole("button", { name: "Crear punto" }).click();
    expect((await app.sent("job:New-GpuVMRestorePoint")).args).toEqual({ Name: "win11-pruebas", ShutdownIfRunning: true, Confirm: false });
    await app.jobProgress("New-GpuVMRestorePoint", "Saving the restore point");
    await expect(header(page).getByRole("button", { name: "Guardando el punto de restauración" })).toBeDisabled();
    await app.change((w) => { w.restorePoints["win11-pruebas"].points.push({ id: "rp-3", label: "Con juegos", createdAt: "2026-12-07T15:00:00Z", sizeGB: 0.1, missing: false, current: true }); });
    await app.finishJob("New-GpuVMRestorePoint");
    await expect(page.locator(".point-row .opt-title")).toHaveText(["Con juegos", "Recién instalada", "Antes de Steam"]);
    await expect(header(page).getByRole("button", { name: "Crear punto" })).toBeEnabled();
  });

  test("a running machine offers Apagar y crear punto", async ({ app, page }) => {
    await openMachine(app, page, "win10", { world: { restorePoints: { win10: POINTS } } });
    await header(page).getByRole("button", { name: "Apagar y crear punto" }).click();
    expect((await app.sent("job:New-GpuVMRestorePoint")).args).toEqual({ Name: "win10", ShutdownIfRunning: true, Confirm: false });
  });

  test("Volver saves how it is now by default and sends the Restore-GpuVMRestorePoint job", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas", { world: withPoints() });
    await pointRow(page, "Antes de Steam").getByRole("button", { name: "Volver" }).click();
    const dialog = page.getByRole("dialog", { name: "Volver a Antes de Steam" });
    await expect(dialog.getByRole("checkbox", { name: /^Guardar cómo está ahora/ })).toHaveAttribute("aria-checked", "true");
    await dialog.getByRole("button", { name: "Volver", exact: true }).click();
    await expect(dialog).toHaveCount(0);
    expect((await app.sent("job:Restore-GpuVMRestorePoint")).args).toEqual({ Name: "win11-pruebas", Id: "rp-1", SaveCurrent: true, ShutdownIfRunning: true, Confirm: false });
  });

  test("Volver without saving the present says so and sends SaveCurrent false", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas", { world: withPoints() });
    await pointRow(page, "Recién instalada").getByRole("button", { name: "Volver" }).click();
    const dialog = page.getByRole("dialog", { name: "Volver a Recién instalada" });
    await dialog.getByRole("checkbox", { name: /^Guardar cómo está ahora/ }).click();
    await expect(dialog.getByRole("checkbox", { name: /^Guardar cómo está ahora/ })).toHaveAttribute("aria-checked", "false");
    await dialog.getByRole("button", { name: "Volver y descartar lo de ahora" }).click();
    expect((await app.sent("job:Restore-GpuVMRestorePoint")).args).toEqual({ Name: "win11-pruebas", Id: "rp-2", SaveCurrent: false, ShutdownIfRunning: true, Confirm: false });
  });

  test("Cancelar and Escape go back to nothing", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas", { world: withPoints() });
    await pointRow(page, "Antes de Steam").getByRole("button", { name: "Volver" }).click();
    const dialog = page.getByRole("dialog", { name: "Volver a Antes de Steam" });
    await dialog.getByRole("button", { name: "Cancelar" }).click();
    await expect(dialog).toHaveCount(0);
    await pointRow(page, "Antes de Steam").getByRole("button", { name: "Volver" }).click();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    expect(await app.count("job:Restore-GpuVMRestorePoint")).toBe(0);
  });

  test("with the most points it can keep, it can't create another or save the present", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas", { world: withPoints({ ...POINTS, max: 2 }) });
    await expect(header(page).getByRole("button", { name: "Crear punto" })).toBeDisabled();
    await expect(header(page).getByRole("button", { name: "Crear punto" })).toHaveAttribute("title", "Borra uno para crear otro");
    await pointRow(page, "Antes de Steam").getByRole("button", { name: "Volver" }).click();
    const dialog = page.getByRole("dialog", { name: "Volver a Antes de Steam" });
    const save = dialog.getByRole("checkbox", { name: /^Guardar cómo está ahora/ });
    await expect(save).toBeDisabled();
    await expect(save).toHaveAttribute("aria-checked", "false");
    await expect(save).toContainText("Ya tiene el máximo de puntos; borra uno para guardarlo.");
    await dialog.getByRole("button", { name: "Volver y descartar lo de ahora" }).click();
    await app.sent("job:Restore-GpuVMRestorePoint", { Id: "rp-1", SaveCurrent: false });
  });

  test("a point whose disk is missing says so and can't be gone back to", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas", { world: withPoints({ ...POINTS, points: [point("rp-1", "Antes de Steam", "2026-12-01T15:00:00Z", { missing: true })] }) });
    await expect(pointRow(page, "Antes de Steam")).toContainText("Falta su disco");
    await expect(pointRow(page, "Antes de Steam").getByRole("button", { name: "Volver" })).toBeDisabled();
  });

  test("Borrar punto asks a second click, then sends the Remove-GpuVMRestorePoint job", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas", { world: withPoints() });
    const row = pointRow(page, "Antes de Steam");
    await row.getByRole("button", { name: "Borrar punto" }).click();
    await expect(row.locator(".btn.danger-fill")).toHaveText("Borrar punto");
    expect(await app.count("job:Remove-GpuVMRestorePoint")).toBe(0);
    await row.getByRole("button", { name: "Borrar punto" }).click();
    expect((await app.sent("job:Remove-GpuVMRestorePoint")).args).toEqual({ Name: "win11-pruebas", Id: "rp-1", ShutdownIfRunning: true, Confirm: false });
  });

  test("the second click of Borrar punto is forgotten after 4 s", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas", { world: withPoints() });
    const row = pointRow(page, "Antes de Steam");
    await row.getByRole("button", { name: "Borrar punto" }).click();
    await expect(row.locator(".btn.danger-fill")).toBeVisible();
    await app.tick(4_000);
    await expect(row.locator(".btn.danger-fill")).toHaveCount(0);
    await expect(row.locator(".icon-btn")).toHaveAccessibleName("Borrar punto");
    expect(await app.count("job:Remove-GpuVMRestorePoint")).toBe(0);
  });

  const failures: [string, string, (page: Page) => Promise<void>, string, string][] = [
    ["creating", "New-GpuVMRestorePoint", (page) => header(page).getByRole("button", { name: "Crear punto" }).click(),
      "Shut down the machine 'win11-pruebas' to create a restore point.", "Apaga la máquina 'win11-pruebas' para crear un punto de restauración."],
    ["going back", "Restore-GpuVMRestorePoint", async (page) => {
      await pointRow(page, "Antes de Steam").getByRole("button", { name: "Volver" }).click();
      await page.getByRole("dialog", { name: "Volver a Antes de Steam" }).getByRole("button", { name: "Volver", exact: true }).click();
    }, "Shut down the machine 'win11-pruebas' to go back to a restore point.", "Apaga la máquina 'win11-pruebas' para volver a un punto de restauración."],
    ["deleting", "Remove-GpuVMRestorePoint", async (page) => {
      await pointRow(page, "Antes de Steam").getByRole("button", { name: "Borrar punto" }).click();
      await pointRow(page, "Antes de Steam").getByRole("button", { name: "Borrar punto" }).click();
    }, "That restore point isn't valid: rp-1", "Punto de restauración no válido: rp-1"],
  ];
  for (const [what, cmd, act, error, shown] of failures) {
    test(`a failure while ${what} a point shows why and the points stay as they were`, async ({ app, page }) => {
      app.allowError(new RegExp(error.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
      await openMachine(app, page, "win11-pruebas", { world: withPoints(), jobs: "hold" });
      await act(page);
      await app.sent(`job:${cmd}`, { Name: "win11-pruebas" });
      await app.finishJob(cmd, { ok: false, error });
      await expect(page.locator(".toast.error")).toHaveText(shown);
      await expect(page.locator(".point-row .opt-title")).toHaveText(["Recién instalada", "Antes de Steam"]);
      await expect(header(page).getByRole("button", { name: "Crear punto" })).toBeEnabled();
    });
  }

  test("a machine GpuVM doesn't manage has no restore points", async ({ app, page }) => {
    const vms = defaultWorld().vms;
    vms[1].managed = false;
    await openMachine(app, page, "win11-pruebas", { world: { vms, ...withPoints() } });
    await expect(page.getByText("Tiempo encendida")).toBeVisible();
    await expect(page.getByText("Puntos de restauración")).toHaveCount(0);
    await expect(page.getByRole("tab")).toHaveCount(0);
    expect(await app.count("ps:Get-GpuVMRestorePoint")).toBe(0);
  });
});

test.describe("disposable machines", () => {
  const disposable = () => { const vms = defaultWorld().vms; vms[1].disposable = true; return vms; };

  test("a disposable machine has no restore points; Conservar makes it a regular machine with them", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas", { world: { vms: disposable(), ...withPoints() } });
    const row = page.locator(".opt-row").filter({ has: page.locator(".opt-title", { hasText: /^Máquina desechable$/ }) });
    await expect(row).toBeVisible();
    await expect(header(page)).toHaveCount(0);
    expect(await app.count("ps:Get-GpuVMRestorePoint")).toBe(0);
    await row.getByRole("button", { name: "Conservar" }).click();
    expect((await app.sent("ps:Set-GpuVMDisposable")).args).toEqual({ Name: "win11-pruebas", Keep: true });
    await expect(header(page).getByRole("button", { name: "Crear punto" })).toBeVisible();
    await expect(row).toHaveCount(0);
    await expect(page.locator(".point-row .opt-title")).toHaveText(["Recién instalada", "Antes de Steam"]);
  });

  test("a Conservar the service refuses shows why and the machine stays disposable", async ({ app, page }) => {
    app.allowError(/disposable machine/);
    await openMachine(app, page, "win11-pruebas", { world: { vms: disposable() } });
    await app.fail("ps:Set-GpuVMDisposable", "Couldn't delete the disposable machine 'win11-pruebas': in use");
    await page.getByRole("button", { name: "Conservar" }).click();
    await expect(page.locator(".toast.error")).toHaveText("No se pudo borrar la máquina desechable 'win11-pruebas': in use");
    await expect(page.getByRole("button", { name: "Conservar" })).toBeEnabled();
    await expect(header(page)).toHaveCount(0);
  });

  test("a disposable machine can't become a template or be exported", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas", { world: { vms: disposable() } });
    await page.getByRole("button", { name: "Más opciones" }).click();
    await expect(page.getByRole("menuitem", { name: "Crear plantilla" })).toHaveCount(0);
    await expect(page.getByRole("menuitem", { name: /^Exportar/ })).toHaveCount(0);
    await expect(page.getByRole("menuitem", { name: "Eliminar máquina" })).toBeVisible();
  });
});

test.describe("opening a disposable from a template", () => {
  const openDisposable = async (app: GpuVM, page: Page, options: FakeConfig = {}) => {
    await app.open({ jobs: "hold", ...options });
    await page.locator("aside.side").getByRole("button", { name: "Biblioteca" }).click();
    await page.getByRole("tab", { name: "Plantillas" }).click();
    await page.locator(".profile-card").filter({ hasText: "juegos-base" }).getByRole("button", { name: "Abrir desechable" }).click();
  };
  const disposableRow = (page: Page) => page.locator("aside.side").getByRole("button", { name: /^juegos-base-desechable( |$)/ });

  test("Abrir desechable creates it with New-GpuVM, then opens its picture", async ({ app, page }) => {
    await openDisposable(app, page);
    expect((await app.sent("job:New-GpuVM")).args).toEqual({ Name: "juegos-base-desechable", Template: "juegos-base", Disposable: true, Confirm: false });
    expect(await app.count("job:Connect-GpuVM")).toBe(0);
    await app.finishJob("New-GpuVM");
    await app.sent("job:Connect-GpuVM", { Name: "juegos-base-desechable" });
    await expect(page.getByRole("main")).toContainText("Preparando");
    expect(await app.count("viewer_reveal")).toBe(0);
    await app.finishJob("Connect-GpuVM");
    await app.sent("viewer_reveal", { vm: "juegos-base-desechable" });
  });

  test("while it is made, its row and its page show the job's steps", async ({ app, page }) => {
    await openDisposable(app, page);
    await app.sent("job:New-GpuVM", { Name: "juegos-base-desechable" });
    // The service lists the new machine while its job still runs.
    await app.change((w) => { w.vms.push({ ...w.vms[1], id: "id-juegos-base-desechable", name: "juegos-base-desechable", disposable: true }); });
    await app.tick(2_000);
    await app.jobProgress("New-GpuVM", "Creating the disk on top of the template 'juegos-base'");
    await expect(disposableRow(page)).toHaveAttribute("title", "juegos-base-desechable, Creando el disco sobre la plantilla 'juegos-base'");
    await disposableRow(page).click();
    await expect(page.getByRole("heading", { level: 1, name: "juegos-base-desechable" })).toBeVisible();
    await expect(page.getByRole("status")).toHaveText("Creando el disco sobre la plantilla 'juegos-base'");
  });

  test("when that name is taken, the new disposable gets the next free one", async ({ app, page }) => {
    const vms = defaultWorld().vms;
    vms.push({ ...vms[1], id: "id-juegos-base-desechable", name: "juegos-base-desechable", disposable: true });
    await openDisposable(app, page, { world: { vms } });
    await app.sent("job:New-GpuVM", { Name: "juegos-base-desechable-2", Template: "juegos-base", Disposable: true });
  });
});

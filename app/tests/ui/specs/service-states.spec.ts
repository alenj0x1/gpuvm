import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";
import { defaultWorld } from "../fake/world";

const screen = (page: Page) => page.locator(".app.single .empty");
const homeShown = (page: Page) => expect(page.locator(".home-panel").getByRole("heading", { level: 1, name: "win10" })).toBeVisible();

test.describe("the service is not running", () => {
  test("stopped: the app says so and Start service starts it and opens Home", async ({ app, page }) => {
    app.allowError(/GpuVM service is stopped/);
    await app.open({ world: { psError: "The GpuVM service is stopped." } });
    await expect(screen(page).getByRole("heading", { name: "El servicio de GpuVM está detenido" })).toBeVisible();
    await expect(screen(page)).toContainText("Es la parte de GpuVM que maneja las máquinas. En Ajustes está en modo manual.");
    await expect(page.locator("aside")).toHaveCount(0);
    await app.set({ psError: null });
    await screen(page).getByRole("button", { name: "Iniciar servicio" }).click();
    await app.sent("start_service");
    await homeShown(page);
  });

  test("stopped: a start that fails says why and stays", async ({ app, page }) => {
    app.allowError(/GpuVM service is stopped|Access is denied/);
    await app.open({ world: { psError: "The GpuVM service is stopped." } });
    await app.fail("start_service", "Access is denied.");
    await screen(page).getByRole("button", { name: "Iniciar servicio" }).click();
    await expect(screen(page).locator(".error-text")).toHaveText("Access is denied.");
    await expect(screen(page).getByRole("button", { name: "Iniciar servicio" })).toBeEnabled();
    await expect(screen(page).getByRole("heading", { name: "El servicio de GpuVM está detenido" })).toBeVisible();
  });

  test("stopping: it names what it waits for and opens Home once the service is back", async ({ app, page }) => {
    app.allowError(/GpuVM service is stopping/);
    await app.open({ world: { psError: "The GpuVM service is stopping.", service: { state: "stopping", withWindows: false, waiting: ["Update-GpuVMTemplate"] } } });
    await expect(screen(page).getByRole("heading", { name: "El servicio de GpuVM se está deteniendo" })).toBeVisible();
    await expect(screen(page)).toContainText("Esperando a que termine la actualización de la plantilla.");
    await expect(screen(page).getByRole("button", { name: "Iniciar servicio" })).toBeDisabled();
    await app.set({ psError: null, service: { state: "running", withWindows: false } });
    await app.tick(2000);
    await homeShown(page);
  });

  test("stopping with nothing to wait for says it stops when it finishes", async ({ app, page }) => {
    app.allowError(/GpuVM service is stopping/);
    await app.open({ world: { psError: "The GpuVM service is stopping.", service: { state: "stopping", withWindows: false, waiting: [] } } });
    await expect(screen(page)).toContainText("Se detiene cuando termine lo que estaba haciendo.");
  });

  test("missing: Repair asks the app to reinstall it and opens Home", async ({ app, page }) => {
    app.allowError(/GpuVM service isn't installed/);
    await app.open({ world: { psError: "The GpuVM service isn't installed." } });
    await expect(screen(page).getByRole("heading", { name: "Falta el servicio de GpuVM" })).toBeVisible();
    await expect(screen(page)).toContainText("Repararlo pide permiso de administrador una vez.");
    await app.set({ psError: null });
    await screen(page).getByRole("button", { name: "Reparar" }).click();
    await app.sent("repair_service");
    await homeShown(page);
  });

  test("missing: a repair that is refused says why", async ({ app, page }) => {
    app.allowError(/GpuVM service isn't installed|canceled the administrator permission/);
    await app.open({ world: { psError: "The GpuVM service isn't installed." } });
    await app.fail("repair_service", "You canceled the administrator permission.");
    await screen(page).getByRole("button", { name: "Reparar" }).click();
    await expect(screen(page).locator(".error-text")).toContainText("administrador");
    await expect(screen(page).getByRole("button", { name: "Reparar" })).toBeEnabled();
  });

  test("no administrator: Open as administrator relaunches the app", async ({ app, page }) => {
    app.allowError(/administrator/);
    await app.open({ world: { psError: "GpuVM needs an administrator account on this PC." } });
    await expect(screen(page).getByRole("heading", { name: "GpuVM necesita permisos de administrador" })).toBeVisible();
    await expect(screen(page)).toContainText("Windows solo deja crear y controlar máquinas virtuales a un administrador.");
    await screen(page).getByRole("button", { name: "Abrir como administrador" }).click();
    await app.sent("relaunch_as_admin");
  });

  test("any other read error shows on the page with Retry, which reads again", async ({ app, page }) => {
    app.allowError(/pipe is broken/);
    await app.open({ world: { psError: "The pipe is broken." } });
    const notice = page.locator(".error-notice");
    await expect(notice).toContainText("No se pudieron leer las máquinas: The pipe is broken.");
    await expect(page.locator("aside").getByRole("button", { name: "Ajustes" })).toBeVisible();
    const reads = await app.count("ps:Get-GpuVMOverview");
    await app.set({ psError: null });
    await notice.getByRole("button", { name: "Reintentar" }).click();
    await expect.poll(() => app.count("ps:Get-GpuVMOverview")).toBeGreaterThan(reads);
    await expect(notice).toHaveCount(0);
    await homeShown(page);
  });
});

test.describe("Virtual Machine Platform", () => {
  const platform = (p: Partial<ReturnType<typeof defaultWorld>["platform"]>) => ({ ...defaultWorld().platform, ready: false, platform: "Disabled" as const, ...p });

  test("off: Turn on enables it and then asks for a restart, which waits a moment before it can be clicked", async ({ app, page }) => {
    await app.open({ world: { platform: platform({ canEnable: true }) } });
    await expect(screen(page).getByRole("heading", { name: "Activa la Plataforma de máquina virtual" })).toBeVisible();
    await expect(screen(page)).toContainText("termina de activarse al reiniciar el equipo");
    await screen(page).getByRole("button", { name: "Activar" }).click();
    const call = await app.sent("ps:Enable-GpuVMPlatform");
    expect(call.args).toEqual({ Confirm: false });
    await expect(screen(page).getByRole("heading", { name: "Reinicia para terminar" })).toBeVisible();
    const restart = screen(page).getByRole("button", { name: "Reiniciar ahora" });
    await expect(restart).toBeDisabled();
    await app.tick(2000);
    await expect(restart).toBeEnabled();
    await restart.click();
    const reboot = await app.sent("ps:Restart-GpuVMHost");
    expect(reboot.args).toEqual({ Confirm: false });
    await expect(screen(page).getByRole("button", { name: "Reiniciando…" })).toBeDisabled();
  });

  test("restart pending: the restart button comes back if Windows didn't restart", async ({ app, page }) => {
    await app.open({ world: { platform: platform({ restartPending: true }) } });
    await expect(screen(page)).toContainText("Windows activa la Plataforma de máquina virtual cuando el equipo vuelve a iniciar. Guarda tu trabajo antes.");
    await app.tick(2000);
    await screen(page).getByRole("button", { name: "Reiniciar ahora" }).click();
    await app.sent("ps:Restart-GpuVMHost");
    await app.tick(20_000);
    await expect(screen(page).getByRole("button", { name: "Reiniciar ahora" })).toBeEnabled();
  });

  test("a failed enable says why", async ({ app, page }) => {
    app.allowError(/DISM failed/);
    await app.open({ world: { platform: platform({ canEnable: true }) } });
    await app.fail("ps:Enable-GpuVMPlatform", "DISM failed with code 87.");
    await screen(page).getByRole("button", { name: "Activar" }).click();
    await expect(screen(page).locator(".error-text")).toHaveText("DISM failed with code 87.");
    await expect(screen(page).getByRole("button", { name: "Activar" })).toBeEnabled();
  });

  test("not available: it says what Windows needs and offers no button", async ({ app, page }) => {
    await app.open({ world: { platform: platform({ canEnable: false }) } });
    await expect(screen(page).getByRole("heading", { name: "La Plataforma de máquina virtual no está disponible" })).toBeVisible();
    await expect(screen(page)).toContainText("GpuVM necesita Windows 10 u 11 con la virtualización activada en la BIOS.");
    await expect(screen(page).getByRole("button")).toHaveCount(0);
  });

  test("ready: machines made with Hyper-V are moved once", async ({ app }) => {
    await app.open();
    const call = await app.sent("ps:Move-GpuVMHyperVMachine");
    expect(call.args).toEqual({ Confirm: false });
    await app.tick(6000);
    await expect.poll(() => app.count("ps:Get-GpuVMOverview")).toBeGreaterThan(1);
    expect(await app.count("ps:Move-GpuVMHyperVMachine")).toBe(1);
  });
});

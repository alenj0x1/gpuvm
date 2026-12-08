import type { Page } from "@playwright/test";
import { test, expect } from "../support/gpuvm";

// Settings › Window and › Service decide whether GpuVM stays in the tray, leaves its machines on and keeps showing
// administrator prompts after quitting, and how its service starts (95-tray-notices).
async function openSection(page: Page, tab: string) {
  await page.getByRole("button", { name: "Ajustes" }).click();
  await page.getByRole("tab", { name: tab }).click();
  await expect(page.getByRole("tab", { name: tab, selected: true })).toBeVisible();
}
const radio = (page: Page, name: string) => page.getByRole("radio", { name, exact: true });
const saved = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem("gpuvm.prefs") ?? "{}"));

test.describe("Settings › Window", () => {
  test("the close setting is readable, and Stay in the tray is chosen, kept and told to the app", async ({ app, page }) => {
    await app.open();
    await openSection(page, "Ventana");
    await expect(radio(page, "Salir por completo")).toHaveAttribute("aria-checked", "true");
    await radio(page, "Quedarse en la bandeja").click();
    await app.sent("set_close_to_tray", { enabled: true });
    await expect(radio(page, "Quedarse en la bandeja")).toHaveAttribute("aria-checked", "true");
    expect((await saved(page)).close).toBe("tray");
    await radio(page, "Salir por completo").click();
    await expect.poll(async () => (await app.calls("set_close_to_tray")).map((c) => c.args.enabled)).toEqual([false, true, false]);
  });

  test("a saved Stay in the tray is told to the app as it starts and shown selected", async ({ app, page }) => {
    await app.open({ prefs: { close: "tray", vmsOnQuit: "keep", noticesAfterQuit: false } });
    await app.sent("set_close_to_tray", { enabled: true });
    await app.sent("set_stop_vms_on_quit", { enabled: false });
    await app.sent("set_notices_after_quit", { enabled: false });
    await openSection(page, "Ventana");
    await expect(radio(page, "Quedarse en la bandeja")).toHaveAttribute("aria-checked", "true");
    await expect(radio(page, "Dejarlas encendidas")).toHaveAttribute("aria-checked", "true");
    await expect(radio(page, "No mostrarlos")).toHaveAttribute("aria-checked", "true");
  });

  test("Leave them on reveals the administrator prompts setting, which can be turned off", async ({ app, page }) => {
    await app.open();
    await openSection(page, "Ventana");
    await expect(radio(page, "Apagarlas")).toHaveAttribute("aria-checked", "true");
    await expect(page.getByText("Avisos de administrador después de salir")).toHaveCount(0);
    await radio(page, "Dejarlas encendidas").click();
    await app.sent("set_stop_vms_on_quit", { enabled: false });
    await expect(page.getByText("Avisos de administrador después de salir")).toBeVisible();
    await expect(radio(page, "Mostrarlos")).toHaveAttribute("aria-checked", "true");
    await radio(page, "No mostrarlos").click();
    await app.sent("set_notices_after_quit", { enabled: false });
    expect(await saved(page)).toMatchObject({ vmsOnQuit: "keep", noticesAfterQuit: false });
    await radio(page, "Mostrarlos").click();
    await expect.poll(async () => (await app.calls("set_notices_after_quit")).map((c) => c.args.enabled)).toEqual([true, false, true]);
  });
});

test.describe("Settings › Service", () => {
  test("the service mode is readable from the service: with Windows when it starts with Windows", async ({ app, page }) => {
    await app.open({ world: { service: { state: "running", withWindows: true } } });
    await openSection(page, "Servicio");
    await expect(radio(page, "Con Windows")).toHaveAttribute("aria-checked", "true");
    await expect(page.locator(".pref-state")).toHaveText("En marcha");
    await expect(page.getByRole("button", { name: "Detener" })).toHaveCount(0);
  });

  test("leaving With Windows asks the service not to start with Windows any more", async ({ app, page }) => {
    await app.open({ world: { service: { state: "running", withWindows: true } } });
    await openSection(page, "Servicio");
    await expect(radio(page, "Con Windows")).toHaveAttribute("aria-checked", "true");
    await radio(page, "Con GpuVM").click();
    await app.sent("set_service_startup", { withWindows: false });
    await app.sent("set_service_mode", { mode: "app" });
  });

  test("Manual shows Stop; Stop stops the service and GpuVM shows it stopped; Start brings it back", async ({ app, page }) => {
    app.allowError(/GpuVM service is stopped/);
    await app.open();
    await openSection(page, "Servicio");
    await expect(radio(page, "Con GpuVM")).toHaveAttribute("aria-checked", "true");
    await radio(page, "Manual").click();
    await app.sent("set_service_mode", { mode: "manual" });
    await expect(page.getByText("Solo se enciende y se apaga desde aquí.")).toBeVisible();
    await app.change((w) => { w.service = { state: "stopped", withWindows: false }; w.psError = "The GpuVM service is stopped."; });
    await page.getByRole("button", { name: "Detener" }).click();
    await app.sent("stop_service");
    await expect(page.getByRole("heading", { name: "El servicio de GpuVM está detenido" }).or(page.locator(".pref-state", { hasText: "Detenido" }))).toBeVisible();
    // Paused, so the app's own poll can't see the service back before Start is clicked.
    await page.clock.pauseAt(new Date(Date.now() + 60_000));
    await app.tick(5_000);
    await expect(page.getByRole("heading", { name: "El servicio de GpuVM está detenido" })).toBeVisible();
    await app.change((w) => { w.service = { state: "running", withWindows: false }; w.psError = null; });
    await page.getByRole("button", { name: "Iniciar servicio" }).click();
    await app.sent("start_service");
    await expect(page.getByRole("heading", { name: "El servicio de GpuVM está detenido" })).toHaveCount(0);
    await openSection(page, "Servicio");
    await expect(page.locator(".pref-state")).toHaveText("En marcha");
    await expect(radio(page, "Manual")).toHaveAttribute("aria-checked", "true");
  });
});

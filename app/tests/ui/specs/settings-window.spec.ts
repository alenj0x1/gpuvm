import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";

const saved = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem("gpuvm.prefs") ?? "{}"));
const row = (page: Page, title: string) => page.locator(".pref-row").filter({ has: page.locator(".pref-text strong", { hasText: title }) });

async function openWindow(page: Page) {
  await page.locator("aside").getByRole("button", { name: "Ajustes" }).click();
  await page.getByRole("tab", { name: "Ventana" }).click();
  await expect(page.getByRole("tab", { name: "Ventana", selected: true })).toBeVisible();
}

test.describe("Settings › Window", () => {
  test("the app is told the saved close choice when it opens", async ({ app }) => {
    await app.open({ prefs: { close: "tray", vmsOnQuit: "keep", noticesAfterQuit: false } });
    await app.sent("set_close_to_tray", { enabled: true });
    await app.sent("set_stop_vms_on_quit", { enabled: false });
    await app.sent("set_notices_after_quit", { enabled: false });
  });

  test("the close choice is readable and Stay in the tray tells the app", async ({ app, page }) => {
    await app.open();
    await openWindow(page);
    const close = row(page, "Al cerrar la ventana");
    await expect(close.getByRole("radio", { checked: true })).toHaveText("Salir por completo");
    await close.getByRole("radio", { name: "Quedarse en la bandeja" }).click();
    await app.sent("set_close_to_tray", { enabled: true });
    await expect(close.getByRole("radio", { checked: true })).toHaveText("Quedarse en la bandeja");
    expect((await saved(page)).close).toBe("tray");
    await close.getByRole("radio", { name: "Salir por completo" }).click();
    await expect.poll(async () => (await app.calls("set_close_to_tray")).filter((c) => c.args.enabled === false).length).toBe(2);
  });

  test("a saved tray choice is the one selected", async ({ app, page }) => {
    await app.open({ prefs: { close: "tray" } });
    await openWindow(page);
    await expect(row(page, "Al cerrar la ventana").getByRole("radio", { checked: true })).toHaveText("Quedarse en la bandeja");
  });

  test("leaving the machines on when quitting offers the administrator prompts after quitting", async ({ app, page }) => {
    await app.open();
    await openWindow(page);
    const quit = row(page, "Al salir de GpuVM");
    await expect(quit.getByRole("radio", { checked: true })).toHaveText("Apagarlas");
    await expect(row(page, "Avisos de administrador después de salir")).toHaveCount(0);
    await quit.getByRole("radio", { name: "Dejarlas encendidas" }).click();
    await app.sent("set_stop_vms_on_quit", { enabled: false });
    const notices = row(page, "Avisos de administrador después de salir");
    await expect(notices.getByRole("radio", { checked: true })).toHaveText("Mostrarlos");
    await notices.getByRole("radio", { name: "No mostrarlos" }).click();
    await app.sent("set_notices_after_quit", { enabled: false });
    expect(await saved(page)).toMatchObject({ vmsOnQuit: "keep", noticesAfterQuit: false });
    await quit.getByRole("radio", { name: "Apagarlas" }).click();
    await expect(notices).toHaveCount(0);
    await expect.poll(async () => (await app.calls("set_stop_vms_on_quit")).filter((c) => c.args.enabled === true).length).toBe(2);
  });

  test("going back to Home keeps the machine connected by default", async ({ app, page }) => {
    await app.open();
    await openWindow(page);
    await expect(row(page, "Al volver a Inicio desde una máquina").getByRole("radio", { checked: true })).toHaveText("Mantenerla conectada");
    await app.emit("viewer-home", { vm: "win10" });
    const call = await app.sent("viewer_home");
    expect(call.args).toEqual({ vm: "win10", keep: true });
  });

  test("Disconnect it is kept and the viewer's Home then disconnects the machine", async ({ app, page }) => {
    await app.open();
    await openWindow(page);
    const home = row(page, "Al volver a Inicio desde una máquina");
    await home.getByRole("radio", { name: "Desconectarla" }).click();
    await expect(home.getByRole("radio", { checked: true })).toHaveText("Desconectarla");
    expect((await saved(page)).viewerHome).toBe("disconnect");
    await app.emit("viewer-home", { vm: "win10" });
    const call = await app.sent("viewer_home");
    expect(call.args).toEqual({ vm: "win10", keep: false });
    await expect(page.getByRole("heading", { level: 1, name: "win10" })).toBeVisible();
  });
});

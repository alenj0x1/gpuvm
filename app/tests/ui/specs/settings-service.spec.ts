import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";

const saved = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem("gpuvm.prefs") ?? "{}"));
const row = (page: Page, title: string) => page.locator(".pref-row").filter({ has: page.locator(".pref-text strong", { hasText: title }) });

async function openService(page: Page) {
  await page.locator("aside").getByRole("button", { name: "Ajustes" }).click();
  await page.getByRole("tab", { name: "Servicio" }).click();
  await expect(page.getByRole("tab", { name: "Servicio", selected: true })).toBeVisible();
}

test.describe("Settings › Service", () => {
  test("shows the service running and starting with GpuVM", async ({ app, page }) => {
    await app.open();
    await openService(page);
    await expect(row(page, "Estado").locator(".pref-state")).toHaveText("En marcha");
    await expect(row(page, "Estado")).toContainText("El servicio maneja las máquinas de GpuVM.");
    const mode = row(page, "Servicio de GpuVM");
    await expect(mode.getByRole("radio", { checked: true })).toHaveText("Con GpuVM");
    await expect(mode).toContainText("Se enciende al abrir GpuVM y se apaga al salir");
    await expect(row(page, "Estado").getByRole("button")).toHaveCount(0);
    await expect(page.locator(".pref-section .error-text")).toHaveCount(0);
  });

  test("With Windows sets the service to start with Windows, then saves the mode", async ({ app, page }) => {
    await app.open();
    await openService(page);
    const mode = row(page, "Servicio de GpuVM");
    await mode.getByRole("radio", { name: "Con Windows" }).click();
    const startup = await app.sent("set_service_startup");
    expect(startup.args).toEqual({ withWindows: true });
    await app.sent("set_service_mode", { mode: "windows" });
    await expect(mode.getByRole("radio", { checked: true })).toHaveText("Con Windows");
    await expect(mode).toContainText("Se enciende con Windows y queda listo antes de abrir GpuVM.");
    expect((await saved(page)).service).toBe("windows");
    await mode.getByRole("radio", { name: "Con GpuVM" }).click();
    await app.sent("set_service_startup", { withWindows: false });
    await app.sent("set_service_mode", { mode: "app" });
  });

  test("a startup change Windows refuses shows why and keeps the mode", async ({ app, page }) => {
    app.allowError(/canceled the administrator permission/);
    await app.open();
    await openService(page);
    await app.fail("set_service_startup", "You canceled the administrator permission.");
    const mode = row(page, "Servicio de GpuVM");
    await mode.getByRole("radio", { name: "Con Windows" }).click();
    await expect(row(page, "Estado").locator(".error-text")).toContainText("administrador");
    await expect(mode.getByRole("radio", { checked: true })).toHaveText("Con GpuVM");
    expect((await app.calls("set_service_mode")).filter((c) => c.args.mode === "windows")).toEqual([]);
  });

  test("a service set to start with Windows outside the app shows With Windows", async ({ app, page }) => {
    await app.open({ world: { service: { state: "running", withWindows: true } } });
    await openService(page);
    await expect(row(page, "Servicio de GpuVM").getByRole("radio", { checked: true })).toHaveText("Con Windows");
    await app.sent("set_service_mode", { mode: "windows" });
    expect(await app.count("set_service_startup")).toBe(0);
  });

  test("Manual offers Stop and Start", async ({ app, page }) => {
    await app.open();
    await openService(page);
    await row(page, "Servicio de GpuVM").getByRole("radio", { name: "Manual" }).click();
    await app.sent("set_service_mode", { mode: "manual" });
    expect(await app.count("set_service_startup")).toBe(0);
    await expect(row(page, "Servicio de GpuVM")).toContainText("Solo se enciende y se apaga desde aquí.");
    const state = row(page, "Estado");
    await app.change((w) => { w.service.state = "stopped"; });
    await state.getByRole("button", { name: "Detener" }).click();
    await app.sent("stop_service");
    await expect(state.locator(".pref-state")).toHaveText("Detenido");
    await app.change((w) => { w.service.state = "running"; });
    await state.getByRole("button", { name: "Iniciar" }).click();
    await app.sent("start_service");
    await expect(state.locator(".pref-state")).toHaveText("En marcha");
    await expect(state.getByRole("button", { name: "Detener" })).toBeEnabled();
  });

  test("while the service stops it names what it waits for and Start waits", async ({ app, page }) => {
    await app.open({ prefs: { service: "manual" }, world: { service: { state: "stopping", withWindows: false, waiting: ["Update-GpuVMTemplate"] } } });
    await openService(page);
    const state = row(page, "Estado");
    await expect(state.locator(".pref-state")).toHaveText("Deteniéndose…");
    await expect(state).toContainText("Esperando a que termine la actualización de la plantilla.");
    await expect(state.getByRole("button", { name: "Iniciar" })).toBeDisabled();
    await app.change((w) => { w.service = { state: "stopped", withWindows: false }; });
    await app.tick(2000);
    await expect(state.locator(".pref-state")).toHaveText("Detenido");
    await expect(state.getByRole("button", { name: "Iniciar" })).toBeEnabled();
  });

  test("a missing service shows Not installed", async ({ app, page }) => {
    await app.open();
    await app.answer("service_status", { state: "missing", withWindows: false }, false);
    await openService(page);
    await expect(row(page, "Estado").locator(".pref-state")).toHaveText("No instalado");
  });

  test("a Stop that fails shows why", async ({ app, page }) => {
    app.allowError(/Access is denied/);
    await app.open({ prefs: { service: "manual" } });
    await openService(page);
    await app.fail("stop_service", "Access is denied.");
    await row(page, "Estado").getByRole("button", { name: "Detener" }).click();
    await expect(row(page, "Estado").locator(".error-text")).toHaveText("Access is denied.");
  });

  test("Save report saves the diagnostics and says where", async ({ app, page }) => {
    await app.open({ answers: { save_diagnostics: "C:\\Users\\you\\Downloads\\GpuVM-report-x.txt" } });
    await openService(page);
    const report = row(page, "Informe de diagnóstico");
    await expect(report).toContainText("Los registros de la app y del servicio en un archivo de texto");
    await report.getByRole("button", { name: "Guardar informe" }).click();
    await app.sent("save_diagnostics");
    await expect(report).toContainText("Guardado en Descargas: GpuVM-report-x.txt");
  });

  test("a report that can't be saved says why", async ({ app, page }) => {
    app.allowError(/Downloads is full/);
    await app.open();
    await openService(page);
    await app.fail("save_diagnostics", "Downloads is full.");
    const report = row(page, "Informe de diagnóstico");
    await report.getByRole("button", { name: "Guardar informe" }).click();
    await expect(report.locator(".error-text")).toHaveText("Downloads is full.");
    await expect(report.getByRole("button", { name: "Guardar informe" })).toBeEnabled();
  });
});

import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";
import { defaultWorld } from "../fake/world";

const saved = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem("gpuvm.prefs") ?? "{}"));
const row = (page: Page, title: string) => page.locator(".pref-row").filter({ has: page.locator(".pref-text strong", { hasText: title }) });

async function openSection(page: Page, tab: string) {
  await page.locator("aside").getByRole("button", { name: "Ajustes" }).click();
  await page.getByRole("tab", { name: tab }).click();
  await expect(page.getByRole("tab", { name: tab, selected: true })).toBeVisible();
}

test.describe("Settings › Machines", () => {
  test("the monitor machines open on is kept and used to turn a machine on", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await openSection(page, "Máquinas");
    const monitor = row(page, "Abrir las máquinas en").getByRole("button", { name: "Monitor" });
    await expect(monitor).toContainText("Principal");
    await expect(monitor).toContainText("El de Windows, ahora KG241Y");
    await monitor.click();
    await expect(page.getByRole("listbox", { name: "Monitor" }).getByRole("option")).toHaveCount(3);
    await page.getByRole("listbox", { name: "Monitor" }).getByRole("option", { name: /^QMS20/ }).click();
    await expect(monitor).toContainText("QMS20");
    expect((await saved(page)).monitor).toBe("mon-a");
    await page.locator("aside").getByRole("button", { name: "Inicio" }).click();
    await page.locator(".home-machine").filter({ hasText: "win11-pruebas" }).getByRole("button", { name: "Encender" }).click();
    await app.sent("job:Connect-GpuVM", { Name: "win11-pruebas", Monitor: "mon-a" });
  });

  test("with one monitor there is nothing to choose", async ({ app, page }) => {
    await app.open();
    await app.answer("ps:Get-GpuVMMonitor", [{ id: "mon-b", name: "KG241Y", primary: true, x: 0, y: 0, width: 1920, height: 1080, hz: 144 }], false);
    await openSection(page, "Máquinas");
    await expect(row(page, "Bloquear tras inactividad")).toBeVisible();
    await expect(row(page, "Abrir las máquinas en")).toHaveCount(0);
  });

  test("the lock after inactivity shows the saved time and saves a new one", async ({ app, page }) => {
    await app.open();
    await openSection(page, "Máquinas");
    const lock = row(page, "Bloquear tras inactividad");
    const slider = lock.getByRole("slider", { name: "Bloquear tras inactividad" });
    await expect(slider).toHaveAttribute("aria-valuenow", "3");
    await expect(lock).toContainText("Una máquina con bloqueo que nadie usa durante este tiempo se apaga y se bloquea.");
    await slider.focus();
    await page.keyboard.press("Home");
    await expect(lock).toContainText("no se bloquean por inactividad");
    await app.tick(400);
    const call = await app.sent("lock_ps:Set-GpuVMLockSettings");
    expect(call.args).toEqual({ IdleMinutes: 0 });
    expect(await app.world((w) => w.lock.idleMinutes)).toBe(0);
  });

  test("without BitLocker the lock row says why and changes nothing", async ({ app, page }) => {
    await app.open({ world: { lock: { ...defaultWorld().lock, supported: false } } });
    await openSection(page, "Máquinas");
    const lock = row(page, "Bloquear tras inactividad");
    await expect(lock).toHaveClass(/pref-disabled/);
    await expect(lock).toContainText("Esta edición de Windows no tiene BitLocker");
    await lock.getByRole("slider").focus();
    await page.keyboard.press("Home");
    await app.tick(400);
    expect(await app.count("lock_ps:Set-GpuVMLockSettings")).toBe(0);
  });
});

test.describe("Settings › Agents", () => {
  const world = () => ({ agents: { ...defaultWorld().agents } });

  test("Take control sends the choice to the app", async ({ app, page }) => {
    await app.open({ world: world() });
    await app.sent("set_agent_prefs", { takeControl: "input" });
    await openSection(page, "Agentes");
    const take = row(page, "Tomar el control");
    await expect(take.getByRole("radio", { checked: true })).toHaveText("Clic o tecla");
    await take.getByRole("radio", { name: "Solo con el botón" }).click();
    await app.sent("set_agent_prefs", { takeControl: "button" });
    await expect(take).toContainText("Solo se pausa con Tomar el control.");
    expect((await saved(page)).takeControl).toBe("button");
  });

  test("the time to answer shows the saved time and goes to its minimum", async ({ app, page }) => {
    await app.open({ world: world() });
    await openSection(page, "Agentes");
    const slider = page.getByRole("slider", { name: "Tiempo para responder" });
    await expect(slider).toHaveAttribute("aria-valuenow", "3");
    await slider.focus();
    await page.keyboard.press("Home");
    await expect(slider).toHaveAttribute("aria-valuenow", "0");
    expect(await app.count("ps:Set-GpuVMAgentSettings")).toBe(0);
    await app.tick(400);
    const call = await app.sent("ps:Set-GpuVMAgentSettings");
    expect(call.args).toEqual({ ApprovalTimeoutSec: 60 });
    await app.sent("agent_settings_changed");
    expect(await app.world((w) => w.agents.settings.approvalTimeoutSec)).toBe(60);
    await expect(slider).toHaveAttribute("aria-valuenow", "0");
  });

  test("a time to answer over 10 minutes says copies wait 10 minutes at most", async ({ app, page }) => {
    await app.open({ world: world() });
    await openSection(page, "Agentes");
    const time = row(page, "Tiempo para responder");
    await expect(time).toContainText("Una solicitud de un agente sin respuesta se rechaza sola pasado este tiempo.");
    await expect(time).not.toContainText("10 min como máximo");
    await time.getByRole("slider").focus();
    await page.keyboard.press("End");
    await expect(time).toContainText("Las copias desde este PC esperan 10 min como máximo.");
    await app.tick(400);
    await app.sent("ps:Set-GpuVMAgentSettings", { ApprovalTimeoutSec: 1800 });
    expect(await app.world((w) => w.agents.settings.approvalTimeoutSec)).toBe(1800);
  });

  test("the session limit is sent with no step limit", async ({ app, page }) => {
    await app.open({ world: world() });
    await openSection(page, "Agentes");
    const limit = row(page, "Límite por sesión");
    await expect(limit.getByRole("slider")).toHaveAttribute("aria-valuenow", "3");
    await expect(limit).toContainText("Un agente puede trabajar lo que dure su tarea.");
    await limit.getByRole("slider").focus();
    await page.keyboard.press("Home");
    await expect(limit).toContainText("La sesión de un agente termina sola pasado este tiempo.");
    await app.tick(400);
    const call = await app.sent("ps:Set-GpuVMAgentSettings", { MaxMinutes: 30 });
    expect(call.args).toEqual({ MaxMinutes: 30, MaxSteps: 0 });
    expect(await app.world((w) => [w.agents.settings.maxMinutes, w.agents.settings.maxSteps])).toEqual([30, 0]);
    await expect(limit.getByRole("slider")).toHaveAttribute("aria-valuenow", "0");
  });

  test("a time the service refuses shows why and the slider goes back", async ({ app, page }) => {
    app.allowError(/settings file is read-only/);
    await app.open({ world: world() });
    await openSection(page, "Agentes");
    const time = row(page, "Tiempo para responder");
    await app.fail("ps:Set-GpuVMAgentSettings", "The settings file is read-only.");
    await time.getByRole("slider").focus();
    await page.keyboard.press("Home");
    await app.tick(400);
    await expect(time.locator(".error-text")).toHaveText("The settings file is read-only.");
    await expect(time.getByRole("slider")).toHaveAttribute("aria-valuenow", "3");
  });
});

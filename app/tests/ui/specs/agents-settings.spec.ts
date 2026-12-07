import type { Page } from "@playwright/test";
import { test, expect } from "../support/gpuvm";
import { defaultWorld } from "../fake/world";

// Settings › Agents: Take control is the app's own pref (set_agent_prefs); the time to answer and the session limit
// are the service's (Set-GpuVMAgentSettings), saved 400 ms after the slider stops or at once when the window loses focus.
async function openAgentSettings(page: Page) {
  await page.getByRole("button", { name: "Ajustes" }).click();
  await page.getByRole("tab", { name: "Agentes" }).click();
  await expect(page.getByRole("tab", { name: "Agentes", selected: true })).toBeVisible();
}
const settings = (over: Record<string, unknown>) => ({ agents: { ...defaultWorld().agents, settings: { ...defaultWorld().agents.settings, ...over } } });
const saved = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem("gpuvm.prefs") ?? "{}"));

test.describe("Settings › Agents", () => {
  test("Take control offers Click or key and Button only; Button only is kept and told to the app", async ({ app, page }) => {
    await app.open();
    await openAgentSettings(page);
    await expect(page.getByRole("radio", { name: "Clic o tecla" })).toHaveAttribute("aria-checked", "true");
    await expect(page.getByText("Un clic, o una tecla con la imagen al frente, pausa al agente")).toBeVisible();
    await page.getByRole("radio", { name: "Solo con el botón" }).click();
    await app.sent("set_agent_prefs", { takeControl: "button" });
    await expect(page.getByRole("radio", { name: "Solo con el botón" })).toHaveAttribute("aria-checked", "true");
    await expect(page.getByText("El agente sigue trabajando hagas lo que hagas sobre la imagen.")).toBeVisible();
    expect((await saved(page)).takeControl).toBe("button");
  });

  test("Take control goes back to what it was", async ({ app, page }) => {
    await app.open({ prefs: { takeControl: "button" } });
    await app.sent("set_agent_prefs", { takeControl: "button" });
    await openAgentSettings(page);
    await expect(page.getByRole("radio", { name: "Solo con el botón" })).toHaveAttribute("aria-checked", "true");
    await page.getByRole("radio", { name: "Clic o tecla" }).click();
    await app.sent("set_agent_prefs", { takeControl: "input" });
    await expect(page.getByRole("radio", { name: "Clic o tecla" })).toHaveAttribute("aria-checked", "true");
    expect((await saved(page)).takeControl).toBe("input");
  });

  test("the sliders show the service's time to answer and session limit", async ({ app, page }) => {
    await app.open({ world: settings({ approvalTimeoutSec: 120, maxMinutes: 60 }) });
    await openAgentSettings(page);
    await expect(page.getByRole("slider", { name: "Tiempo para responder" })).toHaveAttribute("aria-valuenow", "1");
    await expect(page.getByRole("slider", { name: "Límite por sesión" })).toHaveAttribute("aria-valuenow", "1");
    await expect(page.getByText("La sesión de un agente termina sola pasado este tiempo.")).toBeVisible();
  });

  test("a new time to answer is saved once the slider stops", async ({ app, page }) => {
    await app.open({ world: settings({ approvalTimeoutSec: 600, maxMinutes: 0 }) });
    await openAgentSettings(page);
    const slider = page.getByRole("slider", { name: "Tiempo para responder" });
    await expect(slider).toHaveAttribute("aria-valuenow", "3");
    await page.clock.pauseAt(new Date(Date.now() + 60_000));
    await slider.focus();
    await page.keyboard.press("ArrowRight");
    await expect(slider).toHaveAttribute("aria-valuenow", "4");
    await expect(page.getByText("Las copias desde este PC esperan 10 min como máximo.")).toBeVisible();
    expect(await app.count("ps:Set-GpuVMAgentSettings")).toBe(0);
    await app.tick(450);
    await app.sent("ps:Set-GpuVMAgentSettings", { ApprovalTimeoutSec: 900 });
    await app.sent("agent_settings_changed");
    expect(await app.world((w) => w.agents.settings.approvalTimeoutSec)).toBe(900);
    await expect(slider).toHaveAttribute("aria-valuenow", "4");
  });

  test("a slider moved right before leaving the window is saved at once", async ({ app, page }) => {
    await app.open();
    await openAgentSettings(page);
    const slider = page.getByRole("slider", { name: "Límite por sesión" });
    await expect(slider).toHaveAttribute("aria-valuenow", "3");
    await expect(page.getByText("Un agente puede trabajar lo que dure su tarea. Puedes detenerlo cuando quieras.")).toBeVisible();
    await page.clock.pauseAt(new Date(Date.now() + 60_000));
    await slider.focus();
    await page.keyboard.press("Home");
    await expect(slider).toHaveAttribute("aria-valuenow", "0");
    await page.evaluate(() => window.dispatchEvent(new Event("blur")));
    await app.sent("ps:Set-GpuVMAgentSettings", { MaxMinutes: 30, MaxSteps: 0 });
    await expect.poll(() => app.world((w) => [w.agents.settings.maxMinutes, w.agents.settings.maxSteps])).toEqual([30, 0]);
    await expect(slider).toHaveAttribute("aria-valuenow", "0");
  });

  test("a setting the service refuses says why and the slider goes back", async ({ app, page }) => {
    app.allowError(/The setting couldn't be saved/);
    await app.open({ world: settings({ approvalTimeoutSec: 600, maxMinutes: 0 }) });
    await openAgentSettings(page);
    await app.fail("ps:Set-GpuVMAgentSettings", "The setting couldn't be saved.");
    const slider = page.getByRole("slider", { name: "Límite por sesión" });
    await slider.focus();
    await page.keyboard.press("Home");
    await app.sent("ps:Set-GpuVMAgentSettings", { MaxMinutes: 30 });
    await expect(page.locator(".pref-row").filter({ hasText: "Límite por sesión" }).locator(".error-text")).toHaveText("The setting couldn't be saved.");
    await expect(slider).toHaveAttribute("aria-valuenow", "3");
  });
});

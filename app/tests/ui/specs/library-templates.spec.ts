import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";
import { defaultWorld, machine } from "../fake/world";

const section = (page: Page, title: string) => page.locator(".lib-section").filter({ has: page.locator(".opt-title", { hasText: new RegExp(`^${title}$`) }) });
const card = (page: Page, name: string) => section(page, "Plantillas").locator(".profile-card").filter({ has: page.locator("strong", { hasText: new RegExp(`^${name}`) }) });

async function openTemplates(page: Page) {
  await page.locator("aside").getByRole("button", { name: "Biblioteca" }).click();
  await page.getByRole("tab", { name: "Plantillas" }).click();
  await expect(page.getByRole("tab", { name: "Plantillas", selected: true })).toBeVisible();
}

test.describe("Library: templates", () => {
  test("a template shows where it came from and what it takes", async ({ app, page }) => {
    await app.open();
    await openTemplates(page);
    await expect(card(page, "juegos-base").locator(".profile-desc")).toHaveText("Desde win10 · Windows 10 Pro · ocupa 61.4 GB · Windows: privacidad");
  });

  test("Open disposable creates a disposable copy and opens it when it is ready", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await openTemplates(page);
    await card(page, "juegos-base").getByRole("button", { name: "Abrir desechable" }).click();
    const call = await app.sent("job:New-GpuVM");
    expect(call.args).toEqual({ Name: "juegos-base-desechable", Template: "juegos-base", Disposable: true, Confirm: false });
    await app.finishJob("New-GpuVM");
    const open = await app.sent("job:Connect-GpuVM");
    expect(open.args).toEqual({ Name: "juegos-base-desechable", Monitor: "primary" });
  });

  test("Open disposable picks a free name when the first one is taken", async ({ app, page }) => {
    await app.open({ jobs: "hold", world: { vms: [...defaultWorld().vms, machine("juegos-base-desechable", { disposable: true })] } });
    await openTemplates(page);
    await card(page, "juegos-base").getByRole("button", { name: "Abrir desechable" }).click();
    await app.sent("job:New-GpuVM", { Name: "juegos-base-desechable-2", Template: "juegos-base", Disposable: true });
  });

  test("New template saves a machine's Windows under the name given", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await openTemplates(page);
    await page.getByRole("button", { name: "Nueva plantilla" }).click();
    const d = page.getByRole("dialog", { name: "Crear plantilla" });
    await expect(d.getByRole("button", { name: "Máquina" })).toContainText("win10");
    await expect(d.getByLabel("Nombre", { exact: true })).toHaveValue("win10-base");
    await d.getByRole("button", { name: "Máquina" }).click();
    await page.getByRole("listbox", { name: "Máquina" }).getByRole("option", { name: /^win11-pruebas/ }).click();
    await expect(d.getByLabel("Nombre", { exact: true })).toHaveValue("win11-pruebas-base");
    await d.getByLabel("Nombre", { exact: true }).fill("juegos-base");
    await expect(d.getByText("Ya hay una plantilla con ese nombre")).toBeVisible();
    await expect(d.getByRole("button", { name: "Crear plantilla" })).toBeDisabled();
    await d.getByLabel("Nombre", { exact: true }).fill("pruebas-base");
    await d.getByRole("button", { name: "Crear plantilla" }).click();
    const call = await app.sent("job:New-GpuVMTemplate");
    expect(call.args).toEqual({ Name: "pruebas-base", VMName: "win11-pruebas", ShutdownIfRunning: true, Confirm: false });
    await expect(d).toHaveCount(0);
    await app.finishJob("New-GpuVMTemplate");
    await expect(card(page, "pruebas-base")).toBeVisible();
  });

  test("a running machine is shut down to save its template", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await openTemplates(page);
    await page.getByRole("button", { name: "Nueva plantilla" }).click();
    const d = page.getByRole("dialog", { name: "Crear plantilla" });
    await d.getByRole("button", { name: "Apagar y crear" }).click();
    await app.sent("job:New-GpuVMTemplate", { Name: "win10-base", VMName: "win10", ShutdownIfRunning: true });
  });

  test("an unused template is deleted after a confirmation; one in use can't be", async ({ app, page }) => {
    const used = { ...defaultWorld().templates[0], name: "oficina-base", usedBy: ["win11-pruebas"] };
    await app.open({ world: { templates: [...defaultWorld().templates, used] } });
    await openTemplates(page);
    await expect(card(page, "oficina-base").locator(".tag")).toHaveText("Base de win11-pruebas");
    await expect(card(page, "oficina-base").getByRole("button", { name: /^Eliminar/ })).toHaveCount(0);
    await card(page, "oficina-base").getByRole("button", { name: "Ver máquina" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "win11-pruebas" })).toBeVisible();

    await openTemplates(page);
    await card(page, "juegos-base").getByRole("button", { name: "Eliminar juegos-base" }).click();
    await card(page, "juegos-base").getByRole("button", { name: "Borrar 61.4 GB" }).click();
    const call = await app.sent("ps:Remove-GpuVMTemplate");
    expect(call.args).toEqual({ Name: "juegos-base", Confirm: false });
    await expect(page.getByText("Plantilla juegos-base eliminada.")).toBeVisible();
    await expect(card(page, "juegos-base")).toHaveCount(0);
  });
});

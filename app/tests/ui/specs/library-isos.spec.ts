import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";
import { defaultWorld } from "../fake/world";

const section = (page: Page, title: string) => page.locator(".lib-section").filter({ has: page.locator(".opt-title", { hasText: new RegExp(`^${title}$`) }) });
const card = (page: Page, name: string) => section(page, "ISOs").locator(".profile-card").filter({ has: page.locator("strong", { hasText: name }) });

async function openIsos(page: Page) {
  await page.locator("aside").getByRole("button", { name: "Biblioteca" }).click();
  await page.getByRole("tab", { name: "ISOs" }).click();
  await expect(page.getByRole("tab", { name: "ISOs", selected: true })).toBeVisible();
}

test.describe("Library: ISOs", () => {
  test("an ISO shows its size and the machines made from it", async ({ app, page }) => {
    await app.open();
    await openIsos(page);
    await expect(card(page, "Win10_22H2_x64.iso").locator(".profile-desc")).toHaveText("5.4 GB · Usada en win10");
  });

  test("Remove from list forgets the ISO and Add to list remembers it again", async ({ app, page }) => {
    await app.open();
    await openIsos(page);
    const iso = card(page, "Win10_22H2_x64.iso");
    await iso.getByRole("button", { name: "Quitar de la lista" }).click();
    const removed = await app.sent("ps:Remove-GpuVMIso");
    expect(removed.args).toEqual({ Path: "C:\\ISOs\\Win10_22H2_x64.iso" });
    await expect(iso.getByRole("button", { name: "Agregar a la lista" })).toBeVisible();
    await expect(iso.locator(".profile-desc")).toHaveText("5.4 GB · En descargas");
    await iso.getByRole("button", { name: "Agregar a la lista" }).click();
    const added = await app.sent("ps:Add-GpuVMIso");
    expect(added.args).toEqual({ Path: "C:\\ISOs\\Win10_22H2_x64.iso" });
    await expect(iso.getByRole("button", { name: "Quitar de la lista" })).toBeVisible();
  });

  test("Add ISO adds the file chosen", async ({ app, page }) => {
    await app.open();
    await openIsos(page);
    await app.answer("plugin:dialog|open", "D:\\ISOs\\Win11_24H2_Spanish_x64.iso");
    await page.getByRole("button", { name: "Agregar ISO" }).click();
    const call = await app.sent("ps:Add-GpuVMIso");
    expect(call.args).toEqual({ Path: "D:\\ISOs\\Win11_24H2_Spanish_x64.iso" });
    await expect(card(page, "Win11_24H2_Spanish_x64.iso")).toBeVisible();
  });

  test("closing the file picker adds nothing", async ({ app, page }) => {
    await app.open();
    await openIsos(page);
    await page.getByRole("button", { name: "Agregar ISO" }).click();
    await app.sent("plugin:dialog|open");
    await expect(section(page, "ISOs").locator(".profile-card:not(.profile-new)")).toHaveCount(1);
    expect(await app.count("ps:Add-GpuVMIso")).toBe(0);
  });

  test("an ISO no longer on disk says so", async ({ app, page }) => {
    const gone = { ...defaultWorld().isos[0], path: "E:\\Win11.iso", name: "Win11.iso", missing: true, usedBy: [] };
    await app.open({ world: { isos: [...defaultWorld().isos, gone] } });
    await openIsos(page);
    await expect(card(page, "Win11.iso").locator(".profile-desc")).toHaveText("Ya no está en esta ruta");
    await expect(card(page, "Win11.iso")).toHaveClass(/missing/);
  });

  test("an ISO the service can't add shows why", async ({ app, page }) => {
    app.allowError(/isn't a Windows image/);
    await app.open();
    await openIsos(page);
    await app.answer("plugin:dialog|open", "D:\\juego.iso");
    await app.fail("ps:Add-GpuVMIso", "D:\\juego.iso isn't a Windows image.");
    await page.getByRole("button", { name: "Agregar ISO" }).click();
    await expect(page.locator(".toast.error")).toContainText("juego.iso");
    await expect(card(page, "juego.iso")).toHaveCount(0);
  });
});

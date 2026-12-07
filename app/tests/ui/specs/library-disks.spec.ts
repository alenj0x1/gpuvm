import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";
import { defaultWorld } from "../fake/world";

const section = (page: Page, title: string) => page.locator(".lib-section").filter({ has: page.locator(".opt-title", { hasText: new RegExp(`^${title}$`) }) });
const card = (page: Page, name: string, tab = "Discos compartidos") => section(page, tab).locator(".profile-card").filter({ has: page.locator("strong", { hasText: new RegExp(`^${name}`) }) });

async function openTab(page: Page, tab: "Discos compartidos" | "Discos de máquinas") {
  await page.locator("aside").getByRole("button", { name: "Biblioteca" }).click();
  await page.getByRole("tab", { name: tab }).click();
  await expect(page.getByRole("tab", { name: tab, selected: true })).toBeVisible();
}

test.describe("Library: shared disks", () => {
  test("New disk creates a general disk at the size chosen", async ({ app, page }) => {
    await app.open();
    await openTab(page, "Discos compartidos");
    await page.getByRole("button", { name: "Nuevo disco" }).click();
    const d = page.getByRole("dialog", { name: "Nuevo disco compartido" });
    await expect(d.getByLabel("Nombre", { exact: true })).toHaveValue("juegos-2");
    await expect(d.getByRole("radio", { name: "Juegos" })).toHaveAttribute("aria-checked", "true");
    await d.getByRole("radio", { name: "General" }).click();
    await expect(d.getByLabel("Nombre", { exact: true })).toHaveValue("compartido");
    await d.getByRole("slider", { name: "Tamaño" }).focus();
    await page.keyboard.press("Home");
    await expect(d.getByRole("slider", { name: "Tamaño" })).toHaveAttribute("aria-valuenow", "64");
    await d.getByRole("button", { name: "Crear disco" }).click();
    const call = await app.sent("ps:New-GpuVMSharedDisk");
    expect(call.args).toEqual({ Name: "compartido", SizeGB: 64, Purpose: "general" });
    await expect(page.getByText("Disco compartido creado.")).toBeVisible();
    await expect(d).toHaveCount(0);
    await expect(card(page, "compartido")).toContainText("General · 0.1 de 64 GB");
    await expect(card(page, "compartido").locator(".tag")).toHaveText("Libre");
  });

  test("a disk's name must be valid and new", async ({ app, page }) => {
    await app.open();
    await openTab(page, "Discos compartidos");
    await page.getByRole("button", { name: "Nuevo disco" }).click();
    const d = page.getByRole("dialog", { name: "Nuevo disco compartido" });
    await d.getByLabel("Nombre", { exact: true }).fill("JUEGOS");
    await expect(d.getByText("Ya hay un disco con ese nombre")).toBeVisible();
    await expect(d.getByRole("button", { name: "Crear disco" })).toBeDisabled();
    await d.getByLabel("Nombre", { exact: true }).fill("mis juegos");
    await expect(d.getByText("Usa letras, números o guiones, sin espacios")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(d).toHaveCount(0);
    expect(await app.count("ps:New-GpuVMSharedDisk")).toBe(0);
  });

  test("Import folder copies the folder chosen onto the disk", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await openTab(page, "Discos compartidos");
    await app.answer("plugin:dialog|open", "D:\\SteamLibrary");
    await card(page, "juegos").getByRole("button", { name: "Importar carpeta" }).click();
    const call = await app.sent("job:Import-GpuVMSharedDisk");
    expect(call.args).toEqual({ Name: "juegos", Path: "D:\\SteamLibrary" });
    await expect(card(page, "juegos").getByRole("button", { name: "Trabajando" })).toBeDisabled();
    await app.finishJob("Import-GpuVMSharedDisk");
    await expect(page.getByText("Carpeta copiada al disco juegos.")).toBeVisible();
    await expect(card(page, "juegos").getByRole("button", { name: "Importar carpeta" })).toBeEnabled();
  });

  test("the copy's progress shows on the disk in Spanish", async ({ app, page }) => {
    // App bug: Library.tsx shows the job's progress message as the service sent it, without translateModule.
    test.fail(true, "app bug: Import folder's progress is shown in English");
    await app.open({ jobs: "hold" });
    await openTab(page, "Discos compartidos");
    await app.answer("plugin:dialog|open", "D:\\SteamLibrary");
    await card(page, "juegos").getByRole("button", { name: "Importar carpeta" }).click();
    await app.sent("job:Import-GpuVMSharedDisk");
    await app.jobProgress("Import-GpuVMSharedDisk", "Copying 42 %");
    await expect(card(page, "juegos").getByRole("button", { name: "Copiando 42 %" })).toBeVisible();
  });

  test("closing the folder picker copies nothing", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await openTab(page, "Discos compartidos");
    await card(page, "juegos").getByRole("button", { name: "Importar carpeta" }).click();
    await app.sent("plugin:dialog|open");
    await expect(card(page, "juegos").getByRole("button", { name: "Importar carpeta" })).toBeEnabled();
    expect(await app.count("job:Import-GpuVMSharedDisk")).toBe(0);
  });

  test("a disk in a machine can't be deleted; a free one is, after a confirmation", async ({ app, page }) => {
    const free = { ...defaultWorld().shared[0], name: "archivos", purpose: "general" as const, fileGB: 12.5, vm: null, vmRunning: false };
    await app.open({ world: { shared: [...defaultWorld().shared, free] } });
    await openTab(page, "Discos compartidos");
    await expect(card(page, "juegos").locator(".tag")).toHaveText("En win10");
    await expect(card(page, "juegos").getByRole("button", { name: /^Eliminar/ })).toHaveCount(0);
    await card(page, "juegos").getByRole("button", { name: "Ver máquina" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "win10" })).toBeVisible();

    await openTab(page, "Discos compartidos");
    await card(page, "archivos").getByRole("button", { name: "Eliminar archivos" }).click();
    await card(page, "archivos").getByRole("button", { name: "Borrar 12.5 GB" }).click();
    const call = await app.sent("ps:Remove-GpuVMSharedDisk");
    expect(call.args).toEqual({ Name: "archivos", Confirm: false });
    await expect(page.getByText("Disco archivos eliminado.")).toBeVisible();
    await expect(card(page, "archivos")).toHaveCount(0);
  });
});

test.describe("Library: machine disks", () => {
  const orphan = { name: "viejo", path: "C:\\GpuVM\\viejo\\viejo.vhdx", sizeGB: 128, fileGB: 40, type: "Dynamic", vm: null, restorable: true, profile: "balanced", edition: "Windows 11 Pro", createdAt: "2026-09-01T10:00:00", hostFreeGB: 232 };

  test("each machine's disk shows its machine; a free one can be deleted after a confirmation", async ({ app, page }) => {
    await app.open({ world: { disks: [...defaultWorld().disks, orphan] } });
    await openTab(page, "Discos de máquinas");
    await expect(card(page, "win10", "Discos de máquinas")).toContainText("200 GB fijo · Windows 10 Pro");
    await expect(card(page, "win10", "Discos de máquinas").locator(".tag")).toHaveText("En uso");
    await expect(card(page, "win10", "Discos de máquinas").getByRole("button", { name: /^Eliminar/ })).toHaveCount(0);
    await expect(card(page, "viejo", "Discos de máquinas").locator(".tag")).toHaveText("Libre");
    await card(page, "viejo", "Discos de máquinas").getByRole("button", { name: "Eliminar viejo" }).click();
    await card(page, "viejo", "Discos de máquinas").getByRole("button", { name: "Borrar 128 GB" }).click();
    const call = await app.sent("ps:Remove-GpuVMDisk");
    expect(call.args).toEqual({ Name: "viejo", Confirm: false });
    await expect(page.getByText("Disco viejo borrado.")).toBeVisible();
    await expect(card(page, "viejo", "Discos de máquinas")).toHaveCount(0);
  });

  test("a free disk that can be restored creates a machine with it", async ({ app, page }) => {
    await app.open({ jobs: "hold", world: { disks: [...defaultWorld().disks, orphan] } });
    await openTab(page, "Discos de máquinas");
    await card(page, "viejo", "Discos de máquinas").getByRole("button", { name: "Crear máquina" }).click();
    const call = await app.sent("job:Restore-GpuVM");
    expect(call.args).toEqual({ Name: "viejo", Confirm: false });
    await expect(card(page, "viejo", "Discos de máquinas").getByRole("button", { name: "Crear máquina" })).toBeDisabled();
  });

  test("a prepared Windows is deleted after a confirmation and says what it freed", async ({ app, page }) => {
    await app.open();
    await openTab(page, "Discos de máquinas");
    const base = section(page, "Discos de máquinas").locator(".profile-card").filter({ hasText: "Windows preparado" });
    await expect(base).toContainText("Windows 11 Pro");
    await expect(base.locator(".profile-desc")).toContainText("11.8 GB");
    await base.getByRole("button", { name: "Eliminar Windows 11 Pro" }).click();
    await base.getByRole("button", { name: "Borrar 11.8 GB" }).click();
    const call = await app.sent("ps:Remove-GpuVMBase");
    expect(call.args).toEqual({ Key: "3f9c2a71b8e04d15", Confirm: false });
    await expect(page.getByText("Se liberaron 11.8 GB.")).toBeVisible();
    await expect(base).toHaveCount(0);
  });

  test("with no disks it says there are none", async ({ app, page }) => {
    await app.open({ world: { disks: [], bases: [] } });
    await openTab(page, "Discos de máquinas");
    await expect(page.getByText("Sin discos de máquinas")).toBeVisible();
  });
});

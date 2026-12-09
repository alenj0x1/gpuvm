import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";
import { defaultWorld } from "../fake/world";

const ISO = "C:\\ISOs\\Win10_22H2_x64.iso";
const dialog = (page: Page) => page.getByRole("dialog", { name: "Crear máquina" });

async function openFromHome(page: Page) {
  await page.locator(".content").getByRole("button", { name: "Crear máquina" }).first().click();
  await expect(dialog(page)).toBeVisible();
  return dialog(page);
}

async function fillPassword(page: Page, password = "secreta1") {
  const d = dialog(page);
  await d.getByLabel("Contraseña", { exact: true }).fill(password);
  await d.getByLabel("Repetir contraseña").fill(password);
}

test.describe("the Create machine dialog", () => {
  test("Home's Create machine opens it with its sections", async ({ app, page }) => {
    await app.open();
    const d = await openFromHome(page);
    for (const s of ["Nombre y espacio", "Punto de partida", "Recursos"]) await expect(d.getByText(s, { exact: true }).last()).toBeVisible();
    await expect(d.getByLabel("Nombre", { exact: true })).toHaveValue("win-gpu");
    await expect(d.getByLabel("Nombre", { exact: true })).toBeFocused();
    await expect(d.getByRole("radiogroup", { name: "Perfil" }).getByRole("radio", { name: /^Máximo rendimiento/ })).toHaveAttribute("aria-checked", "true");
  });

  test("the sidebar's Create machine opens it", async ({ app, page }) => {
    await app.open();
    await page.locator("aside").getByRole("button", { name: "Crear máquina" }).click();
    await expect(dialog(page)).toBeVisible();
  });

  test("Cancel, the close button and Escape close it and create nothing", async ({ app, page }) => {
    await app.open();
    await expect(page.locator("aside [data-vm]").first()).toBeVisible();
    const rows = await page.locator("aside [data-vm]").count();
    const d = await openFromHome(page);
    await d.getByRole("button", { name: "Cancelar" }).click();
    await expect(dialog(page)).toHaveCount(0);
    await page.locator("aside").getByRole("button", { name: "Crear máquina" }).click();
    await dialog(page).getByRole("button", { name: "Cerrar" }).click();
    await expect(dialog(page)).toHaveCount(0);
    await page.locator("aside").getByRole("button", { name: "Crear máquina" }).click();
    await expect(dialog(page).getByLabel("Nombre", { exact: true })).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(dialog(page)).toHaveCount(0);
    expect(await app.count("job:New-GpuVM")).toBe(0);
    await expect(page.locator("aside [data-vm]")).toHaveCount(rows);
  });

  test("installing Windows from a profile sends the profile, the ISO and the account", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    const d = await openFromHome(page);
    await d.getByLabel("Nombre", { exact: true }).fill("oficina");
    await fillPassword(page);
    await d.getByRole("button", { name: "Crear máquina" }).click();
    const call = await app.sent("job:New-GpuVM");
    expect(call.args).toEqual({
      Name: "oficina", IsoPath: ISO, Profile: "max-performance", Override: { guest: { apps: [], cleanup: "none" } },
      Credential: { user: "gpuvm", password: "secreta1" }, Start: true, Gpu: true,
    });
    await expect(page.getByRole("dialog", { name: "Crear máquina" }).getByRole("heading", { name: "Creando oficina" })).toBeVisible();
    await app.finishJob("New-GpuVM");
    await expect(page.getByText("oficina está lista. Windows termina de configurarse solo en unos minutos.")).toBeVisible();
    await expect(page.getByRole("heading", { level: 1, name: "oficina" })).toBeVisible();
    await expect(dialog(page)).toHaveCount(0);
  });

  test("another profile and changed resources go as an override", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    const d = await openFromHome(page);
    await d.getByRole("radiogroup", { name: "Perfil" }).getByRole("radio", { name: /^Equilibrado/ }).click();
    await d.getByRole("slider", { name: "Hilos" }).focus();
    await page.keyboard.press("Home");
    await expect(d.getByRole("radiogroup", { name: "Perfil" }).getByRole("radio", { name: /^Equilibrado.*Cambiado/ })).toBeVisible();
    await fillPassword(page);
    await d.getByRole("button", { name: "Crear máquina" }).click();
    const call = await app.sent("job:New-GpuVM");
    expect(call.args).toEqual({
      Name: "win-gpu", IsoPath: ISO, Profile: "balanced",
      Override: { vm: { cpu: { count: 2 }, memoryGB: 8, disk: { sizeGB: 128 } }, guest: { apps: [], cleanup: "none" } },
      Credential: { user: "gpuvm", password: "secreta1" }, Start: true, Gpu: true,
    });
  });

  test("from a template it sends the template and no account", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    const d = await openFromHome(page);
    await d.getByRole("radio", { name: "Desde plantilla" }).click();
    await expect(d.getByRole("radiogroup", { name: "Plantilla" }).getByRole("radio", { name: /^juegos-base/ })).toHaveAttribute("aria-checked", "true");
    await expect(d.getByLabel("Contraseña", { exact: true })).toHaveCount(0);
    await d.getByLabel("Nombre", { exact: true }).fill("juegos-2");
    await d.getByRole("button", { name: "Crear máquina" }).click();
    const call = await app.sent("job:New-GpuVM");
    expect(call.args).toEqual({ Name: "juegos-2", Template: "juegos-base", Profile: "max-performance", Start: true, Gpu: true });
    await app.finishJob("New-GpuVM");
    await expect(page.getByText("juegos-2 está lista.", { exact: true })).toBeVisible();
  });

  test("a disposable copy of a template goes without the GPU unless asked", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    const d = await openFromHome(page);
    await d.getByRole("radio", { name: "Desde plantilla" }).click();
    await d.getByRole("checkbox", { name: /^Desechable/ }).click();
    await expect(d.getByRole("checkbox", { name: /^Desechable/ })).toHaveAttribute("aria-checked", "true");
    await expect(d.getByRole("radio", { name: "Ninguna" })).toHaveAttribute("aria-checked", "true");
    await d.getByRole("button", { name: "Crear máquina" }).click();
    const call = await app.sent("job:New-GpuVM");
    expect(call.args).toEqual({ Name: "win-gpu", Template: "juegos-base", Profile: "max-performance", Start: true, Disposable: true, Gpu: false });
  });

  test("a machine for agents is disposable and carries its user", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    const d = await openFromHome(page);
    await d.getByRole("radio", { name: "Desde plantilla" }).click();
    await d.getByRole("checkbox", { name: /^Para agentes de IA/ }).click();
    await expect(d.getByRole("checkbox", { name: /^Desechable/ })).toHaveAttribute("aria-checked", "true");
    await d.getByRole("radio", { name: "Mi usuario" }).click();
    await d.getByRole("button", { name: "Crear máquina" }).click();
    const call = await app.sent("job:New-GpuVM");
    expect(call.args).toEqual({ Name: "win-gpu", Template: "juegos-base", Profile: "max-performance", Start: true, Disposable: true, Gpu: false, Use: "agent", AgentUser: "own" });
  });

  test("Library's template Create machine opens the dialog on that template", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await page.getByRole("button", { name: "Biblioteca" }).click();
    await page.getByRole("tab", { name: "Plantillas" }).click();
    await page.locator(".profile-card").filter({ hasText: "juegos-base" }).getByRole("button", { name: "Crear máquina" }).click();
    const d = dialog(page);
    await expect(d.getByRole("radio", { name: "Desde plantilla" })).toHaveAttribute("aria-checked", "true");
    await expect(d.getByRole("radiogroup", { name: "Plantilla" }).getByRole("radio", { name: /^juegos-base/ })).toHaveAttribute("aria-checked", "true");
    await d.getByRole("button", { name: "Crear máquina" }).click();
    await app.sent("job:New-GpuVM", { Template: "juegos-base", Name: "win-gpu" });
  });

  test("the name is checked as it is typed", async ({ app, page }) => {
    await app.open();
    const d = await openFromHome(page);
    await fillPassword(page);
    const name = d.getByLabel("Nombre", { exact: true });
    const create = d.getByRole("button", { name: "Crear máquina" });
    await expect(create).toBeEnabled();
    const cases: [string, string][] = [
      ["mi maquina", "Usa letras, números o guiones, sin espacios"],
      ["a".repeat(41), "Hasta 40 caracteres"],
      ["WIN10", "Ya hay una máquina con ese nombre"],
    ];
    for (const [value, error] of cases) {
      await name.fill(value);
      await expect(d.getByText(error)).toBeVisible();
      await expect(create).toBeDisabled();
    }
    await name.fill("");
    await expect(create).toBeDisabled();
    await name.fill("nueva-1");
    await expect(d.locator(".error-text")).toHaveCount(0);
    await expect(create).toBeEnabled();
  });

  test("the account is checked before it can be created", async ({ app, page }) => {
    await app.open();
    const d = await openFromHome(page);
    const create = d.getByRole("button", { name: "Crear máquina" });
    await d.getByLabel("Usuario", { exact: true }).fill("Administrador");
    await expect(d.getByText("Windows reserva ese nombre")).toBeVisible();
    await d.getByLabel("Usuario", { exact: true }).fill("ana");
    await d.getByLabel("Contraseña", { exact: true }).fill("abc");
    await d.getByLabel("Repetir contraseña").fill("abd");
    await expect(d.getByText("Las contraseñas no coinciden")).toBeVisible();
    await d.getByLabel("Repetir contraseña").blur();
    await expect(d.getByText("Usa al menos 6 caracteres")).toBeVisible();
    await expect(create).toBeDisabled();
    await fillPassword(page, "abcdef");
    await expect(d.locator(".error-text")).toHaveCount(0);
    await expect(create).toBeEnabled();
  });

  test("Find another ISO adds the file and picks it", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    const d = await openFromHome(page);
    await app.answer("plugin:dialog|open", "D:\\ISOs\\Win11_24H2.iso");
    await d.getByRole("button", { name: "Buscar otro ISO" }).click();
    await app.sent("ps:Add-GpuVMIso", { Path: "D:\\ISOs\\Win11_24H2.iso" });
    await expect(d.getByRole("radio", { name: /^Win11_24H2\.iso/ })).toHaveAttribute("aria-checked", "true");
    await fillPassword(page);
    await d.getByRole("button", { name: "Crear máquina" }).click();
    await app.sent("job:New-GpuVM", { IsoPath: "D:\\ISOs\\Win11_24H2.iso" });
  });

  test("the GPU can't be shared when the PC blocks it", async ({ app, page }) => {
    await app.open({ jobs: "hold", world: { host: { ...defaultWorld().host, gpuBlocked: "Update Windows.", gpuBlockedKind: "outdated" } } });
    const d = await openFromHome(page);
    await expect(d.getByRole("radio", { name: "Ninguna" })).toHaveAttribute("aria-checked", "true");
    await expect(d.getByText("Actualiza Windows para compartir la GPU", { exact: false })).toBeVisible();
    await fillPassword(page);
    await d.getByRole("button", { name: "Crear máquina" }).click();
    await app.sent("job:New-GpuVM", { Gpu: false });
  });

  test("Save as profile saves the changed resources under a new name and picks it", async ({ app, page }) => {
    await app.open();
    const d = await openFromHome(page);
    await d.getByRole("slider", { name: "Memoria" }).focus();
    await page.keyboard.press("End");
    await d.getByRole("button", { name: "Guardar como perfil" }).click();
    await d.getByPlaceholder("Nombre del perfil").fill("mucha memoria");
    await d.getByRole("button", { name: "Guardar", exact: true }).click();
    await expect(d.getByText("Usa letras, números o guiones")).toBeVisible();
    await d.getByPlaceholder("Nombre del perfil").fill("mucha-memoria");
    await d.getByRole("button", { name: "Guardar", exact: true }).click();
    const call = await app.sent("ps:Save-GpuVMProfile", { Name: "mucha-memoria" });
    expect(call.args).toMatchObject({ Name: "mucha-memoria", Description: "", Extends: "max-performance", Settings: { cpu: 8, memoryGB: 12, diskGB: 96, iso: ISO } });
    await expect(d.getByRole("radiogroup", { name: "Perfil" }).getByRole("radio", { name: /^mucha-memoria/ })).toHaveAttribute("aria-checked", "true");
  });

  test("a job that fails shows why in the dialog and in the sidebar's place nothing is added", async ({ app, page }) => {
    app.allowError(/Not enough space/);
    await app.open({ jobs: "hold" });
    const d = await openFromHome(page);
    await fillPassword(page);
    await d.getByRole("button", { name: "Crear máquina" }).click();
    await app.sent("job:New-GpuVM");
    await expect(page.locator("aside").getByRole("button", { name: /win-gpu/ })).toBeVisible();
    await app.finishJob("New-GpuVM", { ok: false, error: "Not enough space on C: for the disk." });
    await expect(dialog(page).getByText("Not enough space on C: for the disk.")).toBeVisible();
    await expect(dialog(page).getByLabel("Nombre", { exact: true })).toHaveValue("win-gpu");
    await expect(page.locator("aside").getByRole("button", { name: /win-gpu/ })).toHaveCount(0);
  });

  test("closed while it is created, a failure reopens the dialog with a toast", async ({ app, page }) => {
    app.allowError(/Not enough space/);
    await app.open({ jobs: "hold" });
    const d = await openFromHome(page);
    await fillPassword(page);
    await d.getByRole("button", { name: "Crear máquina" }).click();
    await app.sent("job:New-GpuVM");
    await app.jobProgress("New-GpuVM", "Creating the disk");
    await expect(dialog(page).getByRole("status")).toContainText("Puedes cerrar esta ventana");
    await dialog(page).getByRole("button", { name: "Cerrar" }).click();
    await expect(dialog(page)).toHaveCount(0);
    await expect(page.locator("aside").getByTitle("Ver avance")).toContainText("win-gpu");
    await app.finishJob("New-GpuVM", { ok: false, error: "Not enough space on C: for the disk." });
    await expect(page.getByText("No se pudo crear win-gpu.")).toBeVisible();
    await expect(dialog(page)).toBeVisible();
  });
});

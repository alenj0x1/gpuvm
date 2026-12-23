import type { Page } from "@playwright/test";
import { test, expect, type GpuVM } from "../support/gpuvm";
import type { FakeConfig } from "../fake/backend";
import { defaultWorld } from "../fake/world";

async function openWindowsTab(app: GpuVM, page: Page, name: string, options: FakeConfig = {}) {
  await app.open(options);
  await page.locator("aside.side").getByRole("button", { name: new RegExp(`^${name}( |$)`) }).click();
  await expect(page.getByRole("heading", { level: 1, name })).toBeVisible();
  await page.getByRole("tab", { name: "Windows" }).click();
  await expect(page.getByRole("tab", { name: "Windows", selected: true })).toBeVisible();
}
const row = (page: Page, title: RegExp) => page.locator(".opt-row").filter({ has: page.locator(".opt-title", { hasText: title }) });
const PASSWORD = "kT7wQm3ZpX9vRbN4sHc2YdLf8GjA6uEe";

test.describe("Windows cleanup", () => {
  const levels = (page: Page) => page.getByRole("radiogroup", { name: "Nivel de limpieza" });
  const level = (page: Page, name: string) => levels(page).getByRole("radio", { name: new RegExp(`^${name}`) });

  test("a level applies with the Set-GpuVMCleanup job, shows its step and is marked Aplicado after", async ({ app, page }) => {
    await openWindowsTab(app, page, "win10", { jobs: "hold" });
    await expect(level(page, "Normal")).toHaveAttribute("aria-checked", "true");
    await expect(level(page, "Normal")).toContainText("Aplicado");
    await expect(row(page, /^Limpieza de Windows$/).getByRole("button")).toHaveCount(0);
    await level(page, "Privacidad").click();
    await expect(page.locator(".cleanup-items li.drop")).toHaveCount(1);
    await row(page, /^Limpieza de Windows$/).getByRole("button", { name: "Aplicar" }).click();
    expect((await app.sent("job:Set-GpuVMCleanup")).args).toEqual({ Name: "win10", Level: "privacy" });
    await app.jobProgress("Set-GpuVMCleanup", "Cleaning up Windows");
    await expect(row(page, /^Limpieza de Windows$/).getByRole("button")).toHaveText("Limpiando Windows");
    await expect(row(page, /^Limpieza de Windows$/).getByRole("button")).toBeDisabled();
    await app.finishJob("Set-GpuVMCleanup");
    await expect(level(page, "Privacidad")).toContainText("Aplicado");
    await expect(level(page, "Normal")).not.toContainText("Aplicado");
    await expect(row(page, /^Limpieza de Windows$/).getByRole("button")).toHaveCount(0);
  });

  test("each level includes the ones before it", async ({ app, page }) => {
    await openWindowsTab(app, page, "win10");
    await level(page, "Mínimo").click();
    await expect(page.locator(".cleanup-items li.drop")).toHaveCount(3);
    await level(page, "Sin apps de más").click();
    await expect(page.locator(".cleanup-items li.drop")).toHaveCount(2);
    await level(page, "Normal").click();
    await expect(page.locator(".cleanup-items li.drop")).toHaveCount(0);
    await expect(row(page, /^Limpieza de Windows$/).getByRole("button")).toHaveCount(0);
    expect(await app.count("job:Set-GpuVMCleanup")).toBe(0);
  });

  test("an Off machine offers Encender y aplicar", async ({ app, page }) => {
    await openWindowsTab(app, page, "win11-pruebas");
    await level(page, "Mínimo").click();
    await row(page, /^Limpieza de Windows$/).getByRole("button", { name: "Encender y aplicar" }).click();
    expect((await app.sent("job:Set-GpuVMCleanup")).args).toEqual({ Name: "win11-pruebas", Level: "minimal" });
  });

  test("a cleanup that fails shows why and keeps the level that was applied", async ({ app, page }) => {
    app.allowError(/Turn off the VM/);
    await openWindowsTab(app, page, "win10", { jobs: "hold" });
    await level(page, "Privacidad").click();
    await row(page, /^Limpieza de Windows$/).getByRole("button", { name: "Aplicar" }).click();
    await app.sent("job:Set-GpuVMCleanup", { Name: "win10", Level: "privacy" });
    await app.finishJob("Set-GpuVMCleanup", { ok: false, error: "Turn off the VM 'win10' before repairing it." });
    await expect(page.locator(".toast.error")).toHaveText("Apaga la VM 'win10' antes de repararla.");
    await expect(level(page, "Normal")).toContainText("Aplicado");
    await expect(row(page, /^Limpieza de Windows$/).getByRole("button", { name: "Aplicar" })).toBeEnabled();
  });
});

test.describe("apps", () => {
  const tiles = (page: Page) => page.getByRole("group", { name: "Apps para instalar" });
  const mine = (page: Page) => page.locator(".apps-mine");

  test("the installed apps show as installed and can't be picked", async ({ app, page }) => {
    await openWindowsTab(app, page, "win10");
    await app.sent("ps:Get-GpuVMInstalledApp", { Name: "win10" });
    await expect(tiles(page).getByRole("checkbox", { name: /^Steam/ })).toBeDisabled();
    await expect(tiles(page).getByRole("checkbox", { name: /^Steam/ })).toContainText("Instalada");
    await expect(mine(page).getByRole("button", { name: "Opciones de Steam" })).toBeVisible();
    await expect(mine(page).getByRole("button", { name: "Opciones de Discord" })).toBeVisible();
  });

  test("picked apps install with the Install-GpuVMApp job and show as installed after", async ({ app, page }) => {
    await openWindowsTab(app, page, "win10", { jobs: "hold" });
    await tiles(page).getByRole("checkbox", { name: /^Chrome/ }).click();
    await tiles(page).getByRole("checkbox", { name: /^VLC/ }).click();
    await expect(tiles(page).getByRole("checkbox", { name: /^Chrome/ })).toHaveAttribute("aria-checked", "true");
    await expect(page.getByText("2 apps elegidas")).toBeVisible();
    await page.locator(".apps-selection").getByRole("button", { name: "Instalar" }).click();
    expect((await app.sent("job:Install-GpuVMApp")).args).toEqual({ Name: "win10", App: ["chrome", "vlc"] });
    await app.jobProgress("Install-GpuVMApp", "Waiting for Windows");
    await expect(page.locator(".apps-selection")).toContainText("Esperando a Windows");
    await app.finishJob("Install-GpuVMApp");
    await expect(tiles(page).getByRole("checkbox", { name: /^Chrome/ })).toContainText("Instalada");
    await expect(mine(page).getByRole("button", { name: "Opciones de VLC" })).toBeVisible();
    await expect(page.locator(".apps-selection")).toHaveCount(0);
  });

  test("Quitar empties the selection without installing", async ({ app, page }) => {
    await openWindowsTab(app, page, "win10");
    await tiles(page).getByRole("checkbox", { name: /^Chrome/ }).click();
    await expect(page.getByText("1 app elegida")).toBeVisible();
    await page.locator(".apps-selection").getByRole("button", { name: "Quitar" }).click();
    await expect(page.locator(".apps-selection")).toHaveCount(0);
    await expect(tiles(page).getByRole("checkbox", { name: /^Chrome/ })).toHaveAttribute("aria-checked", "false");
    expect(await app.count("job:Install-GpuVMApp")).toBe(0);
  });

  test("an Off machine installs from the list with Encender e instalar", async ({ app, page }) => {
    await openWindowsTab(app, page, "win11-pruebas");
    await page.locator(".apps-card").getByRole("radio", { name: "Lista" }).click();
    await page.locator(".app-row").filter({ hasText: /^Firefox/ }).getByRole("button", { name: "Encender e instalar" }).click();
    expect((await app.sent("job:Install-GpuVMApp")).args).toEqual({ Name: "win11-pruebas", App: ["firefox"] });
  });

  test("Desinstalar asks first, then sends the Uninstall-GpuVMApp job", async ({ app, page }) => {
    await openWindowsTab(app, page, "win10");
    await mine(page).getByRole("button", { name: "Opciones de Steam" }).click();
    await page.getByRole("menu").getByRole("menuitem", { name: "Desinstalar" }).click();
    const dialog = page.getByRole("dialog", { name: "Desinstalar Steam" });
    await expect(dialog).toContainText("Se quita de win10 con su propio desinstalador, junto con lo que guarda en su carpeta.");
    await dialog.getByRole("button", { name: "Desinstalar" }).click();
    await expect(dialog).toHaveCount(0);
    expect((await app.sent("job:Uninstall-GpuVMApp")).args).toEqual({ Name: "win10", App: ["steam"], Confirm: false });
    await expect(mine(page).getByRole("button", { name: "Opciones de Steam" })).toHaveCount(0);
    await expect(tiles(page).getByRole("checkbox", { name: /^Steam/ })).toBeEnabled();
  });

  test("an app with its own uninstaller window says so, and an Off machine says it starts", async ({ app, page }) => {
    const world = defaultWorld();
    world.installed["win11-pruebas"] = ["battlenet"];
    await openWindowsTab(app, page, "win11-pruebas", { world: { installed: world.installed } });
    await mine(page).getByRole("button", { name: "Opciones de Battle.net" }).click();
    await page.getByRole("menu").getByRole("menuitem", { name: "Desinstalar" }).click();
    const dialog = page.getByRole("dialog", { name: "Desinstalar Battle.net" });
    await expect(dialog.locator(".dialog-text")).toHaveText("Su desinstalador se abre en la ventana de win11-pruebas. Termínalo ahí. La máquina se enciende para hacerlo.");
    await dialog.getByRole("button", { name: "Cancelar" }).click();
    await expect(dialog).toHaveCount(0);
    expect(await app.count("job:Uninstall-GpuVMApp")).toBe(0);
  });

  test("an app's menu stays when a scroll from before it opened ends, and closes when its button moves", async ({ app, page }) => {
    await openWindowsTab(app, page, "win10");
    const main = page.locator(".main");
    await mine(page).getByRole("button", { name: "Opciones de Discord" }).click();
    await expect(page.getByRole("menu")).toBeVisible();
    await main.evaluate((el) => { el.dispatchEvent(new Event("scroll")); });
    await expect(page.getByRole("menu")).toBeVisible();
    await main.evaluate((el) => { el.scrollTop -= 80; });
    await expect(page.getByRole("menu")).toHaveCount(0);
  });

  test("Reinstalar sends Install-GpuVMApp with Reinstall", async ({ app, page }) => {
    await openWindowsTab(app, page, "win10");
    await mine(page).getByRole("button", { name: "Opciones de Discord" }).click();
    await page.getByRole("menu").getByRole("menuitem", { name: "Reinstalar" }).click();
    expect((await app.sent("job:Install-GpuVMApp")).args).toEqual({ Name: "win10", App: ["discord"], Reinstall: true });
  });

  test("an install that fails shows why and the app is not installed", async ({ app, page }) => {
    app.allowError(/couldn't be opened/);
    await openWindowsTab(app, page, "win10", { jobs: "hold" });
    await tiles(page).getByRole("checkbox", { name: /^Chrome/ }).click();
    await page.locator(".apps-selection").getByRole("button", { name: "Instalar" }).click();
    await app.sent("job:Install-GpuVMApp", { Name: "win10" });
    await app.finishJob("Install-GpuVMApp", { ok: false, error: "ChromeSetup.exe couldn't be opened (error 5); nothing is sent." });
    await expect(page.locator(".toast.error")).toHaveText("No se pudo abrir ChromeSetup.exe (error 5); no se envía nada.");
    await expect(tiles(page).getByRole("checkbox", { name: /^Chrome/ })).not.toContainText("Instalada");
  });
});

test.describe("the machine's Windows password", () => {
  const pw = (page: Page) => row(page, /^Contraseña de Windows/);

  test("Mostrar reads the password and shows it with its user; Ocultar hides it", async ({ app, page }) => {
    await openWindowsTab(app, page, "win10");
    await expect(pw(page).locator(".opt-desc")).toHaveText("Solo esta máquina la tiene.");
    await pw(page).getByRole("button", { name: "Mostrar" }).click();
    expect((await app.sent("ps:Get-GpuVMGuestPassword")).args).toEqual({ Name: "win10" });
    await expect(pw(page).locator(".opt-desc")).toHaveText(PASSWORD);
    await expect(pw(page).locator(".opt-title strong")).toHaveText("gpuvm");
    await pw(page).getByRole("button", { name: "Ocultar" }).click();
    await expect(pw(page).locator(".opt-desc")).toHaveText("Solo esta máquina la tiene.");
    await expect(pw(page)).not.toContainText(PASSWORD);
  });

  test("Copiar copies it through the app without showing it, and says Copiado for a moment", async ({ app, page }) => {
    await openWindowsTab(app, page, "win10");
    await pw(page).getByRole("button", { name: "Copiar" }).click();
    await app.sent("ps:Get-GpuVMGuestPassword", { Name: "win10" });
    expect((await app.sent("copy_secret")).args).toEqual({ text: PASSWORD });
    await expect(pw(page).getByRole("button", { name: "Copiado" })).toBeVisible();
    await expect(pw(page)).not.toContainText(PASSWORD);
    await app.tick(2_000);
    await expect(pw(page).getByRole("button", { name: "Copiar" })).toBeVisible();
  });

  test("Nueva contraseña changes it with the Reset-GpuVMGuestPassword job", async ({ app, page }) => {
    await openWindowsTab(app, page, "win10", { jobs: "hold" });
    await pw(page).getByRole("button", { name: "Nueva contraseña" }).click();
    expect((await app.sent("job:Reset-GpuVMGuestPassword")).args).toEqual({ Name: "win10" });
    await app.jobProgress("Reset-GpuVMGuestPassword", "Changing the Windows password");
    await expect(pw(page).getByRole("button", { name: "Cambiando la contraseña de Windows" })).toBeDisabled();
    await app.finishJob("Reset-GpuVMGuestPassword");
    await pw(page).getByRole("button", { name: "Mostrar" }).click();
    await expect(pw(page).locator(".opt-desc")).toHaveText("newpassword0000000000000000000000");
  });

  test("an Off machine can't get a new password until it starts", async ({ app, page }) => {
    await openWindowsTab(app, page, "win11-pruebas");
    await expect(pw(page).getByRole("button", { name: "Nueva contraseña" })).toBeDisabled();
    await expect(pw(page).getByRole("button", { name: "Nueva contraseña" })).toHaveAttribute("title", "Enciende la máquina para cambiarla");
  });

  test("a new password the machine refuses shows why", async ({ app, page }) => {
    app.allowError(/automatic sign-in/);
    await openWindowsTab(app, page, "win10", { jobs: "hold" });
    await pw(page).getByRole("button", { name: "Nueva contraseña" }).click();
    await app.sent("job:Reset-GpuVMGuestPassword", { Name: "win10" });
    await app.finishJob("Reset-GpuVMGuestPassword", { ok: false, error: "The machine's automatic sign-in couldn't take the new password: access denied" });
    await expect(page.locator(".toast.error")).toHaveText("El inicio de sesión automático de la máquina no pudo tomar la contraseña nueva: access denied");
    await expect(pw(page).getByRole("button", { name: "Nueva contraseña" })).toBeEnabled();
  });

  test("a password that can't be read shows why in its row, for Mostrar and for Copiar", async ({ app, page }) => {
    app.allowError(/The VM 'win10' doesn't exist|Turn off the VM 'win10'/);
    await openWindowsTab(app, page, "win10");
    await app.fail("ps:Get-GpuVMGuestPassword", "The VM 'win10' doesn't exist.");
    await pw(page).getByRole("button", { name: "Mostrar" }).click();
    await expect(pw(page).locator(".opt-desc")).toHaveText("No existe la VM 'win10'.");
    await app.fail("ps:Get-GpuVMGuestPassword", "Turn off the VM 'win10' before repairing it.");
    await pw(page).getByRole("button", { name: "Copiar" }).click();
    await expect(pw(page).locator(".opt-desc")).toHaveText("Apaga la VM 'win10' antes de repararla.");
    expect(await app.count("copy_secret")).toBe(0);
  });

  test("a copy that fails shows why in its row", async ({ app, page }) => {
    app.allowError(/It couldn't be copied/);
    await openWindowsTab(app, page, "win10");
    await app.fail("copy_secret", "It couldn't be copied.");
    await pw(page).getByRole("button", { name: "Copiar" }).click();
    await expect(pw(page).locator(".opt-desc")).toHaveText("No se pudo copiar.");
    await expect(pw(page).getByRole("button", { name: "Copiar" })).toBeVisible();
  });

  test("the saved password is updated with the one set inside the machine", async ({ app, page }) => {
    await openWindowsTab(app, page, "win10");
    await pw(page).getByRole("button", { name: "Actualizar la contraseña guardada" }).click();
    const field = pw(page).getByRole("textbox", { name: "Contraseña puesta dentro de la máquina" });
    await expect(pw(page).getByRole("button", { name: "Guardar" })).toBeDisabled();
    await field.fill("Secreta-123");
    await pw(page).getByRole("button", { name: "Guardar" }).click();
    expect((await app.sent("ps:Set-GpuVMGuestCredential")).args).toEqual({ Name: "win10", Credential: { user: "gpuvm", password: "Secreta-123" } });
    await expect(field).toHaveCount(0);
  });

  test("a machine without its password saved asks for it, and the Windows section appears once saved", async ({ app, page }) => {
    const vms = defaultWorld().vms;
    vms[1].guestCredential = false;
    await app.open({ world: { vms } });
    await page.locator("aside.side").getByRole("button", { name: /^win11-pruebas( |$)/ }).click();
    await expect(page.getByRole("tab", { name: "Windows" })).toHaveCount(0);
    const notice = page.locator(".notice.info");
    await expect(notice).toContainText("Guarda la contraseña de Windows de esta máquina para que GpuVM corrija problemas dentro de ella sin preguntarte.");
    await expect(notice).toContainText("Usuario: gpuvm");
    await notice.getByRole("button", { name: "Guardar" }).click();
    await expect(notice.locator(".error-text")).toHaveText("Escribe la contraseña");
    expect(await app.count("ps:Set-GpuVMGuestCredential")).toBe(0);
    await notice.getByRole("textbox", { name: "Contraseña de Windows" }).fill("mi-clave");
    await notice.getByRole("button", { name: "Guardar" }).click();
    expect((await app.sent("ps:Set-GpuVMGuestCredential")).args).toEqual({ Name: "win11-pruebas", Credential: { user: "gpuvm", password: "mi-clave" } });
    await expect(notice).toHaveCount(0);
    await expect(page.getByRole("tab", { name: "Windows" })).toBeVisible();
  });
});

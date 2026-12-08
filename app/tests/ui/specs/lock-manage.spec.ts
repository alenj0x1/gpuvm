import type { Page } from "@playwright/test";
import { test, expect } from "../support/gpuvm";
import { defaultWorld } from "../fake/world";

// A machine whose lock is open: its Máquina tab can lock it now, change the password (lock_ps Set-GpuVMLockPassword),
// remove the lock (job Disable-GpuVMLock) and export the captures kept in its encrypted disk (Export-GpuVMCapture).
const PASSWORD = "Montaña-2026!";
const KEY = defaultWorld().lock.nextRecoveryKey;
const lockOf = (vms: string[]) => ({ ...defaultWorld().lock, passwords: Object.fromEntries(vms.map((v) => [v, PASSWORD])), recoveryKeys: Object.fromEntries(vms.map((v) => [v, KEY])), open: vms });
const open = (vms: string[]) => ({ lock: lockOf(vms) });

async function machineTab(page: Page, vm: string) {
  await page.locator(`aside button[data-vm="${vm}"]`).click();
  await page.getByRole("tab", { name: "Máquina" }).click();
  await expect(page.locator(".opt-row").filter({ hasText: "Bloqueo con contraseña" })).toBeVisible();
}
const row = (page: Page, title: string) => page.locator(".opt-row").filter({ has: page.locator(".opt-title", { hasText: new RegExp(`^${title}$`) }) });

test.describe("a machine with its lock open", () => {
  test("says when it locks and what stays outside the encryption", async ({ app, page }) => {
    await app.open({ world: open(["win11-pruebas"]) });
    await machineTab(page, "win11-pruebas");
    await app.sent("lock_ps:Get-GpuVMLockStatus", { Name: "win11-pruebas" });
    await expect(row(page, "Bloqueo con contraseña").locator(".opt-desc")).toHaveText("Desbloqueada. Se bloquea al apagarla, al cerrar GpuVM y tras 30 min sin uso.");
    await expect(row(page, "Contraseña").locator(".opt-desc")).toHaveText("Pide la actual o la clave de recuperación.");
    await expect(row(page, "Fuera del cifrado").locator(".opt-desc")).toHaveText("Los archivos que aceptas en Descargas, en la carpeta GpuVM, no se cifran.");
    await expect(row(page, "Quitar el bloqueo").getByRole("button", { name: "Quitar el bloqueo" })).toBeEnabled();
  });

  test("its shared disks are named as outside the encryption", async ({ app, page }) => {
    const disk = (name: string) => ({ ...defaultWorld().shared[0], name, purpose: "general" as const, vm: "win11-pruebas", vmRunning: false });
    await app.open({ world: { lock: { ...lockOf(["win11-pruebas"]), idleMinutes: 0 }, shared: [...defaultWorld().shared, disk("Datos"), disk("Juegos")] } });
    await machineTab(page, "win11-pruebas");
    await expect(row(page, "Fuera del cifrado").locator(".opt-desc")).toHaveText("Sus discos compartidos (Datos, Juegos) y los archivos que aceptas en Descargas, en la carpeta GpuVM, no se cifran.");
    await expect(row(page, "Bloqueo con contraseña").locator(".opt-desc")).toHaveText("Desbloqueada. Se bloquea al apagarla y al cerrar GpuVM.");
  });

  test("Lock now locks it and its page asks for the password", async ({ app, page }) => {
    await app.open({ world: open(["win11-pruebas"]) });
    await machineTab(page, "win11-pruebas");
    await row(page, "Bloqueo con contraseña").getByRole("button", { name: "Bloquear ahora" }).click();
    await app.sent("lock_ps:Lock-GpuVM", { Name: "win11-pruebas" });
    await expect(page.getByRole("heading", { level: 1, name: "win11-pruebas está bloqueada" })).toBeVisible();
    await app.sent("forget_locked_machine", { vm: "win11-pruebas" });
  });

  test("a running machine shuts down to lock, and its lock can't be removed until it's off", async ({ app, page }) => {
    await app.open({ world: open(["win10"]) });
    await machineTab(page, "win10");
    await expect(row(page, "Bloqueo con contraseña").getByRole("button", { name: "Apagar y bloquear" })).toBeEnabled();
    const remove = row(page, "Quitar el bloqueo").getByRole("button", { name: "Quitar el bloqueo" });
    await expect(remove).toBeDisabled();
    await expect(remove).toHaveAttribute("title", "Apágala primero");
  });

  test("Change password asks for the current one and saves the new one", async ({ app, page }) => {
    await app.open({ world: open(["win11-pruebas"]) });
    await machineTab(page, "win11-pruebas");
    await row(page, "Contraseña").getByRole("button", { name: "Cambiar contraseña" }).click();
    const dialog = page.getByRole("dialog", { name: "Cambiar contraseña" });
    const save = dialog.getByRole("button", { name: "Cambiar contraseña" });
    await dialog.getByLabel("Contraseña actual").fill(PASSWORD);
    await expect(save).toBeDisabled();
    await dialog.getByLabel("Nueva contraseña", { exact: true }).fill("Otra-clave-2027");
    await dialog.getByLabel("Repite la nueva contraseña").fill("Otra-clave-2027");
    await save.click();
    await app.sent("lock_ps:Set-GpuVMLockPassword", { Name: "win11-pruebas", Password: PASSWORD, NewPassword: "Otra-clave-2027" });
    await expect(dialog).toHaveCount(0);
    expect(await app.world((w) => w.lock.passwords["win11-pruebas"])).toBe("Otra-clave-2027");
  });

  test("a wrong current password says so and keeps the dialog", async ({ app, page }) => {
    await app.open({ world: open(["win11-pruebas"]) });
    await machineTab(page, "win11-pruebas");
    await row(page, "Contraseña").getByRole("button", { name: "Cambiar contraseña" }).click();
    const dialog = page.getByRole("dialog", { name: "Cambiar contraseña" });
    await dialog.getByLabel("Contraseña actual").fill("not-it");
    await dialog.getByLabel("Nueva contraseña", { exact: true }).fill("Otra-clave-2027");
    await dialog.getByLabel("Repite la nueva contraseña").fill("Otra-clave-2027");
    await dialog.getByRole("button", { name: "Cambiar contraseña" }).click();
    await expect(dialog.locator(".error-text")).toHaveText("Contraseña incorrecta");
    await dialog.getByLabel("Contraseña actual").fill("not-it-either");
    await expect(dialog.locator(".error-text")).toHaveCount(0);
  });

  test("the recovery key can stand in for the current password", async ({ app, page }) => {
    await app.open({ world: open(["win11-pruebas"]) });
    await machineTab(page, "win11-pruebas");
    await row(page, "Contraseña").getByRole("button", { name: "Cambiar contraseña" }).click();
    const dialog = page.getByRole("dialog", { name: "Cambiar contraseña" });
    await dialog.getByRole("button", { name: "Usar la clave de recuperación" }).click();
    await dialog.getByLabel("Clave de recuperación").fill(KEY.replace(/-/g, ""));
    await dialog.getByLabel("Nueva contraseña", { exact: true }).fill("Otra-clave-2027");
    await dialog.getByLabel("Repite la nueva contraseña").fill("Otra-clave-2027");
    await dialog.getByRole("button", { name: "Cambiar contraseña" }).click();
    const sent = await app.sent("lock_ps:Set-GpuVMLockPassword", { Name: "win11-pruebas", RecoveryKey: KEY, NewPassword: "Otra-clave-2027" });
    expect(sent.args).not.toHaveProperty("Password");
    await expect(dialog).toHaveCount(0);
    expect(await app.world((w) => w.lock.passwords["win11-pruebas"])).toBe("Otra-clave-2027");
  });

  test("too many tries make the change wait, counting down", async ({ app, page }) => {
    await app.open({ world: open(["win11-pruebas"]) });
    await machineTab(page, "win11-pruebas");
    await row(page, "Contraseña").getByRole("button", { name: "Cambiar contraseña" }).click();
    const dialog = page.getByRole("dialog", { name: "Cambiar contraseña" });
    await dialog.getByLabel("Contraseña actual").fill("again");
    await dialog.getByLabel("Nueva contraseña", { exact: true }).fill("Otra-clave-2027");
    await dialog.getByLabel("Repite la nueva contraseña").fill("Otra-clave-2027");
    await app.change((w) => { w.lock.waits["win11-pruebas"] = 30_000; });
    await dialog.getByRole("button", { name: "Cambiar contraseña" }).click();
    await expect(dialog.locator(".error-text")).toHaveText(/^Demasiados intentos\. Vuelve a intentarlo en (30|29) s$/);
    await expect(dialog.getByRole("button", { name: "Cambiar contraseña" })).toBeDisabled();
    await app.tick(31_000);
    await expect(dialog.locator(".error-text")).toHaveCount(0);
    await expect(dialog.getByRole("button", { name: "Cambiar contraseña" })).toBeEnabled();
  });

  test("Remove the lock decrypts it with the password, showing the job's steps", async ({ app, page }) => {
    await app.open({ world: open(["win11-pruebas"]), jobs: "hold" });
    await machineTab(page, "win11-pruebas");
    await row(page, "Quitar el bloqueo").getByRole("button", { name: "Quitar el bloqueo" }).click();
    const dialog = page.getByRole("dialog", { name: "Quitar el bloqueo" });
    await expect(dialog).toContainText("El disco de win11-pruebas deja de estar cifrado en este equipo y se abre sin contraseña.");
    await dialog.getByLabel("Contraseña actual").fill(PASSWORD);
    await dialog.getByRole("button", { name: "Quitar el bloqueo" }).click();
    await app.sent("job:Disable-GpuVMLock", { Name: "win11-pruebas", Password: PASSWORD });
    await expect(dialog.getByRole("button", { name: "Descifrando" })).toBeDisabled();
    await expect(dialog.getByRole("button", { name: "Cancelar" })).toBeDisabled();
    await app.finishJob("Disable-GpuVMLock");
    await expect(dialog).toHaveCount(0);
    expect(await app.world((w) => w.lock.passwords)).toEqual({});
    await expect(row(page, "Bloquear con contraseña").getByRole("button", { name: "Bloquear con contraseña" })).toBeEnabled();
  });

  test("a damaged lock says it can't be read", async ({ app, page }) => {
    await app.open();
    await app.answer("lock_ps:Get-GpuVMLockStatus", { ok: true, data: [{ edition: { supported: true, product: "Windows 11 Pro", reason: null }, settings: { idleMinutes: 30, minPasswordChars: 8 },
      machines: [{ name: "win11-pruebas", state: "damaged" }], wipe: { running: false } }] }, false);
    await page.locator('aside button[data-vm="win11-pruebas"]').click();
    await page.getByRole("tab", { name: "Máquina" }).click();
    await expect(row(page, "Bloqueo con contraseña").locator(".opt-desc")).toHaveText("Su bloqueo no se puede leer. Usa su clave de recuperación o elimina la máquina.");
    await expect(page.getByRole("button", { name: "Cambiar contraseña" })).toHaveCount(0);
  });
});

test.describe("the captures kept in its encrypted disk", () => {
  const at = Date.UTC(2026, 11, 5, 15, 30);
  const caps = (n: number) => Array.from({ length: n }, (_, i) => ({ file: `captura-${i + 1}.png`, at, bytes: 2_400_000 }));
  const withCaptures = (list: { file: string; at: number; bytes: number }[], pcFiles: string[] = []) =>
    ({ lock: { ...lockOf(["win11-pruebas"]), captures: { "win11-pruebas": list }, pcFiles } });

  test("none yet: the row says where they'd be kept", async ({ app, page }) => {
    await app.open({ world: open(["win11-pruebas"]) });
    await machineTab(page, "win11-pruebas");
    await app.sent("lock_ps:Get-GpuVMCapture", { Name: "win11-pruebas" });
    await expect(row(page, "Capturas").locator(".opt-desc")).toHaveText("Sus capturas y grabaciones se guardan en su disco cifrado.");
  });

  test("Export copies one to the folder the person picks", async ({ app, page }) => {
    await app.open({ world: withCaptures([{ file: "grabacion.mp4", at, bytes: 91_600_000 }, ...caps(1)]) });
    await machineTab(page, "win11-pruebas");
    await expect(row(page, "Capturas").locator(".opt-desc")).toHaveText("Se guardan en su disco cifrado. Al exportar una, queda una copia en este equipo.");
    const rec = row(page, "grabacion.mp4");
    await expect(rec.locator(".opt-desc")).toContainText("91,6 MB");
    await app.answer("plugin:dialog|open", "D:\\Exportadas");
    await rec.getByRole("button", { name: "Exportar" }).click();
    await app.sent("lock_ps:Export-GpuVMCapture", { Name: "win11-pruebas", File: "grabacion.mp4", Destination: "D:\\Exportadas" });
    await expect(rec.getByRole("button", { name: "Exportada" })).toBeVisible();
    expect(await app.world((w) => w.lock.pcFiles)).toEqual(["D:\\Exportadas\\grabacion.mp4"]);
    await expect(row(page, "captura-1.png").getByRole("button", { name: "Exportar" })).toBeEnabled();
  });

  test("closing the folder picker exports nothing", async ({ app, page }) => {
    await app.open({ world: withCaptures(caps(1)) });
    await machineTab(page, "win11-pruebas");
    await app.answer("plugin:dialog|open", null);
    await row(page, "captura-1.png").getByRole("button", { name: "Exportar" }).click();
    await app.sent("plugin:dialog|open");
    await expect(row(page, "captura-1.png").getByRole("button", { name: "Exportar" })).toBeEnabled();
    expect(await app.count("lock_ps:Export-GpuVMCapture")).toBe(0);
  });

  test("a file already in that folder is said on its row", async ({ app, page }) => {
    await app.open({ world: withCaptures(caps(1), ["D:\\Exportadas\\captura-1.png"]) });
    await machineTab(page, "win11-pruebas");
    await app.answer("plugin:dialog|open", "D:\\Exportadas");
    await row(page, "captura-1.png").getByRole("button", { name: "Exportar" }).click();
    await expect(row(page, "captura-1.png").locator(".opt-desc.error")).toHaveText("Ya hay un archivo con ese nombre en esa carpeta");
  });

  test("past six, the rest are behind Ver todas", async ({ app, page }) => {
    await app.open({ world: withCaptures(caps(8)) });
    await machineTab(page, "win11-pruebas");
    await expect(page.locator(".opt-title", { hasText: /^captura-\d\.png$/ })).toHaveCount(6);
    await page.getByRole("button", { name: "Ver todas" }).click();
    await expect(page.locator(".opt-title", { hasText: /^captura-\d\.png$/ })).toHaveCount(8);
    await page.getByRole("button", { name: "Ver menos" }).click();
    await expect(page.locator(".opt-title", { hasText: /^captura-\d\.png$/ })).toHaveCount(6);
  });
});

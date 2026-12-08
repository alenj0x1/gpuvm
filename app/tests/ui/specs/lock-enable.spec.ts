import type { Page } from "@playwright/test";
import { test, expect } from "../support/gpuvm";
import { defaultWorld } from "../fake/world";

// Locking a machine with a password: the dialog checks the new password, Enable-GpuVMLock runs as a job with its
// steps, and the recovery key is shown once, then the free space can be wiped (Start-GpuVMWipeFreeSpace).
const PASSWORD = "Montaña-2026!";
const KEY = defaultWorld().lock.nextRecoveryKey;

async function openLockDialog(page: Page, vm: string) {
  await page.locator(`aside button[data-vm="${vm}"]`).click();
  await page.getByRole("tab", { name: "Máquina" }).click();
  await page.locator(".opt-row").filter({ hasText: "Cifra su disco, sus capturas y sus ajustes." }).getByRole("button", { name: "Bloquear con contraseña" }).click();
  const dialog = page.getByRole("dialog", { name: "Bloquear con contraseña" });
  await expect(dialog).toBeVisible();
  return dialog;
}

test.describe("locking a machine with a password", () => {
  test("the password has to be long enough and repeated the same; the meter says how strong it is", async ({ app, page }) => {
    await app.open();
    const dialog = await openLockDialog(page, "win11-pruebas");
    await expect(dialog).toContainText("El disco, las capturas y los ajustes de win11-pruebas quedan cifrados en este equipo.");
    await expect(dialog).not.toContainText("La máquina se apaga para cifrarla");
    const lock = dialog.getByRole("button", { name: "Bloquear", exact: true });
    await dialog.getByLabel("Contraseña", { exact: true }).fill("abc");
    await expect(dialog.getByText("Mínimo 8 caracteres")).toBeVisible();
    await expect(dialog.locator(".lock-meter-label")).toHaveText("Débil");
    await dialog.getByLabel("Contraseña", { exact: true }).fill(PASSWORD);
    await expect(dialog.locator(".lock-meter-label")).toHaveText("Fuerte");
    await dialog.getByLabel("Repite la contraseña").fill("Montaña-2026");
    await expect(dialog.getByText("Las contraseñas no coinciden")).toBeVisible();
    await expect(lock).toBeDisabled();
    await dialog.getByLabel("Repite la contraseña").fill(PASSWORD);
    await expect(lock).toBeEnabled();
    await dialog.getByRole("button", { name: "Cancelar" }).click();
    await expect(dialog).toHaveCount(0);
    expect(await app.count("job:Enable-GpuVMLock")).toBe(0);
  });

  test("Lock encrypts it, showing the job's steps, then shows the recovery key once", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    const dialog = await openLockDialog(page, "win11-pruebas");
    await dialog.getByLabel("Contraseña", { exact: true }).fill(PASSWORD);
    await dialog.getByLabel("Repite la contraseña").fill(PASSWORD);
    await dialog.getByRole("button", { name: "Bloquear", exact: true }).click();
    const sent = await app.sent("job:Enable-GpuVMLock", { Name: "win11-pruebas", Password: PASSWORD, ShutdownIfRunning: true });
    expect(String(sent.args.Icon)).toMatch(/^variant-\d+$/);
    await expect(dialog.getByRole("button", { name: "Cifrando" })).toBeDisabled();
    await expect(dialog.getByRole("button", { name: "Cancelar" })).toBeDisabled();
    await app.finishJob("Enable-GpuVMLock");
    const keyDialog = page.getByRole("dialog", { name: "Clave de recuperación" });
    await expect(keyDialog).toContainText("Se muestra una sola vez");
    await expect(keyDialog.locator(".lock-key span")).toHaveText(KEY.split("-"));
    expect(await app.world((w) => ({ password: w.lock.passwords["win11-pruebas"], open: w.lock.open }))).toEqual({ password: PASSWORD, open: [] });
    await keyDialog.getByRole("button", { name: "Ya la guardé" }).click();
    await expect(page.getByRole("dialog", { name: "Borrar espacio libre" })).toBeVisible();
  });

  test("Save writes the recovery key to the file the person picks", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    const dialog = await openLockDialog(page, "win11-pruebas");
    await dialog.getByLabel("Contraseña", { exact: true }).fill(PASSWORD);
    await dialog.getByLabel("Repite la contraseña").fill(PASSWORD);
    await dialog.getByRole("button", { name: "Bloquear", exact: true }).click();
    await app.sent("job:Enable-GpuVMLock");
    await app.finishJob("Enable-GpuVMLock");
    const keyDialog = page.getByRole("dialog", { name: "Clave de recuperación" });
    const path = "C:\\Users\\you\\Documents\\win11-pruebas-clave-de-recuperacion.txt";
    await app.answer("plugin:dialog|save", path);
    await keyDialog.getByRole("button", { name: "Guardar" }).click();
    await app.sent("lock_save_key", { path, name: "win11-pruebas", key: KEY });
    await expect(keyDialog).toContainText("Guardada en win11-pruebas-clave-de-recuperacion.txt");
  });

  test("after the key, it offers to wipe the free space; the wipe shows its passes and can be stopped", async ({ app, page }) => {
    await app.open({ jobs: "hold", world: { lock: { ...defaultWorld().lock, drive: "D:" } } });
    const dialog = await openLockDialog(page, "win11-pruebas");
    await dialog.getByLabel("Contraseña", { exact: true }).fill(PASSWORD);
    await dialog.getByLabel("Repite la contraseña").fill(PASSWORD);
    await dialog.getByRole("button", { name: "Bloquear", exact: true }).click();
    await app.sent("job:Enable-GpuVMLock");
    await app.finishJob("Enable-GpuVMLock");
    await page.getByRole("dialog", { name: "Clave de recuperación" }).getByRole("button", { name: "Ya la guardé" }).click();
    const wipe = page.getByRole("dialog", { name: "Borrar espacio libre" });
    await expect(wipe).toContainText("Espacio libre de D:");
    await expect(wipe).toContainText("Tres pasadas sobre el espacio libre.");
    await app.answer("lock_ps:Start-GpuVMWipeFreeSpace", { ok: true, data: [{ running: true, drive: "D:", phase: 1, phases: 3, percent: 12.6 }] });
    await app.answer("lock_ps:Get-GpuVMWipeFreeSpace", { ok: true, data: [{ running: true, drive: "D:", phase: 2, phases: 3, percent: 47 }] });
    await wipe.getByRole("button", { name: "Borrar espacio libre" }).click();
    await app.sent("lock_ps:Start-GpuVMWipeFreeSpace", { Drive: "D:" });
    await expect(wipe.getByRole("status")).toHaveText("Borrando 12 %");
    await app.tick(1_000);
    await expect(wipe.getByRole("status")).toHaveText("Borrando 47 %");
    await expect(wipe).toContainText("Pasada 2 de 3.");
    await app.answer("lock_ps:Stop-GpuVMWipeFreeSpace", { ok: true, data: [{ running: false, drive: "D:", stopped: true }] });
    await wipe.getByRole("button", { name: "Cancelar" }).click();
    await app.sent("lock_ps:Stop-GpuVMWipeFreeSpace");
    await expect(wipe).toContainText("Detenido. Puedes borrarlo de nuevo más adelante.");
    await wipe.getByRole("button", { name: "Ahora no" }).click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
  });

  test("a wipe that ends says the old files can't be recovered", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    const dialog = await openLockDialog(page, "win11-pruebas");
    await dialog.getByLabel("Contraseña", { exact: true }).fill(PASSWORD);
    await dialog.getByLabel("Repite la contraseña").fill(PASSWORD);
    await dialog.getByRole("button", { name: "Bloquear", exact: true }).click();
    await app.sent("job:Enable-GpuVMLock");
    await app.finishJob("Enable-GpuVMLock");
    await page.getByRole("button", { name: "Ya la guardé" }).click();
    const wipe = page.getByRole("dialog", { name: "Borrar espacio libre" });
    await wipe.getByRole("button", { name: "Borrar espacio libre" }).click();
    await app.sent("lock_ps:Start-GpuVMWipeFreeSpace", { Drive: "C:" });
    await expect(wipe).toContainText("Borrado. Los archivos de antes ya no se pueden recuperar.");
    await wipe.getByRole("button", { name: "Listo" }).click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
  });

  test("a running machine is told it shuts down to be encrypted", async ({ app, page }) => {
    await app.open();
    const dialog = await openLockDialog(page, "win10");
    await expect(dialog).toContainText("La máquina se apaga para cifrarla");
  });

  test("a lock that fails says why and keeps the dialog", async ({ app, page }) => {
    app.allowError(/Not enough free space/);
    await app.open({ jobs: "hold" });
    const dialog = await openLockDialog(page, "win11-pruebas");
    await dialog.getByLabel("Contraseña", { exact: true }).fill(PASSWORD);
    await dialog.getByLabel("Repite la contraseña").fill(PASSWORD);
    await dialog.getByRole("button", { name: "Bloquear", exact: true }).click();
    await app.sent("job:Enable-GpuVMLock");
    await app.finishJob("Enable-GpuVMLock", { ok: false, error: "Not enough free space: 61.4 GB needed, 20.0 GB free.", code: "no_space" });
    await expect(dialog.locator(".error-text")).toHaveText("No hay espacio libre suficiente en el disco del equipo para cifrarla");
    await expect(dialog.getByRole("button", { name: "Bloquear", exact: true })).toBeEnabled();
    await expect(dialog.getByLabel("Contraseña", { exact: true })).toHaveValue(PASSWORD);
  });

  test("on a Windows edition without BitLocker the lock can't be turned on and says why", async ({ app, page }) => {
    await app.open({ world: { lock: { ...defaultWorld().lock, supported: false } } });
    await page.locator('aside button[data-vm="win11-pruebas"]').click();
    const row = page.locator(".opt-row.lock-unsupported");
    await expect(row.getByRole("button", { name: "Bloquear con contraseña" })).toBeDisabled();
    await expect(row.locator(".opt-desc")).not.toBeEmpty();
  });
});

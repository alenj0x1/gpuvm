import type { Page } from "@playwright/test";
import { test, expect } from "../support/gpuvm";
import { defaultWorld } from "../fake/world";

// A machine with a password lock that is closed: the overview gives only its name, its page asks for the password
// or the 48-digit recovery key (lock_ps Unlock-GpuVM), and the app forgets what it kept of it.
const VM = "win11-pruebas";
const PASSWORD = "Montaña-2026!";
const locked = { lock: { ...defaultWorld().lock, passwords: { [VM]: PASSWORD } } };
// A well-formed recovery key that isn't this machine's.
const KEY = defaultWorld().lock.nextRecoveryKey;

async function openLocked(page: Page) {
  await page.locator(`aside button[data-vm="${VM}"]`).click();
  await expect(page.getByRole("heading", { level: 1, name: `${VM} está bloqueada` })).toBeVisible();
}

test.describe("a locked machine", () => {
  test("shows as locked, and the app forgets what it kept of it", async ({ app, page }) => {
    await app.open({ world: locked });
    await app.sent("forget_locked_machine", { vm: VM });
    await expect(page.locator(`aside button[data-vm="${VM}"]`)).toContainText("Bloqueada");
    await openLocked(page);
    await expect(page.getByText("Su disco y todo lo suyo están cifrados")).toBeVisible();
    await app.sent("lock_ps:Get-GpuVMLockStatus", { Name: VM });
    await expect(page.getByRole("button", { name: "Desbloquear" })).toBeDisabled();
  });

  test("a wrong password says so and the machine stays locked", async ({ app, page }) => {
    await app.open({ world: locked });
    await openLocked(page);
    await page.getByLabel("Contraseña").fill("not-the-password");
    await page.getByRole("button", { name: "Desbloquear" }).click();
    await app.sent("lock_ps:Unlock-GpuVM", { Name: VM, Password: "not-the-password" });
    await expect(page.getByRole("status").filter({ hasText: "Contraseña incorrecta" })).toBeVisible();
    await expect(page.getByRole("heading", { level: 1, name: `${VM} está bloqueada` })).toBeVisible();
  });

  test("the right password unlocks it and its page opens", async ({ app, page }) => {
    await app.open({ world: locked });
    await openLocked(page);
    await page.getByLabel("Contraseña").fill(PASSWORD);
    await page.getByLabel("Contraseña").press("Enter");
    await app.sent("lock_ps:Unlock-GpuVM", { Name: VM, Password: PASSWORD });
    await expect(page.getByRole("heading", { level: 1, name: VM })).toBeVisible();
    await expect(page.getByRole("tab", { name: "Máquina" })).toBeVisible();
  });

  test("the recovery key is typed in groups and sent once it has its 48 digits", async ({ app, page }) => {
    await app.open({ world: locked });
    await openLocked(page);
    await page.getByRole("button", { name: "Usar la clave de recuperación" }).click();
    const input = page.getByLabel("Clave de recuperación");
    await input.fill("123456 2345");
    await expect(input).toHaveValue("123456-2345");
    await expect(page.getByRole("button", { name: "Desbloquear" })).toBeDisabled();
    await input.fill(KEY.replace(/-/g, ""));
    await expect(input).toHaveValue(KEY);
    await page.getByRole("button", { name: "Desbloquear" }).click();
    await app.sent("lock_ps:Unlock-GpuVM", { Name: VM, RecoveryKey: KEY });
    expect((await app.sent("lock_ps:Unlock-GpuVM")).args).not.toHaveProperty("Password");
    await expect(page.getByRole("status").filter({ hasText: "Esa clave de recuperación no es de esta máquina" })).toBeVisible();
    await page.getByRole("button", { name: "Usar la contraseña" }).click();
    await expect(page.getByLabel("Contraseña")).toHaveValue("");
  });

  test("too many tries make it wait, counting down, before the next one", async ({ app, page }) => {
    await app.open({ world: locked });
    await openLocked(page);
    // The service starts counting a wait after the page read the lock's status.
    await app.sent("lock_ps:Get-GpuVMLockStatus", { Name: VM });
    await app.change((w) => { w.lock.waits["win11-pruebas"] = 30_000; });
    await page.getByLabel("Contraseña").fill("again");
    await page.getByRole("button", { name: "Desbloquear" }).click();
    const message = page.getByRole("status").filter({ hasText: "Demasiados intentos" });
    await expect(message).toHaveText(/^Demasiados intentos\. Vuelve a intentarlo en (30|29) s$/);
    await expect(page.getByRole("button", { name: "Desbloquear" })).toBeDisabled();
    await app.tick(10_000);
    await expect(message).toHaveText(/en (20|19) s$/);
    await app.tick(21_000);
    await expect(page.getByRole("status").filter({ hasText: "Demasiados intentos" })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Desbloquear" })).toBeEnabled();
  });

  test("a wait the service already counts shows as the page opens", async ({ app, page }) => {
    await app.open({ world: { lock: { ...locked.lock, waits: { [VM]: 90_000 } } } });
    await openLocked(page);
    await expect(page.getByRole("status").filter({ hasText: "Demasiados intentos" })).toHaveText(/en 1:(30|29)$/);
  });

  test("it can be deleted with its disk, after confirming", async ({ app, page }) => {
    await app.open({ world: locked });
    await openLocked(page);
    await page.getByRole("button", { name: "Más opciones" }).click();
    await page.getByRole("menuitem", { name: "Eliminar máquina" }).click();
    const dialog = page.getByRole("dialog", { name: `Eliminar ${VM}` });
    await expect(dialog).toContainText("Está bloqueada, así que se elimina con su disco y todo lo suyo. Se pierde para siempre.");
    await dialog.getByRole("button", { name: "Eliminar" }).click();
    await app.sent("ps:Remove-GpuVM", { Name: VM, DeleteDisk: true, Confirm: false });
    await expect(page.locator(`aside button[data-vm="${VM}"]`)).toHaveCount(0);
  });
});

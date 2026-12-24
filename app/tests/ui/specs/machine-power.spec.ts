import type { Page } from "@playwright/test";
import { test, expect, type GpuVM } from "../support/gpuvm";
import type { FakeConfig } from "../fake/backend";
import { defaultWorld } from "../fake/world";

async function openMachine(app: GpuVM, page: Page, name: string, options: FakeConfig = {}) {
  await app.open(options);
  await sideRow(page, name).click();
  await expect(page.getByRole("tab", { name: "Máquina" })).toBeVisible();
  await expect(page.getByRole("heading", { level: 1, name })).toBeVisible();
}
const sideRow = (page: Page, name: string) => page.locator("aside.side").getByRole("button", { name: new RegExp(`^${name}( |$)`) });
const pill = (page: Page) => page.locator(".head .state-pill");
const menu = async (page: Page) => { await page.getByRole("button", { name: "Más opciones" }).click(); return page.getByRole("menu"); };

test.describe("power actions in Más opciones", () => {
  test("Apagar shuts the machine down with a job and the state turns Apagada", async ({ app, page }) => {
    await openMachine(app, page, "win10", { jobs: "hold" });
    await expect(pill(page)).toHaveText("Encendida");
    await (await menu(page)).getByRole("menuitem", { name: "Apagar", exact: true }).click();
    await app.sent("job:Invoke-GpuVMPower", { Name: "win10", Action: "Shutdown" });
    await expect(page.getByRole("status")).toHaveText("Apagando");
    await app.finishJob("Invoke-GpuVMPower");
    await expect(pill(page)).toHaveText("Apagada");
    await expect(page.getByRole("button", { name: "Encender y abrir" })).toBeVisible();
  });

  test("Forzar apagado asks a second click before it turns the machine off", async ({ app, page }) => {
    await openMachine(app, page, "win10");
    const items = await menu(page);
    await items.getByRole("menuitem", { name: "Forzar apagado" }).click();
    await expect(items.getByRole("menuitem", { name: "Forzar: se pierde lo no guardado" })).toBeVisible();
    expect(await app.count("ps:Invoke-GpuVMPower")).toBe(0);
    await expect(pill(page)).toHaveText("Encendida");
    await items.getByRole("menuitem", { name: "Forzar: se pierde lo no guardado" }).click();
    await app.sent("ps:Invoke-GpuVMPower", { Name: "win10", Action: "TurnOff" });
    await expect(pill(page)).toHaveText("Apagada");
  });

  test("a disposable forced off leaves the sidebar when the service deletes it", async ({ app, page }) => {
    const vms = defaultWorld().vms;
    vms[0].disposable = true;
    await openMachine(app, page, "win10", { world: { vms } });
    const items = await menu(page);
    await items.getByRole("menuitem", { name: "Forzar apagado" }).click();
    await items.getByRole("menuitem", { name: "Forzar: se pierde lo no guardado" }).click();
    await app.sent("ps:Invoke-GpuVMPower", { Name: "win10", Action: "TurnOff" });
    await app.change((w) => { w.vms = w.vms.filter((v) => v.name !== "win10"); });
    await app.tick(6_000);
    await expect(sideRow(page, "win10")).toHaveCount(0);
    await expect(page.getByRole("tab", { name: "Máquina" })).toHaveCount(0);
  });

  test("closing the menu forgets the first click of Forzar apagado", async ({ app, page }) => {
    await openMachine(app, page, "win10");
    await (await menu(page)).getByRole("menuitem", { name: "Forzar apagado" }).click();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("menu")).toHaveCount(0);
    await expect((await menu(page)).getByRole("menuitem", { name: "Forzar apagado" })).toBeVisible();
    expect(await app.count("ps:Invoke-GpuVMPower")).toBe(0);
  });

  test("Reiniciar sends Restart and the header says Reiniciando… until the service answers", async ({ app, page }) => {
    await openMachine(app, page, "win10");
    await app.hang("ps:Invoke-GpuVMPower");
    await (await menu(page)).getByRole("menuitem", { name: "Reiniciar" }).click();
    await app.sent("ps:Invoke-GpuVMPower", { Name: "win10", Action: "Restart" });
    await expect(page.getByRole("status")).toHaveText("Reiniciando…");
    await expect(page.getByRole("button", { name: "Abrir", exact: true })).toHaveCount(0);
  });

  test("Pausar pauses the machine, and Reanudar from the menu turns it back on", async ({ app, page }) => {
    await openMachine(app, page, "win10");
    await (await menu(page)).getByRole("menuitem", { name: "Pausar" }).click();
    await app.sent("ps:Invoke-GpuVMPower", { Name: "win10", Action: "Pause" });
    await expect(pill(page)).toHaveText("En pausa");
    await expect(page.getByRole("button", { name: "Reanudar" })).toBeVisible();
    const items = await menu(page);
    await expect(items.getByRole("menuitem", { name: "Pausar" })).toHaveCount(0);
    await items.getByRole("menuitem", { name: "Reanudar" }).click();
    await app.sent("ps:Invoke-GpuVMPower", { Name: "win10", Action: "Resume" });
    await expect(pill(page)).toHaveText("Encendida");
  });

  test("the Reanudar button of a paused machine resumes it", async ({ app, page }) => {
    await app.open();
    await app.change((w) => { w.vms[0].state = "Paused"; });
    await app.tick(2_000);
    await sideRow(page, "win10").click();
    await expect(pill(page)).toHaveText("En pausa");
    await page.getByRole("button", { name: "Reanudar" }).click();
    await app.sent("ps:Invoke-GpuVMPower", { Name: "win10", Action: "Resume" });
    await expect(pill(page)).toHaveText("Encendida");
  });

  test("an Off machine offers Encender sin abrir and no power actions", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas");
    const items = await menu(page);
    for (const name of ["Apagar", "Forzar apagado", "Reiniciar", "Pausar"]) await expect(items.getByRole("menuitem", { name, exact: true })).toHaveCount(0);
    await items.getByRole("menuitem", { name: "Encender sin abrir" }).click();
    await app.sent("ps:Invoke-GpuVMPower", { Name: "win11-pruebas", Action: "Start" });
    await expect(pill(page)).toHaveText("Encendida");
    expect(await app.count("job:Connect-GpuVM")).toBe(0);
  });

  for (const [item, action] of [["Pausar", "Pause"], ["Reiniciar", "Restart"]] as const) {
    test(`a failed ${item} shows why and the machine stays on`, async ({ app, page }) => {
      app.allowError(/vmcompute/);
      await openMachine(app, page, "win10");
      await app.fail("ps:Invoke-GpuVMPower", "The Host Compute Service (vmcompute) is missing; restart after turning on Virtual Machine Platform.");
      await (await menu(page)).getByRole("menuitem", { name: item }).click();
      await app.sent("ps:Invoke-GpuVMPower", { Name: "win10", Action: action });
      await expect(page.locator(".toast.error")).toContainText("Host Compute Service (vmcompute)");
      await expect(pill(page)).toHaveText("Encendida");
      await expect(page.getByRole("status")).toHaveCount(0);
    });
  }

  test("a failed shutdown job shows why and the machine stays on", async ({ app, page }) => {
    app.allowError(/Turn off the VM/);
    await openMachine(app, page, "win10", { jobs: "hold" });
    await (await menu(page)).getByRole("menuitem", { name: "Apagar", exact: true }).click();
    await app.sent("job:Invoke-GpuVMPower", { Name: "win10", Action: "Shutdown" });
    await app.finishJob("Invoke-GpuVMPower", { ok: false, error: "Turn off the VM 'win10' before syncing the driver." });
    await expect(page.locator(".toast.error")).toHaveText("Apaga la VM 'win10' antes de sincronizar el driver.");
    await expect(pill(page)).toHaveText("Encendida");
  });
});

test.describe("rename", () => {
  const openRename = async (app: GpuVM, page: Page, options: FakeConfig = {}) => {
    await openMachine(app, page, "win11-pruebas", options);
    await (await menu(page)).getByRole("menuitem", { name: "Cambiar nombre" }).click();
    return page.getByRole("dialog", { name: "Cambiar el nombre de win11-pruebas" });
  };

  test("a running machine has no Cambiar nombre", async ({ app, page }) => {
    await openMachine(app, page, "win10");
    await expect((await menu(page)).getByRole("menuitem", { name: "Cambiar nombre" })).toHaveCount(0);
  });

  test("each wrong name says why and the button stays off", async ({ app, page }) => {
    const dialog = await openRename(app, page);
    const field = dialog.getByRole("textbox", { name: "Nombre" });
    const button = dialog.getByRole("button", { name: "Cambiar nombre" });
    await expect(field).toHaveValue("win11-pruebas");
    await expect(button).toBeDisabled();
    const cases: [string, string][] = [
      ["", "Escribe un nombre"],
      ["mi maquina", "Usa letras, números o guiones, sin espacios"],
      ["nombre.raro", "Usa letras, números o guiones, sin espacios"],
      ["a".repeat(41), "Hasta 40 caracteres"],
      ["WIN10", "Ya hay una máquina con ese nombre"],
    ];
    for (const [name, message] of cases) {
      await field.fill(name);
      await expect(dialog.locator(".error-text")).toHaveText(message);
      await expect(button).toBeDisabled();
    }
    await field.fill("  pruebas-2  ");
    await expect(dialog.locator(".error-text")).toHaveCount(0);
    await expect(button).toBeEnabled();
    expect(await app.count("job:Rename-GpuVM")).toBe(0);
  });

  test("a good name renames the machine: the job, then the new name in the header and the sidebar", async ({ app, page }) => {
    const dialog = await openRename(app, page, { jobs: "hold" });
    await dialog.getByRole("textbox", { name: "Nombre" }).fill("pruebas-2");
    await dialog.getByRole("button", { name: "Cambiar nombre" }).click();
    await expect(dialog).toHaveCount(0);
    const call = await app.sent("job:Rename-GpuVM");
    expect(call.args).toEqual({ Name: "win11-pruebas", NewName: "pruebas-2", Confirm: false });
    await app.finishJob("Rename-GpuVM");
    await expect(page.getByRole("heading", { level: 1, name: "pruebas-2" })).toBeVisible();
    await expect(sideRow(page, "pruebas-2")).toHaveClass(/active/);
    await expect(sideRow(page, "win11-pruebas")).toHaveCount(0);
  });

  test("Cancelar and Escape rename nothing", async ({ app, page }) => {
    let dialog = await openRename(app, page);
    await dialog.getByRole("textbox", { name: "Nombre" }).fill("otro");
    await dialog.getByRole("button", { name: "Cancelar" }).click();
    await expect(dialog).toHaveCount(0);
    await (await menu(page)).getByRole("menuitem", { name: "Cambiar nombre" }).click();
    dialog = page.getByRole("dialog", { name: "Cambiar el nombre de win11-pruebas" });
    await expect(dialog.getByRole("textbox", { name: "Nombre" })).toHaveValue("win11-pruebas");
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    expect(await app.count("job:Rename-GpuVM")).toBe(0);
    await expect(page.getByRole("heading", { level: 1, name: "win11-pruebas" })).toBeVisible();
  });

  test("a rename the service refuses shows why and keeps the old name", async ({ app, page }) => {
    app.allowError(/already a VM called/);
    const dialog = await openRename(app, page, { jobs: "hold" });
    await dialog.getByRole("textbox", { name: "Nombre" }).fill("Juegos");
    await dialog.getByRole("button", { name: "Cambiar nombre" }).click();
    await app.sent("job:Rename-GpuVM", { Name: "win11-pruebas", NewName: "Juegos" });
    await app.finishJob("Rename-GpuVM", { ok: false, error: "There's already a VM called 'Juegos'." });
    await expect(page.locator(".toast.error")).toHaveText("Ya existe una VM llamada 'Juegos'.");
    await expect(page.getByRole("heading", { level: 1, name: "win11-pruebas" })).toBeVisible();
    await expect(sideRow(page, "win11-pruebas")).toBeVisible();
  });
});

test.describe("delete", () => {
  for (const [choice, deleteDisk] of [["Conservar el disco", false], ["Borrar también el disco", true]] as const) {
    test(`Eliminar with "${choice}" removes the machine and goes Home`, async ({ app, page }) => {
      await openMachine(app, page, "win11-pruebas");
      await (await menu(page)).getByRole("menuitem", { name: "Eliminar máquina" }).click();
      const dialog = page.getByRole("dialog", { name: "Eliminar win11-pruebas" });
      await expect(dialog.getByRole("radio", { name: /^Conservar el disco/ })).toHaveAttribute("aria-checked", "true");
      await dialog.getByRole("radio", { name: new RegExp(`^${choice}`) }).click();
      await expect(dialog.getByRole("radio", { name: new RegExp(`^${choice}`) })).toHaveAttribute("aria-checked", "true");
      await dialog.getByRole("button", { name: "Eliminar", exact: true }).click();
      const call = await app.sent("ps:Remove-GpuVM");
      expect(call.args).toEqual({ Name: "win11-pruebas", DeleteDisk: deleteDisk, Confirm: false });
      await expect(sideRow(page, "win11-pruebas")).toHaveCount(0);
      await expect(page.getByRole("tab", { name: "Máquina" })).toHaveCount(0);
      await expect(page.getByRole("heading", { level: 1, name: "win10" })).toBeVisible();
    });
  }

  test("Cancelar deletes nothing", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas");
    await (await menu(page)).getByRole("menuitem", { name: "Eliminar máquina" }).click();
    const dialog = page.getByRole("dialog", { name: "Eliminar win11-pruebas" });
    await dialog.getByRole("button", { name: "Cancelar" }).click();
    await expect(dialog).toHaveCount(0);
    expect(await app.count("ps:Remove-GpuVM")).toBe(0);
    await expect(page.getByRole("heading", { level: 1, name: "win11-pruebas" })).toBeVisible();
  });

  test("a machine whose creation was cut short is deleted whole, with no choice about its disk", async ({ app, page }) => {
    const vms = defaultWorld().vms.map((v) => (v.name === "win11-pruebas" ? { ...v, managed: false, profile: null, edition: null, options: null, streaming: false, guestCredential: false } : v));
    await app.open({ world: { vms } });
    await sideRow(page, "win11-pruebas").click();
    await (await menu(page)).getByRole("menuitem", { name: "Eliminar máquina" }).click();
    const dialog = page.getByRole("dialog", { name: "Eliminar win11-pruebas" });
    await expect(dialog).toContainText("Esta máquina nunca se terminó de crear.");
    await expect(dialog.getByRole("radio")).toHaveCount(0);
    await dialog.getByRole("button", { name: "Eliminar", exact: true }).click();
    expect((await app.sent("ps:Remove-GpuVM")).args).toEqual({ Name: "win11-pruebas", DeleteDisk: true, Confirm: false });
    await expect(sideRow(page, "win11-pruebas")).toHaveCount(0);
  });

  test("a delete the service refuses shows why and the machine stays", async ({ app, page }) => {
    app.allowError(/won't be deleted with its disk/);
    await openMachine(app, page, "win11-pruebas");
    await app.fail("ps:Remove-GpuVM", "The VM won't be deleted with its disk: D:/Otra isn't the VM's folder inside C:/GpuVM. Delete it keeping the disk.");
    await (await menu(page)).getByRole("menuitem", { name: "Eliminar máquina" }).click();
    const dialog = page.getByRole("dialog", { name: "Eliminar win11-pruebas" });
    await dialog.getByRole("radio", { name: /^Borrar también el disco/ }).click();
    await dialog.getByRole("button", { name: "Eliminar", exact: true }).click();
    await app.sent("ps:Remove-GpuVM", { Name: "win11-pruebas", DeleteDisk: true });
    await expect(page.locator(".toast.error")).toHaveText("No se borra la VM con su disco: D:/Otra no es la carpeta de la VM dentro de C:/GpuVM. Elimínala conservando el disco.");
    await expect(page.getByRole("heading", { level: 1, name: "win11-pruebas" })).toBeVisible();
    await expect(sideRow(page, "win11-pruebas")).toBeVisible();
  });
});

import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";
import { defaultWorld } from "../fake/world";

const section = (page: Page, title: string) => page.locator(".lib-section").filter({ has: page.locator(".opt-title", { hasText: new RegExp(`^${title}$`) }) });
const card = (page: Page, name: string | RegExp) => section(page, "Perfiles").locator(".profile-card").filter({ has: page.locator("strong", { hasText: name }) });

async function openProfiles(page: Page) {
  await page.locator("aside").getByRole("button", { name: "Biblioteca" }).click();
  await expect(page.getByRole("tab", { name: "Perfiles", selected: true })).toBeVisible();
}

test.describe("Library: profiles", () => {
  test("Library opens on Profiles with every section described and no error", async ({ app, page }) => {
    await app.open();
    await openProfiles(page);
    await expect(page.getByText("Recetas de máquina: recursos, apps y limpieza listos para usar.")).toBeVisible();
    await expect(page.getByRole("tablist").getByRole("tab")).toHaveText(["Perfiles", "Plantillas", "Discos compartidos", "Discos de máquinas", "ISOs"]);
    await expect(page.locator(".storage")).toContainText("232 GB libres");
    await expect(page.locator(".toast.error, .error-notice, .error-text")).toHaveCount(0);
  });

  test("each tab selects its section, described, with no error", async ({ app, page }) => {
    await app.open();
    await openProfiles(page);
    const tabs: [string, string][] = [
      ["Plantillas", "Windows ya instalado"], ["Discos compartidos", "Se conectan a la máquina"],
      ["Discos de máquinas", "El disco de cada máquina"], ["ISOs", "imágenes de Windows para crear"], ["Perfiles", "Recetas de máquina"],
    ];
    for (const [tab, desc] of tabs) {
      await page.getByRole("tab", { name: tab }).click();
      await expect(page.getByRole("tab", { name: tab, selected: true })).toBeVisible();
      await expect(section(page, tab).locator(".opt-desc")).toContainText(desc);
      await expect(page.locator(".toast.error, .error-notice, .error-text")).toHaveCount(0);
    }
  });

  test("the built-in profiles are marked and offer Duplicate but not Edit or Delete", async ({ app, page }) => {
    await app.open();
    await openProfiles(page);
    for (const name of ["Equilibrado", "Máximo rendimiento"]) {
      const c = card(page, name);
      await expect(c.locator(".tag")).toHaveText("Incluido");
      await expect(c.getByRole("button", { name: "Duplicar" })).toBeVisible();
      await expect(c.getByRole("button", { name: "Editar" })).toHaveCount(0);
      await expect(c.getByRole("button", { name: /^Eliminar/ })).toHaveCount(0);
    }
    await expect(card(page, /^base/)).toHaveCount(0);
  });

  test("Duplicate, save, edit and delete a profile", async ({ app, page }) => {
    await app.open();
    await openProfiles(page);
    await card(page, "Equilibrado").getByRole("button", { name: "Duplicar" }).click();
    const create = page.getByRole("dialog", { name: "Nuevo perfil" });
    await expect(create.getByRole("radio", { name: "Equilibrado" })).toHaveAttribute("aria-checked", "true");
    await expect(create.getByRole("slider", { name: "Hilos" })).toHaveAttribute("aria-valuenow", "8");
    await expect(create.getByRole("button", { name: "Guardar perfil" })).toBeDisabled();
    await create.getByLabel("Nombre", { exact: true }).fill("e2e-1");
    await create.getByRole("button", { name: "Guardar perfil" }).click();
    const saved = await app.sent("ps:Save-GpuVMProfile", { Name: "e2e-1" });
    expect(saved.args).toEqual({ Name: "e2e-1", Description: "", Extends: "balanced", Settings: {
      cpu: 8, memoryGB: 8, diskGB: 128, diskType: "Dynamic", iso: null, apps: [], cleanup: "none", resolution: "1920x1080", fps: 0, displayMode: "fullscreen", vsync: true, framePacing: false, mouse: "capture",
    } });
    await expect(page.getByText("Perfil e2e-1 guardado.")).toBeVisible();
    await expect(create).toHaveCount(0);
    await expect(card(page, "e2e-1")).toBeVisible();

    await card(page, "e2e-1").getByRole("button", { name: "Editar" }).click();
    const edit = page.getByRole("dialog", { name: "Editar e2e-1" });
    await expect(edit.getByLabel("Nombre", { exact: true })).toHaveValue("e2e-1");
    await edit.getByLabel("Descripción").fill("Para juegos");
    await edit.getByRole("button", { name: "Guardar perfil" }).click();
    const edited = await app.sent("ps:Save-GpuVMProfile", { Description: "Para juegos" });
    expect(edited.args).toMatchObject({ Name: "e2e-1", Description: "Para juegos", Extends: "balanced", Previous: "e2e-1" });
    await expect(card(page, "e2e-1").locator(".profile-desc")).toHaveText("Para juegos");

    await card(page, "e2e-1").getByRole("button", { name: "Eliminar e2e-1" }).click();
    await card(page, "e2e-1").getByRole("button", { name: "Confirmar" }).click();
    await app.sent("ps:Remove-GpuVMProfile", { Name: "e2e-1" });
    await expect(card(page, "e2e-1")).toHaveCount(0);
  });

  test("a renamed profile is saved with its previous name", async ({ app, page }) => {
    await app.open({ world: { profiles: [...defaultWorld().profiles,
      { Name: "juegos", Extends: "max-performance", Description: "", BuiltIn: false, Settings: { ...defaultWorld().profiles[2].Settings!, cpu: 6, apps: ["steam"] } }] } });
    await openProfiles(page);
    await card(page, "juegos").getByRole("button", { name: "Editar" }).click();
    const edit = page.getByRole("dialog", { name: "Editar juegos" });
    await edit.getByLabel("Nombre", { exact: true }).fill("juegos-pro");
    await edit.getByRole("button", { name: "Guardar perfil" }).click();
    await app.sent("ps:Save-GpuVMProfile", { Name: "juegos-pro", Previous: "juegos", Extends: "max-performance" });
    await expect(card(page, "juegos-pro")).toBeVisible();
    await expect(card(page, /^juegos$/)).toHaveCount(0);
  });

  test("New profile starts from Maximum performance and checks its name", async ({ app, page }) => {
    await app.open();
    await openProfiles(page);
    await page.getByRole("button", { name: "Nuevo perfil" }).click();
    const d = page.getByRole("dialog", { name: "Nuevo perfil" });
    await expect(d.getByRole("radio", { name: "Máximo rendimiento" })).toHaveAttribute("aria-checked", "true");
    const save = d.getByRole("button", { name: "Guardar perfil" });
    await d.getByLabel("Nombre", { exact: true }).fill("con espacio");
    await expect(d.getByText("Usa letras, números o guiones, sin espacios")).toBeVisible();
    await expect(save).toBeDisabled();
    await d.getByLabel("Nombre", { exact: true }).fill("balanced");
    await expect(d.getByText("Ya hay un perfil con ese nombre")).toBeVisible();
    await expect(save).toBeDisabled();
    await d.getByLabel("Nombre", { exact: true }).fill("oficina");
    await d.getByRole("slider", { name: "Memoria" }).focus();
    await page.keyboard.press("Home");
    await save.click();
    await app.sent("ps:Save-GpuVMProfile", { Name: "oficina", Extends: "max-performance", Settings: { memoryGB: 4, diskType: "Fixed" } });
  });

  test("Cancel and Escape close the profile dialog without saving", async ({ app, page }) => {
    await app.open();
    await openProfiles(page);
    await page.getByRole("button", { name: "Nuevo perfil" }).click();
    await page.getByRole("dialog", { name: "Nuevo perfil" }).getByRole("button", { name: "Cancelar" }).click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await card(page, "Equilibrado").getByRole("button", { name: "Duplicar" }).click();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
    expect(await app.count("ps:Save-GpuVMProfile")).toBe(0);
  });

  test("a save the service refuses shows why and keeps the dialog", async ({ app, page }) => {
    app.allowError(/Access denied/);
    await app.open();
    await openProfiles(page);
    await page.getByRole("button", { name: "Nuevo perfil" }).click();
    const d = page.getByRole("dialog", { name: "Nuevo perfil" });
    await d.getByLabel("Nombre", { exact: true }).fill("oficina");
    await app.fail("ps:Save-GpuVMProfile", "Access denied to profiles.json.");
    await d.getByRole("button", { name: "Guardar perfil" }).click();
    await expect(d.locator(".error-notice")).toHaveText("Access denied to profiles.json.");
    await expect(d).toBeVisible();
    await expect(card(page, "oficina")).toHaveCount(0);
  });
});

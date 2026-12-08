import { test, expect } from "../support/gpuvm";

test.describe("every page of the main window", () => {
  test("Home shows the last machine and the rest of the machines", async ({ app, page }) => {
    await app.open();
    await expect(page.getByRole("heading", { level: 1, name: "win10" })).toBeVisible();
    await expect(page.getByRole("button", { name: "win11-pruebas Apagada · 8 GB" })).toBeVisible();
    await expect(page.getByRole("button", { name: "3 Perfiles" })).toBeVisible();
  });

  test("the sidebar opens Library, Agents, Settings and a machine page", async ({ app, page }) => {
    await app.open();
    const side = page.getByRole("navigation").or(page.locator("aside")).first();
    await side.getByRole("button", { name: "Biblioteca" }).click();
    await expect(page.getByRole("tab", { name: "Perfiles", selected: true })).toBeVisible();
    await side.getByRole("button", { name: "Agentes" }).click();
    await expect(page).toHaveURL(/#%3Aagents$/);
    await side.getByRole("button", { name: "Ajustes" }).click();
    await expect(page.getByRole("tab", { name: "Apariencia", selected: true })).toBeVisible();
    await side.getByRole("button", { name: "win11-pruebas" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "win11-pruebas" })).toBeVisible();
    await expect(page.getByRole("tab", { name: "Máquina", selected: true })).toBeVisible();
  });

  test("each Library tab brings its own section into view", async ({ app, page }) => {
    await app.open();
    await page.getByRole("button", { name: "Biblioteca" }).click();
    const tabs: [string, string | RegExp][] = [["Plantillas", "juegos-base"], ["Discos compartidos", /Juegos · 132\.6 de 500 GB/], ["Discos de máquinas", /31\.4 GB/], ["ISOs", "Win10_22H2_x64.iso"], ["Perfiles", "Crea tu propio perfil"]];
    for (const [tab, item] of tabs) {
      await page.getByRole("tab", { name: tab }).click();
      await expect(page.getByRole("tab", { name: tab, selected: true })).toBeVisible();
      await expect(page.getByText(item, { exact: typeof item === "string" }).first()).toBeInViewport();
    }
  });

  test("each machine tab opens", async ({ app, page }) => {
    await app.open();
    await page.getByRole("button", { name: "win11-pruebas" }).first().click();
    for (const tab of ["Imagen y control", "Windows", "Personalizar", "Máquina"]) {
      await page.getByRole("tab", { name: tab }).click();
      await expect(page.getByRole("tab", { name: tab, selected: true })).toBeVisible();
    }
  });

  test("each Settings section opens", async ({ app, page }) => {
    await app.open();
    await page.getByRole("button", { name: "Ajustes" }).click();
    for (const tab of ["Ventana", "Máquinas", "Capturas", "Servicio", "Apariencia"]) {
      await page.getByRole("tab", { name: tab }).click();
      await expect(page.getByRole("tab", { name: tab, selected: true })).toBeVisible();
    }
  });

  test("with no machines, Home offers to create one", async ({ app, page }) => {
    await app.open({ world: { vms: [] } });
    await expect(page.getByRole("button", { name: "Crear máquina" }).first()).toBeVisible();
    await expect(page.getByRole("heading", { level: 1, name: "win10" })).toHaveCount(0);
  });
});

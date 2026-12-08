import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";

type SavedSpace = { id: string; name: string; ambient: string; machines: string[] };
const spaces = (page: Page): Promise<SavedSpace[]> => page.evaluate(() => JSON.parse(localStorage.getItem("gpuvm.spaces") ?? "[]"));
const bar = (page: Page) => page.locator(".space-bar");

async function newSpace(page: Page, name: string, machines: string[] = []) {
  await bar(page).getByRole("button", { name: "Nuevo espacio" }).click();
  const d = page.getByRole("dialog", { name: "Nuevo espacio" });
  await expect(d).toBeVisible();
  await d.getByLabel("Nombre", { exact: true }).fill(name);
  for (const m of machines) await d.getByRole("checkbox", { name: new RegExp(`^${m}`) }).click();
  await d.getByRole("button", { name: "Crear espacio" }).click();
  await expect(d).toHaveCount(0);
}

test.describe("spaces on Home", () => {
  test("New space opens its dialog and Create space adds its tab and shows it", async ({ app, page }) => {
    await app.open();
    await newSpace(page, "e2e-1");
    await expect(bar(page).getByRole("radio", { name: "e2e-1" })).toHaveAttribute("aria-checked", "true");
    expect((await spaces(page)).map((s) => s.name)).toEqual(["", "e2e-1"]);
    await expect(page.locator(".home-panel").getByRole("heading", { level: 1, name: "e2e-1" })).toBeVisible();
    await expect(page.locator(".home-panel")).toContainText("Un espacio sin máquinas todavía.");
    await expect(page.locator("aside").getByRole("button", { name: "e2e-1" })).toBeVisible();
  });

  test("a new space with a machine picked takes it from the first space", async ({ app, page }) => {
    await app.open();
    await newSpace(page, "pruebas", ["win11-pruebas"]);
    const saved = await spaces(page);
    expect(saved.find((s) => s.name === "pruebas")!.machines).toEqual(["win11-pruebas"]);
    await expect(page.locator(".home-panel").getByRole("heading", { level: 1, name: "win11-pruebas" })).toBeVisible();
    await bar(page).getByRole("radio", { name: "Mis máquinas" }).click();
    await expect(page.locator(".home-panel").getByRole("heading", { level: 1, name: "win10" })).toBeVisible();
    await expect(page.locator(".home-machine").filter({ hasText: "win11-pruebas" })).toHaveClass(/home-bring/);
    await expect(page.locator(".home-bring").filter({ hasText: "win11-pruebas" })).toContainText("En pruebas");
  });

  test("an empty space brings a machine from another space", async ({ app, page }) => {
    await app.open();
    await newSpace(page, "vacio");
    const card = page.locator(".home-bring").filter({ hasText: "win11-pruebas" });
    await expect(card).toContainText("En Mis máquinas");
    await card.getByRole("button", { name: "Traer aquí" }).click();
    await expect(page.locator(".home-panel").getByRole("heading", { level: 1, name: "win11-pruebas" })).toBeVisible();
    expect((await spaces(page)).find((s) => s.name === "vacio")!.machines).toEqual(["win11-pruebas"]);
  });

  test("Create machine in a space creates the machine in that space", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await newSpace(page, "lab");
    await page.locator(".home-panel").getByRole("button", { name: "Crear máquina" }).click();
    const d = page.getByRole("dialog", { name: "Crear máquina" });
    await expect(d.getByRole("button", { name: "Espacio", exact: true })).toContainText("lab");
    await d.getByRole("radio", { name: "Desde plantilla" }).click();
    await d.getByRole("button", { name: "Crear máquina" }).click();
    await app.sent("job:New-GpuVM", { Name: "win-gpu", Template: "juegos-base" });
    expect((await spaces(page)).find((s) => s.name === "lab")!.machines).toEqual(["win-gpu"]);
  });

  test("Edit saves another ambient and keeps the tab; Delete space removes it", async ({ app, page }) => {
    await app.open();
    await newSpace(page, "e2e-1");
    await bar(page).getByRole("button", { name: "Editar e2e-1" }).click();
    const d = page.getByRole("dialog", { name: "Editar e2e-1" });
    await expect(d.getByRole("radio", { name: /^Placa base/ })).toHaveAttribute("aria-checked", "true");
    await d.getByRole("radio", { name: /^Bloques/ }).click();
    await d.getByRole("button", { name: "Guardar" }).click();
    await expect(d).toHaveCount(0);
    expect((await spaces(page)).find((s) => s.name === "e2e-1")!.ambient).toBe("blocks");
    await expect(bar(page).getByRole("radio", { name: "e2e-1" })).toHaveAttribute("aria-checked", "true");

    await bar(page).getByRole("button", { name: "Editar e2e-1" }).click();
    await d.getByRole("button", { name: "Eliminar espacio" }).click();
    await expect(d.getByText("Sus máquinas vuelven a Mis máquinas.")).toBeVisible();
    await d.getByRole("button", { name: "Eliminar", exact: true }).click();
    await expect(d).toHaveCount(0);
    await expect(bar(page).getByRole("radio", { name: "e2e-1" })).toHaveCount(0);
    expect((await spaces(page)).map((s) => s.name)).toEqual([""]);
    await expect(page.locator(".home-panel").getByRole("heading", { level: 1, name: "win10" })).toBeVisible();
  });

  test("a space's name must be new", async ({ app, page }) => {
    await app.open();
    await bar(page).getByRole("button", { name: "Nuevo espacio" }).click();
    const d = page.getByRole("dialog", { name: "Nuevo espacio" });
    await d.getByLabel("Nombre", { exact: true }).fill("mis máquinas");
    await expect(d.getByText("Ya hay un espacio con ese nombre.")).toBeVisible();
    await expect(d.getByRole("button", { name: "Crear espacio" })).toBeDisabled();
    await page.keyboard.press("Escape");
  });

  test("the first space can be edited but not deleted", async ({ app, page }) => {
    await app.open();
    await bar(page).getByRole("button", { name: "Editar Mis máquinas" }).click();
    const d = page.getByRole("dialog", { name: "Editar Mis máquinas" });
    await expect(d).toBeVisible();
    await expect(d.getByRole("button", { name: "Eliminar espacio" })).toHaveCount(0);
    await d.getByRole("button", { name: "Cancelar" }).click();
    await expect(d).toHaveCount(0);
  });
});

test.describe("games on Home", () => {
  test("Play opens the gallery and Stack plays with a score until you leave", async ({ app, page }) => {
    await app.open();
    await page.locator(".home-space").getByRole("button", { name: "Jugar", exact: true }).click();
    const gallery = page.locator(".game-gallery");
    await expect(gallery.getByRole("button", { name: "Jugar Stack" })).toBeVisible();
    await gallery.getByRole("button", { name: "Jugar Stack" }).click();
    await page.locator(".game-start").getByRole("button", { name: "Jugar", exact: true }).click();
    const score = page.locator(".game-score");
    await expect(score).toHaveText("0");
    await page.keyboard.press(" ");
    await expect.poll(async () => (await page.locator(".game-card").filter({ hasText: "Fin del juego" }).count()) > 0 || (await score.textContent()) !== "0").toBe(true);
    await page.getByRole("button", { name: "Salir del juego" }).click();
    await expect(score).toHaveCount(0);
    await expect(gallery).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.locator(".game-gallery, .game-stage")).toHaveCount(0);
    await expect(page.locator(".home-space").getByRole("button", { name: "Jugar", exact: true })).toBeVisible();
  });
});

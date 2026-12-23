import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";

const saved = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem("gpuvm.prefs") ?? "{}"));
const row = (page: Page, title: string) => page.locator(".pref-row").filter({ has: page.locator(".pref-text strong", { hasText: title }) });
const accent = (page: Page) => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--accent").trim());

async function openSettings(page: Page) {
  await page.locator("aside").getByRole("button", { name: "Ajustes" }).click();
  await expect(page.getByRole("tablist", { name: "Secciones de Ajustes" })).toBeVisible();
}

test.describe("Settings › Appearance", () => {
  test("Settings opens on Appearance with its six sections and no error", async ({ app, page }) => {
    await app.open();
    await openSettings(page);
    await expect(page.getByRole("tablist", { name: "Secciones de Ajustes" }).getByRole("tab")).toHaveText(["Apariencia", "Ventana", "Máquinas", "Agentes", "Capturas", "Servicio"]);
    await expect(page.getByRole("tab", { name: "Apariencia", selected: true })).toBeVisible();
    for (const title of ["Tema", "Idioma", "Color de énfasis", "Solicitudes y avisos", "Fluidez de las animaciones", "Calidad de las animaciones"]) {
      await expect(page.locator(".pref-section").getByText(title, { exact: true })).toBeVisible();
    }
    await expect(page.locator(".toast.error, .error-notice, .error-text")).toHaveCount(0);
  });

  test("each section opens with its options and their controls", async ({ app, page }) => {
    await app.open();
    await openSettings(page);
    const sections: [string, string[], number][] = [
      ["Ventana", ["Al cerrar la ventana", "Al volver a Inicio desde una máquina", "Al salir de GpuVM"], 3],
      ["Máquinas", ["Abrir las máquinas en", "Bloquear tras inactividad"], 2],
      ["Agentes", ["Tomar el control", "Tiempo para responder", "Límite por sesión"], 3],
      ["Capturas", ["Guardar los últimos 30 s", "Carpeta de capturas", "Carpeta de videos", "Grabaciones", "Atajos"], 6],
      ["Servicio", ["Servicio de GpuVM", "Estado", "Informe de diagnóstico"], 2],
      ["Apariencia", ["Tema", "Idioma", "Color de énfasis", "Solicitudes y avisos", "Fluidez de las animaciones", "Calidad de las animaciones"], 6],
    ];
    for (const [tab, titles, controls] of sections) {
      await page.getByRole("tab", { name: tab }).click();
      const section = page.locator(".pref-section");
      await expect(section.getByRole("heading", { level: 2, name: tab })).toBeVisible();
      await expect(section.locator(".pref-text strong")).toHaveText(titles);
      await expect(section.locator('[role="radiogroup"], [role="slider"], button.dropdown, .pref-side > button, .pref-row > button')).toHaveCount(controls);
      await expect(page.locator(".toast.error, .error-notice, .pref-section .error-text")).toHaveCount(0);
    }
  });

  test("the saved theme is the one selected, and each theme applies and comes back", async ({ app, page }) => {
    await app.open({ prefs: { theme: "light" } });
    await openSettings(page);
    const theme = row(page, "Tema");
    await expect(theme.getByRole("radio")).toHaveText(["Sistema", "Claro", "Oscuro"]);
    await expect(theme.getByRole("radio", { checked: true })).toHaveText("Claro");
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
    await theme.getByRole("radio", { name: "Oscuro" }).click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
    await expect(theme.getByRole("radio", { checked: true })).toHaveText("Oscuro");
    expect((await saved(page)).theme).toBe("dark");
    await theme.getByRole("radio", { name: "Claro" }).click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
    await theme.getByRole("radio", { name: "Sistema" }).click();
    expect((await saved(page)).theme).toBe("system");
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  });

  test("the language follows Windows by default; English and Español relabel the app and tell it", async ({ app, page }) => {
    await app.open();
    await openSettings(page);
    const lang = row(page, "Idioma");
    await expect(lang.getByRole("radio", { checked: true })).toHaveText("Windows");
    await lang.getByRole("radio", { name: "English" }).click();
    await app.sent("set_language", { lang: "en" });
    await app.sent("set_capture_prefs", { lang: "en" });
    await expect(page.locator("aside").getByRole("button")).toContainText(["Home", "Library", "Agents"]);
    await expect(page.locator("aside").getByRole("button", { name: "Settings" })).toBeVisible();
    expect((await saved(page)).lang).toBe("en");
    await page.locator(".pref-row").filter({ hasText: "Language" }).getByRole("radio", { name: "Español" }).click();
    await expect(page.locator("aside").getByRole("button", { name: "Ajustes" })).toBeVisible();
    await expect(page.locator("aside").getByRole("button", { name: "Inicio" })).toBeVisible();
    expect((await saved(page)).lang).toBe("es");
    expect(await app.count("set_language")).toBe(3);
  });

  test("a saved English is the one selected and the app opens in English", async ({ app, page }) => {
    await app.open({ prefs: { lang: "en" } });
    await app.sent("set_language", { lang: "en" });
    await page.locator("aside").getByRole("button", { name: "Settings" }).click();
    await expect(page.locator(".pref-row").filter({ hasText: "Language" }).getByRole("radio", { checked: true })).toHaveText("English");
    await page.locator(".pref-row").filter({ hasText: "Language" }).getByRole("radio", { name: "Español" }).click();
    await app.sent("set_language", { lang: "es" });
    await expect(page.locator("aside").getByRole("button", { name: "Biblioteca" })).toBeVisible();
  });

  test("Chinese relabels the app, marks the page as Chinese and reaches the tray and the captures", async ({ app, page }) => {
    await app.open();
    await openSettings(page);
    await row(page, "Idioma").getByRole("radio", { name: "简体中文" }).click();
    await app.sent("set_language", { lang: "zh" });
    await app.sent("set_capture_prefs", { lang: "zh" });
    await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN");
    await expect(page.locator("aside").getByRole("button", { name: "设置" })).toBeVisible();
    expect((await saved(page)).lang).toBe("zh");
  });

  test("the accent swatches show the saved one selected and another one recolors the app", async ({ app, page }) => {
    await app.open({ prefs: { accent: "blue" } });
    await openSettings(page);
    const swatches = page.getByRole("radiogroup", { name: "Color de énfasis" });
    await expect(swatches.getByRole("radio")).toHaveCount(5);
    await expect(swatches.getByRole("radio", { checked: true })).toHaveAccessibleName("Azul");
    expect(await accent(page)).toBe("#2f5bd3");
    await swatches.getByRole("radio", { name: "Ámbar" }).click();
    await expect(swatches.getByRole("radio", { name: "Ámbar" })).toHaveAttribute("aria-checked", "true");
    await expect(page.locator("html")).toHaveAttribute("data-accent", "amber");
    expect(await accent(page)).toBe("#a8650f");
    expect((await saved(page)).accent).toBe("amber");
    await swatches.getByRole("radio", { name: "Azul" }).click();
    await expect(page.locator("html")).toHaveAttribute("data-accent", "blue");
    expect(await accent(page)).toBe("#2f5bd3");
  });

  test("the placement editor draws a desktop with the requests dock and the notices notch", async ({ app, page }) => {
    await app.open();
    await openSettings(page);
    const editor = page.locator(".pl-stage");
    await editor.scrollIntoViewIfNeeded();
    await expect(editor.locator(".pl-desk")).toBeVisible();
    await expect(editor.getByRole("button", { name: "Solicitudes" })).toBeInViewport();
    await expect(editor.getByRole("button", { name: "Solicitudes" })).toContainText("Claude Code te necesita");
    await expect(editor.getByRole("button", { name: "Avisos de estado" })).toBeInViewport();
    await expect(editor.getByRole("button", { name: "Avisos de estado" })).toContainText("Grabando");
    await expect(row(page, "Solicitudes y avisos").getByRole("radio", { checked: true })).toHaveText("Avisos sobre la imagen");
  });

  test("the notices dragged to the top snap to it, and Recommended places puts them back", async ({ app, page }) => {
    await app.open();
    await openSettings(page);
    const stage = page.locator(".pl-stage");
    const notch = stage.getByRole("button", { name: "Avisos de estado" });
    await notch.scrollIntoViewIfNeeded();
    const s = (await stage.boundingBox())!, n = (await notch.boundingBox())!;
    await page.mouse.move(n.x + n.width / 2, n.y + n.height / 2);
    await page.mouse.down();
    await page.mouse.move(n.x + n.width / 2, s.y + 40, { steps: 5 });
    await page.mouse.move(n.x + n.width / 2, s.y - 30, { steps: 5 });
    await page.mouse.up();
    await app.sent("set_status_prefs", { placement: "picture", x: 0.5, y: 0, dockX: 0.5, dockY: 0 });
    expect((await saved(page)).notchPos).toEqual({ x: 0.5, y: 0 });
    expect(Math.abs((await notch.boundingBox())!.y - s.y)).toBeLessThanOrEqual(2);
    const back = stage.locator("..").getByRole("button", { name: "Lugares recomendados" });
    await back.click();
    await app.sent("set_status_prefs", { placement: "picture", x: 0.5, y: 0.93, dockX: 0.5, dockY: 0 });
    expect((await saved(page)).notchPos).toEqual({ x: 0.5, y: 0.93 });
    await expect(back).toHaveCount(0);
  });

  test("Only in the side panel takes the notices out of the picture, and back", async ({ app, page }) => {
    await app.open();
    await openSettings(page);
    const placement = row(page, "Solicitudes y avisos");
    await placement.getByRole("radio", { name: "Solo en el panel lateral" }).click();
    await app.sent("set_status_prefs", { placement: "panel" });
    expect((await saved(page)).statusPlacement).toBe("panel");
    await expect(page.locator(".pl-stage").getByRole("button", { name: "Avisos de estado" })).toHaveCount(0);
    await expect(page.locator(".pl-stage").getByRole("button", { name: "Solicitudes" })).toBeVisible();
    await placement.getByRole("radio", { name: "Avisos sobre la imagen" }).click();
    await expect.poll(async () => (await app.calls("set_status_prefs")).at(-1)?.args.placement).toBe("picture");
    await expect(page.locator(".pl-stage").getByRole("button", { name: "Avisos de estado" })).toBeVisible();
  });

  test("the animation sliders keep what they are set to", async ({ app, page }) => {
    await app.open();
    await openSettings(page);
    const fps = page.getByRole("slider", { name: "Fluidez de las animaciones" });
    await expect(fps).toHaveAttribute("aria-valuenow", "4");
    await fps.focus();
    await page.keyboard.press("Home");
    await expect(fps).toHaveAttribute("aria-valuenow", "0");
    expect((await saved(page)).animFps).toBe(15);
    const quality = page.getByRole("slider", { name: "Calidad de las animaciones" });
    await quality.focus();
    await page.keyboard.press("ArrowLeft");
    await expect(quality).toHaveAttribute("aria-valuenow", "75");
    expect((await saved(page)).animQuality).toBe(75);
  });
});

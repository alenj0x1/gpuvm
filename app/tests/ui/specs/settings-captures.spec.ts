import { test, expect } from "../support/gpuvm";
import type { Page } from "@playwright/test";

const saved = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem("gpuvm.prefs") ?? "{}"));
const row = (page: Page, title: string) => page.locator(".pref-row").filter({ has: page.locator(".pref-text strong", { hasText: title }) });
const FOLDERS = { shots: "C:\\Users\\you\\Pictures\\GpuVM", videos: "C:\\Users\\you\\Videos\\GpuVM" };

async function openCaptures(page: Page) {
  await page.locator("aside").getByRole("button", { name: "Ajustes" }).click();
  await page.getByRole("tab", { name: "Capturas" }).click();
  await expect(page.getByRole("tab", { name: "Capturas", selected: true })).toBeVisible();
}

test.describe("Settings › Captures", () => {
  test("Save the last 30 s is off by default, turns on and off and tells the viewer", async ({ app, page }) => {
    await app.open();
    await openCaptures(page);
    const replay = row(page, "Guardar los últimos 30 s");
    await expect(replay.getByRole("radio", { checked: true })).toHaveText("Desactivado");
    await replay.getByRole("radio", { name: "Activado", exact: true }).click();
    const on = await app.sent("set_capture_prefs", { replay: true });
    expect(on.args).toEqual({ replay: true, shotsDir: null, videosDir: null, lang: "es", recordFps: 60 });
    expect((await saved(page)).replay).toBe(true);
    await expect(replay.getByRole("radio", { checked: true })).toHaveText("Activado");
    await replay.getByRole("radio", { name: "Desactivado" }).click();
    await expect.poll(async () => (await app.calls("set_capture_prefs")).at(-1)?.args.replay).toBe(false);
    expect((await saved(page)).replay).toBe(false);
  });

  test("Save the last 30 s turned on here and off again in another window shows off", async ({ app, page }) => {
    await app.open();
    await openCaptures(page);
    const replay = row(page, "Guardar los últimos 30 s");
    await replay.getByRole("radio", { name: "Activado", exact: true }).click();
    await expect(replay.getByRole("radio", { checked: true })).toHaveText("Activado");
    // What another window's savePrefs does: it writes the prefs, and this window gets a storage event.
    await page.evaluate(() => {
      const prefs = JSON.parse(localStorage.getItem("gpuvm.prefs") ?? "{}");
      localStorage.setItem("gpuvm.prefs", JSON.stringify({ ...prefs, replay: false }));
      window.dispatchEvent(new StorageEvent("storage", { key: "gpuvm.prefs" }));
    });
    await expect(replay.getByRole("radio", { checked: true })).toHaveText("Desactivado");
  });

  test("a saved replay is the one selected", async ({ app, page }) => {
    await app.open({ prefs: { replay: true } });
    await app.sent("set_capture_prefs", { replay: true });
    await openCaptures(page);
    await expect(row(page, "Guardar los últimos 30 s").getByRole("radio", { checked: true })).toHaveText("Activado");
  });

  test("recordings at the picture's own rate send 0 fps", async ({ app, page }) => {
    await app.open();
    await openCaptures(page);
    const rec = row(page, "Grabaciones");
    await expect(rec.getByRole("radio", { checked: true })).toHaveText("60 fps");
    await rec.getByRole("radio", { name: "Como la imagen" }).click();
    await app.sent("set_capture_prefs", { recordFps: 0 });
    expect((await saved(page)).recordFps).toBe(0);
  });

  test("the folders show where captures go; Choose folder and Reset change it", async ({ app, page }) => {
    await app.open({ answers: { capture_folders: FOLDERS } });
    await openCaptures(page);
    const shots = row(page, "Carpeta de capturas");
    await expect(shots.locator(".pref-path")).toHaveText("C:\\Users\\you\\Pictures\\GpuVM, una carpeta por máquina");
    await expect(row(page, "Carpeta de videos").locator(".pref-path")).toHaveText("C:\\Users\\you\\Videos\\GpuVM, una carpeta por máquina");
    await expect(shots.getByRole("button", { name: "Restablecer" })).toHaveCount(0);
    await app.answer("plugin:dialog|open", "D:\\Capturas");
    await shots.getByRole("button", { name: "Elegir carpeta" }).click();
    await app.sent("set_capture_prefs", { shotsDir: "D:\\Capturas", videosDir: null });
    expect((await saved(page)).shotsDir).toBe("D:\\Capturas");
    await shots.getByRole("button", { name: "Restablecer" }).click();
    await expect.poll(async () => (await app.calls("set_capture_prefs")).at(-1)?.args.shotsDir).toBeNull();
    await expect(shots.getByRole("button", { name: "Restablecer" })).toHaveCount(0);
  });

  test("Choose folder for videos sets only the videos folder", async ({ app, page }) => {
    await app.open({ answers: { capture_folders: FOLDERS } });
    await openCaptures(page);
    await app.answer("plugin:dialog|open", "E:\\Videos");
    await row(page, "Carpeta de videos").getByRole("button", { name: "Elegir carpeta" }).click();
    await app.sent("set_capture_prefs", { shotsDir: null, videosDir: "E:\\Videos" });
  });

  test("Open opens each folder, and a folder that can't open says why", async ({ app, page }) => {
    app.allowError(/Couldn't create the folder/);
    await app.open({ answers: { capture_folders: FOLDERS } });
    await openCaptures(page);
    await row(page, "Carpeta de capturas").getByRole("button", { name: "Abrir" }).click();
    await app.sent("capture_open_folder", { video: false });
    await app.fail("capture_open_folder", "Couldn't create the folder.");
    await row(page, "Carpeta de videos").getByRole("button", { name: "Abrir" }).click();
    await app.sent("capture_open_folder", { video: true });
    await expect(row(page, "Atajos").locator(".error-text")).toHaveText("No se pudo crear la carpeta.");
  });
});

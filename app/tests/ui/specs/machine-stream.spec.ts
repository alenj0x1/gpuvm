import type { Page } from "@playwright/test";
import { test, expect, type GpuVM } from "../support/gpuvm";
import type { FakeConfig } from "../fake/backend";

async function openPictureTab(app: GpuVM, page: Page, name: string, options: FakeConfig = {}) {
  await app.open(options);
  await page.locator("aside.side").getByRole("button", { name: new RegExp(`^${name}( |$)`) }).click();
  await expect(page.getByRole("heading", { level: 1, name })).toBeVisible();
  await page.getByRole("tab", { name: "Imagen y control" }).click();
  await expect(page.getByRole("tab", { name: "Imagen y control", selected: true })).toBeVisible();
}
const row = (page: Page, title: RegExp) => page.locator(".opt-row").filter({ has: page.locator(".opt-title", { hasText: title }) });
const radio = (page: Page, title: RegExp, name: string) => row(page, title).getByRole("radio", { name, exact: true });
const save = (page: Page) => page.getByRole("button", { name: "Guardar", exact: true }).click();
const BASE = { Name: "win11-pruebas", Resolution: "1920x1080", Fps: 60 };

test.describe("picture and control settings", () => {
  test("Resolución sends only the resolution and the FPS", async ({ app, page }) => {
    await openPictureTab(app, page, "win11-pruebas");
    await expect(radio(page, /^Resolución$/, "1080p")).toHaveAttribute("aria-checked", "true");
    await radio(page, /^Resolución$/, "1440p").click();
    await save(page);
    expect((await app.sent("ps:Set-GpuVMStreamingClient")).args).toEqual({ ...BASE, Resolution: "2560x1440" });
    await expect(page.getByText("Guardado", { exact: true })).toBeVisible();
    await expect(radio(page, /^Resolución$/, "1440p")).toHaveAttribute("aria-checked", "true");
  });

  test("Ventana sends DisplayMode windowed", async ({ app, page }) => {
    await openPictureTab(app, page, "win11-pruebas");
    await expect(radio(page, /^Ventana$/, "Pantalla completa")).toHaveAttribute("aria-checked", "true");
    await radio(page, /^Ventana$/, "Ventana").click();
    await save(page);
    expect((await app.sent("ps:Set-GpuVMStreamingClient")).args).toEqual({ ...BASE, DisplayMode: "windowed" });
  });

  test("Mouse Libre sends Mouse absolute", async ({ app, page }) => {
    await openPictureTab(app, page, "win11-pruebas");
    await expect(radio(page, /^Mouse$/, "Para juegos")).toHaveAttribute("aria-checked", "true");
    await radio(page, /^Mouse$/, "Libre").click();
    await save(page);
    expect((await app.sent("ps:Set-GpuVMStreamingClient")).args).toEqual({ ...BASE, Mouse: "absolute" });
  });

  test("Vertical sync off sends VSync false, and frame pacing is only offered with it on", async ({ app, page }) => {
    await openPictureTab(app, page, "win11-pruebas");
    await radio(page, /^Sincronización vertical$/, "Más rápida").click();
    await expect(row(page, /^Ritmo de cuadros$/).locator(".opt-desc")).toHaveText("Solo con la imagen entera.");
    await save(page);
    expect((await app.sent("ps:Set-GpuVMStreamingClient")).args).toEqual({ ...BASE, VSync: false });
  });

  test("Ritmo de cuadros Parejo sends FramePacing true", async ({ app, page }) => {
    await openPictureTab(app, page, "win11-pruebas");
    await radio(page, /^Ritmo de cuadros$/, "Parejo").click();
    await save(page);
    expect((await app.sent("ps:Set-GpuVMStreamingClient")).args).toEqual({ ...BASE, FramePacing: true });
  });

  test("the codec is under Avanzado and sends Codec", async ({ app, page }) => {
    await openPictureTab(app, page, "win11-pruebas");
    await expect(row(page, /^Códec$/)).toHaveCount(0);
    await page.getByRole("button", { name: "Avanzado" }).click();
    await expect(radio(page, /^Códec$/, "Automático")).toHaveAttribute("aria-checked", "true");
    await radio(page, /^Códec$/, "HEVC").click();
    await save(page);
    expect((await app.sent("ps:Set-GpuVMStreamingClient")).args).toEqual({ ...BASE, Codec: "HEVC" });
  });

  test("FPS like the monitor sends Fps 0", async ({ app, page }) => {
    await openPictureTab(app, page, "win11-pruebas");
    await row(page, /^Cuadros por segundo$/).getByRole("button", { name: "Cuadros por segundo" }).click();
    await page.getByRole("listbox", { name: "Cuadros por segundo" }).getByRole("option", { name: /^144 FPS, como el monitor/ }).click();
    await expect(row(page, /^Cuadros por segundo$/).locator(".opt-desc")).toHaveText("Siempre al ritmo del monitor donde se abre");
    await save(page);
    expect((await app.sent("ps:Set-GpuVMStreamingClient")).args).toEqual({ ...BASE, Fps: 0 });
  });

  test("a second monitor is saved with SecondMonitor", async ({ app, page }) => {
    await openPictureTab(app, page, "win11-pruebas");
    const monitors = row(page, /^Monitores$/).getByRole("button", { name: "Monitores" });
    await expect(monitors).toContainText("KG241Y");
    await monitors.click();
    await page.getByRole("listbox", { name: "Monitores" }).getByRole("option", { name: /^QMS20/ }).click();
    await expect(monitors).toContainText("KG241Y y QMS20");
    await save(page);
    await expect(page.getByText("Guardado", { exact: true })).toBeVisible();
    expect((await app.calls("ps:Set-GpuVMStreamingClient")).map((c) => c.args)).toEqual([{ Name: "win11-pruebas", SecondMonitor: "mon-a" }]);
  });

  test("the list of monitors stays when a scroll from before it opened ends", async ({ app, page }) => {
    await openPictureTab(app, page, "win11-pruebas");
    await row(page, /^Monitores$/).getByRole("button", { name: "Monitores" }).click();
    await page.locator(".main").evaluate((el) => { el.dispatchEvent(new Event("scroll")); });
    await expect(page.getByRole("listbox", { name: "Monitores" })).toBeVisible();
  });

  test("making the other monitor the main one saves both monitors", async ({ app, page }) => {
    await openPictureTab(app, page, "win11-pruebas");
    await row(page, /^Monitores$/).getByRole("button", { name: "Monitores" }).click();
    const list = page.getByRole("listbox", { name: "Monitores" });
    await list.getByRole("option", { name: /^QMS20/ }).click();
    await list.locator(".screens-row").filter({ hasText: "QMS20" }).getByRole("button", { name: "Hacer principal" }).click();
    await expect(row(page, /^Monitores$/).getByRole("button", { name: "Monitores" })).toContainText("QMS20 y KG241Y");
    await save(page);
    await expect(page.getByText("Guardado", { exact: true })).toBeVisible();
    expect((await app.calls("ps:Set-GpuVMStreamingClient")).map((c) => c.args)).toEqual([
      { Name: "win11-pruebas", Monitor: "mon-a" },
      { Name: "win11-pruebas", SecondMonitor: "mon-b" },
    ]);
  });

  test("a running machine saves its picture settings without shutting down", async ({ app, page }) => {
    await openPictureTab(app, page, "win10");
    await radio(page, /^Resolución$/, "720p").click();
    await expect(page.getByRole("button", { name: "Apagar y aplicar" })).toHaveCount(0);
    await save(page);
    expect((await app.sent("ps:Set-GpuVMStreamingClient")).args).toEqual({ Name: "win10", Resolution: "1280x720", Fps: 60 });
    expect(await app.count("ps:Invoke-GpuVMPower")).toBe(0);
  });

  test("Descartar puts every change back and sends nothing", async ({ app, page }) => {
    await openPictureTab(app, page, "win11-pruebas");
    await radio(page, /^Resolución$/, "2160p").click();
    await radio(page, /^Mouse$/, "Libre").click();
    await page.getByRole("button", { name: "Descartar" }).click();
    await expect(radio(page, /^Resolución$/, "1080p")).toHaveAttribute("aria-checked", "true");
    await expect(radio(page, /^Mouse$/, "Para juegos")).toHaveAttribute("aria-checked", "true");
    await expect(page.getByRole("button", { name: "Guardar", exact: true })).toHaveCount(0);
    expect(await app.count("ps:Set-GpuVMStreamingClient")).toBe(0);
  });

  test("settings the service refuses show why and stay to try again", async ({ app, page }) => {
    app.allowError(/streaming\.client\.resolution/);
    await openPictureTab(app, page, "win11-pruebas");
    await app.fail("ps:Set-GpuVMStreamingClient", "streaming.client.resolution must look like 1920x1080.");
    await radio(page, /^Resolución$/, "1440p").click();
    await save(page);
    await app.sent("ps:Set-GpuVMStreamingClient", { Name: "win11-pruebas", Resolution: "2560x1440" });
    await expect(page.locator(".toast.error")).toHaveText("streaming.client.resolution debe tener la forma 1920x1080.");
    await expect(radio(page, /^Resolución$/, "1440p")).toHaveAttribute("aria-checked", "true");
    await expect(page.getByRole("button", { name: "Guardar", exact: true })).toBeEnabled();
    await expect(page.getByText("Guardado", { exact: true })).toHaveCount(0);
  });
});

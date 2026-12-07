import type { Page } from "@playwright/test";
import { test, expect } from "../support/gpuvm";
import { machine } from "../fake/world";

// The side panel next to a machine's picture (overlay.rs): a window 340 px wide that the app opens with the
// machine's name (viewer_panel_vm / viewer-panel) and whose widgets talk to the viewer through viewer_send.
test.use({ viewport: { width: 340, height: 1000 } });

const VM = "win10";
const open = { label: "viewer-panel", answers: { viewer_panel_vm: VM } };
const panel = (page: Page) => page.getByRole("complementary", { name: "Panel del visor" });
const widget = (page: Page, name: string) => panel(page).getByRole("region", { name, exact: true });
const DEFAULT_WIDGETS = ["Máquinas", "Imagen", "Reloj", "Acciones", "Captura", "Archivos", "Portapapeles", "Estantería", "Juegos"];
const both = { vms: [machine("win10", { state: "Running" }), machine("win11-pruebas", { state: "Running" })] };

/** What the panel sent the main window with emitTo (Home, switching machines). */
const emitted = (app: import("../support/gpuvm").GpuVM) => async () => (await app.calls("plugin:event|emit_to")).map((c) => c.args);

/** The widgets that stick out of the panel, once the board has laid itself out for the panel's width. */
function outside(page: Page) {
  return panel(page).evaluate((aside) => {
    const outer = aside.getBoundingClientRect();
    const all = [...aside.querySelectorAll("section.vp-widget")];
    if (!all.length) return ["no widgets"];
    return all.filter((e) => { const r = e.getBoundingClientRect(); return r.left < outer.left - 0.5 || r.right > outer.right + 0.5; })
      .map((e) => e.getAttribute("aria-label"));
  });
}

test.describe("the viewer's side panel", () => {
  test("shows the machine's name and every default widget with its title", async ({ app, page }) => {
    await app.open(open);
    await expect(panel(page).locator(".viewer-panel-machine")).toHaveText(VM);
    await expect(panel(page).locator("section.vp-widget")).toHaveCount(DEFAULT_WIDGETS.length);
    for (const name of DEFAULT_WIDGETS) await expect(widget(page, name)).toBeVisible();
    await app.sent("capture_state", { vm: VM });
  });

  test("Machines lists the other machines, or says there are none", async ({ app, page }) => {
    await app.open(open);
    const machines = widget(page, "Máquinas");
    await expect(machines).toContainText("win10Viendo ahora");
    await expect(machines).toContainText("win11-pruebasApagada");
    await expect(machines.getByRole("button", { name: "Encender" })).toBeEnabled();
    await app.change((w) => { w.vms = w.vms.filter((v) => v.name === "win10"); });
    await app.tick(4_000);
    await expect(machines).toHaveText("Sin otras máquinas");
  });

  test("Switch hands the picture to the other machine and closes the panel", async ({ app, page }) => {
    await app.open({ ...open, world: both });
    await widget(page, "Máquinas").getByRole("button", { name: "Cambiar" }).click();
    await expect.poll(emitted(app)).toEqual([{ target: { kind: "AnyLabel", label: "main" }, event: "viewer-switch", payload: { from: VM, to: "win11-pruebas" } }]);
    await app.sent("viewer_panel_close");
  });

  test("Clock shows the time", async ({ app, page }) => {
    await app.open(open);
    await page.clock.setSystemTime(new Date("2026-12-07T15:04:30-05:00"));
    await app.tick(61_000);
    await expect(widget(page, "Reloj").locator(".vp-time")).toHaveText("15:05");
  });

  test("Capture takes a screenshot and starts and stops a recording through the viewer", async ({ app, page }) => {
    await app.open(open);
    const capture = widget(page, "Captura");
    await capture.getByRole("button", { name: "Capturar" }).click();
    await app.sent("viewer_send", { vm: VM, msg: { type: "screenshot" } });
    await capture.getByRole("button", { name: "Grabar" }).click();
    await app.sent("viewer_send", { vm: VM, msg: { type: "record", on: true } });
    await app.emit("viewer", { vm: VM, msg: { type: "recording", on: true } });
    const stop = capture.getByRole("button", { name: "Detener" });
    await expect(stop).toHaveAttribute("aria-pressed", "true");
    await app.tick(5_000);
    await expect(stop.locator(".vp-rec-time")).toHaveText(/^00:0[5-6]$/);
    await stop.click();
    await app.sent("viewer_send", { vm: VM, msg: { type: "record", on: false } });
    await app.emit("viewer", { vm: VM, msg: { type: "recording", on: false } });
    await expect(capture.getByRole("button", { name: "Grabar" })).toHaveAttribute("aria-pressed", "false");
  });

  test("Capture shows the saved file, opens it and shows it in its folder", async ({ app, page }) => {
    await app.open(open);
    const capture = widget(page, "Captura");
    await expect(capture).toContainText("Sin capturas todavía");
    const path = "C:\\Users\\you\\Pictures\\GpuVM\\win10\\win10 2026-12-07 10.00.00.png";
    await app.emit("capture-saved", { vm: VM, kind: "shot", path, name: "win10 2026-12-07 10.00.00.png", thumb: null, durationMs: 0, width: 1920, height: 1080, bytes: 412_000, at: Date.now() });
    await expect(capture).toContainText("win10 2026-12-07 10.00.00.png");
    await expect(capture).toContainText("Hace un momento");
    await capture.getByRole("button", { name: "Mostrar en la carpeta" }).click();
    await app.sent("capture_reveal", { path });
    await capture.getByRole("button", { name: "Abrir win10 2026-12-07 10.00.00.png" }).click();
    await app.sent("capture_open", { path });
  });

  test("Capture shows the last capture the app kept, and a capture that failed says why", async ({ app, page }) => {
    const path = "C:\\Users\\you\\Videos\\GpuVM\\win10\\win10 2026-12-07 09.00.00.mp4";
    await app.open({ ...open, answers: { ...open.answers, capture_state: { last: { kind: "clip", path, name: "win10 2026-12-07 09.00.00.mp4", thumb: null, durationMs: 83_000, at: Date.now() - 180_000 }, recordingSince: null } } });
    const capture = widget(page, "Captura");
    await expect(capture).toContainText("win10 2026-12-07 09.00.00.mp4");
    await expect(capture).toContainText("Hace 3 min");
    await expect(capture.locator(".vp-capture-thumb small")).toHaveText("01:23");
    await app.emit("viewer", { vm: VM, msg: { type: "capture-error", kind: "move", reason: "disk-full" } });
    await expect(capture.locator(".vp-error")).toHaveText("No hay espacio en el disco");
    await app.tick(5_100);
    await expect(capture).toContainText("win10 2026-12-07 09.00.00.mp4");
  });

  test("Save 30 s, on in Settings, saves the clip", async ({ app, page }) => {
    await app.open({ ...open, prefs: { replay: true } });
    await widget(page, "Captura").getByRole("button", { name: "Guardar los últimos 30 s" }).click();
    await app.sent("viewer_send", { vm: VM, msg: { type: "replay-save" } });
  });

  test("Save 30 s turned on in Settings while the panel exists is usable when the panel opens again", async ({ app, page }) => {
    // App bug: refreshPrefs (prefs.ts) tells the page only when the theme or the accent changed, so the panel, a window
    // that is hidden and shown again, keeps the setting it read when it was built.
    test.fail(true, "app bug: the side panel keeps a stale 'Save the last 30 s' setting until it is rebuilt");
    await app.open(open);
    await expect(widget(page, "Captura").getByRole("button", { name: "Actívalo en Ajustes, en Capturas" })).toBeDisabled();
    // What the main window's Settings does: it saves the prefs, and the other windows get a storage event.
    await page.evaluate(() => {
      const prefs = JSON.parse(localStorage.getItem("gpuvm.prefs") ?? "{}");
      localStorage.setItem("gpuvm.prefs", JSON.stringify({ version: 2, ...prefs, replay: true }));
      window.dispatchEvent(new StorageEvent("storage", { key: "gpuvm.prefs" }));
    });
    await app.emit("viewer-panel", { open: false, vm: VM });
    await app.emit("viewer-panel", { open: true, vm: VM });
    await expect(widget(page, "Captura").getByRole("button", { name: "Guardar los últimos 30 s" })).toBeEnabled();
  });

  test("Actions: full screen, stats on the picture and Disconnect", async ({ app, page }) => {
    await app.open(open);
    const actions = widget(page, "Acciones");
    await actions.getByRole("button", { name: "Pantalla completa" }).click();
    await app.sent("viewer_send", { vm: VM, msg: { type: "fullscreen" } });
    await app.emit("viewer", { vm: VM, msg: { type: "window", fullScreen: true } });
    await expect(actions.getByRole("button", { name: "Dentro de GpuVM" })).toBeVisible();
    await actions.getByRole("button", { name: "Datos sobre la imagen" }).click();
    await app.sent("viewer_send", { vm: VM, msg: { type: "stats", on: true } });
    await expect(actions.getByRole("button", { name: "Datos sobre la imagen" })).toHaveAttribute("aria-pressed", "true");
    await actions.getByRole("button", { name: "Desconectar" }).click();
    await app.sent("viewer_panel_close");
    await app.sent("viewer_send", { vm: VM, msg: { type: "quit" } });
  });

  test("Home, and Ctrl+Alt+Shift+H, send the main window back Home", async ({ app, page }) => {
    await app.open(open);
    await widget(page, "Acciones").getByRole("button", { name: "Inicio" }).click();
    await expect.poll(emitted(app)).toEqual([{ target: { kind: "AnyLabel", label: "main" }, event: "viewer-home", payload: { vm: VM } }]);
    await page.keyboard.press("Control+Alt+Shift+KeyH");
    await expect.poll(async () => (await emitted(app)()).length).toBe(2);
  });

  test("Ctrl+Alt+Shift+G and Escape close the panel; Escape in edit mode only leaves it", async ({ app, page }) => {
    await app.open(open);
    await expect(widget(page, "Acciones")).toBeVisible();
    await page.keyboard.press("Control+Alt+Shift+KeyG");
    await app.sent("viewer_panel_close");
    await panel(page).getByRole("button", { name: "Editar" }).click();
    await page.keyboard.press("Escape");
    await expect(panel(page).getByRole("button", { name: "Editar" })).toBeVisible();
    expect(await app.count("viewer_panel_close")).toBe(1);
    await page.keyboard.press("Escape");
    await expect.poll(() => app.count("viewer_panel_close")).toBe(2);
    await panel(page).getByRole("button", { name: "Cerrar" }).click();
    await expect.poll(() => app.count("viewer_panel_close")).toBe(3);
  });

  test("Edit shows Done and a Remove on each widget; Done without changes keeps the layout", async ({ app, page }) => {
    await app.open(open);
    const sections = panel(page).locator("section.vp-widget");
    await expect(sections).toHaveCount(DEFAULT_WIDGETS.length);
    // Where each widget sits on the board and its size: the panel itself may still be sliding in.
    const layout = () => sections.evaluateAll((els) => els.map((e) => [e.getAttribute("aria-label"), e.getAttribute("style")]));
    const before = await layout();
    await panel(page).getByRole("button", { name: "Editar" }).click();
    await expect(panel(page).getByRole("button", { name: "Listo" })).toBeVisible();
    await expect(panel(page).getByRole("button", { name: "Quitar" })).toHaveCount(DEFAULT_WIDGETS.length);
    await panel(page).getByRole("button", { name: "Listo" }).click();
    await expect(panel(page).getByRole("button", { name: "Editar" })).toBeVisible();
    await expect(panel(page).getByRole("button", { name: "Quitar" })).toHaveCount(0);
    expect(await layout()).toEqual(before);
    expect(await page.evaluate(() => localStorage.getItem("gpuvm.viewerPanelWidgets"))).toBeNull();
  });

  test("a widget removed in edit mode is gone and stays gone", async ({ app, page }) => {
    await app.open(open);
    await panel(page).getByRole("button", { name: "Editar" }).click();
    await widget(page, "Juegos").getByRole("button", { name: "Quitar" }).click();
    await expect(widget(page, "Juegos")).toHaveCount(0);
    const saved = await page.evaluate(() => JSON.parse(localStorage.getItem("gpuvm.viewerPanelWidgets") ?? "[]") as { type: string }[]);
    expect(saved.map((s) => s.type)).not.toContain("games");
    expect(saved).toHaveLength(DEFAULT_WIDGETS.length - 1);
    await page.reload();
    await expect(widget(page, "Estantería")).toBeVisible();
    await expect(widget(page, "Juegos")).toHaveCount(0);
  });

  test("no widget is wider than the panel or outside it, as opened, widened or narrowed", async ({ app, page }) => {
    await app.open(open);
    await expect(panel(page).locator("section.vp-widget")).toHaveCount(DEFAULT_WIDGETS.length);
    await expect.poll(() => outside(page)).toEqual([]);
    // overlay.rs keeps the panel between 300 and 560 px wide.
    await page.setViewportSize({ width: 520, height: 1000 });
    await expect(panel(page).locator(".vp-board")).toHaveJSProperty("clientWidth", 496);
    await expect.poll(() => outside(page)).toEqual([]);
    await page.setViewportSize({ width: 300, height: 1000 });
    await expect(panel(page).locator(".vp-board")).toHaveJSProperty("clientWidth", 276);
    await expect.poll(() => outside(page)).toEqual([]);
  });

  test("dragging the panel's edge resizes it and keeps the width; dragging back restores it", async ({ app, page }) => {
    await app.open(open);
    // The panel slides in from the right (320 ms): the drag starts on its edge once it is in place.
    await expect.poll(async () => (await panel(page).boundingBox())?.x).toBe(0);
    await app.answer("viewer_panel_resize", 520, false);
    const edge = (await panel(page).locator(".viewer-panel-edge").boundingBox())!;
    const x = edge.x + edge.width / 2, y = edge.y + 200;
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x - 90, y);
    await page.mouse.move(x - 180, y);
    await page.mouse.up();
    await app.sent("viewer_panel_resize", { width: 520 });
    await expect.poll(() => page.evaluate(() => localStorage.getItem("gpuvm.viewerPanelWidth"))).toBe("520");
    // The app made the window 520 px wide; its edge is still on its left side.
    await page.setViewportSize({ width: 520, height: 1000 });
    const before = await app.count("viewer_panel_resize");
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + 90, y);
    await page.mouse.move(x + 180, y);
    await page.mouse.up();
    // The release asks for the width it ended at: back to 340.
    await expect.poll(async () => (await app.calls("viewer_panel_resize")).slice(before).at(-1)?.args).toEqual({ width: 340 });
  });

  test("a width kept from before is asked for as the panel opens", async ({ app, page }) => {
    await page.addInitScript(() => localStorage.setItem("gpuvm.viewerPanelWidth", "480"));
    await app.open(open);
    await app.sent("viewer_panel_resize", { width: 480 });
  });

  test("a double click on the edge puts the panel back to its width and forgets the kept one", async ({ app, page }) => {
    // App bug: each click of the double click also ends a drag (startResize's pointerup), which saves the window's
    // width again after the dblclick handler removed it (ViewerPanel.tsx startResize / onDoubleClick).
    test.fail(true, "app bug: the double click's own pointerup saves the old width again after the reset forgets it");
    await page.addInitScript(() => { if (!sessionStorage.getItem("seeded")) { sessionStorage.setItem("seeded", "1"); localStorage.setItem("gpuvm.viewerPanelWidth", "480"); } });
    await app.open({ ...open, answers: { ...open.answers, viewer_panel_resize: 480 } });
    await app.sent("viewer_panel_resize", { width: 480 });
    // The app made the window 480 px wide.
    await page.setViewportSize({ width: 480, height: 1000 });
    await panel(page).locator(".viewer-panel-edge").dblclick();
    await app.sent("viewer_panel_resize", { width: 340 });
    // The panel's next page asks for a kept width as it mounts, before it reads its capture state.
    await page.reload();
    await app.sent("capture_state", { vm: VM });
    expect(await app.count("viewer_panel_resize")).toBe(0);
  });

  test("Files lists the copies to and from this machine, and Cancel stops one", async ({ app, page }) => {
    const running = { id: "t1", vm: VM, from: null, names: ["fotos-vacaciones", "informe.pdf"], state: "running", percent: 42, message: "Sending 42 % · 1.2 of 2.9 GB", error: null, items: [] };
    const other = { id: "t2", vm: "win11-pruebas", from: null, names: ["otra.txt"], state: "done", percent: 100, message: "", error: null, items: ["otra.txt"], folder: "Received" };
    await app.open({ ...open, answers: { ...open.answers, transfer_list: [other, running] } });
    const files = widget(page, "Archivos");
    await expect(files.locator(".vp-transfer")).toHaveCount(1);
    await expect(files).toContainText("fotos-vacaciones y 1 más");
    await expect(files).toContainText("1,2 de 2,9 GB");
    await files.getByRole("button", { name: "Cancelar" }).click();
    await app.sent("transfer_cancel", { id: "t1" });
    await app.emit("transfer", { ...running, state: "cancelled", percent: 0 });
    await expect(files).toContainText("Cancelado");
  });

  test("Files sends what is selected in Explorer to another running machine", async ({ app, page }) => {
    await app.open({ ...open, world: both });
    const files = widget(page, "Archivos");
    await expect(files).toContainText("Suelta archivos sobre la imagen");
    await files.getByRole("button", { name: "win11-pruebas" }).click();
    await app.sent("ps:Get-GpuVMExplorerSelection", { Name: VM });
    await expect(files).toContainText("Selecciona archivos en el Explorador de win10.");
    expect(await app.count("transfer_start")).toBe(0);
    await app.answer("ps:Get-GpuVMExplorerSelection", [{ name: VM, paths: ["C:\\Users\\gpuvm\\Desktop\\informe.pdf"], names: ["informe.pdf"] }]);
    await files.getByRole("button", { name: "win11-pruebas" }).click();
    await app.sent("transfer_start", { vm: "win11-pruebas", paths: ["C:\\Users\\gpuvm\\Desktop\\informe.pdf"], folder: "Recibidos", from: VM });
  });

  test("Clipboard lists what was copied on the PC and pastes an entry into the machine", async ({ app, page }) => {
    const items = [{ id: 1, kind: "text", text: "e2e-clip-1", chars: 10 }, { id: 2, kind: "image", width: 1280, height: 720, bytes: 412_000, thumb: null }];
    await app.open({ ...open, answers: { ...open.answers, clipboard_items: items } });
    const clip = widget(page, "Portapapeles");
    await expect(clip.locator("li")).toHaveText(["e2e-clip-1", "Imagen 1280 × 720"]);
    await app.emit("clipboard", [{ id: 3, kind: "files", names: ["informe.docx", "fotos"], count: 2, bytes: 14_680_064 }, ...items]);
    await expect(clip.locator("li").first()).toHaveText("informe.docx y 1 más · 14 MB");
    await clip.getByRole("button", { name: "Pegar en win10" }).nth(1).click();
    await app.sent("clipboard_send", { vm: VM, id: 1, folder: "Recibidos" });
  });

  test("Clipboard: On copy sends what is copied on its own, and Clear empties it", async ({ app, page }) => {
    await app.open({ ...open, answers: { ...open.answers, clipboard_items: [{ id: 1, kind: "text", text: "e2e-clip-1", chars: 10 }] } });
    const clip = widget(page, "Portapapeles");
    await app.sent("clipboard_auto", { vm: null });
    await clip.getByRole("button", { name: "Al copiar" }).click();
    await app.sent("clipboard_auto", { vm: VM });
    await expect(clip.getByRole("button", { name: "Al copiar" })).toHaveAttribute("aria-pressed", "true");
    await clip.getByRole("button", { name: "Borrar" }).click();
    await app.sent("clipboard_clear");
    await app.emit("clipboard", []);
    await expect(clip).toContainText("Copia algo en el PC");
  });

  test("a paste that fails says why on its row", async ({ app, page }) => {
    await app.open({ ...open, answers: { ...open.answers, clipboard_items: [{ id: 1, kind: "text", text: "e2e-clip-1", chars: 10 }] } });
    const clip = widget(page, "Portapapeles");
    await app.emit("clipboard-sent", { id: 1, vm: VM, error: "That copy is no longer there." });
    await expect(clip.locator(".sub.err")).toHaveText("That copy is no longer there.");
  });

  test("with notices in the side panel, the agent's row and its button are there", async ({ app, page }) => {
    await app.open({ ...open, prefs: { statusPlacement: "panel" }, answers: { ...open.answers, status_state: { vm: VM, items: [{ id: "agent", kind: "control", client: "c1", clientName: "Claude Code" }], placement: "panel" } } });
    const status = panel(page).getByRole("status");
    await expect(status).toContainText("Tienes el control");
    await status.getByRole("button", { name: "Volver al agente" }).click();
    await app.sent("status_action", { id: "agent" });
    await app.emit("status-items", { vm: VM, items: [], placement: "panel" });
    await expect(status).toHaveCount(0);
  });
});

test.describe("the main window after the panel's Home or Disconnect", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("Home from the panel leaves the picture connected and Home offers Open, which shows it again", async ({ app, page }) => {
    await app.open({ answers: { viewer_is_open: true } });
    await app.emit("viewer-home", { vm: VM });
    await app.sent("viewer_home", { vm: VM, keep: true });
    await expect(page.getByRole("heading", { level: 1, name: VM })).toBeVisible();
    await page.getByRole("button", { name: "Abrir", exact: true }).click();
    await app.sent("viewer_show", { vm: VM });
    expect(await app.count("job:Connect-GpuVM")).toBe(0);
  });

  test("after Disconnect, Open connects the machine again", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await app.emit("viewer", { vm: VM, msg: { type: "closed" } });
    await page.getByRole("button", { name: "Abrir", exact: true }).click();
    await app.sent("job:Connect-GpuVM", { Name: VM });
  });
});

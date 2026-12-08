import { test, expect } from "../support/gpuvm";

// agent-live (live.rs): only shapes arrive, in the machine's desktop pixels, never the typed text.
const step = (n: number, shapes: Record<string, unknown>[], over: Record<string, unknown> = {}) =>
  ({ phase: "start", step: n, clientName: "Claude Code", method: "input.act", intent: null, screen: { w: 1280, h: 800 }, shapes, ...over });

test.describe("the agent's live overlay", () => {
  test("a click glides the agent's cursor, with its name, to the spot and marks it", async ({ app, page }) => {
    await app.open({ label: "agent-live" });
    await app.emit("agent-live", step(1, [{ type: "click", x: 300, y: 240 }]));
    const cursor = page.locator(".lv-cursor");
    await expect(cursor).toHaveCSS("transform", "matrix(1, 0, 0, 1, 300, 240)");
    await expect(cursor.locator(".lv-name")).toHaveText("Claude Code");
    await expect(page.locator(".lv-mark.ring")).toHaveCount(1);
    await app.tick(800);
    await expect(page.locator(".lv-mark")).toHaveCount(0);
  });

  test("a double click leaves a double mark", async ({ app, page }) => {
    await app.open({ label: "agent-live" });
    await app.emit("agent-live", step(1, [{ type: "click", x: 980, y: 620, count: 2 }]));
    await expect(page.locator(".lv-mark.double")).toHaveCount(1);
  });

  test("keys show by name and typing shows only that it types, never the text", async ({ app, page }) => {
    await app.open({ label: "agent-live" });
    await app.emit("agent-live", step(1, [{ type: "move", x: 640, y: 400 }, { type: "key", keys: "ctrl+s" }]));
    await expect(page.locator(".lv-act")).toHaveText("Ctrl + S");
    await app.emit("agent-live", step(2, [{ type: "type", chars: 9 }]));
    await expect(page.locator(".lv-act")).toHaveText("Escribiendo");
    await app.tick(1500);
    await expect(page.locator(".lv-act")).toHaveCount(0);
  });

  test("a drag draws its stroke, which fades away afterwards", async ({ app, page }) => {
    await app.open({ label: "agent-live" });
    await app.emit("agent-live", step(1, [{ type: "drag", strokes: [[[100, 100], [400, 100], [400, 300]]], ms: 250 }]));
    const stroke = page.locator(".lv-strokes path");
    await expect(stroke).toHaveAttribute("d", "M100.0 100.0 L400.0 100.0 L400.0 300.0");
    await app.tick(1300);
    await expect(stroke).toHaveClass("fading");
    await app.tick(1000);
    await expect(stroke).toHaveCount(0);
  });

  test("the picture's size maps the machine's pixels into the window", async ({ app, page }) => {
    await app.open({ label: "agent-live" });
    await app.emit("agent-live", step(1, [{ type: "move", x: 1280, y: 800 }], { screen: { w: 2560, h: 1600 } }));
    await expect(page.locator(".lv-cursor")).toHaveCSS("transform", "matrix(1, 0, 0, 1, 640, 400)");
  });
});

// The drop zone over a machine's picture (dropzone.rs): viewer-drop says drag / over / card, transfer events the progress.
const transfer = (over: Record<string, unknown> = {}) => ({ id: "t1", vm: "win10", from: null, names: ["fotos-vacaciones", "informe.pdf"], state: "running",
  percent: 42, message: "Sending 42 % · 1.2 of 2.9 GB", error: null, items: [], ...over });

test.describe("the drop zone", () => {
  test("a drag over the picture says where the files go", async ({ app, page }) => {
    await app.open({ label: "viewer-drop", answers: { viewer_drop_state: { vm: "win10", state: "drag", id: null } } });
    await expect(page.getByText("Soltar para enviar")).toBeVisible();
    await expect(page.getByText("win10 · Escritorio › Recibidos")).toBeVisible();
    await expect(page.locator(".drop-veil")).not.toHaveClass(/over/);
    await app.emit("viewer-drop", { vm: "win10", state: "over", id: null });
    await expect(page.locator(".drop-veil")).toHaveClass(/over/);
  });

  test("after the drop, the card follows the copy and Cancel stops it", async ({ app, page }) => {
    await app.open({ label: "viewer-drop", answers: { viewer_drop_state: { vm: "win10", state: "drag", id: null } } });
    await app.emit("transfer", transfer());
    await app.emit("viewer-drop", { vm: "win10", state: "card", id: "t1" });
    const row = page.locator(".vp-transfer");
    await expect(row).toContainText("fotos-vacaciones y 1 más");
    await expect(row).toContainText("42 %");
    await expect(row).toContainText("1,2 de 2,9 GB");
    await row.getByRole("button", { name: "Cancelar" }).click();
    await app.sent("transfer_cancel", { id: "t1" });
  });

  test("a finished copy says where it landed and the card hides by itself a moment later", async ({ app, page }) => {
    await app.open({ label: "viewer-drop", answers: { viewer_drop_state: { vm: "win10", state: "card", id: "t1" }, transfer_list: [transfer()] } });
    await expect(page.locator(".vp-transfer")).toContainText("42 %");
    await app.emit("transfer", transfer({ state: "done", percent: 100, message: "", items: ["fotos-vacaciones", "informe.pdf"], folder: "Received" }));
    await expect(page.locator(".vp-transfer")).toContainText("En win10 › Recibidos");
    expect(await app.count("viewer_drop_hide")).toBe(0);
    await app.tick(3600);
    await app.sent("viewer_drop_hide");
  });

  test("a copy that doesn't fit says why", async ({ app, page }) => {
    app.allowError(/It doesn't fit/);
    await app.open({ label: "viewer-drop", answers: { viewer_drop_state: { vm: "win10", state: "card", id: "t1" } } });
    await app.emit("transfer", transfer({ state: "error", percent: 0, message: "", error: "It doesn't fit: it's 6200 MB and win10 has 4100 MB free." }));
    await expect(page.locator(".vp-transfer")).toHaveClass(/error/);
    await expect(page.locator(".vp-transfer .sub")).not.toBeEmpty();
  });
});

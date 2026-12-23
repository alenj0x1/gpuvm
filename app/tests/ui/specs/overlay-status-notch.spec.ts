import { test, expect } from "../support/gpuvm";

// The notch over a machine's picture (status.rs): the app sends { vm, items, placement } and the notch's buttons
// call status_action with the item's id ("live" takes control, "agent" resumes).
const state = (...items: Record<string, unknown>[]) => ({ vm: "win-agent", items, placement: "picture" });
const live = (over: Record<string, unknown> = {}) => ({ id: "live", kind: "live", client: "c1", clientName: "Claude Code", method: "input.act", intent: null, shape: "click", thinking: false, ...over });
const control = { id: "agent", kind: "control", client: "c1", clientName: "Claude Code" };

test.describe("the status notch", () => {
  test("shows the agent's intent while it works", async ({ app, page }) => {
    await app.open({ label: "status-notch", answers: { status_state: state(live({ method: "exec.run", intent: "Checking the notch" })) } });
    const notch = page.getByRole("status");
    await expect(notch).toHaveText(/Claude Code · Checking the notch/);
    await expect(notch).toHaveClass(/\bon\b/);
  });

  test("says what the agent does when it gives no intent", async ({ app, page }) => {
    await app.open({ label: "status-notch", answers: { status_state: state(live({ shape: "draw" })) } });
    const notch = page.getByRole("status");
    await expect(notch).toContainText("Claude Code · Dibujando");
    await app.emit("status-notch", state(live({ method: "exec.run", shape: null })));
    await expect(notch).toContainText("Claude Code · Ejecutando un comando");
    await app.emit("status-notch", state(live({ thinking: true })));
    await expect(notch).toContainText("Claude Code · Pensando…");
  });

  test("Take control pauses the agent, and the notch then offers to give it back", async ({ app, page }) => {
    await app.open({ label: "status-notch", answers: { status_state: state(live({ intent: "Hover check" })) } });
    const notch = page.getByRole("status");
    await expect(notch).toContainText("Hover check");
    await notch.getByRole("button", { name: "Tomar el control" }).click();
    await app.sent("status_action", { id: "live" });
    await app.emit("status-notch", state(control));
    await expect(notch).toContainText("Tomaste el control · Claude Code en pausa");
    await notch.getByRole("button", { name: "Volver al agente" }).click();
    await app.sent("status_action", { id: "agent" });
    expect(await app.count("status_action")).toBe(2);
  });

  test("news that arrives late doesn't cover that the person has control", async ({ app, page }) => {
    await app.open({ label: "status-notch", answers: { status_state: { ...state(live({ intent: "Hover check" })), seq: 4 } } });
    const notch = page.getByRole("status");
    await expect(notch).toContainText("Hover check");
    await app.emit("status-notch", { ...state(control), seq: 6 });
    await expect(notch).toContainText("Tomaste el control");
    await app.emit("status-notch", { ...state(live({ method: null, shape: null })), seq: 5 });
    await app.emit("status-place", { under: true });
    await expect(page.locator(".sn-stage")).toHaveClass(/\bunder\b/);
    await expect(notch).toContainText("Tomaste el control");
    await app.emit("status-notch", { ...state(live({ thinking: true })), seq: 7 });
    await expect(notch).toContainText("Pensando…");
  });

  test("a paused agent can be resumed from the notch", async ({ app, page }) => {
    await app.open({ label: "status-notch", answers: { status_state: state({ id: "agent", kind: "paused", client: "c1", clientName: "Claude Code" }) } });
    const notch = page.getByRole("status");
    await expect(notch).toContainText("Claude Code en pausa");
    await notch.getByRole("button", { name: "Reanudar" }).click();
    await app.sent("status_action", { id: "agent" });
  });

  test("an action the app can't do says why in the notch", async ({ app, page }) => {
    app.allowError(/That notice already went|Ese aviso ya se fue/);
    await app.open({ label: "status-notch", answers: { status_state: state(control) } });
    await app.fail("status_action", "That notice already went.");
    const notch = page.getByRole("status");
    await notch.getByRole("button", { name: "Volver al agente" }).click();
    await expect(notch).toContainText("Ese aviso ya se fue.");
    await expect(notch.getByRole("button", { name: "Volver al agente" })).toBeEnabled();
  });

  test("a delivery shows its copy, then where it was saved", async ({ app, page }) => {
    await app.open({ label: "status-notch", answers: { status_state: state({ id: "copy:o1", kind: "copy", state: "copying", name: "report.md", error: null }) } });
    const notch = page.getByRole("status");
    await expect(notch).toContainText("Copiando report.md…");
    await app.emit("status-notch", state({ id: "copy:o1", kind: "copy", state: "accepted", name: "report.md", error: null }));
    await expect(notch).toContainText("report.md guardado en Descargas");
  });

  test("a delivery that couldn't be saved says why", async ({ app, page }) => {
    await app.open({ label: "status-notch", answers: { status_state: state({ id: "copy:o1", kind: "copy", state: "failed", name: "report.md", error: "That copy is no longer there." }) } });
    await expect(page.getByRole("status")).toContainText("No se pudo guardar report.md. Esa copia ya no está.");
  });

  test("a recording shows its running time, and its notice once saved", async ({ app, page }) => {
    await app.open({ label: "status-notch", answers: { status_state: state({ id: "recording", kind: "recording", since: Date.now() - 83_000 }) } });
    const notch = page.getByRole("status");
    await expect(notch).toContainText("Grabando");
    await expect(notch.locator(".sn-time")).toHaveText(/^01:2\d$/);
    await app.emit("status-notch", state({ id: "notice:2", kind: "notice", key: "recording" }));
    await expect(notch).toHaveText("Grabación guardada");
  });

  test("each notice says what happened", async ({ app, page }) => {
    await app.open({ label: "status-notch", answers: { status_state: state({ id: "notice:1", kind: "notice", key: "shot" }) } });
    const notch = page.getByRole("status");
    const notices: [string, string][] = [["shot", "Captura guardada"], ["replay", "Clip guardado"], ["replay-off", "Activa los últimos 30 s en Ajustes"], ["disk-full", "No hay espacio en el disco"], ["error", "No se pudo guardar"], ["pad-hidden", "Otro programa oculta tu control"]];
    for (const [key, text] of notices) {
      await app.emit("status-notch", state({ id: `notice:${key}`, kind: "notice", key }));
      await expect(notch).toHaveText(text);
    }
  });

  // The agent's row sits nearest the edge the notch is on, then the recording, then notices.
  const mixed = state({ id: "notice:1", kind: "notice", key: "shot" }, { id: "recording", kind: "recording", since: Date.now() }, control);
  test("on a notch at the bottom the agent's row is the lowest", async ({ app, page }) => {
    await app.open({ label: "status-notch", answers: { status_state: mixed } });
    await expect(page.locator(".sn-row .sn-text")).toHaveText(["Captura guardada", "Grabando", "Tomaste el control · Claude Code en pausa"]);
  });

  test("on a notch at the top the agent's row is the highest", async ({ app, page }) => {
    await app.open({ label: "status-notch", answers: { status_state: mixed }, prefs: { notchPos: { x: 0.5, y: 0 } } });
    await expect(page.locator(".sn-row .sn-text")).toHaveText(["Tomaste el control · Claude Code en pausa", "Grabando", "Captura guardada"]);
  });

  test("the notch tells the app its size, and slides away when nothing is left", async ({ app, page }) => {
    await app.open({ label: "status-notch", answers: { status_state: state(control) } });
    const sized = await app.sent("status_resize");
    expect(Number(sized.args.width)).toBeGreaterThan(100);
    expect(Number(sized.args.height)).toBeGreaterThan(20);
    const notch = page.getByRole("status");
    await expect(notch).toHaveClass(/\bon\b/);
    await app.emit("status-notch", state());
    await expect(notch).not.toHaveClass(/\bon\b/);
  });
});

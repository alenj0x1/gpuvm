import { test, expect } from "../support/gpuvm";

// The administrator prompt card (prompt.rs) for a machine whose picture isn't on screen: it answers through the
// narrow card_answer command with the prompt's machine and id.
const prompt = (over: Record<string, unknown> = {}) => ({ name: "win10", id: 7, app: "Steam Setup", publisher: "Valve Corp.", ...over });

test.describe("the administrator prompt card", () => {
  test("names the machine, the program and its publisher, and Allow answers yes", async ({ app, page }) => {
    await app.open({ label: "prompt", world: { adminPrompts: [prompt()] } });
    const card = page.getByRole("alertdialog", { name: "win10 pide permiso de administrador" });
    await expect(card).toContainText("Steam Setup");
    await expect(card).toContainText("Valve Corp.");
    await card.getByRole("button", { name: "Permitir" }).click();
    await app.sent("card_answer", { name: "win10", id: 7, allow: true });
  });

  test("Deny answers no", async ({ app, page }) => {
    await app.open({ label: "prompt", world: { adminPrompts: [prompt()] } });
    await page.getByRole("button", { name: "Rechazar" }).click();
    await app.sent("card_answer", { name: "win10", id: 7, allow: false });
    expect(await app.count("card_answer")).toBe(1);
  });

  test("a program with no publisher, or Windows' 'Unknown', is shown as unknown", async ({ app, page }) => {
    await app.open({ label: "prompt", world: { adminPrompts: [prompt({ app: null, publisher: null })] } });
    const card = page.getByRole("alertdialog");
    await expect(card.locator(".prompt-name")).toHaveText("Un programa");
    await expect(card.locator(".prompt-publisher")).toHaveText("Editor desconocido");
    await expect(card.locator(".prompt-publisher")).toHaveClass(/unknown/);
    await app.emit("admin-prompt", [prompt({ id: 8, publisher: "Desconocido" })]);
    await expect(card.locator(".prompt-name")).toHaveText("Steam Setup");
    await expect(card.locator(".prompt-publisher")).toHaveText("Editor desconocido");
  });

  test("while the machine still reads the prompt, only Deny can answer", async ({ app, page }) => {
    await app.open({ label: "prompt", world: { adminPrompts: [prompt({ app: null, publisher: null, reading: true })] } });
    const card = page.getByRole("alertdialog");
    await expect(card.getByRole("button", { name: "Permitir" })).toBeDisabled();
    await expect(card.getByRole("button", { name: "Rechazar" })).toBeEnabled();
    await app.emit("admin-prompt", [prompt()]);
    await expect(card.getByRole("button", { name: "Permitir" })).toBeEnabled();
  });

  test("an answer that fails says why and can be tried again", async ({ app, page }) => {
    app.allowError(/The prompt is gone/);
    await app.open({ label: "prompt", world: { adminPrompts: [prompt()] } });
    await app.fail("card_answer", "The prompt is gone.");
    const card = page.getByRole("alertdialog");
    await card.getByRole("button", { name: "Permitir" }).click();
    await expect(card.locator(".error-text")).toHaveText("The prompt is gone.");
    await card.getByRole("button", { name: "Permitir" }).click();
    await expect.poll(() => app.count("card_answer")).toBe(2);
  });

  test("the next prompt replaces an answered one, and the card goes when none is left", async ({ app, page }) => {
    await app.open({ label: "prompt", world: { adminPrompts: [prompt(), prompt({ name: "win11-pruebas", id: 3, app: "Setup.exe" })] } });
    await page.getByRole("button", { name: "Permitir" }).click();
    await app.sent("card_answer", { name: "win10", id: 7, allow: true });
    await app.emit("admin-prompt", [prompt({ name: "win11-pruebas", id: 3, app: "Setup.exe" })]);
    const next = page.getByRole("alertdialog", { name: "win11-pruebas pide permiso de administrador" });
    await expect(next).toContainText("Setup.exe");
    await expect(next.getByRole("button", { name: "Permitir" })).toBeEnabled();
    await app.emit("admin-prompt", []);
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
  });
});

import { test, expect } from "../support/gpuvm";

// The dock over a machine's picture that asks the person about one agent request (agent.rs show_dock). It gets the
// broker's own request, answers through agent_dock_answer / agent_dock_resume, and goes when the app sends null.
const request = (over: Record<string, unknown> = {}) => ({
  id: "r1", connection: "c1", client: "c1", clientName: "Claude Code", machine: "win-agent", state: "pending",
  kind: "network", title: "Connect to github.com", reason: "Download the latest release of GpuVM",
  createdAt: Date.now(), expiresAt: Date.now() + 54_000, ...over,
});
// The broker's send request carries its paths, files and bytes at the top (agent.rs send_paths).
const sendFile = { id: "r-send", kind: "send", title: "", reason: "The installer to test",
  paths: ["C:\\Users\\you\\Downloads\\tag-send.txt"], bytes: 18_432, files: 1 };
const sendFolder = { id: "r-folder", kind: "send", title: "", reason: null,
  paths: ["C:\\Users\\you\\Documents\\fotos-vacaciones"], bytes: 1_288_490_188, files: 342 };
// agent.rs offer_request: a pending delivery is docked as kind "deliver" with its file.
const offer = { id: "offer:o1", offerId: "o1", kind: "deliver", title: "Deliver report.md", reason: "Results of the installer test",
  file: { name: "report.md", sizeBytes: 18_432 } };
const human = { id: "human:c1", kind: "admin", title: "Windows asks for a password", reason: null, human: true, createdAt: 0, expiresAt: null };

test.describe("the agent's request dock", () => {
  test("a request_approval shows its title, who asks and the agent's words, and Allow answers it", async ({ app, page }) => {
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request() } });
    const dock = page.getByRole("alertdialog", { name: "Conectarse a github.com" });
    await expect(dock).toBeVisible();
    await expect(dock).toContainText("Claude Code");
    await expect(dock).toContainText("En palabras del agente");
    await expect(dock).toContainText("Download the latest release of GpuVM");
    await expect(dock.locator(".agent-said")).toHaveCSS("box-shadow", "none");
    await expect(dock.getByText(/^\d+ s$/)).toBeVisible();
    await dock.getByRole("button", { name: "Permitir" }).click();
    await app.sent("agent_dock_answer", { id: "r1", allow: true, forTask: false });
    await app.emit("agent-dock", { request: null });
    await expect(dock).not.toHaveClass(/\bon\b/);
  });

  test("Allow and Refuse wait until the dock is armed, so a click meant for the picture never answers", async ({ app, page }) => {
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request() } });
    await page.clock.pauseAt(new Date(Date.now() + 60_000));
    await app.emit("agent-dock", { request: request({ id: "r-armed" }) });
    const dock = page.getByRole("alertdialog", { name: "Conectarse a github.com" });
    await expect(dock.getByRole("button", { name: "Permitir" })).toBeDisabled();
    await expect(dock.getByRole("button", { name: "Rechazar" })).toBeDisabled();
    await app.tick(800);
    await expect(dock.getByRole("button", { name: "Permitir" })).toBeEnabled();
    await expect(dock.getByRole("button", { name: "Rechazar" })).toBeEnabled();
    expect(await app.count("agent_dock_answer")).toBe(0);
  });

  test("Refuse answers no, and a second request takes the dock's place", async ({ app, page }) => {
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request() } });
    await page.getByRole("button", { name: "Rechazar" }).click();
    await app.sent("agent_dock_answer", { id: "r1", allow: false, forTask: false });
    await app.emit("agent-dock", { request: request({ id: "r2", kind: "admin", title: "Install Visual Studio Build Tools as administrator", reason: "The build needs MSVC" }) });
    const second = page.getByRole("alertdialog", { name: "Instalar Visual Studio Build Tools como administrador" });
    await expect(second).toBeVisible();
    await expect(second.getByRole("button", { name: "Rechazar" })).toBeEnabled();
    await second.getByRole("button", { name: "Rechazar" }).click();
    await app.sent("agent_dock_answer", { id: "r2", allow: false });
  });

  test("the right-click menu allows a request for the rest of the task", async ({ app, page }) => {
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request() } });
    const dock = page.getByRole("alertdialog", { name: "Conectarse a github.com" });
    await expect(dock.getByRole("button", { name: "Permitir" })).toBeEnabled();
    await dock.click({ button: "right" });
    const menu = page.getByRole("menu");
    await expect(menu.getByRole("menuitem")).toHaveText(["Permitir", "Permitir en esta tarea", "Rechazar"]);
    await menu.getByRole("menuitem", { name: "Permitir en esta tarea" }).click();
    await app.sent("agent_dock_answer", { id: "r1", allow: true, forTask: true });
    expect(await app.count("agent_dock_answer")).toBe(1);
  });

  test("send_file names the file it copies to the machine and can't be allowed for the whole task", async ({ app, page }) => {
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request(sendFile) } });
    const dock = page.getByRole("alertdialog", { name: "Claude Code quiere copiar a win-agent" });
    await expect(dock).toContainText("C:\\Users\\you\\Downloads\\tag-send.txt");
    await expect(dock).toContainText("18 KB");
    await expect(dock.getByRole("button", { name: "Permitir" })).toBeEnabled();
    await dock.click({ button: "right" });
    await expect(page.getByRole("menu").getByRole("menuitem")).toHaveText(["Permitir", "Rechazar"]);
    await page.getByRole("menu").getByRole("menuitem", { name: "Rechazar" }).click();
    await app.sent("agent_dock_answer", { id: "r-send", allow: false, forTask: false });
  });

  test("a folder send shows how many files and how much, and Allow copies it", async ({ app, page }) => {
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request(sendFolder) } });
    const dock = page.getByRole("alertdialog", { name: "Claude Code quiere copiar a win-agent" });
    await expect(dock).toContainText("fotos-vacaciones");
    await expect(dock).toContainText("342 archivos · 1,2 GB");
    await dock.getByRole("button", { name: "Permitir" }).click();
    await app.sent("agent_dock_answer", { id: "r-folder", allow: true, forTask: false });
  });

  test("a send whose paths didn't arrive can be refused but never allowed", async ({ app, page }) => {
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request({ id: "r-empty", kind: "send", title: "", paths: ["  "], bytes: 0, files: 0 }) } });
    const dock = page.getByRole("alertdialog", { name: "Claude Code quiere copiar a win-agent" });
    await expect(dock.getByRole("button", { name: "Rechazar" })).toBeEnabled();
    await expect(dock.getByRole("button", { name: "Permitir" })).toBeDisabled();
  });

  test("offer_file asks to accept the delivery with the agent's note, and Accept takes it", async ({ app, page }) => {
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request(offer) } });
    const dock = page.getByRole("alertdialog", { name: /^Entregar report ?\.md$/ });
    await expect(dock).toContainText("Results of the installer test");
    await expect(dock).toContainText("Claude Code · 18 KB");
    await expect(dock).not.toContainText("Puede ejecutar programas");
    await dock.getByRole("button", { name: "Aceptar" }).click();
    await app.sent("agent_dock_answer", { id: "offer:o1", allow: true, forTask: false });
  });

  test("Refuse on an offer sends no", async ({ app, page }) => {
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request(offer) } });
    await page.getByRole("alertdialog", { name: /^Entregar report ?\.md$/ }).getByRole("button", { name: "Rechazar" }).click();
    await app.sent("agent_dock_answer", { id: "offer:o1", allow: false, forTask: false });
  });

  test("a delivery that is really a program warns that it can run programs, keeping its whole extension", async ({ app, page }) => {
    const name = "Quarterly report for the board meeting final version signed copy.pdf                .exe";
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request({ ...offer, title: "", file: { name, sizeBytes: 734_208 } }) } });
    const dock = page.getByRole("alertdialog");
    await expect(dock).toContainText("Puede ejecutar programas en tu PC");
    await expect(dock.locator(".file-name-ext")).toHaveText(".exe");
  });

  test("restore_point_revert asks with Allow", async ({ app, page }) => {
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request({ id: "r-revert", kind: "revert", title: "Go back to the restore point Before installing", reason: "The installer left the machine broken" }) } });
    const dock = page.getByRole("alertdialog", { name: "Volver al punto Before installing" });
    await expect(dock).toContainText("The installer left the machine broken");
    await dock.getByRole("button", { name: "Permitir" }).click();
    await app.sent("agent_dock_answer", { id: "r-revert", allow: true });
  });

  test("an answer the app refuses shows why and leaves the buttons usable", async ({ app, page }) => {
    app.allowError(/The request just appeared|La solicitud acaba de aparecer/);
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request() } });
    await app.fail("agent_dock_answer", "The request just appeared.");
    const dock = page.getByRole("alertdialog", { name: "Conectarse a github.com" });
    await dock.getByRole("button", { name: "Permitir" }).click();
    await expect(dock.locator(".dock-error")).toHaveText("La solicitud acaba de aparecer.");
    await expect(dock.getByRole("button", { name: "Permitir" })).toBeEnabled();
    await dock.getByRole("button", { name: "Permitir" }).click();
    await expect.poll(() => app.count("agent_dock_answer")).toBe(2);
  });

  test("request_human shows the agent's message and Return to agent hands the machine back", async ({ app, page }) => {
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request(human) } });
    const dock = page.getByRole("alertdialog", { name: "Claude Code te necesita" });
    await expect(dock).toContainText("Windows pide una contraseña");
    await expect(dock.getByRole("button", { name: "Rechazar" })).toHaveCount(0);
    await dock.getByRole("button", { name: "Volver al agente" }).click();
    await app.sent("agent_dock_resume", { id: "human:c1" });
    expect(await app.count("agent_dock_answer")).toBe(0);
  });

  test("a request the agent withdraws leaves the dock", async ({ app, page }) => {
    await app.open({ label: "agent-dock", answers: { agent_dock_request: request(human) } });
    const dock = page.getByRole("alertdialog", { name: "Claude Code te necesita" });
    await expect(dock).toHaveClass(/\bon\b/);
    await app.emit("agent-dock", { request: null });
    await expect(dock).not.toHaveClass(/\bon\b/);
  });
});

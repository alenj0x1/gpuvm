import type { Page } from "@playwright/test";
import { test, expect } from "../support/gpuvm";
import { defaultWorld, type World } from "../fake/world";

// The Agents page reads the broker through ps (Get-GpuVMAgentClient, -Request, -Offer, -Settings, -Broker, -History)
// and answers through Resolve-GpuVMAgentRequest / -Offer, Suspend/Resume-GpuVMAgent and Stop-GpuVMAgentClient.
const now = Date.now();
const client = (over: Record<string, unknown> = {}) => ({
  id: "c1", name: "Claude Code", version: "2.4.1", connectedAt: now - 380_000, machine: "win10", state: "working",
  task: "Test the GpuVM installer in a clean Windows", reason: null, steps: 42, maxSteps: 200, minutes: 6, maxMinutes: 60,
  actions: [{ id: 2, at: now - 4_000, method: "input.act", text: "Clicked Next", ok: true }, { id: 1, at: now - 9_000, method: "screen.capture", text: "Took a screenshot", ok: true }],
  ...over,
});
const req = (over: Record<string, unknown> = {}) => ({
  id: "r-net", connection: "c1", clientName: "Claude Code", machine: "win10", kind: "network", title: "Connect to github.com",
  reason: "Download the latest release of GpuVM", createdAt: now - 6_000, expiresAt: now + 600_000, state: "pending", ...over,
});
const offer = (over: Record<string, unknown> = {}) => ({
  id: "o1", machine: "win10", connection: "c1", clientName: "Claude Code", name: "report.md", sizeBytes: 18_432,
  note: "Results of the installer test", createdAt: now - 40_000, state: "pending", ...over,
});
const history = [
  { id: "h1", client: "Claude Code", version: "2.4.1", task: "Probar el instalador de GpuVM", machines: ["win10"], start: now - 3 * 3600e3 - 22 * 60e3, end: now - 3 * 3600e3,
    steps: 340, runs: 18, approvals: 2, offers: 2, controls: 1, ended: "done" },
  { id: "h2", client: "Cursor", version: "1.9", task: null, machines: ["win11-pruebas"], start: now - 26 * 3600e3 - 41 * 60e3, end: now - 26 * 3600e3,
    steps: 4, runs: 0, approvals: 0, offers: 0, controls: 0, ended: "stopped" },
  { id: "h3", client: "Claude Code", version: "2.4.0", task: "Noche estrellada en Paint", machines: ["win10"], start: now - 2 * 3600e3 - 60 * 60e3, end: now - 2 * 3600e3,
    steps: 1210, runs: 0, approvals: 0, offers: 0, controls: 0, ended: "limit" },
];
const recording = { machine: "win10", client: "c1", clientName: "Claude Code", path: "C:\\Users\\you\\Videos\\GpuVM\\win10\\win10 2026-12-07 09.40.02.mp4",
  name: "win10 2026-12-07 09.40.02.mp4", durationMs: 412_000, bytes: 96_000_000, at: now - 3600e3 };

function agentsWorld(agents: Partial<World["agents"]>): Partial<World> {
  return { agents: { ...defaultWorld().agents, ...agents } };
}

async function openAgents(page: Page, label = "Agentes") {
  await page.locator("aside").first().getByRole("button", { name: label }).click();
  await expect(page).toHaveURL(/#%3Aagents$/);
}

test.describe("the Agents page", () => {
  test("with no agent it offers to connect Claude Code, or shows the command when Claude Code isn't installed", async ({ app, page }) => {
    await app.open();
    await openAgents(page);
    await expect(page.getByText("Ningún agente conectado")).toBeVisible();
    await expect(page.locator(".ag-command code")).toHaveText('claude mcp add gpuvm -- "C:\\Program Files\\GpuVM\\gpuvm-mcp.exe" --mcp');
    await expect(page.getByText("Sin entregas")).toBeVisible();
    await expect(page.getByText("Aún no hay sesiones")).toBeVisible();
  });

  test("Connect adds GpuVM to Claude Code", async ({ app, page }) => {
    await app.open({ answers: { claude_code_state: { cli: true, added: false, current: false, allowed: false } } });
    await openAgents(page);
    await page.getByRole("button", { name: "Conectar" }).click();
    await app.sent("connect_claude_code");
    await expect(page.getByText("Conectado a Claude Code")).toBeVisible();
    await expect(page.getByRole("button", { name: "Conectar" })).toHaveCount(0);
  });

  test("a broker that can't listen says the agents can't reach their machines", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ broker: { listening: false, error: "Another program holds the agents' channel." } }) });
    await openAgents(page);
    await expect(page.locator(".error-notice")).toContainText("Los agentes no llegan a sus máquinas: Another program holds the agents' channel.");
  });

  test("a connected agent shows its task, state, budget and machine", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ clients: [client()] }) });
    await openAgents(page);
    const card = page.locator(".ag-client");
    await expect(card).toContainText("Claude Code");
    await expect(card).toContainText("Test the GpuVM installer in a clean Windows");
    await expect(card.locator(".ag-state")).toHaveText("Trabajando");
    await expect(card.locator(".ag-budget-text")).toHaveText(/^42 acciones\s*·\s*6 min\s*·\s*Límite 60 min$/);
    await expect(card.getByRole("button", { name: "win10" })).toBeVisible();
    await expect(card).toContainText("Versión 2.4.1 · conectado hace 6 min");
  });

  test("Pause, Take control and Stop act on that agent's connection", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ clients: [client()] }) });
    await openAgents(page);
    const card = page.locator(".ag-client");
    await card.getByRole("button", { name: "Pausar" }).click();
    await app.sent("ps:Suspend-GpuVMAgent", { Connection: "c1", Reason: "person", Message: "Paused by you" });
    await expect(card.locator(".ag-state")).toHaveText("En pausa");
    await card.getByRole("button", { name: "Tomar el control" }).click();
    await app.sent("ps:Suspend-GpuVMAgent", { Connection: "c1", Reason: "control", Message: "You took control" });
    await expect(card.locator(".ag-state")).toHaveText("Tienes el control");
    await card.getByRole("button", { name: "Detener" }).click();
    await app.sent("ps:Stop-GpuVMAgentClient", { Connection: "c1" });
    expect(await app.world((w) => w.agents.clients.map((c) => [c.state, c.machine]))).toEqual([["stopped", null]]);
  });

  test("a paused agent resumes on its machine, and one you took control of goes back to the agent", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ clients: [client({ state: "paused", reason: "Paused by you" })] }) });
    await openAgents(page);
    const card = page.locator(".ag-client");
    await expect(card.locator(".ag-state")).toHaveText("En pausa");
    await card.getByRole("button", { name: "Reanudar" }).click();
    await app.sent("ps:Resume-GpuVMAgent", { Name: "win10", Connection: "c1" });
    await expect(card.locator(".ag-state")).toHaveText("Trabajando");
    await card.getByRole("button", { name: "Tomar el control" }).click();
    await app.sent("ps:Suspend-GpuVMAgent", { Connection: "c1", Reason: "control" });
    await expect(card.locator(".ag-state")).toHaveText("Tienes el control");
    await card.getByRole("button", { name: "Volver al agente" }).click();
    await expect.poll(() => app.count("ps:Resume-GpuVMAgent")).toBe(2);
  });

  test("an agent on a machine with no display can only be stopped", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ clients: [client({ state: "idle" })], machines: [{ name: "win10", state: "no-display", lastError: null }] }) });
    await openAgents(page);
    const card = page.locator(".ag-client");
    await expect(card.locator(".ag-state")).toHaveText("Sin pantalla");
    await expect(card).toContainText("El agente no ve la pantalla de esta máquina.");
    await expect(card.getByRole("button", { name: "Pausar" })).toHaveCount(0);
    await card.getByRole("button", { name: "Detener" }).click();
    await app.sent("ps:Stop-GpuVMAgentClient", { Connection: "c1" });
  });

  test("Stop all asks first, then stops every working agent", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ clients: [client(), client({ id: "c2", name: "Cursor", machine: "win11-pruebas", state: "paused" }), client({ id: "c3", name: "Visual Studio Code", machine: null, state: "idle" })] }) });
    await openAgents(page);
    await page.getByRole("button", { name: "Detener todos" }).click();
    await page.getByRole("button", { name: "Cancelar" }).click();
    await expect(page.getByRole("button", { name: "Detener todos" })).toBeVisible();
    expect(await app.count("ps:Stop-GpuVMAgentClient")).toBe(0);
    await page.getByRole("button", { name: "Detener todos" }).click();
    await page.getByRole("button", { name: "Detener 2 agentes" }).click();
    await app.sent("ps:Stop-GpuVMAgentClient", { All: true });
  });

  test("Approve from the client turns on its low-risk approvals", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ clients: [client()] }) });
    await openAgents(page);
    const box = page.getByRole("checkbox", { name: /Aprobar desde Claude Code/ });
    await expect(box).toHaveAttribute("aria-checked", "false");
    await box.click();
    await app.sent("ps:Set-GpuVMAgentClient", { Name: "Claude Code", ClientApprovals: true });
    await expect(box).toHaveAttribute("aria-checked", "true");
  });

  test("a request is allowed once armed, and leaves the list", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ clients: [client({ state: "waiting", reason: "Waiting for your approval" })], requests: [req()] }) });
    await openAgents(page);
    const row = page.locator(".ag-request");
    await expect(row).toContainText("Conectarse a github.com");
    await expect(row).toContainText("Claude Code · win10");
    await expect(row).toContainText("Download the latest release of GpuVM");
    await expect(row.locator(".agent-said")).toHaveCSS("box-shadow", "none");
    await expect(row.getByText("10 min")).toBeVisible();
    await row.getByRole("button", { name: "Permitir" }).click();
    await app.sent("ps:Resolve-GpuVMAgentRequest", { Id: "r-net", Allow: true });
    expect((await app.sent("ps:Resolve-GpuVMAgentRequest")).args).not.toHaveProperty("ForTask");
    await expect(page.locator(".ag-request")).toHaveCount(0);
  });

  test("Refuse answers no", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ requests: [req({ id: "r-admin", kind: "admin", title: "Install Visual Studio Build Tools as administrator" })] }) });
    await openAgents(page);
    const row = page.locator(".ag-request");
    await expect(row).toContainText("Instalar Visual Studio Build Tools como administrador");
    await row.getByRole("button", { name: "Rechazar" }).click();
    await app.sent("ps:Resolve-GpuVMAgentRequest", { Id: "r-admin", Allow: false });
  });

  test("the right-click menu allows a request for the rest of the task", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ requests: [req()] }) });
    await openAgents(page);
    const row = page.locator(".ag-request");
    await expect(row.getByRole("button", { name: "Permitir" })).toBeEnabled();
    await row.click({ button: "right" });
    await expect(page.getByRole("menu").getByRole("menuitem")).toHaveText(["Permitir", "Permitir en esta tarea", "Rechazar"]);
    await page.getByRole("menuitem", { name: "Permitir en esta tarea" }).click();
    await app.sent("ps:Resolve-GpuVMAgentRequest", { Id: "r-net", Allow: true, ForTask: true });
  });

  test("a copy from this PC names its path and is never allowed for the whole task", async ({ app, page }) => {
    const send = req({ id: "r-send", kind: "send", title: "", reason: "The installer to test", paths: ["C:\\Users\\you\\Downloads\\GpuVM_0.9.0_x64-setup.exe"], bytes: 48_234_496, files: 1 });
    await app.open({ world: agentsWorld({ requests: [send] }) });
    await openAgents(page);
    const row = page.locator(".ag-request");
    await expect(row).toContainText("Claude Code quiere copiar a win10");
    await expect(row).toContainText("C:\\Users\\you\\Downloads\\GpuVM_0.9.0_x64-setup.exe");
    await expect(row).toContainText("46 MB");
    await expect(row.getByRole("button", { name: "Permitir" })).toBeEnabled();
    await row.click({ button: "right" });
    await expect(page.getByRole("menu").getByRole("menuitem")).toHaveText(["Permitir", "Rechazar"]);
    await page.getByRole("menuitem", { name: "Permitir" }).click();
    await app.sent("ps:Resolve-GpuVMAgentRequest", { Id: "r-send", Allow: true });
  });

  test("an answer that fails says why on the request", async ({ app, page }) => {
    app.allowError(/The request already ended/);
    await app.open({ world: agentsWorld({ requests: [req()] }) });
    await app.fail("ps:Resolve-GpuVMAgentRequest", "The request already ended.");
    await openAgents(page);
    const row = page.locator(".ag-request");
    await row.getByRole("button", { name: "Rechazar" }).click();
    await expect(row.locator(".error-text")).toHaveText("The request already ended.");
    await expect(row.getByRole("button", { name: "Rechazar" })).toBeEnabled();
  });

  test("an agent that needs the person shows its message, and Return to agent resumes it", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ clients: [client({ state: "human", reason: "Windows asks for a password" })] }) });
    await openAgents(page);
    const row = page.locator(".ag-request.human");
    await expect(row).toContainText("Windows pide una contraseña");
    await expect(row.getByRole("button", { name: "Rechazar" })).toHaveCount(0);
    await row.getByRole("button", { name: "Volver al agente" }).click();
    await app.sent("ps:Resume-GpuVMAgent", { Name: "win10", Connection: "c1" });
    await expect(row).toHaveCount(0);
    await expect(page.locator(".ag-client .ag-state")).toHaveText("Trabajando");
  });

  test("View on an agent that needs the person opens its machine", async ({ app, page }) => {
    await app.open({ jobs: "hold", world: agentsWorld({ clients: [client({ state: "human", reason: "Windows asks for a password" })] }) });
    await openAgents(page);
    await page.locator(".ag-request.human").getByRole("button", { name: "Ver", exact: true }).click();
    await app.sent("job:Connect-GpuVM", { Name: "win10" });
  });

  test("a new state pushed by the app shows at once, without waiting for the next read", async ({ app, page }) => {
    await app.open();
    await openAgents(page);
    await expect(page.getByText("Ningún agente conectado")).toBeVisible();
    await app.emit("agents-state", { clients: [client({ name: "Cursor" })], requests: [req()], offers: [], machines: [], settings: { clients: {} }, broker: { listening: true }, recordings: [] });
    await expect(page.locator(".ag-client")).toContainText("Cursor");
    await expect(page.locator(".ag-request")).toContainText("Conectarse a github.com");
  });
});

test.describe("requests nobody answered", () => {
  const missed = (over: Record<string, unknown> = {}) => req({ id: "r-missed", state: "expired", createdAt: now - 25 * 60_000, expiresAt: now - 15 * 60_000, ...over });

  test("one that ran out stays listed as unanswered, with nothing left to answer", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ requests: [missed()] }) });
    await openAgents(page);
    const section = page.locator(".ag-section", { has: page.getByText("Solicitudes", { exact: true }) });
    await expect(section).toContainText("Se acabó el tiempo sin tu respuesta, así que se rechazaron.");
    const row = section.locator(".ag-request.expired");
    await expect(row).toContainText("Conectarse a github.com");
    await expect(row).toContainText("Claude Code · win10 · 15 min");
    await expect(row).toContainText("Sin respuesta");
    await expect(row.getByRole("button")).toHaveCount(0);
    await expect(page.locator("aside").first().getByRole("button", { name: "Agentes" })).toHaveText("Agentes");
  });

  test("they come after what still waits, the latest five of the last day", async ({ app, page }) => {
    const old = Array.from({ length: 7 }, (_, i) => missed({ id: `r-${i}`, title: `Paso ${i}`, expiresAt: now - (i + 1) * 60_000 }));
    await app.open({ world: agentsWorld({ clients: [client({ state: "waiting" })], requests: [
      missed({ id: "r-days", title: "Paso viejo", expiresAt: now - 25 * 3600e3 }), ...old, missed({ id: "r-no", title: "Paso retirado", state: "withdrawn" }), req(),
    ] }) });
    await openAgents(page);
    const rows = page.locator(".ag-request");
    await expect(rows).toHaveCount(6);
    await expect(rows.nth(0)).toContainText("Conectarse a github.com");
    await expect(rows.nth(0).getByRole("button", { name: "Permitir" })).toBeVisible();
    for (let i = 0; i < 5; i++) await expect(rows.nth(i + 1)).toContainText(`Paso ${i}`);
    await expect(page.locator(".ag-section", { has: page.getByText("Solicitudes", { exact: true }) })).toContainText("Un agente espera tu respuesta.");
  });

  test("a copy from the PC nobody answered names its files, and one of a stopped session isn't listed", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ clients: [client({ state: "waiting" })], requests: [
      missed({ kind: "send", title: "Send", paths: ["C:\\Users\\you\\report.docx"], bytes: 18_432, files: 1 }), req(),
    ] }) });
    await openAgents(page);
    await expect(page.locator(".ag-request.expired")).toContainText("Claude Code quiere copiar a win10");
    await expect(page.locator(".ag-request.expired")).toContainText("C:\\Users\\you\\report.docx");
    await page.locator(".ag-client").getByRole("button", { name: "Detener" }).click();
    await app.sent("ps:Stop-GpuVMAgentClient", { Connection: "c1" });
    await expect(page.locator(".ag-request")).toHaveCount(1);
    await expect(page.locator(".ag-request.expired")).toHaveCount(1);
  });
});

test.describe("deliveries, recordings and history", () => {
  test("a pending delivery is accepted once armed", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ offers: [offer()] }) });
    await openAgents(page);
    const row = page.locator(".ag-offer.pending");
    await expect(row).toContainText("Results of the installer test");
    await expect(row).toContainText("18 KB · Claude Code · win10");
    await row.getByRole("button", { name: "Aceptar" }).click();
    await app.sent("ps:Resolve-GpuVMAgentOffer", { Id: "o1", Accept: true });
  });

  test("Refuse refuses the delivery", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ offers: [offer()] }) });
    await openAgents(page);
    await page.locator(".ag-offer.pending").getByRole("button", { name: "Rechazar" }).click();
    await app.sent("ps:Resolve-GpuVMAgentOffer", { Id: "o1", Accept: false });
  });

  test("each delivery says how it ended, and a program warns that it can run", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ offers: [
      offer({ id: "o2", name: "viewer-build.log", state: "accepted", savedTo: "Downloads\\GpuVM\\win10\\viewer-build.log" }),
      offer({ id: "o3", name: "settings.png", state: "refused" }),
      offer({ id: "o4", name: "notes.txt", state: "expired" }),
      offer({ id: "o5", name: "big.zip", state: "failed", error: "That copy is no longer there." }),
      offer({ id: "o6", name: "setup.exe" }),
    ] }) });
    await openAgents(page);
    await expect(page.locator(".ag-offer.accepted .ag-offer-status")).toHaveText("Guardado en Downloads\\GpuVM\\win10\\viewer-build.log");
    await expect(page.locator(".ag-offer.refused .ag-offer-status")).toHaveText("Rechazado");
    await expect(page.locator(".ag-offer.expired .ag-offer-status")).toHaveText("Vencido");
    await expect(page.locator(".ag-offer.failed .ag-offer-status")).toHaveText("No se pudo guardar: Esa copia ya no está.");
    await expect(page.locator(".ag-offer.pending")).toContainText("Puede ejecutar programas en tu PC");
  });

  test("an agent's recording plays from its card", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ clients: [client()] }), answers: { agent_recordings: [recording] } });
    await openAgents(page);
    const rec = page.locator(".ag-client .ag-recordings");
    await expect(rec).toContainText("win10 2026-12-07 09.40.02.mp4");
    await expect(rec).toContainText("7 min · 91,6 MB · win10");
    await rec.getByRole("button", { name: "Reproducir" }).click();
    await app.sent("capture_open", { path: recording.path });
  });

  test("History lists past sessions with how they ended; a row opens what the agent did and its recording", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ history }), answers: { agent_recordings: [{ ...recording, client: "h1" }] } });
    await openAgents(page);
    await app.sent("ps:Get-GpuVMAgentHistory", { Limit: 200 });
    const rows = page.locator(".ag-history-row");
    await expect(rows).toHaveCount(3);
    await expect(rows.nth(0)).toContainText("Probar el instalador de GpuVM");
    await expect(rows.nth(0)).toContainText("Claude Code · win10 · hace 3 h · 22 min · 340 acciones");
    await expect(rows.nth(0).locator(".ag-ended")).toHaveText("Terminó");
    await expect(rows.nth(1)).toContainText("Sin tarea");
    await expect(rows.nth(1).locator(".ag-ended")).toHaveText("Lo detuviste");
    await expect(rows.nth(2).locator(".ag-ended")).toHaveText("Llegó al límite");
    await rows.nth(0).click();
    await expect(rows.nth(0)).toHaveAttribute("aria-expanded", "true");
    const detail = page.locator(".ag-history-detail");
    await expect(detail).toContainText("18 comandos ejecutados");
    await expect(detail).toContainText("2 aprobaciones pedidas");
    await expect(detail).toContainText("2 archivos entregados");
    await expect(detail).toContainText("Tomaste el control 1 vez");
    await detail.getByRole("button", { name: "Ver grabación" }).click();
    await app.sent("capture_open", { path: recording.path });
    await rows.nth(2).click();
    await expect(page.locator(".ag-history-detail").nth(1)).toHaveText("Solo miró y usó el mouse y el teclado");
  });

  for (const [lang, agents, title, about] of [
    ["es", "Agentes", "Historial", "Qué agentes usaron tus máquinas, cuándo y qué hicieron."],
    ["en", "Agents", "History", "Which agents used your machines, when and what they did."],
  ] as const) {
    test(`History says what it lists, over its past sessions (${lang})`, async ({ app, page }) => {
      await app.open({ prefs: { lang }, world: agentsWorld({ history }) });
      await openAgents(page, agents);
      const section = page.locator(".ag-section").filter({ has: page.locator(".ag-history-row") });
      await expect(section.locator(".ag-history-row")).toHaveCount(3);
      await expect(section.locator(".ag-head .opt-title")).toHaveText(title);
      await expect(section.locator(".ag-head .opt-desc")).toHaveText(about);
    });
  }
});

test.describe("a machine's Agent tab", () => {
  test("shows the agent working on it, its latest actions, its requests and only its history", async ({ app, page }) => {
    await app.open({ world: agentsWorld({ clients: [client()], requests: [req()], history }) });
    await page.locator("aside").first().getByRole("button", { name: "win10" }).click();
    await page.getByRole("tab", { name: "Agente" }).click();
    const live = page.locator(".ag-machine-live");
    await expect(live).toContainText("Claude Code");
    await expect(live.locator(".ag-action-text")).toHaveText(["Clic en Next", "Tomó una captura"]);
    await expect(page.locator(".ag-request")).toContainText("Conectarse a github.com");
    await expect(page.locator(".ag-history-row")).toHaveCount(2);
  });
});

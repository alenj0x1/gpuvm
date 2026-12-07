import type { Page } from "@playwright/test";
import { test, expect, type GpuVM } from "../support/gpuvm";
import type { FakeConfig } from "../fake/backend";
import { defaultWorld } from "../fake/world";
import type { VmOverview } from "../../../src/types";

async function openMachine(app: GpuVM, page: Page, name: string, options: FakeConfig = {}) {
  await app.open(options);
  await page.locator("aside.side").getByRole("button", { name: new RegExp(`^${name}( |$)`) }).click();
  await expect(page.getByRole("tab", { name: "Máquina" })).toBeVisible();
  await expect(page.getByRole("heading", { level: 1, name })).toBeVisible();
}
const row = (page: Page, title: RegExp) => page.locator(".opt-row").filter({ has: page.locator(".opt-title", { hasText: title }) });
const radio = (page: Page, title: RegExp, name: string) => row(page, title).getByRole("radio", { name, exact: true });
const pill = (page: Page) => page.locator(".head .state-pill");
const gpuStat = (page: Page) => page.locator(".stat").filter({ has: page.locator(".label", { hasText: /^GPU$/ }) });

/** The default machines, with `change` applied to the one called `name`. */
function vmsWith(name: string, change: (v: VmOverview) => void) {
  const vms = defaultWorld().vms;
  change(vms.find((v) => v.name === name)!);
  return vms;
}
const gpuOff = (v: VmOverview) => { v.options!.gpuShared = false; v.hasGpu = false; v.gpuPercent = 0; };
const gamesOn = (v: VmOverview) => { v.options!.games = { ...v.options!.games!, on: true }; };

const GAMES_ROWS = [/^Directo a la GPU$/, /^Procesadores siempre activos$/, /^OpenGL y Vulkan$/, /^DLSS$/, /^Actualizaciones de NVIDIA$/];
const BLOCKED_HOST = "Windows on this PC (10.0.19045.5000) lacks the July 2026 security update that closes a way out of a machine through the shared GPU (CVE-2026-50382). Update Windows to 10.0.19045.6100 or later to give a machine the GPU.";
const BLOCKED_HOST_ES = "Windows en este equipo (10.0.19045.5000) no tiene la actualización de seguridad de julio de 2026 que cierra una salida de la máquina a través de la GPU compartida (CVE-2026-50382). Actualiza Windows a 10.0.19045.6100 o posterior para darle la GPU a una máquina.";

test.describe("network isolation", () => {
  test("Internet y red local on an Off machine saves at once with Set-GpuVMNetworkIsolation", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas");
    await expect(radio(page, /^Red$/, "Solo internet")).toHaveAttribute("aria-checked", "true");
    await radio(page, /^Red$/, "Internet y red local").click();
    await expect(row(page, /^Red$/)).toContainText("La VM llega a los demás equipos de tu red, pero no a este.");
    await page.getByRole("button", { name: "Guardar", exact: true }).click();
    const call = await app.sent("ps:Set-GpuVMNetworkIsolation");
    expect(call.args).toEqual({ Name: "win11-pruebas", Enabled: false });
    await expect(page.getByText("Guardado", { exact: true })).toBeVisible();
    await expect(radio(page, /^Red$/, "Internet y red local")).toHaveAttribute("aria-checked", "true");
  });

  test("a running machine turns isolation back on without shutting down", async ({ app, page }) => {
    await openMachine(app, page, "win10", { world: { vms: vmsWith("win10", (v) => { v.options!.networkIsolation = false; }) } });
    await radio(page, /^Red$/, "Solo internet").click();
    await expect(page.getByRole("button", { name: "Apagar y aplicar" })).toHaveCount(0);
    await page.getByRole("button", { name: "Guardar", exact: true }).click();
    const call = await app.sent("ps:Set-GpuVMNetworkIsolation");
    expect(call.args).toEqual({ Name: "win10", Enabled: true });
    await expect(pill(page)).toHaveText("Encendida");
    expect(await app.count("job:Set-GpuVMGpu") + await app.count("ps:Invoke-GpuVMPower")).toBe(0);
  });

  test("Descartar puts the network back as it was and sends nothing", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas");
    await radio(page, /^Red$/, "Internet y red local").click();
    await page.getByRole("button", { name: "Descartar" }).click();
    await expect(radio(page, /^Red$/, "Solo internet")).toHaveAttribute("aria-checked", "true");
    await expect(page.getByRole("button", { name: "Guardar", exact: true })).toHaveCount(0);
    expect(await app.count("ps:Set-GpuVMNetworkIsolation")).toBe(0);
  });

  test("a change the service refuses shows why and keeps the choice to try again", async ({ app, page }) => {
    app.allowError(/external switch/);
    await openMachine(app, page, "win11-pruebas");
    await app.fail("ps:Set-GpuVMNetworkIsolation", "The VM 'win11-pruebas' uses the external switch 'Externo': network isolation only works with the Default Switch or an internal one.");
    await radio(page, /^Red$/, "Internet y red local").click();
    await page.getByRole("button", { name: "Guardar", exact: true }).click();
    await app.sent("ps:Set-GpuVMNetworkIsolation", { Name: "win11-pruebas", Enabled: false });
    await expect(page.locator(".toast.error")).toHaveText("La VM 'win11-pruebas' usa el conmutador externo 'Externo': el aislamiento de red solo funciona con el Default Switch o uno interno.");
    await expect(page.getByRole("button", { name: "Guardar", exact: true })).toBeEnabled();
    await expect(page.getByText("Guardado", { exact: true })).toHaveCount(0);
  });
});

test.describe("GPU", () => {
  test("Ninguna on a running machine shuts it down and applies with the Set-GpuVMGpu job", async ({ app, page }) => {
    await openMachine(app, page, "win10", { jobs: "hold" });
    await radio(page, /^GPU$/, "Ninguna").click();
    await expect(row(page, /^GPU$/)).toContainText("Gráficos básicos.");
    await page.getByRole("button", { name: "Apagar y aplicar" }).click();
    const call = await app.sent("job:Set-GpuVMGpu");
    expect(call.args).toEqual({ Name: "win10", Shared: false, ShutdownIfRunning: true });
    await app.finishJob("Set-GpuVMGpu");
    await expect(gpuStat(page).locator(".value")).toHaveText("Ninguna");
    await expect(gpuStat(page).locator(".sub")).toHaveText("Solo gráficos básicos");
    await expect(row(page, /^Juegos$/)).toHaveCount(0);
  });

  test("Ninguna on an Off machine saves with Set-GpuVMGpu and no job", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas");
    await radio(page, /^GPU$/, "Ninguna").click();
    await page.getByRole("button", { name: "Guardar", exact: true }).click();
    const call = await app.sent("ps:Set-GpuVMGpu");
    expect(call.args).toEqual({ Name: "win11-pruebas", Shared: false });
    expect(await app.count("job:Set-GpuVMGpu")).toBe(0);
    await expect(gpuStat(page).locator(".value")).toHaveText("Ninguna");
  });

  test("Compartida con tu PC on a running machine turns the GPU on with the job", async ({ app, page }) => {
    await openMachine(app, page, "win10", { world: { vms: vmsWith("win10", gpuOff) } });
    await expect(radio(page, /^GPU$/, "Ninguna")).toHaveAttribute("aria-checked", "true");
    await radio(page, /^GPU$/, "Compartida con tu PC").click();
    await page.getByRole("button", { name: "Apagar y aplicar" }).click();
    const call = await app.sent("job:Set-GpuVMGpu");
    expect(call.args).toEqual({ Name: "win10", Shared: true, ShutdownIfRunning: true });
    await expect(gpuStat(page).locator(".sub")).toHaveText("NVIDIA GeForce RTX 4060");
  });

  test("on a PC whose Windows lacks the GPU fix, turning the GPU on shows why it can't", async ({ app, page }) => {
    app.allowError(/CVE-2026-50382/);
    const world = { ...defaultWorld(), vms: vmsWith("win11-pruebas", gpuOff) };
    world.host.gpuBlocked = BLOCKED_HOST;
    await openMachine(app, page, "win11-pruebas", { world: { vms: world.vms, host: world.host } });
    await radio(page, /^GPU$/, "Compartida con tu PC").click();
    await page.getByRole("button", { name: "Guardar", exact: true }).click();
    await app.sent("ps:Set-GpuVMGpu", { Name: "win11-pruebas", Shared: true });
    await expect(page.locator(".toast.error")).toHaveText(BLOCKED_HOST_ES);
    await expect(gpuStat(page).locator(".value")).toHaveText("Ninguna");
  });

  test("the same refusal from the job of a running machine shows why too", async ({ app, page }) => {
    app.allowError(/CVE-2026-50382/);
    const world = { ...defaultWorld(), vms: vmsWith("win10", gpuOff) };
    world.host.gpuBlocked = BLOCKED_HOST;
    await openMachine(app, page, "win10", { world: { vms: world.vms, host: world.host } });
    await radio(page, /^GPU$/, "Compartida con tu PC").click();
    await page.getByRole("button", { name: "Apagar y aplicar" }).click();
    await app.sent("job:Set-GpuVMGpu", { Name: "win10", Shared: true, ShutdownIfRunning: true });
    await expect(page.locator(".toast.error")).toHaveText(BLOCKED_HOST_ES);
    await expect(gpuStat(page).locator(".value")).toHaveText("Ninguna");
  });

  for (const [kind, text] of [
    ["outdated", "Actualiza Windows para compartir la GPU. Le falta el parche de seguridad de julio de 2026."],
    ["unknown", "GPU desactivada. GpuVM no puede confirmar que este Windows tenga el parche de seguridad de julio de 2026."],
  ] as const) {
    test(`a machine whose GPU is blocked (${kind}) says why and can't pick it`, async ({ app, page }) => {
      await openMachine(app, page, "win11-pruebas", { world: { vms: vmsWith("win11-pruebas", (v) => {
        gpuOff(v); v.options!.gpuShared = true; v.options!.gpuBlocked = BLOCKED_HOST; v.options!.gpuBlockedKind = kind;
      }) } });
      await expect(row(page, /^GPU$/).locator(".opt-desc")).toHaveText(text);
      await expect(radio(page, /^GPU$/, "Ninguna")).toHaveAttribute("aria-checked", "true");
      // The mouse can't reach it; the keyboard still can, and must not change it either.
      await radio(page, /^GPU$/, "Compartida con tu PC").focus();
      await page.keyboard.press("Space");
      await expect(radio(page, /^GPU$/, "Ninguna")).toHaveAttribute("aria-checked", "true");
      await expect(page.getByRole("button", { name: "Guardar", exact: true })).toHaveCount(0);
      await expect(row(page, /^Juegos$/)).toHaveCount(0);
    });
  }
});

test.describe("games mode", () => {
  test("a machine with the shared GPU shows Games, off, with its options hidden", async ({ app, page }) => {
    await openMachine(app, page, "win10");
    await expect(row(page, /^Juegos$/)).toBeVisible();
    await expect(radio(page, /^Juegos$/, "Desactivado")).toHaveAttribute("aria-checked", "true");
    await expect(row(page, /^Juegos$/)).toContainText("Windows tal como viene. Actívalo para prepararlo para juegos.");
    for (const title of GAMES_ROWS) await expect(row(page, title)).toHaveCount(0);
  });

  test("a machine without the GPU and games off has no Games row", async ({ app, page }) => {
    await openMachine(app, page, "win10", { world: { vms: vmsWith("win10", gpuOff) } });
    await expect(row(page, /^GPU$/)).toBeVisible();
    await expect(row(page, /^Juegos$/)).toHaveCount(0);
  });

  test("Activado shows its five options, all on, each warning, and Apagar y aplicar", async ({ app, page }) => {
    await openMachine(app, page, "win10");
    await radio(page, /^Juegos$/, "Activado").click();
    for (const title of GAMES_ROWS) await expect(row(page, title).getByRole("radio", { name: "Activado", exact: true })).toHaveAttribute("aria-checked", "true");
    await expect(row(page, /^Procesadores siempre activos$/).locator(".opt-warn")).toHaveText("Usa más procesador de tu PC mientras la máquina está encendida, también cuando no juegas.");
    await expect(row(page, /^OpenGL y Vulkan$/).locator(".opt-warn")).toHaveText("GpuVM cambia el archivo de OpenGL y Vulkan de NVIDIA en la máquina por uno propio que carga el de NVIDIA. Algunos antitrampas pueden rechazarlo.");
    await expect(row(page, /^DLSS$/).locator(".opt-warn")).toHaveText("GpuVM agrega un archivo propio al Windows de la máquina para que los juegos encuentren DLSS. Algunos antitrampas pueden rechazarlo.");
    await expect(row(page, /^Actualizaciones de NVIDIA$/).locator(".opt-warn")).toHaveText("Se descarga código de NVIDIA a la máquina sin pedirte permiso antes.");
    await expect(row(page, /^Directo a la GPU$/).locator(".opt-warn")).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Apagar y aplicar" })).toBeVisible();
  });

  test("turning an option off hides its warning", async ({ app, page }) => {
    await openMachine(app, page, "win10");
    await radio(page, /^Juegos$/, "Activado").click();
    await radio(page, /^Procesadores siempre activos$/, "Desactivado").click();
    await expect(row(page, /^Procesadores siempre activos$/).locator(".opt-warn")).toHaveCount(0);
    await radio(page, /^OpenGL y Vulkan$/, "Desactivado").click();
    await expect(row(page, /^OpenGL y Vulkan$/).locator(".opt-warn")).toHaveCount(0);
  });

  test("DLSS Desactivado hides NVIDIA updates and Activado shows them again", async ({ app, page }) => {
    await openMachine(app, page, "win10");
    await radio(page, /^Juegos$/, "Activado").click();
    await radio(page, /^DLSS$/, "Desactivado").click();
    await expect(row(page, /^DLSS$/).locator(".opt-warn")).toHaveCount(0);
    await expect(row(page, /^Actualizaciones de NVIDIA$/)).toHaveCount(0);
    await radio(page, /^DLSS$/, "Activado").click();
    await expect(row(page, /^Actualizaciones de NVIDIA$/)).toBeVisible();
  });

  test("Descartar leaves games mode off with its options hidden and sends nothing", async ({ app, page }) => {
    await openMachine(app, page, "win10");
    await radio(page, /^Juegos$/, "Activado").click();
    await page.getByRole("button", { name: "Descartar" }).click();
    await expect(radio(page, /^Juegos$/, "Desactivado")).toHaveAttribute("aria-checked", "true");
    for (const title of GAMES_ROWS) await expect(row(page, title)).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Apagar y aplicar" })).toHaveCount(0);
    expect(await app.count("job:Set-GpuVMGames") + await app.count("ps:Set-GpuVMGames")).toBe(0);
  });

  test("Apagar y aplicar sends the Set-GpuVMGames job, shows its steps, and the machine is on with games mode after", async ({ app, page }) => {
    await openMachine(app, page, "win10", { jobs: "hold" });
    await radio(page, /^Juegos$/, "Activado").click();
    await page.getByRole("button", { name: "Apagar y aplicar" }).click();
    const call = await app.sent("job:Set-GpuVMGames");
    expect(call.args).toEqual({ Name: "win10", Games: { on: true }, ShutdownIfRunning: true });
    await app.jobProgress("Set-GpuVMGames", "Setting up Windows for games");
    await expect(page.getByRole("status")).toHaveText("Preparando Windows para juegos");
    await app.finishJob("Set-GpuVMGames");
    await expect(page.getByRole("status")).toHaveCount(0);
    await expect(pill(page)).toHaveText("Encendida");
    await expect(radio(page, /^Juegos$/, "Activado")).toHaveAttribute("aria-checked", "true");
    await expect(row(page, /^DLSS$/)).toBeVisible();
    await expect(page.getByRole("button", { name: "Apagar y aplicar" })).toHaveCount(0);
  });

  test("on an Off machine games mode saves with Set-GpuVMGames and no job", async ({ app, page }) => {
    await openMachine(app, page, "win11-pruebas");
    await radio(page, /^Juegos$/, "Activado").click();
    await page.getByRole("button", { name: "Guardar", exact: true }).click();
    const call = await app.sent("ps:Set-GpuVMGames");
    expect(call.args).toEqual({ Name: "win11-pruebas", Games: { on: true } });
    expect(await app.count("job:Set-GpuVMGames")).toBe(0);
    await expect(page.getByText("Guardado", { exact: true })).toBeVisible();
  });

  test("without the GPU driver in Windows: the refusal is shown and the machine is back on", async ({ app, page }) => {
    app.allowError(/nvapi64\.dll/);
    await openMachine(app, page, "win10", { jobs: "hold" });
    await radio(page, /^Juegos$/, "Activado").click();
    await page.getByRole("button", { name: "Apagar y aplicar" }).click();
    await app.sent("job:Set-GpuVMGames", { Name: "win10", Games: { on: true }, ShutdownIfRunning: true });
    await app.finishJob("Set-GpuVMGames", { ok: false, error: "NVIDIA's nvapi64.dll isn't in the machine's Windows: its GPU driver isn't copied. Update the GPU driver from the machine's menu, then turn games mode on." });
    await expect(page.locator(".toast.error")).toContainText("nvapi64.dll");
    await expect(pill(page)).toHaveText("Encendida");
    await expect(page.getByRole("status")).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Apagar y aplicar" })).toBeEnabled();
  });

  test("without the GPU driver in Windows: the refusal is in Spanish", async ({ app, page }) => {
    // App bug: the host's games-mode driver errors (hcs/offline.rs) have no Spanish entry in src/i18n/es, so an es-MX person reads English.
    test.fail(true, "app bug: the games-mode driver error is shown in English");
    app.allowError(/nvapi64\.dll/);
    await openMachine(app, page, "win10", { jobs: "hold" });
    await radio(page, /^Juegos$/, "Activado").click();
    await page.getByRole("button", { name: "Apagar y aplicar" }).click();
    await app.sent("job:Set-GpuVMGames");
    await app.finishJob("Set-GpuVMGames", { ok: false, error: "NVIDIA's nvapi64.dll isn't in the machine's Windows: its GPU driver isn't copied. Update the GPU driver from the machine's menu, then turn games mode on." });
    await expect(page.locator(".toast.error")).toContainText("nvapi64.dll");
    await expect(page.locator(".toast.error")).not.toContainText("Update the GPU driver");
  });

  test("NVIDIA updates Desactivado saves without a restart", async ({ app, page }) => {
    await openMachine(app, page, "win10", { world: { vms: vmsWith("win10", gamesOn) } });
    await radio(page, /^Actualizaciones de NVIDIA$/, "Desactivado").click();
    await expect(page.getByRole("button", { name: "Apagar y aplicar" })).toHaveCount(0);
    await page.getByRole("button", { name: "Guardar", exact: true }).click();
    const call = await app.sent("ps:Set-GpuVMGames");
    expect(call.args).toEqual({ Name: "win10", Games: { nvidiaUpdates: false } });
    expect(await app.count("job:Set-GpuVMGames")).toBe(0);
    await expect(pill(page)).toHaveText("Encendida");
  });

  test("games mode Desactivado shuts down and applies with the job", async ({ app, page }) => {
    await openMachine(app, page, "win10", { world: { vms: vmsWith("win10", gamesOn) } });
    await radio(page, /^Juegos$/, "Desactivado").click();
    for (const title of GAMES_ROWS) await expect(row(page, title)).toHaveCount(0);
    await page.getByRole("button", { name: "Apagar y aplicar" }).click();
    const call = await app.sent("job:Set-GpuVMGames");
    expect(call.args).toEqual({ Name: "win10", Games: { on: false }, ShutdownIfRunning: true });
    await expect(radio(page, /^Juegos$/, "Desactivado")).toHaveAttribute("aria-checked", "true");
  });

  test("games mode left on in a machine without the GPU can still be turned off", async ({ app, page }) => {
    await openMachine(app, page, "win10", { world: { vms: vmsWith("win10", (v) => { gpuOff(v); gamesOn(v); }) } });
    await expect(radio(page, /^Juegos$/, "Activado")).toHaveAttribute("aria-checked", "true");
    for (const title of GAMES_ROWS) await expect(row(page, title)).toHaveCount(0);
    await radio(page, /^Juegos$/, "Desactivado").click();
    await page.getByRole("button", { name: "Apagar y aplicar" }).click();
    const call = await app.sent("job:Set-GpuVMGames");
    expect(call.args).toEqual({ Name: "win10", Games: { on: false }, ShutdownIfRunning: true });
  });

  test("the GPU and games mode together restart the machine once: the GPU job, then the games job", async ({ app, page }) => {
    await openMachine(app, page, "win10", { world: { vms: vmsWith("win10", gpuOff) }, jobs: "hold" });
    await radio(page, /^GPU$/, "Compartida con tu PC").click();
    await radio(page, /^Juegos$/, "Activado").click();
    await page.getByRole("button", { name: "Apagar y aplicar" }).click();
    expect((await app.sent("job:Set-GpuVMGpu")).args).toEqual({ Name: "win10", Shared: true, ShutdownIfRunning: true });
    expect(await app.count("job:Set-GpuVMGames")).toBe(0);
    await app.finishJob("Set-GpuVMGpu");
    expect((await app.sent("job:Set-GpuVMGames")).args).toEqual({ Name: "win10", Games: { on: true }, ShutdownIfRunning: true });
  });
});

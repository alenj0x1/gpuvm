import { test, expect } from "../support/gpuvm";

// An agent calls open_viewer: the app gets `agent-view` with the machine's name and must show its picture.
test.describe("the viewer an agent asks for", () => {
  test("opens at once for a running machine", async ({ app }) => {
    await app.open({ jobs: "hold" });
    await app.sent("ps:Get-GpuVMOverview");
    await app.emit("agent-view", "win10");
    await app.sent("agent_view_taken");
    await app.sent("job:Connect-GpuVM", { Name: "win10" });
  });

  test("waits for a machine that is still starting and opens when it runs", async ({ app }) => {
    await app.open({ jobs: "hold" });
    await app.sent("ps:Get-GpuVMOverview");
    await app.emit("agent-view", "win11-pruebas");
    await app.sent("agent_view_taken");
    expect(await app.count("job:Connect-GpuVM")).toBe(0);
    await app.change((w) => { w.vms.find((v) => v.name === "win11-pruebas")!.state = "Running"; });
    await app.tick(6_000);
    await app.sent("job:Connect-GpuVM", { Name: "win11-pruebas" });
  });

  test("asked before the app had loaded its machines, it opens once they load", async ({ app }) => {
    await app.open({ jobs: "hold", answers: { pending_agent_view: "win10" } });
    await app.sent("job:Connect-GpuVM", { Name: "win10" });
  });

  test("asked while another job runs on that machine, it opens when that job ends", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await page.getByRole("button", { name: /^win10 / }).click();
    await page.getByRole("tab", { name: "Windows" }).click();
    await page.getByRole("radiogroup", { name: "Nivel de limpieza" }).getByRole("radio", { name: /^Privacidad/ }).click();
    await page.getByRole("button", { name: /Aplicar/ }).click();
    await app.sent("job:Set-GpuVMCleanup", { Name: "win10" });
    await app.emit("agent-view", "win10");
    await app.sent("agent_view_taken");
    await app.finishJob("Set-GpuVMCleanup");
    await app.sent("job:Connect-GpuVM", { Name: "win10" });
  });

  test("asked while another job runs for more than three minutes, it opens when that job ends", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await page.getByRole("button", { name: /^win10 / }).click();
    await page.getByRole("tab", { name: "Windows" }).click();
    await page.getByRole("radiogroup", { name: "Nivel de limpieza" }).getByRole("radio", { name: /^Privacidad/ }).click();
    await page.getByRole("button", { name: /Aplicar/ }).click();
    await app.sent("job:Set-GpuVMCleanup", { Name: "win10" });
    await app.emit("agent-view", "win10");
    await app.sent("agent_view_taken");
    await app.tick(240_000);
    await app.finishJob("Set-GpuVMCleanup");
    await app.sent("job:Connect-GpuVM", { Name: "win10" });
  });

  test("asked while another job runs that then fails, it still opens the running machine", async ({ app, page }) => {
    app.allowError(/Cleanup failed/);
    await app.open({ jobs: "hold" });
    await page.getByRole("button", { name: /^win10 / }).click();
    await page.getByRole("tab", { name: "Windows" }).click();
    await page.getByRole("radiogroup", { name: "Nivel de limpieza" }).getByRole("radio", { name: /^Privacidad/ }).click();
    await page.getByRole("button", { name: /Aplicar/ }).click();
    await app.sent("job:Set-GpuVMCleanup", { Name: "win10" });
    await app.emit("agent-view", "win10");
    await app.sent("agent_view_taken");
    await app.finishJob("Set-GpuVMCleanup", { ok: false, error: "Cleanup failed." });
    await app.sent("job:Connect-GpuVM", { Name: "win10" });
  });

  test("asked while the machine is already being opened, it is opened once", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await page.getByRole("button", { name: "Encender" }).click();
    await app.sent("job:Connect-GpuVM", { Name: "win11-pruebas" });
    await app.change((w) => { w.vms.find((v) => v.name === "win11-pruebas")!.state = "Running"; });
    await app.emit("agent-view", "win11-pruebas");
    await app.sent("agent_view_taken");
    await app.tick(6_000);
    await app.sent("ps:Get-GpuVMOverview");
    await app.finishJob("Connect-GpuVM");
    await app.sent("viewer_reveal", { vm: "win11-pruebas" });
    await app.tick(6_000);
    expect(await app.count("job:Connect-GpuVM")).toBe(1);
  });
});

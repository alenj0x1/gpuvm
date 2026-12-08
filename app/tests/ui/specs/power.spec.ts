import { test, expect } from "../support/gpuvm";

test.describe("turning a machine on", () => {
  test("Encender starts the machine on the saved monitor and shows its picture when the job ends", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await page.getByRole("button", { name: "Encender" }).click();
    await app.sent("viewer_is_open", { vm: "win11-pruebas" });
    await app.sent("job:Connect-GpuVM", { Name: "win11-pruebas", Monitor: "primary" });
    expect(await app.count("viewer_reveal")).toBe(0);
    await app.finishJob("Connect-GpuVM");
    await app.sent("viewer_reveal", { vm: "win11-pruebas" });
  });

  test("the job's progress shows while it runs", async ({ app, page }) => {
    await app.open({ jobs: "hold" });
    await page.getByRole("button", { name: "Encender" }).click();
    await app.sent("job:Connect-GpuVM");
    await app.jobProgress("Connect-GpuVM", "Waiting for Windows");
    await expect(page.getByText(/Esperando a Windows/).first()).toBeVisible();
  });

  test("a failed start shows why and opens no picture", async ({ app, page }) => {
    app.allowError(/Not enough memory/);
    await app.open({ jobs: "hold" });
    await page.getByRole("button", { name: "Encender" }).click();
    await app.sent("job:Connect-GpuVM");
    await app.finishJob("Connect-GpuVM", { ok: false, error: "Not enough memory to start win11-pruebas." });
    await expect(page.getByText(/memoria|memory/i).filter({ hasText: /win11-pruebas/ }).first()).toBeVisible();
    expect(await app.count("viewer_reveal")).toBe(0);
  });

  test("a machine whose viewer is still open is shown again without a new start", async ({ app, page }) => {
    await app.open({ answers: { viewer_is_open: true } });
    await page.getByRole("button", { name: "Encender" }).click();
    await app.sent("viewer_show", { vm: "win11-pruebas" });
    expect(await app.count("job:Connect-GpuVM")).toBe(0);
  });
});

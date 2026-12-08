import { test, expect } from "../support/gpuvm";

// The fixture's own promises: answers set before the page opens, and which override answers when several are set.
const read = (page: import("@playwright/test").Page) =>
  page.evaluate(() => (window as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a: unknown) => Promise<unknown> } })
    .__TAURI_INTERNALS__.invoke("ps", { cmd: "Get-GpuVMHostInfo", args: {} }));

test.describe("the app fixture", () => {
  test("an answer set before the page opens holds from the page's first read", async ({ app, page }) => {
    await app.answer("ps:Get-GpuVMOverview", [], false);
    await app.open();
    await app.sent("ps:Get-GpuVMOverview");
    await expect(page.locator("aside button[data-vm]")).toHaveCount(0);
  });

  test("the latest standing answer replaces the one before it, and a one-time answer comes first", async ({ app, page }) => {
    await app.open();
    await app.answer("ps:Get-GpuVMHostInfo", ["first"], false);
    await app.answer("ps:Get-GpuVMHostInfo", ["second"], false);
    expect(await read(page)).toEqual(["second"]);
    await app.answer("ps:Get-GpuVMHostInfo", ["once"]);
    expect([await read(page), await read(page)]).toEqual([["once"], ["second"]]);
  });
});

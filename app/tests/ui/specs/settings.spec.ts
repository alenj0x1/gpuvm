import { test, expect } from "../support/gpuvm";

const saved = (page: import("@playwright/test").Page) => page.evaluate(() => JSON.parse(localStorage.getItem("gpuvm.prefs") ?? "{}"));

test.describe("Settings", () => {
  test("the dark theme applies at once and is kept", async ({ app, page }) => {
    await app.open();
    await page.getByRole("button", { name: "Ajustes" }).click();
    await page.getByRole("radio", { name: "Oscuro" }).click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
    expect((await saved(page)).theme).toBe("dark");
    await page.reload();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  });

  test("a saved theme is applied before the first paint of the page", async ({ app, page }) => {
    await app.open({ prefs: { theme: "dark" } });
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  });

  test("English switches the page and tells the app", async ({ app, page }) => {
    await app.open();
    await page.getByRole("button", { name: "Ajustes" }).click();
    await page.getByRole("radio", { name: "English" }).click();
    await app.sent("set_language", { lang: "en" });
    await expect(page.getByRole("button", { name: "Settings" })).toBeVisible();
    await expect(page.getByRole("tab", { name: "Appearance", selected: true })).toBeVisible();
  });

  test("the accent color is applied to the page", async ({ app, page }) => {
    await app.open();
    await page.getByRole("button", { name: "Ajustes" }).click();
    await page.getByRole("radio", { name: "Verde" }).click();
    await expect(page.locator("html")).toHaveAttribute("data-accent", "green");
  });
});

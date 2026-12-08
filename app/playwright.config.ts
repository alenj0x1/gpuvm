import { defineConfig } from "@playwright/test";

const port = Number(process.env.GPUVM_UI_PORT ?? 1431);
// Workers load this file again and inherit the runner's environment: one id per run keeps every run's traces.
const run = (process.env.GPUVM_UI_RUN ??= new Date().toISOString().replace(/[:.]/g, "-"));

// Edge is the browser WebView2 is built on, and it is already on every Windows PC: nothing to download.
export default defineConfig({
  testDir: "tests/ui/specs",
  outputDir: `test-results/${port}/${run}`,
  fullyParallel: true,
  forbidOnly: true,
  retries: 0,
  failOnFlakyTests: true,
  workers: process.env.CI ? 2 : "50%",
  // The fake answers at once and the clock is the test's: a passing test never waits for these. They only
  // keep a PC busy with other work from failing a test that would pass.
  timeout: 30_000,
  expect: { timeout: 10_000 },
  reporter: [["list"], ["json", { outputFile: `test-results/${port}/${run}/report.json` }]],
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    channel: "msedge",
    headless: true,
    locale: "es-MX",
    timezoneId: "America/Guayaquil",
    colorScheme: "light",
    reducedMotion: "reduce",
    viewport: { width: 1280, height: 800 },
    trace: "retain-on-failure",
  },
  webServer: {
    env: { GPUVM_UI_PORT: String(port) },
    command: `npx vite build -c vite.test.config.ts --logLevel warn && npx vite preview -c vite.test.config.ts --port ${port}`,
    url: `http://127.0.0.1:${port}/tests/ui/harness/index.html`,
    reuseExistingServer: false,
    timeout: 180_000,
  },
});

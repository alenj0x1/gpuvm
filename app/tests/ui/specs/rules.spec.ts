import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test, expect } from "@playwright/test";

// A test waits for what the app does (a command, an event, an element), never for time to pass.
test("no spec sleeps, retries or skips", () => {
  const dir = dirname(fileURLToPath(import.meta.url));
  const banned = [/waitForTimeout\s*\(/, /\bsetTimeout\s*\(/, /\bsleep\s*\(/, /test\.skip\s*\(/, /test\.only\s*\(/, /retries\s*:/, /\.fixme\s*\(/];
  const found: string[] = [];
  for (const file of readdirSync(dir).filter((f) => f.endsWith(".spec.ts") && f !== "rules.spec.ts")) {
    readFileSync(join(dir, file), "utf8").split("\n").forEach((line, i) => {
      if (banned.some((b) => b.test(line))) found.push(`${file}:${i + 1}: ${line.trim()}`);
    });
  }
  expect(found).toEqual([]);
});

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { test } from "node:test";
import { filesWith } from "./installer.mjs";

const folder = String.raw`C:\Users\you`;

test("finds the user folder in any form a compiler writes it", async () => {
  const dir = mkdtempSync(join(tmpdir(), "gpuvm-installer-"));
  try {
    mkdirSync(join(dir, "deep"));
    const put = (name, text, as = "utf8") => writeFileSync(join(dir, name), Buffer.concat([Buffer.from([0, 255, 200]), Buffer.from(text, as), Buffer.from([0])]));
    put("backslash.exe", String.raw`C:\Users\you\src\main.rs`);
    put("slash.dll", "c:/users/YOU/src/main.cpp");
    put("escaped.json", String.raw`"C:\\Users\\you\\a"`);
    put(join("deep", "wide.exe"), String.raw`C:\Users\you\app.pdb`, "utf16le");
    put("clean.exe", String.raw`gpuvm\app\src\main.rs C:\Users\Public`);
    assert.deepEqual((await filesWith(folder, [dir])).map((f) => basename(f)).sort(), ["backslash.exe", "escaped.json", "slash.dll", "wide.exe"]);
    assert.deepEqual(await filesWith(folder, [join(dir, "clean.exe")]), []);
  } finally {
    rmSync(dir, { recursive: true });
  }
});

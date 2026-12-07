import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { createFake, type FakeConfig } from "../fake/backend";

const config: FakeConfig = (window as unknown as { __GPUVM_TEST__?: FakeConfig }).__GPUVM_TEST__ ?? {};
mockWindows(config.label ?? "main");
const fake = createFake(config);
(window as unknown as { __fake: typeof fake }).__fake = fake;
// Tauri sends JSON both ways: the page never shares an object with the service.
const wire = <T>(value: T): T => (value === undefined ? (null as T) : JSON.parse(JSON.stringify(value)));
mockIPC(async (cmd, args) => wire(await fake.invoke(cmd, wire((args ?? {}) as Record<string, unknown>))), { shouldMockEvents: true });
// Which events the page listens to right now, so a test emits only once the page can hear it.
const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: (cmd: string, args?: Record<string, unknown>, o?: unknown) => Promise<unknown> } }).__TAURI_INTERNALS__;
const ipc = internals.invoke;
internals.invoke = async (cmd, args, o) => {
  // Tauri's event mock drops emit_to: it is recorded, so a test sees what one window sends to another.
  if (cmd === "plugin:event|emit_to") fake.record(cmd, wire((args ?? {}) as Record<string, unknown>));
  const answer = await ipc(cmd, args, o);
  if (cmd === "plugin:event|listen") fake.listening(String(args?.event), 1);
  if (cmd === "plugin:event|unlisten") fake.listening(String(args?.event), -1);
  return answer;
};
await import("../../../src/main.tsx");

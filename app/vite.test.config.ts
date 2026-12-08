import { defineConfig, mergeConfig } from "vite";
import base from "./vite.config.ts";

// The UI tests run the production build of the page, with the harness as its entry: what ships, compiled once.
export default mergeConfig(base, defineConfig({
  build: {
    outDir: `tests/ui/.build/${process.env.GPUVM_UI_PORT ?? 1431}`,
    emptyOutDir: true,
    sourcemap: true,
    rollupOptions: { input: { harness: "tests/ui/harness/index.html" } },
  },
  preview: { strictPort: true, host: "127.0.0.1" },
}));

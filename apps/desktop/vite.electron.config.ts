import { defineConfig } from "vite";

export default defineConfig({
  build: {
    outDir: "dist-electron",
    target: "node24",
    lib: {
      entry: { main: "electron/main.ts", preload: "electron/preload.ts", "code/code": "electron/code.ts" },
      formats: ["cjs"],
      fileName: (_format, name) => `${name}.cjs`,
    },
    rollupOptions: { external: ["electron", /^node:/] },
  },
});

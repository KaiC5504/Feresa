import { defineConfig } from "vite";

// `--mode code` builds what an update swaps inside the window. Built with the rest it would share files with that, which
// stay as they are in such an update.
export default defineConfig(({ mode }) => {
  const isCode = mode === "code";
  const entry: Record<string, string> = isCode ? { "code/code": "electron/code.ts" } : { main: "electron/main.ts", preload: "electron/preload.ts" };
  return {
    build: {
      outDir: "dist-electron",
      emptyOutDir: !isCode,
      target: "node24",
      lib: {
        entry,
        formats: ["cjs"],
        fileName: (_format, name) => `${name}.cjs`,
      },
      rollupOptions: { external: ["electron", /^node:/] },
    },
  };
});

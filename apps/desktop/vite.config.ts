import solid from "vite-plugin-solid";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [solid()],
  // The Tauri shell loads the page from this port in a dev run.
  server: { port: 1420, strictPort: true },
  test: {
    projects: [
      {
        extends: true,
        test: { name: "unit", environment: "jsdom", pool: "vmThreads", include: ["src/**/*.test.{ts,tsx}"] },
      },
      {
        test: {
          name: "measure",
          environment: "node",
          include: ["tests/measure/**/*.spec.ts"],
          // One file at a time: each runs its own headless Chrome, and side by side they missed timings.
          fileParallelism: false,
          globalSetup: ["tests/measure/lock.ts"],
          testTimeout: 60_000,
          hookTimeout: 60_000,
        },
      },
      {
        test: {
          name: "smoke",
          environment: "node",
          include: ["tests/smoke/**/*.spec.ts"],
          testTimeout: 120_000,
          hookTimeout: 900_000,
        },
      },
    ],
  },
});

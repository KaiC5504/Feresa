import solid from "vite-plugin-solid";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [solid()],
  // The only one a dev core takes a page from.
  server: { port: 1420, strictPort: true },
  test: {
    projects: [
      {
        extends: true,
        test: {
          name: "unit",
          environment: "jsdom",
          pool: "vmThreads",
          include: ["{src,electron}/**/*.test.{ts,tsx}"],
          // Only for a test that hangs: a busy CI machine took over 5 s for ones that take a moment here.
          testTimeout: 30_000,
        },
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
    ],
  },
});

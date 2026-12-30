import { join } from "node:path";
import { type Browser, chromium } from "playwright-core";
import { type PreviewServer, preview } from "vite";
import { afterAll, beforeAll, expect, it } from "vitest";
import { fixtures } from "../../src/dev/fixtures";
import type { Load } from "../../src/protocol/Load";

type Win = { feresaFake: { emit(event: "load.changed", load: Load): void } };

let server: PreviewServer;
let browser: Browser;

beforeAll(async () => {
  server = await preview({ root: join(import.meta.dirname, "../.."), logLevel: "silent", preview: { host: "127.0.0.1", port: 0 } });
  browser = await chromium.launch({ channel: "chrome", headless: true });
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
});

// One comes every 2 s, so an animation here draws the window for as long as it is open.
it("shows a new reading of the PC's load without animating it", async () => {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  await page.goto(server.resolvedUrls!.local[0]!);
  const cpu = page.locator(".load-part").first();
  await cpu.waitFor();
  const read = (percent: number) =>
    page.evaluate(
      async (load) => {
        (window as unknown as Win).feresaFake.emit("load.changed", load);
        await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        const rings = document.querySelector(".load-parts")!;
        return rings.getAnimations({ subtree: true }).map((one) => (one as CSSTransition).transitionProperty);
      },
      { ...fixtures.load, cpu: percent },
    );
  await read(10);
  expect(await read(60)).toEqual([]);
  expect(await cpu.locator(".load-value").textContent()).toBe("60%");
  expect(await cpu.locator("circle").last().evaluate((ring) => getComputedStyle(ring).strokeDasharray)).toMatch(/^60(px)?, 100(px)?$/);
});

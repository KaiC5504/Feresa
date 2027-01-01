import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { preview, type PreviewServer } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { FakeConnection } from "../../src/client/fake";
import type { Devices } from "../../src/protocol/Devices";

const SCALES = [1, 1.25, 1.5, 1.75];
const WINDOWS = [
  { width: 1440, height: 900 },
  { width: 960, height: 600 },
];
const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");

let server: PreviewServer;
let browser: Browser;
let url: string;

beforeAll(async () => {
  server = await preview({ root, logLevel: "silent", preview: { host: "127.0.0.1", port: 0 } });
  url = server.resolvedUrls?.local[0] ?? "";
  browser = await chromium.launch({ channel: "chrome", headless: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  mkdirSync(shots, { recursive: true });
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
});

type Win = { feresaFake: FakeConnection };

const BUILT = new Date(2026, 11, 29, 22, 47).getTime();
const id = (n: number) => String(n).repeat(64);
const MANY: Devices = {
  name: "PC",
  kind: "desktop",
  linked: true,
  built_ms: BUILT,
  addresses: [],
  runs_folder: "D:\\Repos\\feresa-runs",
  devices: [
    {
      id: id(1),
      name: "The laptop that travels along",
      kind: "laptop",
      online: true,
      built_ms: BUILT,
      update: { built_ms: BUILT, state: { type: "sending", sent: 118_000_000, total: 236_000_000 } },
      files: { count: 12, to: "Feresa", state: { type: "failed", why: "It stopped answering." } },
    },
    { id: id(2), name: "Mac mini", kind: "desktop", online: true, files: { count: 3, to: "Feresa", state: { type: "sending", sent: 48, total: 120 } } },
    { id: id(3), name: "Old laptop", kind: "laptop", online: false, last_seen_ms: BUILT, built_ms: BUILT },
    { id: id(4), name: "Work PC", kind: "desktop", online: true },
  ],
};

/** What the page or an open box has to scroll, what is cut off without meaning to, and where each tile is. */
const measured = (page: Page) =>
  page.evaluate(() => {
    const area = document.querySelector(".devices-page")!;
    const all = [area, ...area.querySelectorAll<HTMLElement>("*")].filter((e) => !(e instanceof SVGElement));
    const over = (e: Element) => e.scrollHeight > e.clientHeight + 1 || e.scrollWidth > e.clientWidth + 1;
    return {
      over: all
        .filter((e) => over(e) && getComputedStyle(e).display !== "inline" && !e.matches("[data-truncate], .sr-only"))
        .map((e) => e.className),
      tiles: [...area.querySelectorAll(".device-tile")].map((tile) => {
        const { x, y, width, height } = tile.getBoundingClientRect();
        return [x, y, width, height].map(Math.round).join();
      }),
      drawings: Math.min(...[...area.querySelectorAll(".device-tile .device-drawing")].map((it) => it.getBoundingClientRect().height)),
    };
  });

/** Once nothing eases in any more. */
const settled = (page: Page) =>
  page.evaluate(async () => {
    const passing = document.getAnimations().filter((it) => it.effect?.getComputedTiming().iterations !== Infinity);
    await Promise.all(passing.map((it) => it.finished.catch(() => undefined)));
  });

describe("the Devices page", () => {
  it("a device's box stays as it is while its projects are compared", async () => {
    const page = await browser.newPage({ viewport: WINDOWS[0], deviceScaleFactor: 1.5 });
    await page.goto(url);
    await page.locator(".sidebar-row").first().waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await page.getByRole("button", { name: "Devices", exact: true }).click();
    await page.evaluate(() => {
      const fake = (window as unknown as Win).feresaFake;
      const request = fake.request.bind(fake);
      const held: (() => void)[] = [];
      fake.request = async (method, params) => {
        if (method === "device.local_files" || method === "device.default_branch") await new Promise<void>((done) => held.push(done));
        // A branch that is behind on top of files to send opens a line of its own.
        return request(method, method === "device.default_branch" ? { ...params!, project_id: "none" } : params);
      };
      Object.assign(window, { letGo: () => held.splice(0).forEach((go) => go()) });
    });
    const places = () =>
      page.evaluate(() =>
        [...document.querySelectorAll(".device-dialog, .send-row, .send-name, .send-rest")].map((it) => {
          const { x, y, height } = it.getBoundingClientRect();
          return [x, y, height].map((n) => Math.round(n * 10) / 10).join();
        }),
      );
    await page.locator(".device-tile").nth(1).click();
    await page.locator(".send-bar").first().waitFor();
    await settled(page);
    const waiting = await places();
    await page.screenshot({ path: join(shots, "devices-box-comparing.png") });
    expect(waiting.length).toBeGreaterThan(5);
    await page.waitForFunction(() => {
      (window as unknown as { letGo(): void }).letGo();
      return document.querySelector(".send-bar") === null;
    });
    await settled(page);
    await page.screenshot({ path: join(shots, "devices-box-compared.png") });
    expect(await places()).toEqual(waiting);
    await page.close();
  });

  for (const viewport of WINDOWS) {
    it(`shows every device at once at ${viewport.width}x${viewport.height}, busy or not`, async () => {
      for (const scale of SCALES) {
        const context = await browser.newContext({ viewport, deviceScaleFactor: scale });
        const page = await context.newPage();
        const shot = (name: string) =>
          scale === 1.5 ? page.screenshot({ path: join(shots, `devices-${name}-${viewport.width}.png`) }) : undefined;
        await page.goto(url);
        await page.locator(".sidebar-row").first().waitFor();
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await page.getByRole("button", { name: "Devices", exact: true }).click();
        await page.locator(".device-tile").nth(3).waitFor();
        const few = await measured(page);
        await shot("few");
        expect(few.over).toEqual([]);

        const tell = (devices: Devices) =>
          page.evaluate((next) => (window as unknown as Win).feresaFake.emit("devices.changed", next), devices);
        const quiet = { ...MANY, devices: MANY.devices.map(({ update: _, files: __, ...device }) => device) };
        await tell(quiet);
        await page.locator(".device-tile").nth(6).waitFor();
        const before = await measured(page);
        await tell(MANY);
        await page.locator(".device-progress i").first().waitFor();
        const busy = await measured(page);
        await shot("busy");
        expect(before.over).toEqual([]);
        expect(busy.over).toEqual([]);
        expect(busy.tiles).toHaveLength(7);
        expect(busy.tiles).toEqual(before.tiles);
        expect(busy.drawings).toBeGreaterThan(60);

        for (const name of ["PC", "The laptop that travels along", "Old laptop"]) {
          await page.locator(".device-tile", { hasText: name }).first().click();
          await page.locator(".device-dialog").waitFor();
          await page.waitForFunction(() => !document.querySelector(".send-bar"));
          await settled(page);
          await shot(`box-${name.split(" ").at(-1)!.toLowerCase()}`);
          expect((await measured(page)).over, `${name} at ${scale}`).toEqual([]);
          await page.keyboard.press("Escape");
          await page.locator(".device-dialog").waitFor({ state: "detached" });
        }

        await tell({ ...MANY, linked: false, devices: [] });
        await page.locator(".device-tile-new").waitFor();
        await shot("alone");
        expect((await measured(page)).over).toEqual([]);
        await context.close();
      }
    });
  }
});

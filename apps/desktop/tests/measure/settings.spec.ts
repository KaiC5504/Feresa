import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { preview, type PreviewServer } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

/** In CSS pixels; the last two are the smallest window at 150 and 200 %. */
const WINDOWS = [
  { width: 1440, height: 900, beside: true },
  { width: 960, height: 600, beside: true },
  { width: 640, height: 400, beside: false },
  { width: 480, height: 300, beside: false },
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

async function open(viewport: { width: number; height: number }, query = "") {
  const page = await browser.newPage({ viewport, deviceScaleFactor: 1.5 });
  await page.goto(url + query);
  await page.locator(".sidebar-row").first().waitFor();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.locator(".look-preview .code-block").waitFor();
  return page;
}

const boxOf = async (page: Page, selector: string) => (await page.locator(selector).boundingBox())!;

/** What is wider than its place, which nothing here may be. */
const tooWide = (page: Page) =>
  page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>(".settings, .settings *")]
      .filter((e) => !(e instanceof SVGElement) && getComputedStyle(e).display !== "inline" && !e.matches(".sr-only, pre, pre *"))
      .filter((e) => e.scrollWidth > e.clientWidth + 1)
      .map((e) => `${e.localName}.${e.className}`),
  );

describe("the settings", () => {
  for (const { beside, ...viewport } of WINDOWS) {
    it(`fit a window of ${viewport.width}x${viewport.height}`, async () => {
      const page = await open(viewport);
      const shot = (name: string) => page.screenshot({ path: join(shots, `settings-${name}-${viewport.width}.png`) });
      const box = await boxOf(page, ".settings");
      expect(box.width).toBeCloseTo(Math.min(1120, viewport.width - 32), 0);
      expect(box.height).toBeCloseTo(Math.min(640, viewport.height - 32), 0);
      expect(await tooWide(page)).toEqual([]);
      await shot("appearance");

      const before = await boxOf(page, ".look-preview");
      await page.getByRole("radio", { name: "Monaspace Neon" }).last().scrollIntoViewIfNeeded();
      const scrolled = await page.evaluate(() => [".look-set", ".look-body"].map((it) => document.querySelector(it)!.scrollTop));
      expect(Math.max(...scrolled)).toBeGreaterThan(0);
      if (beside) {
        expect(await boxOf(page, ".look-preview")).toEqual(before);
        expect(before.y + before.height).toBeLessThanOrEqual(box.y + box.height);
      }

      await page.getByRole("button", { name: "Skills", exact: true }).click();
      await page.getByRole("button", { name: "Set up" }).waitFor();
      expect(await tooWide(page)).toEqual([]);
      expect(await boxOf(page, ".settings")).toEqual(box);
      await shot("skills");
      await page.close();
    });
  }

  it("keep the keyboard, whichever way Tab goes", async () => {
    const page = await open({ width: 1440, height: 900 });
    const stops = { forward: new Set<string>(), back: new Set<string>() };
    for (const [way, key] of [["forward", "Tab"], ["back", "Shift+Tab"]] as const) {
      for (let i = 0; i < 40; i++) {
        await page.keyboard.press(key);
        const at = await page.evaluate(() => {
          const active = document.activeElement!;
          return active.closest(".settings") === null ? "outside" : (active.getAttribute("aria-label") ?? active.className);
        });
        stops[way].add(at);
      }
    }
    expect(stops.forward).not.toContain("outside");
    expect(stops.back).not.toContain("outside");
    expect([...stops.forward].sort()).toEqual([...stops.back].sort());
    await page.close();
  });

  it("show what a skill's card asks for", async () => {
    for (const lock of ["unset", "pin", "button"]) {
      const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1.5 });
      await page.addInitScript(() => localStorage.setItem("feresa.session", "toast"));
      await page.goto(`${url}?skill=${lock}`);
      const foot = page.locator(".skill-foot");
      await foot.getByRole("button", { name: lock === "unset" ? "Set up approving…" : "Approve" }).waitFor();
      expect(await foot.locator(".skill-pin").count()).toBe(lock === "pin" ? 1 : 0);
      await page.screenshot({ path: join(shots, `skill-card-${lock}.png`) });
      await page.close();
    }
  });
});

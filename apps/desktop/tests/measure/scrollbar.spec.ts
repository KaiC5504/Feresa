import { mkdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { build, type PreviewServer, preview } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");
const outDir = join(tmpdir(), `feresa-scrollbar-measure-${process.pid}`);
const SLIDER = ".terminal-view .scrollbar.vertical > .slider";

let server: PreviewServer;
let browser: Browser;
let page: Page;

beforeAll(async () => {
  await build({
    root,
    logLevel: "silent",
    build: { outDir, emptyOutDir: true, rolldownOptions: { input: join(root, "src/terminal/measure/index.html") } },
  });
  server = await preview({ root, logLevel: "silent", build: { outDir }, preview: { host: "127.0.0.1", port: 0 } });
  const url = new URL("src/terminal/measure/index.html", server.resolvedUrls?.local[0]).href;
  browser = await chromium.launch({ channel: "chrome", headless: true });
  // The owner's display scale.
  page = await browser.newPage({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1.5 });
  await page.goto(url);
  await page.locator(".terminal-screen .xterm").waitFor();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await page.evaluate(() => {
    for (let i = 1; i <= 3000; i++) window.terminal.emit(`line ${i} of the scrollbar check\r\n`);
  });
  await page.waitForTimeout(300);
  mkdirSync(shots, { recursive: true });
}, 120_000);

afterAll(async () => {
  await browser?.close();
  await server?.close();
  rmSync(outDir, { recursive: true, force: true });
});

const slider = () =>
  page.evaluate((selector) => {
    const element = document.querySelector<HTMLElement>(selector)!;
    const style = getComputedStyle(element);
    const strip = element.parentElement!.getBoundingClientRect();
    const box = element.getBoundingClientRect();
    return {
      stripWidth: strip.width,
      stripRight: strip.right,
      width: box.width,
      height: box.height,
      border: style.borderLeftWidth,
      radius: style.borderTopLeftRadius,
      clip: style.backgroundClip,
      color: style.backgroundColor,
      opacity: getComputedStyle(element.parentElement!).opacity,
    };
  }, SLIDER);

const token = (name: string) =>
  page.evaluate((name) => {
    const probe = document.createElement("div");
    probe.style.color = `var(${name})`;
    document.body.append(probe);
    const color = getComputedStyle(probe).color;
    probe.remove();
    return color;
  }, name);

const shoot = async (name: string) => {
  const box = (await page.locator(".terminal-view .scrollbar.vertical").boundingBox())!;
  await page.screenshot({
    path: join(shots, name),
    clip: { x: box.x - 30, y: box.y + box.height - 120, width: box.width + 30, height: 120 },
  });
};

describe("the terminal's scrollbar", () => {
  it("is the app's 10 px strip with a 4 px pill, at least 44 px long", async () => {
    await page.hover(".terminal-screen", { position: { x: 200, y: 200 } });
    await page.waitForTimeout(200);
    const shown = await slider();
    await shoot("terminal-scrollbar.png");
    expect(shown.opacity).toBe("1");
    expect(shown.stripWidth).toBe(10);
    expect(shown.width).toBe(10);
    expect(shown.border).toBe("3px");
    expect(shown.radius).toBe("999px");
    expect(shown.clip).toBe("padding-box");
    expect(shown.height).toBeGreaterThanOrEqual(44);
    expect(shown.color).toBe(await token("--scroll-thumb"));
  });

  it("widens to 6 px in the hover colour under the pointer", async () => {
    await page.hover(SLIDER);
    await page.waitForTimeout(200);
    const hovered = await slider();
    await shoot("terminal-scrollbar-hover.png");
    expect(hovered.border).toBe("2px");
    expect(hovered.clip).toBe("padding-box");
    expect(hovered.color).toBe(await token("--scroll-thumb-hover"));
  });

  it("leaves the text no wider than the space beside the strip, and no column of it unused", async () => {
    const fit = await page.evaluate(() => {
      const area = document.querySelector<HTMLElement>(".terminal-screen")!.getBoundingClientRect();
      const text = document.querySelector<HTMLElement>(".terminal-view .xterm-screen")!.getBoundingClientRect();
      const strip = document.querySelector<HTMLElement>(".terminal-view .scrollbar.vertical")!.getBoundingClientRect();
      const font = getComputedStyle(document.documentElement).getPropertyValue("--font-code");
      const ctx = new OffscreenCanvas(1, 1).getContext("2d")!;
      ctx.font = `12.5px ${font}`;
      return {
        spare: strip.left - text.right,
        cell: ctx.measureText("W").width,
        stripRight: strip.right,
        areaRight: area.right,
      };
    });
    expect(fit.stripRight).toBe(fit.areaRight);
    expect(fit.spare).toBeGreaterThanOrEqual(0);
    expect(fit.spare).toBeLessThan(fit.cell);
  });

  it("hides once the pointer leaves", async () => {
    await page.mouse.move(100, 100);
    await page.waitForTimeout(1500);
    expect((await slider()).opacity).toBe("0");
  });
});

import { mkdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { build, type PreviewServer, preview } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const SCALES = [1, 1.5];
const WIDTH = 1440;
const HEIGHT = 900;
const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");
// Per process: another run of the measured checks may be building at the same time.
const outDir = join(tmpdir(), `feresa-news-measure-${process.pid}`);

let server: PreviewServer;
let browser: Browser;
let url: string;

beforeAll(async () => {
  // The chat page of tests/measure/chat.spec.ts, built as the app is.
  await build({
    root,
    logLevel: "silent",
    build: { outDir, emptyOutDir: true, rolldownOptions: { input: join(root, "src/chat/measure/index.html") } },
  });
  server = await preview({ root, logLevel: "silent", build: { outDir }, preview: { host: "127.0.0.1", port: 0 } });
  url = new URL("src/chat/measure/index.html?thread=new", server.resolvedUrls?.local[0]).href;
  // Headless, so no window is ever shown or brought to the front.
  browser = await chromium.launch({ channel: "chrome", headless: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  mkdirSync(shots, { recursive: true });
}, 120_000);

afterAll(async () => {
  await browser?.close();
  await server?.close();
  rmSync(outDir, { recursive: true, force: true });
});

const frames = (page: Page, count = 3) =>
  page.evaluate(
    (n) =>
      new Promise<void>((resolve) => {
        const step = (left: number) => (left === 0 ? resolve() : requestAnimationFrame(() => step(left - 1)));
        step(n);
      }),
    count,
  );

/** Each New pill's state, how far its line is under the top of the list, and how much of its canvas is drawn on. */
const pills = (page: Page) =>
  page.evaluate(() => {
    const top = document.querySelector(".chat-scroll")!.getBoundingClientRect().top;
    return [...document.querySelectorAll<HTMLElement>(".answer-line[data-new]")].map((line) => {
      const canvas = line.querySelector("canvas")!;
      const { data } = canvas.getContext("2d")!.getImageData(0, 0, canvas.width, canvas.height);
      let ink = 0;
      for (let i = 3; i < data.length; i += 4) ink += data[i]!;
      return { state: line.dataset.new, under: line.getBoundingClientRect().top - top, ink };
    });
  });

describe.each(SCALES)("new answers at display scale %s", (scale) => {
  let page: Page;

  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    page = await context.newPage();
    await page.goto(url);
    await page.locator(".new-pill").first().waitFor();
  });

  afterAll(async () => {
    await page.context().close();
  });

  it("opens at the first new answer, whose pill is made of dust and then keeps still in its place", async () => {
    const early = await pills(page);
    expect(early[0]!.under).toBeGreaterThan(0);
    expect(early[0]!.under).toBeLessThan(120);
    await page.waitForTimeout(2300);
    const late = await pills(page);
    expect(late.map((pill) => pill.state)).toEqual(early.map(() => "new"));
    expect(Math.abs(late[0]!.under - early[0]!.under)).toBeLessThan(0.5);
    expect(late[0]!.ink).toBeGreaterThan(early[0]!.ink);
    await page.screenshot({ path: join(shots, `news@${scale}x.png`) });
    await page.waitForTimeout(200);
    expect((await pills(page))[0]!.ink, "the dust drifts on").not.toBe(late[0]!.ink);
  });

  it("has the first new answer in its place on every frame, whatever comes in above it", async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    try {
      const other = await context.newPage();
      // Rows shorter than a row not yet measured is taken for: several rounds of them fill the screen above.
      await other.goto(`${url}&before=40&mount=manual`);
      await other.evaluate(() => window.chat.fontsLoaded.then(() => undefined));
      const seen = await other.evaluate(
        () =>
          new Promise<{ under: number; rows: number }[]>((resolve) => {
            const frames: { under: number; rows: number }[] = [];
            const tick = () => {
              const channel = new MessageChannel();
              channel.port1.onmessage = () => {
                const row = document.querySelector('[data-item-id="answer-2"]');
                if (row !== null)
                  frames.push({
                    under: row.getBoundingClientRect().top - document.querySelector(".chat-scroll")!.getBoundingClientRect().top,
                    rows: document.querySelectorAll(".chat-row").length,
                  });
                if (frames.length < 30) requestAnimationFrame(tick);
                else resolve(frames);
              };
              channel.port2.postMessage(0);
            };
            requestAnimationFrame(tick);
            void window.chat.mount();
          }),
      );
      expect(seen.at(-1)!.rows, "the rows above came in").toBeGreaterThan(seen[0]!.rows + 5);
      expect(seen[0]!.under).toBeGreaterThan(0);
      expect(seen[0]!.under).toBeLessThan(120);
      const moved = seen.map((frame) => frame.under - seen[0]!.under).filter((by) => Math.abs(by) >= 0.5);
      expect(moved, "how far it was off its place, frame by frame").toEqual([]);
    } finally {
      await context.close();
    }
  });

  it("blows the pills away as the owner writes back, with every answer where it was", async () => {
    const answers = () =>
      page.evaluate(() => [...document.querySelectorAll('.chat-row[data-item-id^="answer"]')].map((row) => row.getBoundingClientRect().top));
    const before = await answers();
    const whole = (await pills(page))[0]!.ink;
    await page.evaluate(() => window.chat.write());
    await page.waitForTimeout(700);
    const going = await pills(page);
    expect(going[0]!.state).toBe("going");
    expect(going[0]!.ink).toBeLessThan(whole);
    await page.screenshot({ path: join(shots, `news-going@${scale}x.png`) });
    await page.locator(".new-pill").first().waitFor({ state: "detached" });
    const after = await answers();
    expect(after).toHaveLength(before.length);
    after.forEach((top, i) => expect(Math.abs(top - before[i]!)).toBeLessThan(0.5));
  });

  it("leaves a turn's first answer where it is too as its mark goes", async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    const other = await context.newPage();
    await other.goto(`${url}&read=none`);
    await other.locator(".new-pill").first().waitFor();
    await frames(other, 6);
    const top = () => other.evaluate(() => document.querySelector('[data-item-id="answer-1"] .assistant')!.getBoundingClientRect().top);
    const before = await top();
    await other.evaluate(() => window.chat.write());
    await other.locator(".new-pill").first().waitFor({ state: "detached" });
    await frames(other, 3);
    expect(Math.abs((await top()) - before)).toBeLessThan(0.5);
    await other.screenshot({ path: join(shots, `news-first@${scale}x.png`) });
    await context.close();
  });

  it("shows the pill whole at once with reduced motion", async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale, reducedMotion: "reduce" });
    const still = await context.newPage();
    await still.goto(url);
    await still.locator(".new-pill").first().waitFor();
    const first = (await pills(still))[0]!.ink;
    await frames(still, 20);
    expect((await pills(still))[0]!.ink).toBe(first);
    await context.close();
  });
});

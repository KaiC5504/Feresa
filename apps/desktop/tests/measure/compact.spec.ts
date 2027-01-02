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
const outDir = join(tmpdir(), `feresa-compact-measure-${process.pid}`);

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
  url = new URL("src/chat/measure/index.html", server.resolvedUrls?.local[0]).href;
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

type Sample = { at: number; light: number; count: string; time: string; sideLeft: number };

/** Reads the live card, and how much light its picture holds, on each of the next `count` frames. */
function sampleCard(page: Page, count: number): Promise<Sample[]> {
  return page.evaluate(
    (n) =>
      new Promise<Sample[]>((resolve) => {
        const out: Sample[] = [];
        const read = (at: number) => {
          const card = document.querySelector(".compact-live")!;
          const sky = card.querySelector<HTMLCanvasElement>(".compact-sky")!;
          const { data } = sky.getContext("2d")!.getImageData(0, 0, sky.width, sky.height);
          let light = 0;
          for (let i = 3; i < data.length; i += 4) light += data[i]!;
          out.push({
            at,
            light,
            count: card.querySelector(".compact-count")?.textContent ?? "",
            time: card.querySelector(".compact-time")!.textContent ?? "",
            sideLeft: card.querySelector(".compact-side")!.getBoundingClientRect().left,
          });
          if (out.length < n) requestAnimationFrame(read);
          else resolve(out);
        };
        requestAnimationFrame(read);
      }),
    count,
  );
}

function startCompacting(page: Page, fromTokens: number) {
  return page.evaluate((from_tokens) => {
    window.chat.emit({
      type: "meta",
      meta: { ...window.chat.meta, compacting: { started_ms: Date.now(), from_tokens } },
    });
  }, fromTokens);
}

describe.each(SCALES)("compacting at display scale %s", (scale) => {
  let page: Page;

  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    page = await context.newPage();
    await page.goto(url);
    await page.locator(".chat-row").first().waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await frames(page, 6);
  });

  afterAll(async () => {
    await page.context().close();
  });

  it("keeps the live card moving, then turns it into the finished line with no layout shift", async () => {
    await startCompacting(page, 522_564);
    await page.locator(".compact-live").waitFor();
    await frames(page, 3);
    await page.screenshot({ path: join(shots, `compact-live@${scale}x.png`) });

    const samples = await sampleCard(page, 60);
    expect(samples[0]!.light).toBeGreaterThan(0);
    expect(new Set(samples.map((s) => s.light)).size).toBeGreaterThan(8);
    const counts = samples.map((s) => Number.parseInt(s.count, 10));
    expect(counts[0]).toBeLessThanOrEqual(522);
    expect(counts.at(-1)).toBeLessThan(counts[0]!);
    expect(counts.every((n, i) => i === 0 || n <= counts[i - 1]!)).toBe(true);
    expect(samples.every((s) => /^\d{3}k$/.test(s.count) && /^\ds$/.test(s.time))).toBe(true);
    expect(new Set(samples.map((s) => s.sideLeft)).size).toBe(1);

    const result = await page.evaluate(
      () =>
        new Promise<{ shift: number; before: DOMRect; after: DOMRect; aboveBefore: DOMRect; aboveAfter: DOMRect; done: string }>(
          (resolve) => {
            let shift = 0;
            const observer = new PerformanceObserver((list) => {
              for (const entry of list.getEntries()) shift += (entry as PerformanceEntry & { value: number }).value;
            });
            observer.observe({ type: "layout-shift" });
            const live = document.querySelector<HTMLElement>(".chat-row:has(.compact-live)")!;
            const above = live.previousElementSibling as HTMLElement;
            const before = live.getBoundingClientRect();
            const aboveBefore = above.getBoundingClientRect();
            window.chat.emit({
              type: "upsert",
              item: {
                id: "compacted-1",
                at_ms: Date.now(),
                body: {
                  type: "notice",
                  kind: "compaction",
                  text: "The conversation was compacted from 522564 to 35670 tokens.",
                  compacted: { before: 522_564, after: 35_670, duration_ms: 14_200 },
                },
              },
            });
            window.chat.emit({ type: "meta", meta: window.chat.meta });
            let left = 6;
            const step = () => {
              if (--left > 0) return requestAnimationFrame(step);
              const row = document.querySelector<HTMLElement>('[data-item-id="compacted-1"]')!;
              observer.takeRecords().forEach((entry) => {
                shift += (entry as PerformanceEntry & { value: number }).value;
              });
              observer.disconnect();
              const after = row.getBoundingClientRect();
              const aboveAfter = above.getBoundingClientRect();
              // The hole collapses into the line's mark first.
              const over = () =>
                row.querySelector(".compact-ending") === null
                  ? resolve({ shift, before, after, aboveBefore, aboveAfter, done: row.textContent ?? "" })
                  : requestAnimationFrame(over);
              over();
            };
            requestAnimationFrame(step);
          },
        ),
    );
    await page.screenshot({ path: join(shots, `compact-done@${scale}x.png`) });
    expect(result.done).toBe("Compacted 522k → 35k tokens · 14s");
    expect(Math.abs(result.after.top - result.before.top)).toBeLessThan(0.5);
    expect(Math.abs(result.after.height - result.before.height)).toBeLessThan(0.5);
    expect(Math.abs(result.aboveAfter.top - result.aboveBefore.top)).toBeLessThan(0.5);
    expect(result.shift).toBe(0);
    expect(await page.locator(".compact-live").count()).toBe(0);
  });

  it("draws a finished line that was never live in this view at notice height", async () => {
    const heights = await page.evaluate(
      () =>
        new Promise<{ line: number; landed: number }>((resolve) => {
          window.chat.emit({
            type: "upsert",
            item: {
              id: "compacted-2",
              at_ms: Date.now(),
              body: {
                type: "notice",
                kind: "compaction",
                text: "The conversation was compacted from 90000 to 20000 tokens.",
                compacted: { before: 90_000, after: 20_000, duration_ms: 3_000 },
              },
            },
          });
          requestAnimationFrame(() =>
            requestAnimationFrame(() => {
              const height = (id: string) =>
                document.querySelector(`[data-item-id="${id}"] .compact-done`)!.getBoundingClientRect().height;
              resolve({ line: height("compacted-2"), landed: height("compacted-1") });
            }),
          );
        }),
    );
    expect(heights.landed).toBeCloseTo(62, 0);
    expect(heights.line).toBeCloseTo(28, 0);
  });

  it("rests while the owner is away, and goes on when they are back", async () => {
    await startCompacting(page, 400_000);
    await page.locator(".compact-live").waitFor();
    /** How many pictures it draws in a second, however slow the machine is to look. */
    const pace = async () => {
      const samples = await sampleCard(page, 90);
      const drawn = samples.filter((s, i) => i > 0 && s.light !== samples[i - 1]!.light).length;
      return (drawn * 1000) / (samples.at(-1)!.at - samples[0]!.at);
    };
    expect(await pace()).toBeGreaterThan(4);
    await page.evaluate(() => window.chat.present(false));
    await frames(page, 6);
    expect(await pace()).toBeLessThan(2);
    await page.evaluate(() => window.chat.present(true));
    expect(await pace()).toBeGreaterThan(4);
    await page.evaluate(() => window.chat.emit({ type: "meta", meta: window.chat.meta }));
    await page.locator(".compact-live").waitFor({ state: "detached" });
  });

  it("keeps the count falling beside a still picture with reduced motion", async () => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await startCompacting(page, 300_000);
    await page.locator(".compact-live").waitFor();
    // Chrome moves a canvas that is read back off the graphics card, which changes its edges a little.
    await sampleCard(page, 10);
    const samples = await sampleCard(page, 60);
    expect(Number.parseInt(samples.at(-1)!.count, 10)).toBeLessThan(Number.parseInt(samples[0]!.count, 10));
    expect(samples[0]!.light).toBeGreaterThan(0);
    expect(new Set(samples.map((s) => s.light)).size).toBe(1);
    await page.evaluate(() => window.chat.emit({ type: "meta", meta: window.chat.meta }));
    await page.emulateMedia({ reducedMotion: null });
  });
});

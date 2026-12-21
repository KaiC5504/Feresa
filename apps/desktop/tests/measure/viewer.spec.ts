import { mkdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { build, type PreviewServer, preview } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const SCALES = [1, 1.5];
const WIDTH = 1440;
const HEIGHT = 900;
const FLIGHT_MS = 300;
const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");
// Per process: another run of the measured checks may be building at the same time.
const outDir = join(tmpdir(), `feresa-viewer-measure-${process.pid}`);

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

type Box = { x: number; y: number; w: number; h: number };
type Sample = { at: number; box: Box; opacity: number };

/**
 * Starts `action` in the page, then reads the picture's box on every frame for `ms`. Clicks and keys are
 * sent from the page itself, so the pointer never moves and no hover restyles anything on the way.
 */
function sampleWhile(page: Page, action: "open" | "close", ms: number): Promise<Sample[]> {
  return page.evaluate(
    ([kind, span]) =>
      new Promise<Sample[]>((resolve) => {
        const out: Sample[] = [];
        if (kind === "open") document.querySelector<HTMLElement>("[data-test-thumb]")!.click();
        else document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
        let start: number | undefined;
        const read = (now: number) => {
          const picture = document.querySelector(".viewer-picture:not([aria-hidden])");
          if (picture !== null) {
            start ??= now;
            const r = picture.getBoundingClientRect();
            out.push({
              at: now - start,
              box: { x: r.left, y: r.top, w: r.width, h: r.height },
              opacity: Number(getComputedStyle(picture).opacity),
            });
          }
          if (start !== undefined && (now - start > span || picture === null)) resolve(out);
          else requestAnimationFrame(read);
        };
        requestAnimationFrame(read);
      }),
    [action, ms] as const,
  );
}

const thumbBox = (page: Page) =>
  page.evaluate(() => {
    const r = document.querySelector("[data-test-thumb]")!.getBoundingClientRect();
    return { x: r.left, y: r.top, w: r.width, h: r.height };
  });

const gone = (page: Page) => page.waitForFunction(() => document.querySelector(".viewer") === null);

/** Up the thread to a message with a picture and text, then that message to the middle of the chat. */
const markThumb = (page: Page) =>
  page.evaluate(async () => {
    const scroller = document.querySelector(".chat-scroll")!;
    const find = () =>
      [...document.querySelectorAll(".user-bubble")].find(
        (b) => b.querySelector(".user-image img") !== null && b.querySelector(".user-text") !== null,
      );
    for (let i = 0; i < 60 && find() === undefined; i++) {
      scroller.scrollTop -= scroller.clientHeight;
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    }
    const thumb = find()!.querySelector<HTMLElement>(".user-image")!;
    for (const old of document.querySelectorAll("[data-test-thumb]")) old.removeAttribute("data-test-thumb");
    thumb.setAttribute("data-test-thumb", "");
    thumb.scrollIntoView({ block: "center" });
  });

type TraceEvent = {
  name: string;
  ph: string;
  ts: number;
  id2?: { local?: string };
  args?: { data?: { nodeName?: string; compositeFailed?: number } };
};

describe.each(SCALES)("image viewer at display scale %s", (scale) => {
  let page: Page;

  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    page = await context.newPage();
    await page.goto(url);
    await page.locator(".chat-row").first().waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await markThumb(page);
    await frames(page, 6);
  });

  afterAll(async () => {
    await page.context().close();
  });

  it("starts a sent picture at the text's left edge", async () => {
    const edges = await page.evaluate(() => {
      const bubble = document.querySelector("[data-test-thumb]")!.closest(".user-bubble")!;
      return {
        image: bubble.querySelector(".user-image")!.getBoundingClientRect().left,
        text: bubble.querySelector(".user-text")!.getBoundingClientRect().left,
      };
    });
    expect(Math.abs(edges.image - edges.text)).toBeLessThan(0.5);
  });

  it("grows the picture out of its thumbnail with transform and opacity alone, on the compositor", async () => {
    // Once first: a fresh page's first raster of a new layer can hold one frame.
    await sampleWhile(page, "open", 400);
    await sampleWhile(page, "close", 400);
    await gone(page);

    await browser.startTracing(page, {
      categories: ["devtools.timeline", "blink.animations", "disabled-by-default-devtools.timeline"],
    });
    const keyframes = await page.evaluate(
      () =>
        new Promise<string[][]>((resolve) => {
          document.querySelector<HTMLElement>("[data-test-thumb]")!.click();
          const look = () => {
            const playing = document
              .getAnimations()
              .filter((a) => ((a.effect as KeyframeEffect).target as Element | null)?.closest(".viewer"));
            if (playing.length === 0) return requestAnimationFrame(look);
            resolve(
              playing.flatMap((a) =>
                (a.effect as KeyframeEffect).getKeyframes().map((k) =>
                  Object.keys(k).filter((p) => !["offset", "computedOffset", "easing", "composite"].includes(p)),
                ),
              ),
            );
          };
          look();
        }),
    );
    await page.waitForTimeout(FLIGHT_MS + 300);
    const { traceEvents } = JSON.parse((await browser.stopTracing()).toString()) as { traceEvents: TraceEvent[] };
    await page.keyboard.press("Escape");
    await gone(page);

    expect(new Set(keyframes.flat())).toEqual(new Set(["transform", "opacity"]));
    const begun = traceEvents.filter(
      (e) => e.name === "Animation" && e.ph === "b" && e.args?.data?.nodeName?.includes("viewer"),
    );
    expect(begun.map((e) => e.args!.data!.nodeName)).toEqual([
      "DIV class='viewer-picture'",
      "DIV class='viewer-scrim'",
      "DIV class='viewer-controls'",
    ]);
    // Chrome notes on an animation's trace every time it could not hand it to the compositor, and why
    // (a width animation here gets compositeFailed 8224).
    const ids = new Set(begun.map((e) => e.id2?.local));
    const failed = traceEvents.filter(
      (e) => e.name === "Animation" && ids.has(e.id2?.local) && (e.args?.data?.compositeFailed ?? 0) !== 0,
    );
    expect(failed, "animations Chrome could not composite").toEqual([]);

    // Nothing is laid out while it flies. As each animation ends, Chrome lays out three or four objects once.
    const start = Math.min(...begun.map((e) => e.ts));
    const during = traceEvents.filter(
      (e) => e.name === "Layout" && e.ts > start + 20_000 && e.ts < start + (FLIGHT_MS - 20) * 1000,
    );
    expect(during, "layouts while it flies").toEqual([]);
  });

  it("moves on every frame from the thumbnail to the middle of the window", async () => {
    const thumb = await thumbBox(page);
    const samples = await sampleWhile(page, "open", FLIGHT_MS + 100);
    await page.screenshot({ path: join(shots, `viewer-open@${scale}x.png`) });

    const first = samples[0]!.box;
    expect(Math.abs(first.x - thumb.x)).toBeLessThan(1);
    expect(Math.abs(first.y - thumb.y)).toBeLessThan(1);
    expect(Math.abs(first.w - thumb.w)).toBeLessThan(1);
    const last = samples.at(-1)!.box;
    // The 480 by 270 fixture, at one device pixel per pixel of it.
    expect(last.w).toBeCloseTo(480 / scale, 0);
    expect(last.h).toBeCloseTo(270 / scale, 0);
    expect(Math.abs(last.x + last.w / 2 - WIDTH / 2)).toBeLessThan(1);
    expect(Math.abs(last.y + last.h / 2 - HEIGHT / 2)).toBeLessThan(1);

    const flight = samples.filter((s) => s.at < FLIGHT_MS - 20);
    const grew = flight.slice(1).filter((s, i) => s.box.w > flight[i]!.box.w).length;
    expect(grew).toBeGreaterThanOrEqual(flight.length - 2);
    const gaps = samples.slice(1).map((s, i) => s.at - samples[i]!.at);
    expect(Math.max(...gaps)).toBeLessThanOrEqual(50);
  });

  it("goes back into its thumbnail on Esc and gives the thumbnail focus", async () => {
    const thumb = await thumbBox(page);
    const samples = await sampleWhile(page, "close", FLIGHT_MS + 200);
    await gone(page);
    const last = samples.at(-1)!.box;
    expect(Math.abs(last.x - thumb.x)).toBeLessThan(1);
    expect(Math.abs(last.y - thumb.y)).toBeLessThan(1);
    expect(Math.abs(last.w - thumb.w)).toBeLessThan(1);
    const after = await page.evaluate(() => {
      const thumb = document.querySelector<HTMLElement>("[data-test-thumb]")!;
      return { focused: document.activeElement === thumb, opacity: getComputedStyle(thumb).opacity };
    });
    expect(after).toEqual({ focused: true, opacity: "1" });
  });

  it("fades where it is when its thumbnail has scrolled away", async () => {
    await sampleWhile(page, "open", FLIGHT_MS + 100);
    // One screen down: below the chat, and still in the list's window of rows.
    await page.evaluate(() => {
      const scroller = document.querySelector(".chat-scroll")!;
      scroller.scrollTop -= scroller.clientHeight;
    });
    await frames(page, 4);
    const samples = await sampleWhile(page, "close", 400);
    await gone(page);
    const centre = (b: Box) => [b.x + b.w / 2, b.y + b.h / 2];
    for (const s of samples) {
      const [x, y] = centre(s.box);
      expect(Math.abs(x! - WIDTH / 2)).toBeLessThan(1.5);
      expect(Math.abs(y! - HEIGHT / 2)).toBeLessThan(1.5);
    }
    expect(samples.at(-1)!.opacity).toBeLessThan(0.2);
    await markThumb(page);
    await frames(page, 4);
  });

  it("only fades with reduced motion", async () => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    const samples = await sampleWhile(page, "open", 300);
    await page.keyboard.press("Escape");
    await gone(page);
    await page.emulateMedia({ reducedMotion: null });
    const first = samples[0]!.box;
    expect(samples.every((s) => Math.abs(s.box.x - first.x) < 0.5 && Math.abs(s.box.w - first.w) < 0.5)).toBe(true);
    expect(samples[0]!.opacity).toBeLessThan(0.5);
    expect(samples.at(-1)!.opacity).toBe(1);
  });
});

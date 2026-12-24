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
const outDir = join(tmpdir(), `feresa-waiting-measure-${process.pid}`);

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

let sent = 0;

/** Sends a message in the running turn; the waiting row shows under it at once. */
function send(page: Page) {
  return page.evaluate((n) => {
    window.chat.emit({
      type: "upsert",
      item: {
        id: `waiting-sent-${n}`,
        at_ms: Date.now(),
        body: { type: "user_message", text: "Why does the release build fail?", images: [], mentions: [], queued: false },
      },
    });
  }, ++sent);
}

/** The first text of the answer, which takes the waiting row's place. */
function answer(page: Page) {
  return page.evaluate((n) => {
    window.chat.emit({
      type: "upsert",
      item: { id: `waiting-answer-${n}`, at_ms: Date.now(), body: { type: "assistant_text", text: "The lock", streaming: true } },
    });
  }, sent);
}

type TraceEvent = {
  name: string;
  ph: string;
  ts: number;
  id2?: { local?: string };
  args?: { data?: { nodeName?: string; compositeFailed?: number; message?: string } };
};

describe.each(SCALES)("waiting row at display scale %s", (scale) => {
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

  it("shows, ticks and gives way to the first text without shifting anything at the end of the list", async () => {
    type Frame = { row: DOMRect; star: DOMRect; word: number; message: DOMRect; time: string };
    const watch = page.evaluate(
      () =>
        new Promise<{ shift: number; seen: Frame[]; landed: DOMRect; last: DOMRect }>((resolve) => {
          let shift = 0;
          const observer = new PerformanceObserver((list) => {
            for (const entry of list.getEntries()) shift += (entry as PerformanceEntry & { value: number }).value;
          });
          observer.observe({ type: "layout-shift" });
          const seen: Frame[] = [];
          const read = () => {
            const row = document.querySelector<HTMLElement>('.chat-row[data-row-id="live:waiting"]');
            if (row !== null) {
              if (seen.length === 1) {
                // The message also folds the turn before it, which moves the rows above in that one frame.
                observer.takeRecords();
                shift = 0;
              }
              const message = row.previousElementSibling as HTMLElement;
              seen.push({
                row: row.getBoundingClientRect(),
                star: row.querySelector(".waiting-star")!.getBoundingClientRect(),
                word: row.querySelector(".waiting-word")!.getBoundingClientRect().left,
                message: message.getBoundingClientRect(),
                time: row.querySelector(".waiting-time")!.textContent ?? "",
              });
            } else if (seen.length > 0) {
              const text = document.querySelector<HTMLElement>(".chat-row:last-child")!;
              for (const entry of observer.takeRecords()) shift += (entry as PerformanceEntry & { value: number }).value;
              observer.disconnect();
              return resolve({
                shift,
                seen,
                landed: text.getBoundingClientRect(),
                last: (text.previousElementSibling as HTMLElement).getBoundingClientRect(),
              });
            }
            requestAnimationFrame(read);
          };
          requestAnimationFrame(read);
        }),
    );
    await send(page);
    await page.locator(".waiting").waitFor();
    await page.waitForTimeout(2300);
    await page.screenshot({ path: join(shots, `waiting@${scale}x.png`) });
    await answer(page);
    const result = await watch;

    const first = result.seen[0]!;
    // Pinned to the end, it sits just above the message box from its first frame.
    for (const frame of result.seen) {
      expect(Math.abs(frame.row.top - first.row.top)).toBeLessThan(0.5);
      expect(Math.abs(frame.row.height - first.row.height)).toBeLessThan(0.5);
      expect(Math.abs(frame.star.left - first.star.left)).toBeLessThan(0.5);
      expect(Math.abs(frame.star.top - first.star.top)).toBeLessThan(0.5);
      expect(Math.abs(frame.word - first.word)).toBeLessThan(0.5);
      expect(Math.abs(frame.message.top - first.message.top)).toBeLessThan(0.5);
    }
    expect(result.seen.map((f) => f.time)).toEqual(expect.arrayContaining(["(0s)", "(1s)", "(2s)"]));
    // The text lands where the row was, under the same message.
    expect(Math.abs(result.landed.top - first.row.top)).toBeLessThan(0.5);
    expect(Math.abs(result.last.top - first.message.top)).toBeLessThan(0.5);
    expect(result.shift).toBe(0);
  });

  it("steps the star with a transform alone, on the compositor, with no layout or paint between the seconds", async () => {
    // From before it shows: Chrome writes an animation into the trace only as it starts.
    await browser.startTracing(page, {
      categories: ["devtools.timeline", "blink.animations", "disabled-by-default-devtools.timeline"],
    });
    await send(page);
    await page.locator(".waiting").waitFor();
    const keyframes = await page.evaluate(() =>
      Object.fromEntries(
        document.getAnimations().flatMap((a) => {
          const target = (a.effect as KeyframeEffect).target as Element | null;
          if (target === null || target.closest(".waiting") === null) return [];
          const props = (a.effect as KeyframeEffect)
            .getKeyframes()
            .flatMap((k) => Object.keys(k).filter((p) => !["offset", "computedOffset", "easing", "composite"].includes(p)));
          return [[target.className, [...new Set(props)]]];
        }),
      ),
    );
    // A quiet stretch marked in the trace: from two frames after the seconds turn over (that frame lays the
    // figure out) for 600 ms, about five of the star's steps, before they turn over again.
    const window = await page.evaluate(
      () =>
        new Promise<{ before: string; after: string }>((resolve) => {
          const time = document.querySelector(".waiting-time")!;
          new MutationObserver((_, observer) => {
            observer.disconnect();
            requestAnimationFrame(() =>
              requestAnimationFrame(() => {
                const before = time.textContent ?? "";
                console.timeStamp("waiting-quiet-from");
                setTimeout(() => {
                  console.timeStamp("waiting-quiet-to");
                  resolve({ before, after: time.textContent ?? "" });
                }, 600);
              }),
            );
          }).observe(time, { characterData: true, childList: true, subtree: true });
        }),
    );
    const { traceEvents } = JSON.parse((await browser.stopTracing()).toString()) as { traceEvents: TraceEvent[] };
    await answer(page);
    await page.locator(".waiting").waitFor({ state: "detached" });

    expect(keyframes).toEqual({ "waiting-frames": ["transform"], waiting: ["opacity"] });
    const begun = traceEvents.filter(
      (e) => e.name === "Animation" && e.ph === "b" && e.args?.data?.nodeName?.includes("waiting"),
    );
    expect(begun.map((e) => e.args!.data!.nodeName).sort()).toEqual(["DIV class='waiting'", "SPAN class='waiting-frames'"]);
    // Chrome notes on an animation's trace every time it could not hand it to the compositor, and why.
    const ids = new Set(begun.map((e) => e.id2?.local));
    const failed = traceEvents.filter(
      (e) => e.name === "Animation" && ids.has(e.id2?.local) && (e.args?.data?.compositeFailed ?? 0) !== 0,
    );
    expect(failed, "animations Chrome could not composite").toEqual([]);

    expect(window.after, "the seconds turned over inside the quiet stretch").toBe(window.before);
    const mark = (message: string) =>
      traceEvents.find((e) => e.name === "TimeStamp" && e.args?.data?.message === message)!.ts;
    const from = mark("waiting-quiet-from");
    const to = mark("waiting-quiet-to");
    const inside = (name: string) => traceEvents.filter((e) => e.name === name && e.ts > from && e.ts < to);
    // The trace does hold them: the row showing up was laid out and painted.
    expect(traceEvents.some((e) => e.name === "Layout" && e.ts < from)).toBe(true);
    expect(traceEvents.some((e) => e.name === "Paint" && e.ts < from)).toBe(true);
    expect(inside("Layout"), "layouts while the star steps").toEqual([]);
    expect(inside("Paint"), "paints while the star steps").toEqual([]);
  });

  it("stops the star on ✻ with reduced motion and keeps counting", async () => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await send(page);
    await page.locator(".waiting").waitFor();
    await frames(page, 3);
    const still = await page.evaluate(() => {
      const strip = document.querySelector<HTMLElement>(".waiting-frames")!;
      const window = document.querySelector(".waiting-star")!.getBoundingClientRect();
      const shown = [...strip.children].find((cell) => {
        const box = cell.getBoundingClientRect();
        return Math.abs(box.left - window.left) < 0.5;
      });
      return { animations: strip.getAnimations().length, shown: shown?.textContent };
    });
    expect(still).toEqual({ animations: 0, shown: "✻" });
    // Past its fade in.
    await page.waitForTimeout(200);
    await page.screenshot({ path: join(shots, `waiting-reduced@${scale}x.png`) });
    await answer(page);
    await page.emulateMedia({ reducedMotion: null });
  });
});

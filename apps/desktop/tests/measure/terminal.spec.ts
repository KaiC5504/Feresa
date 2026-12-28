import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Browser, chromium } from "playwright-core";
import { build, type PreviewServer, preview } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { expectWithin, median, references } from "./quiet";

const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");
const outDir = join(tmpdir(), `feresa-terminal-measure-${process.pid}`);

const PIECE_BYTES = 64 * 1024;
const TOTAL_BYTES = 2 * 1024 * 1024;
const EVERY_MS = 16;
const TYPED = "Keep the chosen labels per project and show a count.";
// The first run in a browser is not judged: Chromium compiles the graphics program of each new kind of
// drawing as it first meets it, which holds up a frame for 50 to 110 ms. It keeps them in its profile,
// which is empty here at every start; the window's own is not.
//
// The flood runs this long before the keys are measured. The terminal's first output costs one long
// task while it builds its glyphs and warms up its parser: keys typed in that first 100 ms took up to
// 160 ms, every key after it under 16 ms.
const WARM_MS = 500;

let server: PreviewServer;
let browser: Browser;
let url: string;

beforeAll(async () => {
  await build({
    root,
    logLevel: "silent",
    build: { outDir, emptyOutDir: true, rolldownOptions: { input: join(root, "src/terminal/measure/index.html") } },
  });
  server = await preview({ root, logLevel: "silent", build: { outDir }, preview: { host: "127.0.0.1", port: 0 } });
  url = new URL("src/terminal/measure/index.html", server.resolvedUrls?.local[0]).href;
  // Headless, so no window is ever shown or brought to the front.
  browser = await chromium.launch({ channel: "chrome", headless: true });
  mkdirSync(shots, { recursive: true });
}, 120_000);

afterAll(async () => {
  await browser?.close();
  await server?.close();
  rmSync(outDir, { recursive: true, force: true });
});

/** Types on a fresh page while its terminal takes the flood, and says how long each key took to show. */
async function typeBesideFlood(): Promise<{ lags: number[]; sent: number }> {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  try {
    await page.goto(url);
    await page.locator(".composer-input").waitFor();
    await page.locator(".terminal-screen .xterm").waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await page.focus(".composer-input");
    await page.evaluate(
      ({ pieceBytes, totalBytes, everyMs }) => {
        const line = "\x1b[32m2026-12-20 09:14:07\x1b[0m INFO feresa_core::terminals: output line for the flood\r\n";
        const piece = line.repeat(Math.ceil(pieceBytes / line.length)).slice(0, pieceBytes);
        const box = document.querySelector<HTMLTextAreaElement>(".composer-input")!;
        const keys: { at: number; shown?: number }[] = [];
        let pending: number | undefined;
        box.addEventListener("keydown", (event) => {
          pending = event.timeStamp;
        });
        box.addEventListener("input", () => {
          if (pending === undefined) return;
          const entry: { at: number; shown?: number } = { at: pending };
          keys.push(entry);
          pending = undefined;
          requestAnimationFrame(() => {
            const channel = new MessageChannel();
            channel.port1.onmessage = () => {
              entry.shown = performance.now();
            };
            channel.port2.postMessage(0);
          });
        });
        let sent = 0;
        const feeding = setInterval(() => {
          window.terminal.emit(piece);
          sent += pieceBytes;
        }, everyMs);
        const stop = () => clearInterval(feeding);
        Object.assign(window, { flood: { keys, stop, sent: () => sent, total: totalBytes } });
      },
      { pieceBytes: PIECE_BYTES, totalBytes: TOTAL_BYTES, everyMs: EVERY_MS },
    );
    await page.waitForTimeout(WARM_MS);
    await page.keyboard.type(TYPED, { delay: 30 });
    // Until at least 2 MB has gone in, then the last keys get their frame.
    await page.waitForFunction(() => {
      const flood = (window as unknown as { flood: { sent(): number; total: number } }).flood;
      return flood.sent() >= flood.total;
    });
    return await page.evaluate(
      () =>
        new Promise<{ lags: number[]; sent: number }>((resolve) => {
          const flood = (
            window as unknown as {
              flood: { keys: { at: number; shown?: number }[]; stop(): void; sent(): number };
            }
          ).flood;
          flood.stop();
          requestAnimationFrame(() =>
            requestAnimationFrame(() =>
              resolve({
                lags: flood.keys.map((k) => (k.shown === undefined ? Number.POSITIVE_INFINITY : k.shown - k.at)),
                sent: flood.sent(),
              }),
            ),
          );
        }),
    );
  } finally {
    await page.close();
  }
}

describe("a terminal flooding beside the chat", () => {
  // The terminal takes 2 MB in 64 KB pieces every 16 ms, repeated for as long as the typing lasts.
  it("still shows keys typed in the composer within 16 ms at the median and 50 ms at worst", async (context) => {
    await typeBesideFlood();
    const before = await references(browser);
    const result = await typeBesideFlood();
    const fixedWork = [...before, ...(await references(browser))];
    const round = (ms: number) => Math.round(ms * 10) / 10;
    const numbers = {
      keys: result.lags.length,
      sentBytes: result.sent,
      medianLagMs: round(median(result.lags)),
      worstLagMs: round(Math.max(...result.lags)),
      referencesMs: fixedWork,
    };
    writeFileSync(join(shots, "terminal-flood-typing.json"), JSON.stringify(numbers, null, 2));
    expect(numbers.keys).toBe(TYPED.length);
    expect(numbers.sentBytes).toBeGreaterThanOrEqual(TOTAL_BYTES);
    expect(result.lags, "every key is shown").not.toContain(Number.POSITIVE_INFINITY);
    expectWithin(
      context,
      [
        { what: "the median key", ms: numbers.medianLagMs, limit: 16 },
        { what: "the slowest key", ms: numbers.worstLagMs, limit: 50 },
      ],
      fixedWork,
    );
  });
});

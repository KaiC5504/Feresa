import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Browser, chromium } from "playwright-core";
import { build, type PreviewServer, preview } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");
const outDir = join(tmpdir(), `feresa-stream-measure-${process.pid}`);

const PROSE = "The filter row reads the labels once and keeps the chosen ones for `each project`, so **nothing** is asked twice.\n\n";
const CODE = "  const chosen = labels.filter((label) => kept.has(label.name));\n";
const LINE = "- one more thing the check looked at, with `its name` and what came of it\n";
const ROW = "| crates/core/src/lib.rs | 120 | the start of the core |\n";
const KB = 1024;

const REPLIES: Record<string, string> = {
  prose: PROSE.repeat(Math.ceil((100 * KB) / PROSE.length)),
  code: `\`\`\`ts\n${CODE.repeat(Math.ceil((100 * KB) / CODE.length))}`,
  list: LINE.repeat(Math.ceil((100 * KB) / LINE.length)),
  table: `| File | Lines | What |\n| --- | --- | --- |\n${ROW.repeat(Math.ceil((100 * KB) / ROW.length))}`,
};

/** The most a frame may take at the median. Laying a long table or list out again is Chromium's share. */
const LIMIT_MS: Record<string, number> = { prose: 12, code: 16, list: 60, table: 200 };

let server: PreviewServer;
let browser: Browser;
let url: string;

beforeAll(async () => {
  await build({
    root,
    logLevel: "silent",
    build: { outDir, emptyOutDir: true, rolldownOptions: { input: join(root, "src/chat/measure/index.html") } },
  });
  server = await preview({ root, logLevel: "silent", build: { outDir }, preview: { host: "127.0.0.1", port: 0 } });
  url = new URL("src/chat/measure/index.html", server.resolvedUrls?.local[0]).href;
  browser = await chromium.launch({ channel: "chrome", headless: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  mkdirSync(shots, { recursive: true });
}, 120_000);

afterAll(async () => {
  await browser?.close();
  await server?.close();
  rmSync(outDir, { recursive: true, force: true });
});

describe("a long reply coming in", () => {
  it.each(Object.keys(REPLIES))("adds to 100 KB of %s", async (kind) => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    await page.goto(url);
    await page.locator(".chat-row").first().waitFor();
    const numbers = await page.evaluate(async (reply) => {
      const frame = () =>
        new Promise<void>((resolve) =>
          requestAnimationFrame(() => {
            const channel = new MessageChannel();
            channel.port1.onmessage = () => resolve();
            channel.port2.postMessage(0);
          }),
        );
      const id = "long-reply";
      window.chat.emit({
        type: "upsert",
        item: { id, at_ms: Date.now(), body: { type: "assistant_text", text: reply, streaming: true } },
      });
      for (let i = 0; i < 20; i++) await frame();
      // The frame's own work, script to layout, without the wait for the screen.
      const busy: number[] = [];
      for (let i = 0; i < 60; i++) {
        window.chat.emit({ type: "text_delta", item_id: id, field: "text", text: "word " });
        await new Promise<void>((resolve) =>
          requestAnimationFrame((began) => {
            const start = Math.max(began, performance.now());
            const channel = new MessageChannel();
            channel.port1.onmessage = () => {
              busy.push(performance.now() - start);
              resolve();
            };
            channel.port2.postMessage(0);
          }),
        );
      }
      const shown = document.querySelector(`[data-item-id="${id}"]`)?.textContent ?? "";
      return { busy, complete: shown.trimEnd().endsWith("word word") };
    }, REPLIES[kind]!);
    const sorted = [...numbers.busy].sort((a, b) => a - b);
    const round = (ms: number) => Math.round(ms * 10) / 10;
    const result = { kind, medianMs: round(sorted[30]!), worstMs: round(sorted.at(-1)!) };
    console.log(JSON.stringify(result));
    writeFileSync(join(shots, `stream-${kind}.json`), JSON.stringify(result, null, 2));
    await page.close();
    expect(numbers.complete, "every word that came is shown").toBe(true);
    expect(result.medianMs, "one more word").toBeLessThan(LIMIT_MS[kind]!);
  });
});

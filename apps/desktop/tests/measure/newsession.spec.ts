import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { type Browser, chromium } from "playwright-core";
import { type PreviewServer, preview } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const SCALES = [1, 1.25, 1.5, 1.75];
const WIDTH = 1440;
const HEIGHT = 900;
const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");

let server: PreviewServer;
let browser: Browser;
let url: string;

beforeAll(async () => {
  // The whole app as built by `npm run build`, on its fake core.
  server = await preview({ root, logLevel: "silent", preview: { host: "127.0.0.1", port: 0 } });
  url = server.resolvedUrls?.local[0] ?? "";
  // Headless: no window is shown, and the press below is a click dispatched inside the page.
  browser = await chromium.launch({ channel: "chrome", headless: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  // Headless Chrome draws on a software GPU, and the first page it shows pays for every glyph and
  // shader cold (over 100 ms for the start page); the app's window draws on the real GPU (7 ms there).
  const warm = await browser.newPage();
  await warm.goto(url);
  await warm.locator('button[aria-label^="New session in "]').first().click();
  await warm.locator(".start-page .composer-input").waitFor();
  await warm.waitForTimeout(500);
  await warm.close();
  mkdirSync(shots, { recursive: true });
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
});

describe.each(SCALES)("a new session at display scale %s", (scale) => {
  it("has its start page composer focused and painted within 150 ms of pressing a project's +", async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    try {
      const page = await context.newPage();
      await page.goto(url);
      await page.locator(".composer-input").waitFor();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await page.waitForTimeout(300);
      const ms = await page.evaluate(
        () =>
          new Promise<number>((resolve, reject) => {
            const button = document.querySelector<HTMLButtonElement>('button[aria-label^="New session in "]');
            if (button === null) return reject(new Error("no New session button"));
            const start = performance.now();
            button.click();
            const frame = () => {
              const box = document.querySelector(".start-page .composer-input");
              const ready = box !== null && document.activeElement === box;
              if (!ready) {
                if (performance.now() - start > 5000) return reject(new Error("the start page's composer never got focus"));
                return requestAnimationFrame(frame);
              }
              // In a frame callback: the message runs once this frame's rendering has been handed on.
              const channel = new MessageChannel();
              channel.port1.onmessage = () => resolve(performance.now() - start);
              channel.port2.postMessage(0);
            };
            requestAnimationFrame(frame);
          }),
      );
      const rounded = Math.round(ms * 10) / 10;
      writeFileSync(join(shots, `new-session@${scale}x.json`), JSON.stringify({ scale, readyMs: rounded }, null, 2));
      expect(rounded).toBeLessThan(150);
    } finally {
      await context.close();
    }
  });

  it("paints the sent message in the new chat within two frames of Send, and keeps it there as the made chat takes over", async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    try {
      const page = await context.newPage();
      // The core takes half a second to make the session, as `git worktree add` does, and a socket's wait for
      // the rest; a chat opened after a send holds the message and runs its turn, as the core's does.
      await page.addInitScript(() => {
        type Params = Record<string, unknown>;
        type Fake = { request(method: string, params: Params): Promise<Record<string, unknown>> };
        const sent = new Map<string, { text: string; at: number }>();
        let fake: Fake | undefined;
        Object.defineProperty(window, "feresaFake", {
          configurable: true,
          get: () => fake,
          set(value: Fake) {
            fake = value;
            const answer = value.request.bind(value);
            value.request = async (method, params) => {
              await new Promise((done) => setTimeout(done, method === "session.create" ? 500 : 5));
              const answered = await answer(method, params);
              const threadId = params.thread_id as string;
              if (method === "thread.send") sent.set(threadId, { text: params.text as string, at: Date.now() });
              const message = sent.get(threadId);
              if (method !== "thread.open" || message === undefined) return answered;
              const item = {
                id: `${threadId}-first`,
                at_ms: message.at,
                body: { type: "user_message", text: message.text, images: [], mentions: [], queued: false },
              };
              const thread = { ...(answered.thread as Params), status: "running" };
              return { ...answered, thread, total_items: 1, items: [item] };
            };
          },
        });
      });
      await page.goto(url);
      await page.locator(".composer-input").waitFor();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await page.locator('button[aria-label^="New session in "]').first().click();
      await page.locator(".start-page .composer-input").waitFor();
      await page.waitForTimeout(300);
      const seen = await page.evaluate(
        () =>
          new Promise<{
            firstFrame: number;
            frames: { bubble: boolean; loading: boolean; startPage: boolean; tab: boolean }[];
            title: string;
            focused: boolean;
          }>(
            (resolve) => {
              const text = "Fix the login form";
              const box = document.querySelector<HTMLTextAreaElement>(".start-page .composer-input")!;
              box.value = text;
              box.dispatchEvent(new Event("input", { bubbles: true }));
              const frames: { bubble: boolean; loading: boolean; startPage: boolean; tab: boolean }[] = [];
              document.querySelector<HTMLButtonElement>('.start-page button[aria-label="Send"]')!.click();
              const start = performance.now();
              const frame = () => {
                const shown = [...document.querySelectorAll(".chat-view:not(.chat-coming)")];
                frames.push({
                  bubble: shown.some((view) =>
                    [...view.querySelectorAll(".user-text")].some((p) => p.textContent === text && p.getBoundingClientRect().height > 0),
                  ),
                  loading: shown.some((view) => view.querySelector(".chat-loading") !== null),
                  startPage: document.querySelector(".start-page") !== null,
                  tab: document.querySelector('[role="tab"][aria-selected="true"]') !== null,
                });
                if (performance.now() - start < 1200) return requestAnimationFrame(frame);
                const selected = document.querySelector('.sidebar-row[aria-selected="true"] .sidebar-row-title');
                resolve({
                  firstFrame: frames.findIndex((f) => f.bubble && !f.startPage) + 1,
                  frames,
                  title: selected?.textContent ?? "",
                  focused: document.activeElement?.matches(".chat-view .composer-input") === true,
                });
              };
              requestAnimationFrame(frame);
            },
          ),
      );
      writeFileSync(
        join(shots, `new-session-send@${scale}x.json`),
        JSON.stringify({ scale, firstFrame: seen.firstFrame, frames: seen.frames.length }, null, 2),
      );
      expect(seen.firstFrame, "the frame the message first shows in").toBeGreaterThan(0);
      expect(seen.firstFrame).toBeLessThanOrEqual(2);
      // From then on, through the made chat taking over half a second later, it never leaves or shows loading bars.
      const after = seen.frames.slice(seen.firstFrame - 1);
      expect(after.every((f) => f.bubble && !f.loading && !f.startPage && f.tab), JSON.stringify(seen.frames)).toBe(true);
      expect(seen.focused, "the new chat's message box has focus").toBe(true);
      expect(seen.title).toMatch(/Fix the login form|New session/);
    } finally {
      await context.close();
    }
  });
});

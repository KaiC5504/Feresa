import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { type Browser, type BrowserContext, chromium, type Page } from "playwright-core";
import { type PreviewServer, preview } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { longThread } from "../../src/dev/chatFixtures";
import type { Item } from "../../src/protocol/Item";
import { expectWithin, reference, type Timed } from "./quiet";

const SCALES = [1, 1.25, 1.5, 1.75];
const WIDTH = 1440;
const HEIGHT = 900;
const FRAMES = 15;
const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");

let server: PreviewServer;
let browser: Browser;
let url: string;

beforeAll(async () => {
  // The whole app as built by `npm run build`, on its fake core.
  server = await preview({ root, logLevel: "silent", preview: { host: "127.0.0.1", port: 0 } });
  url = server.resolvedUrls?.local[0] ?? "";
  // Headless: no window is shown; the clicks are dispatched inside the page.
  browser = await chromium.launch({ channel: "chrome", headless: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  mkdirSync(shots, { recursive: true });
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
});

type Frame = {
  present: boolean;
  node: number;
  rect: string;
  opacity: string;
  visibility: string;
  dockH: string;
  chips: number;
  loading: boolean;
  listEnd: string;
  buttons: string;
};

/** Clicks the session row titled `title`, then reads the composer on each of the next frames. */
function switchTo(page: Page, title: string): Promise<Frame[]> {
  return page.evaluate(
    ([title, count]) => {
      const ids = new WeakMap<Element, number>();
      let next = 1;
      const read = (): Frame => {
        const composer = document.querySelector(".composer");
        if (composer === null)
          return { present: false, node: 0, rect: "", opacity: "", visibility: "", dockH: "", chips: 0, loading: true, listEnd: "", buttons: "" };
        if (!ids.has(composer)) ids.set(composer, next++);
        const r = composer.getBoundingClientRect();
        const style = getComputedStyle(composer);
        return {
          present: true,
          node: ids.get(composer)!,
          rect: [r.left, r.top, r.width, r.height].map((v) => v.toFixed(2)).join(","),
          opacity: style.opacity,
          visibility: style.visibility,
          dockH: getComputedStyle(document.querySelector(".chat-view")!).getPropertyValue("--dock-h"),
          chips: composer.parentElement!.querySelectorAll('button[aria-label^="Model: "], button[aria-label^="Mode: "]').length,
          loading: document.querySelector('.chat-loading, [aria-busy="true"]') !== null,
          buttons: [...composer.querySelectorAll("button")].map((b) => b.getAttribute("aria-label")).join("|"),
          listEnd: (() => {
            const bottoms = [...document.querySelectorAll(".chat-row")].map((row) => row.getBoundingClientRect().bottom);
            return bottoms.length === 0 ? "none" : (r.top - Math.max(...bottoms)).toFixed(2);
          })(),
        };
      };
      const before = read();
      const row = [...document.querySelectorAll<HTMLElement>(".sidebar-row")].find((r) =>
        r.querySelector(".sidebar-row-title")?.textContent?.includes(title),
      )!;
      row.click();
      const frames: Frame[] = [before];
      return new Promise<Frame[]>((resolve) => {
        const step = () => {
          frames.push(read());
          if (frames.length > count) resolve(frames);
          else requestAnimationFrame(step);
        };
        requestAnimationFrame(step);
      });
    },
    [title, FRAMES] as const,
  );
}

describe.each(SCALES)("switching sessions at display scale %s", (scale) => {
  it("keeps the message box in place, the same size and with its chips on every frame", async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    try {
      const page = await context.newPage();
      await page.goto(url);
      await page.locator(".composer-input").waitFor();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await page.waitForTimeout(300);
      // The core answers over a socket, a frame or more later; the fake answers at once otherwise.
      await page.evaluate(() => {
        const fake = (window as unknown as { feresaFake: { request(m: string, p: unknown): Promise<unknown> } }).feresaFake;
        const answer = fake.request.bind(fake);
        fake.request = (m, p) => new Promise((done) => setTimeout(done, 40)).then(() => answer(m, p));
      });
      const runs = {
        firstVisit: await switchTo(page, "Typing lag under load"),
        back: await switchTo(page, "Issue view for GitHub"),
        again: await switchTo(page, "Typing lag under load"),
      };
      writeFileSync(join(shots, `switch@${scale}x.json`), JSON.stringify(runs, null, 1));
      for (const [name, frames] of Object.entries(runs)) {
        const first = frames[0]!;
        for (const [i, frame] of frames.entries()) {
          const at = `${name}, frame ${i}`;
          expect(frame.present, at).toBe(true);
          expect(frame.rect, at).toBe(first.rect);
          expect([frame.opacity, frame.visibility], at).toEqual(["1", "visible"]);
          expect(frame.chips, at).toBe(2);
          expect(frame.dockH, `${at}: the list keeps its room under the composer`).toBe(first.dockH);
          // Send or Stop is the new chat's from its first frame, not the default until its snapshot arrives.
          if (i > 1) expect(frame.buttons, at).toBe(frames[1]!.buttons);
        }
      }
    } finally {
      await context.close();
    }
  });
});

/** The fixture thread of `count` items, its words marked `[tag]` so a frame tells which chat it shows. */
function marked(tag: string, count: number): Item[] {
  return longThread(count).map((item) =>
    item.body.type === "user_message" || item.body.type === "assistant_text"
      ? { ...item, body: { ...item.body, text: `[${tag}] ${item.body.text}` } }
      : item,
  );
}

const CHATS: Record<string, Item[]> = {
  "issue-view-claude": marked("ISSUE", 2000),
  "issue-view-codex": marked("CODEX", 6),
  "typing-lag-claude": marked("TYPING", 1500),
  "worktree-cleanup-claude": marked("SHORT", 6),
};
// What a chat's open takes over the socket: a frame or more, so a switch has frames to get wrong.
const OPEN_MS = 40;
// The 2,000-item thread's limit from its snapshot to its last item painted.
const PAINT_MS = 60;

type Painted = { at: number; afterSnapshot: boolean; tag: string; loading: boolean; rows: number; fromBottom: number };
type Switch = { frames: Painted[]; opened: number | undefined };

/**
 * Clicks `target`, then reads the chat on screen after each frame is painted (the task after the frame's
 * callbacks runs once style, layout and paint are done): which chat's words its last row shows, whether
 * it is loading, and how far it is from its end. Stops 10 frames after `tag` first shows. `opened` is
 * when the next chat's snapshot came.
 */
function switchChat(page: Page, target: string, tag: string): Promise<Switch> {
  return page.evaluate(
    ([target, tag]) => {
      const probe = window as unknown as { opened?: { thread: string; at: number }[] };
      const before = probe.opened!.length;
      const read = () => {
        // The chat on screen: a chat still opening lies over it unseen, but for its message box.
        const view = document.querySelector(".chat-view:not(.chat-coming)");
        const scroller = view?.querySelector<HTMLElement>(".chat-scroll");
        const box = scroller?.getBoundingClientRect();
        const rows = [...(view?.querySelectorAll<HTMLElement>(".chat-row") ?? [])].filter((row) => {
          const r = row.getBoundingClientRect();
          return box !== undefined && r.height > 0 && r.bottom > box.top && r.top < box.bottom;
        });
        return {
          at: performance.now(),
          afterSnapshot: probe.opened!.length > before,
          tag: /\[([A-Z]+)\]/.exec(rows.at(-1)?.textContent ?? "")?.[1] ?? "",
          loading: view?.querySelector(".chat-loading") != null,
          rows: rows.length,
          fromBottom: scroller === undefined || scroller === null ? -1 : scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight,
        };
      };
      const button = [...document.querySelectorAll<HTMLElement>(".sidebar-row, .tab-label")].find(
        (el) => (el.querySelector(".sidebar-row-title")?.textContent ?? el.textContent)?.trim() === target,
      )!;
      const frames: Painted[] = [read()];
      button.click();
      return new Promise<Switch>((resolve) => {
        const tick = () => {
          const channel = new MessageChannel();
          channel.port1.onmessage = () => {
            frames.push(read());
            const shown = frames.findIndex((f) => f.tag === tag);
            if ((shown !== -1 && frames.length - shown > 10) || frames.length > 120)
              resolve({ frames, opened: probe.opened![before]?.at });
            else requestAnimationFrame(tick);
          };
          channel.port2.postMessage(0);
        };
        requestAnimationFrame(tick);
      });
    },
    [target, tag] as const,
  );
}

/** From the chat of the first name, by a click on the row or tab of the second, to the chat of the third. */
const RUNS: [string, string, string][] = [
  ["ISSUE", "Typing lag under load", "TYPING"],
  ["TYPING", "Worktree cleanup on delete", "SHORT"],
  ["SHORT", "Issue view for GitHub", "ISSUE"],
  ["ISSUE", "Codex", "CODEX"],
  ["CODEX", "Claude Code", "ISSUE"],
];

describe.each(SCALES)("switching between long and short chats at display scale %s", (scale) => {
  async function openChats(context: BrowserContext): Promise<Page> {
    const page = await context.newPage();
    // Each chat opens its own thread a socket's wait later, and notes when its snapshot came.
    await page.addInitScript(
      ([chats, wait]) => {
        type Fake = { request(method: string, params: Record<string, unknown>): Promise<Record<string, unknown>> };
        const probe = window as unknown as { opened: { thread: string; at: number }[] };
        probe.opened = [];
        let fake: Fake | undefined;
        Object.defineProperty(window, "feresaFake", {
          configurable: true,
          get: () => fake,
          set(value: Fake) {
            fake = value;
            const answer = value.request.bind(value);
            value.request = async (method, params) => {
              const answered = await answer(method, params);
              const items = chats[params.thread_id as string];
              if (items === undefined || (method !== "thread.open" && method !== "thread.items")) return answered;
              await new Promise((done) => setTimeout(done, wait));
              if (method === "thread.items") {
                const start = Math.max(0, params.start as number);
                return items.slice(start, start + (params.limit as number)) as never;
              }
              const first = Math.max(0, items.length - (params.tail as number));
              probe.opened.push({ thread: params.thread_id as string, at: performance.now() });
              return { ...answered, total_items: items.length, first_index: first, items: items.slice(first) };
            };
          },
        });
      },
      [CHATS as Record<string, unknown[]>, OPEN_MS] as const,
    );
    await page.goto(url);
    await page.locator(".chat-row").first().waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await page.waitForTimeout(300);
    return page;
  }

  // Not judged: Chromium compiles the graphics program of each new kind of drawing as it first meets it,
  // which holds up a frame for 50 to 110 ms. It keeps them in its profile, which is empty here at every
  // start; the window's own is not.
  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    try {
      const page = await openChats(context);
      for (const [, target, to] of RUNS) await switchChat(page, target, to);
    } finally {
      await context.close();
    }
  });

  it("shows the chat it leaves, then the next one whole at its end, with nothing between", async (test) => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    try {
      const page = await openChats(context);
      const recorded: Record<string, Switch> = {};
      const painted: Timed[] = [];
      const fixedWork = [await reference(browser, scale)];
      for (const [from, target, to] of RUNS) {
        const run = await switchChat(page, target, to);
        fixedWork.push(await reference(browser, scale));
        recorded[`${from} to ${to}`] = run;
        writeFileSync(join(shots, `switch-chats@${scale}x.json`), JSON.stringify(recorded, null, 1));
        const { frames, opened } = run;
        const shown = frames.findIndex((f) => f.tag === to);
        expect(shown, `${from} to ${to}: the next chat shows`).toBeGreaterThan(0);
        expect(opened, `${from} to ${to}: the snapshot came`).toBeDefined();
        for (const f of frames) {
          const at = `${from} to ${to}, ${(f.at - opened!).toFixed(1)} ms after the snapshot`;
          expect(f.loading, `${at}: no loading state`).toBe(false);
          expect(f.rows, `${at}: rows on screen`).toBeGreaterThan(0);
          // A read after the snapshot sees what the next frame paints at the latest: by then, the next chat.
          expect(f.tag, `${at}: the chat it left until the snapshot, then the next one`).toBe(f.afterSnapshot ? to : from);
          expect(f.fromBottom, `${at}: at its end`).toBeLessThanOrEqual(1);
        }
        painted.push({ what: `${from} to ${to}, snapshot to painted,`, ms: Math.round((frames[shown]!.at - opened!) * 10) / 10, limit: PAINT_MS });
      }
      writeFileSync(join(shots, `switch-times@${scale}x.json`), JSON.stringify({ painted, references: fixedWork }, null, 1));
      expectWithin(test, painted, fixedWork);
    } finally {
      await context.close();
    }
  });
});

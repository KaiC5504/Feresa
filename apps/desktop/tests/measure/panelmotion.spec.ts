import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { type PreviewServer, preview } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { longThread } from "../../src/dev/chatFixtures";

const SCALES = [1, 1.5];
const WIDTH = 1440;
const HEIGHT = 900;
// The close's fade and width (580 ms), and a little after.
const WATCH_MS = 700;
const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");

/** The button with this name that is live now: on its panel, or in the tab row while the panel is hidden. */
const live = (label: string) => `button[aria-label="${label}"]:not([inert] *)`;

let server: PreviewServer;
let browser: Browser;
let url: string;

beforeAll(async () => {
  // The whole app as built by `npm run build`, on its fake core.
  server = await preview({ root, logLevel: "silent", preview: { host: "127.0.0.1", port: 0 } });
  url = server.resolvedUrls?.local[0] ?? "";
  // Headless: no window is shown; the toggles are pressed inside the page.
  browser = await chromium.launch({ channel: "chrome", headless: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  mkdirSync(shots, { recursive: true });
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
});

type Sample = { t: number; work: number; edge: number; slot: number; offCentre: number };

/**
 * Presses `toggle`, then on every frame for WATCH_MS reads the panel's edge width, the width of
 * its button's place in the tab row, how far the composer is off the chat's centre, and the
 * frame's main-thread work: from the frame's first callback to the task after it, which runs once
 * style, layout and paint are done.
 */
function watch(page: Page, toggle: string, edge: string, slot: string): Promise<Sample[]> {
  return page.evaluate(
    ([toggle, edge, slot, ms]) =>
      new Promise<Sample[]>((resolve) => {
        const samples: Sample[] = [];
        const start = performance.now();
        const read = () => {
          const view = document.querySelector(".chat-view")!.getBoundingClientRect();
          const dock = document.querySelector(".composer-dock")!.getBoundingClientRect();
          return {
            edge: document.querySelector(edge)?.getBoundingClientRect().width ?? 0,
            slot: document.querySelector(slot)!.getBoundingClientRect().width,
            offCentre: Math.abs(dock.left + dock.width / 2 - (view.left + view.width / 2)),
          };
        };
        const tick = (t: number) => {
          const began = performance.now();
          const channel = new MessageChannel();
          channel.port1.onmessage = () => {
            samples.push({ t: t - start, work: performance.now() - began, ...read() });
            if (performance.now() - start < ms) requestAnimationFrame(tick);
            else resolve(samples);
          };
          channel.port2.postMessage(0);
        };
        document.querySelector<HTMLElement>(toggle)!.click();
        requestAnimationFrame(tick);
      }),
    [toggle, edge, slot, WATCH_MS] as const,
  );
}

function summary(samples: Sample[]) {
  const gaps = samples.slice(1).map((s, i) => s.t - samples[i]!.t);
  const sorted = (values: number[]) => [...values].sort((a, b) => a - b);
  const at = (values: number[], q: number) => sorted(values)[Math.min(values.length - 1, Math.floor(values.length * q))]!;
  const round = (n: number) => Math.round(n * 10) / 10;
  const works = samples.map((s) => s.work);
  return {
    frames: samples.length,
    medianGapMs: round(at(gaps, 0.5)),
    longestGapMs: round(Math.max(...gaps)),
    medianWorkMs: round(at(works, 0.5)),
    p95WorkMs: round(at(works, 0.95)),
    longestWorkMs: round(Math.max(...works)),
    mostOffCentrePx: round(Math.max(...samples.map((s) => s.offCentre))),
  };
}

it("snaps both panels shut and open at once under reduced motion", async () => {
  const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, reducedMotion: "reduce" });
  try {
    const page = await context.newPage();
    await page.goto(url);
    await page.locator(".right-panel").waitFor();
    const next = (toggle: string) =>
      page.evaluate(
        (toggle) =>
          new Promise<{ panel: number; sidebar: number; slots: number[] }>((resolve) => {
            document.querySelector<HTMLElement>(toggle)!.click();
            requestAnimationFrame(() =>
              resolve({
                panel: document.querySelector(".right-panel-edge")?.getBoundingClientRect().width ?? 0,
                sidebar: document.querySelector(".frame-sidebar")?.getBoundingClientRect().width ?? 0,
                slots: [".toggle-slot-start", ".toggle-slot-end"].map(
                  (slot) => document.querySelector(slot)!.getBoundingClientRect().width,
                ),
              }),
            );
          }),
        toggle,
      );
    expect(await next(live("Hide right panel"))).toEqual({ panel: 0, sidebar: 280, slots: [0, 83] });
    expect(await next(live("Show right panel"))).toEqual({ panel: 360, sidebar: 280, slots: [0, 0] });
    expect(await next(live("Sidebar"))).toEqual({ panel: 360, sidebar: 0, slots: [34, 0] });
    expect(await next(live("Sidebar"))).toEqual({ panel: 360, sidebar: 280, slots: [0, 0] });
  } finally {
    await context.close();
  }
});

describe.each(SCALES)("panel motion on a long chat at display scale %s", (scale) => {
  let page: Page;

  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    page = await context.newPage();
    // Every chat opens the 2,000-item fixture thread instead of the app fixture's empty one.
    await page.addInitScript((items: unknown[]) => {
      type Fake = { request(method: string, params: Record<string, number>): Promise<Record<string, unknown>> };
      let fake: Fake | undefined;
      Object.defineProperty(window, "feresaFake", {
        configurable: true,
        get: () => fake,
        set(value: Fake) {
          fake = value;
          const answer = value.request.bind(value);
          value.request = async (method, params) => {
            const answered = await answer(method, params);
            if (method === "thread.open") {
              const first = params.tail === undefined ? 0 : Math.max(0, items.length - params.tail);
              return { ...answered, total_items: items.length, first_index: first, items: items.slice(first) };
            }
            if (method === "thread.items")
              return items.slice(Math.max(0, params.start!), Math.max(0, params.start! + params.limit!)) as never;
            return answered;
          };
        },
      });
    }, longThread(2000) as unknown[]);
    await page.goto(url);
    await page.locator(".chat-row").first().waitFor();
    await page.locator(".right-panel").waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await page.waitForTimeout(500);
    // The first fade of each kind after Chrome starts builds its GPU pipeline, a one-off task of 35 to
    // 170 ms in Chrome's GPU process; one close and open of both sides first keeps it out of the numbers.
    await watch(page, live("Hide right panel"), ".right-panel-edge", ".toggle-slot-end");
    await watch(page, live("Show right panel"), ".right-panel-edge", ".toggle-slot-end");
    await watch(page, live("Sidebar"), ".frame-sidebar", ".toggle-slot-start");
    await watch(page, live("Sidebar"), ".frame-sidebar", ".toggle-slot-start");
  });

  afterAll(async () => {
    await page.context().close();
  });

  it("closes and opens both panels at 60 fps, keeping the chat centred, with no overshoot", async () => {
    const runs = {
      panelClose: await watch(page, live("Hide right panel"), ".right-panel-edge", ".toggle-slot-end"),
      panelOpen: await watch(page, live("Show right panel"), ".right-panel-edge", ".toggle-slot-end"),
      sidebarClose: await watch(page, live("Sidebar"), ".frame-sidebar", ".toggle-slot-start"),
      sidebarOpen: await watch(page, live("Sidebar"), ".frame-sidebar", ".toggle-slot-start"),
    };
    await page.screenshot({ path: join(shots, `panelmotion@${scale}x.png`) });
    const numbers = Object.fromEntries(Object.entries(runs).map(([name, samples]) => [name, summary(samples)]));
    writeFileSync(join(shots, `panelmotion@${scale}x.json`), JSON.stringify({ numbers, runs }, null, 1));
    console.log(`panel motion at ${scale}x`, numbers);

    for (const [name, samples] of Object.entries(runs)) {
      const n = numbers[name]!;
      // About 42 frames in 700 ms at 60 Hz; a dropped frame or two on a busy PC is allowed, no stall.
      expect(n.frames, name).toBeGreaterThanOrEqual(36);
      expect(n.medianGapMs, name).toBeLessThanOrEqual(17.5);
      expect(n.longestGapMs, name).toBeLessThanOrEqual(50);
      expect(n.medianWorkMs, `${name}: a frame's work fits in a 60 Hz frame`).toBeLessThanOrEqual(8);
      expect(n.mostOffCentrePx, `${name}: the composer stays centred in the chat`).toBeLessThanOrEqual(1);

      const widths = samples.map((s) => s.edge);
      const opening = name.endsWith("Open");
      const final = opening ? widths.at(-1)! : widths[0]!;
      for (const [i, w] of widths.entries()) {
        expect(w, `${name}: no overshoot at frame ${i}`).toBeLessThanOrEqual(final + 0.5);
        if (i > 0) {
          const step = w - widths[i - 1]!;
          expect(opening ? step : -step, `${name}: one way only at frame ${i}`).toBeGreaterThanOrEqual(-0.5);
        }
      }
    }
    // Closing holds the width while the cards fade, then moves; both reach where they rest.
    const panelClose = runs.panelClose.map((s) => s.edge);
    expect(panelClose.filter((w, i) => runs.panelClose[i]!.t < 120).every((w) => w === panelClose[0])).toBe(true);
    expect(panelClose.at(-1)).toBe(0);
    expect(runs.sidebarClose.at(-1)!.edge).toBe(0);
    expect(runs.panelOpen.at(-1)!.edge).toBeCloseTo(360, 0);
    expect(runs.sidebarOpen.at(-1)!.edge).toBeCloseTo(280, 0);

    // The button's place in the tab row opens with the closing edge, after the fade, and is shut
    // again by the time the panel is open; it moves one way, with no overshoot.
    const slotWidth = { panel: 83, sidebar: 34 };
    for (const [name, samples] of Object.entries(runs)) {
      const full = slotWidth[name.startsWith("panel") ? "panel" : "sidebar"];
      const slots = samples.map((s) => s.slot);
      const opening = name.endsWith("Close");
      expect(slots.at(-1), `${name}: the slot comes to rest`).toBeCloseTo(opening ? full : 0, 0);
      for (const [i, w] of slots.entries()) {
        expect(w, `${name}: the slot within its width at frame ${i}`).toBeLessThanOrEqual(full + 0.5);
        if (i > 0) {
          const step = w - slots[i - 1]!;
          expect(opening ? step : -step, `${name}: the slot moves one way at frame ${i}`).toBeGreaterThanOrEqual(-0.5);
        }
      }
      if (opening)
        expect(
          samples.filter((s) => s.t < 120).every((s) => s.slot === 0),
          `${name}: the slot waits out the fade`,
        ).toBe(true);
    }
  });

  it("turns the right panel round mid-close from the width it has reached", async () => {
    const widths = await page.evaluate(
      ([hide, show]) =>
        new Promise<number[]>((resolve) => {
          const edge = () => document.querySelector(".right-panel-edge")?.getBoundingClientRect().width ?? 0;
          document.querySelector<HTMLElement>(hide)!.click();
          // The fade's 160 ms and some of the width's way.
          setTimeout(() => {
            const seen = [edge()];
            document.querySelector<HTMLElement>(show)!.click();
            const start = performance.now();
            const tick = () => {
              seen.push(edge());
              if (performance.now() - start < 700) requestAnimationFrame(tick);
              else resolve(seen);
            };
            requestAnimationFrame(tick);
          }, 330);
        }),
      [live("Hide right panel"), live("Show right panel")] as const,
    );
    const [turn, ...after] = widths as [number, ...number[]];
    expect(turn, "part way shut when turned").toBeGreaterThan(10);
    expect(turn).toBeLessThan(340);
    expect(Math.abs(after[0]! - turn), "no jump at the turn").toBeLessThan(30);
    for (const [i, w] of after.entries()) {
      expect(w, `no overshoot at frame ${i}`).toBeLessThanOrEqual(360.5);
      if (i > 0) expect(w - after[i - 1]!, `opens one way only at frame ${i}`).toBeGreaterThanOrEqual(-0.5);
    }
    expect(after.at(-1)).toBeCloseTo(360, 0);
  });
});

type Box = { left: number; top: number; width: number } | null;

/** Clicks `press`, then reads where `parts` are on the first frame after it and again 600 ms later, once a close would be over. */
function pressAndRead(page: Page, press: string, parts: string[]) {
  return page.evaluate(
    ([press, parts]) =>
      new Promise<{ first: Box[]; later: Box[] }>((resolve) => {
        const read = () =>
          parts.map((part) => {
            const box = document.querySelector(part)?.getBoundingClientRect();
            return box === undefined ? null : { left: Math.round(box.left), top: Math.round(box.top), width: Math.round(box.width) };
          });
        document.querySelector<HTMLElement>(press)!.click();
        requestAnimationFrame(() => {
          const first = read();
          setTimeout(() => resolve({ first, later: read() }), 600);
        });
      }),
    [press, parts] as const,
  );
}

describe.each(SCALES)("pages without the right panel at display scale %s", (scale) => {
  let page: Page;

  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    page = await context.newPage();
    await page.goto(url);
    await page.locator(".right-panel").waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await page.waitForTimeout(300);
  });

  afterAll(async () => {
    await page.context().close();
  });

  // The first session row is the one in front, so coming back shows the same chat.
  const backToChat = async () => {
    const back = await pressAndRead(page, ".sidebar-row", [".right-panel-edge", ".chat-view .composer-dock"]);
    expect(back.first[0]?.width, "the panel is open on the first frame back").toBe(360);
    expect(back.later, "nothing moves on the way back").toEqual(back.first);
  };

  it("shows the start page at its own width from the first frame after +, and the chat with its panel open after", async () => {
    const start = await pressAndRead(page, 'button[aria-label^="New session in "]', [
      ".start-title",
      ".start-page .composer-dock",
      ".right-panel-edge",
    ]);
    expect(start.first[2], "no panel on the first frame").toBeNull();
    expect(start.later, "the title and the message box stay where they are").toEqual(start.first);
    await backToChat();
  });

  it("shows the GitHub page at its own width from the first frame, and the chat with its panel open after", async () => {
    const github = await pressAndRead(page, 'button[aria-label="GitHub"]', [".gh-page", ".gh-head", ".right-panel-edge"]);
    expect(github.first[2], "no panel on the first frame").toBeNull();
    expect(github.later, "the page keeps its width").toEqual(github.first);
    await backToChat();
  });
});

import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { type Browser, chromium, type Page } from "playwright-core";
import { preview, type PreviewServer } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { FakeConnection } from "../../src/client/fake";
import type { SkillProposal } from "../../src/protocol/SkillProposal";

const SCALES = [1, 1.25, 1.5, 1.75];
const WIDTH = 1440;
const HEIGHT = 900;
const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");

let server: PreviewServer;
let browser: Browser;
let url: string;

interface Clip {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** A screenshot as the brightest channel of each device pixel; the Island colours are all grey. */
interface Pixels {
  width: number;
  height: number;
  scale: number;
  values: number[];
}

function brightness(pixels: Pixels, x: number, y: number): number {
  return pixels.values[y * pixels.width + x] ?? 0;
}

/** The device pixels on row `y` between two CSS x positions measured from the clip's left edge. */
function across(pixels: Pixels, y: number, from: number, to: number): number[] {
  const values: number[] = [];
  const last = Math.min(pixels.width, Math.ceil(to * pixels.scale));
  for (let x = Math.max(0, Math.floor(from * pixels.scale)); x < last; x++) values.push(brightness(pixels, x, y));
  return values;
}

function luminance(css: string): number {
  const [r, g, b] = css
    .match(/[\d.]+/g)!
    .slice(0, 3)
    .map((v) => {
      const c = Number(v) / 255;
      return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
    });
  return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
}

function contrast(a: string, b: string): number {
  const [light, dark] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (light! + 0.05) / (dark! + 0.05);
}

beforeAll(async () => {
  server = await preview({ root, logLevel: "silent", preview: { host: "127.0.0.1", port: 0 } });
  url = server.resolvedUrls?.local[0] ?? "";
  // Headless, so no window is ever shown or brought to the front. Playwright hides scrollbars in
  // headless runs by default; they are kept so the layout and screenshots match the app.
  browser = await chromium.launch({ channel: "chrome", headless: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  mkdirSync(shots, { recursive: true });
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
});

describe.each(SCALES)("at display scale %s", (scale) => {
  let page: Page;
  let decoder: Page;

  // Decoded in a blank page of its own so the page under test is not touched. The image is rounded
  // to whole device pixels (a 10 px clip at 1.25 is 13 wide), so its size does not give the scale.
  async function capture(clip: Clip): Promise<Pixels> {
    const png = await page.screenshot({ clip });
    const decoded = await decoder.evaluate(async (base64) => {
      const image = new Image();
      image.src = `data:image/png;base64,${base64}`;
      await image.decode();
      const canvas = document.createElement("canvas");
      canvas.width = image.width;
      canvas.height = image.height;
      const context = canvas.getContext("2d")!;
      context.drawImage(image, 0, 0);
      const rgba = context.getImageData(0, 0, image.width, image.height).data;
      const values: number[] = [];
      for (let i = 0; i < rgba.length; i += 4) values.push(Math.max(rgba[i]!, rgba[i + 1]!, rgba[i + 2]!));
      return { width: image.width, height: image.height, values };
    }, png.toString("base64"));
    return { ...decoded, scale };
  }

  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    decoder = await context.newPage();
    page = await context.newPage();
    await page.goto(url);
    await page.locator(".sidebar-row").first().waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await page.screenshot({ path: join(shots, `layout@${scale}x.png`) });
  });

  afterAll(async () => {
    await page.context().close();
  });

  it("saves the sidebar and tab strip beside the same regions of the Island sample", async () => {
    const sample = await page.context().newPage();
    try {
      await sample.goto(`${pathToFileURL(join(root, "tests/measure/island-sample.html")).href}#island`);
      await sample.evaluate(() => document.fonts.ready.then(() => undefined));
      const regions = async (target: Page, side: string, tabs: string) =>
        target.evaluate(
          ([side, tabs]) =>
            [side, tabs].map((selector) => {
              const r = document.querySelector(selector!)!.getBoundingClientRect();
              return { x: r.left, y: r.top, width: r.width, height: Math.min(r.height, 520) };
            }),
          [side, tabs],
        );
      const [appSide, appTabs] = await regions(page, ".frame-sidebar", ".app-top");
      const [sampleSide, sampleTabs] = await regions(sample, ".island .side", ".island .tabs");
      await page.screenshot({ path: join(shots, `region-sidebar-app@${scale}x.png`), clip: appSide! });
      await page.screenshot({ path: join(shots, `region-tabs-app@${scale}x.png`), clip: appTabs! });
      await sample.screenshot({ path: join(shots, `region-sidebar-sample@${scale}x.png`), clip: sampleSide! });
      await sample.screenshot({ path: join(shots, `region-tabs-sample@${scale}x.png`), clip: sampleTabs! });
      expect(appSide!.width).toBeGreaterThan(0);
      expect(sampleSide!.width).toBeGreaterThan(0);
    } finally {
      await sample.close();
    }
  });

  it("hides the right panel in a window narrower than 1,180 px", async () => {
    const narrow = await browser.newContext({ viewport: { width: 960, height: HEIGHT }, deviceScaleFactor: scale });
    try {
      const small = await narrow.newPage();
      await small.goto(url);
      await small.locator(".composer-input").waitFor();
      expect(await small.locator(".right-panel").count()).toBe(0);
    } finally {
      await narrow.close();
    }
  });

  it("does not scroll the document", async () => {
    const size = await page.evaluate(() => ({
      width: document.documentElement.scrollWidth,
      height: document.documentElement.scrollHeight,
      bodyWidth: document.body.scrollWidth,
      bodyHeight: document.body.scrollHeight,
    }));
    expect(size).toEqual({ width: WIDTH, height: HEIGHT, bodyWidth: WIDTH, bodyHeight: HEIGHT });
  });

  it("draws the frame, island, tabs and rows at their sizes", async () => {
    const box = await page.evaluate(() => {
      const rect = (el: Element) => el.getBoundingClientRect();
      const island = document.querySelector(".island")!;
      const style = getComputedStyle(island);
      return {
        sidebar: rect(document.querySelector('nav[aria-label="Sessions"]')!).width,
        islandTop: rect(island).top,
        islandRight: innerWidth - rect(island).right,
        islandBottom: innerHeight - rect(island).bottom,
        radii: [
          style.borderTopLeftRadius,
          style.borderTopRightRadius,
          style.borderBottomRightRadius,
          style.borderBottomLeftRadius,
        ],
        tabs: [...document.querySelectorAll(".tab")].map((el) => rect(el).height),
        rows: [...document.querySelectorAll(".sidebar-row")].map((el) => rect(el).height),
        sidePanels: document.querySelectorAll(".right-panel").length,
        panelWidth: rect(document.querySelector(".right-panel")!).width,
        chatWidth: rect(document.querySelector(".app-chat")!).width,
        bodyWidth: rect(document.querySelector(".app-body")!).width,
        column: (() => {
          const chat = rect(document.querySelector(".app-chat")!);
          const box = rect(document.querySelector(".composer-dock")!);
          return { width: box.width, offCentre: Math.abs(box.left + box.width / 2 - (chat.left + chat.width / 2)) };
        })(),
        headers: document.querySelectorAll("h1, header").length,
        chatBelowTop: rect(document.querySelector(".chat-view")!).top - rect(document.querySelector(".app-top")!).bottom,
      };
    });
    expect(box.sidebar).toBeCloseTo(280, 2);
    expect(box.headers, "no title header over the chat").toBe(0);
    expect(box.chatBelowTop, "the chat starts right under the tabs").toBeCloseTo(0, 2);
    expect(box.islandTop).toBeCloseTo(8, 2);
    expect(box.islandRight).toBeCloseTo(8, 2);
    expect(box.islandBottom).toBeCloseTo(8, 2);
    expect(box.radii).toEqual(["14px", "14px", "14px", "14px"]);
    expect(box.tabs.length).toBeGreaterThan(0);
    for (const height of box.tabs) expect(height).toBeCloseTo(34, 2);
    expect(box.rows.length).toBe(8);
    for (const height of box.rows) expect(height).toBeGreaterThanOrEqual(38);
    expect(box.sidePanels, "the right panel shows for a chat").toBe(1);
    expect(box.panelWidth).toBeCloseTo(360, 2);
    expect(box.chatWidth, "the chat takes the rest of the island").toBeCloseTo(box.bodyWidth - 360, 1);
    expect(box.column.offCentre, "the chat column is centred in what is left").toBeLessThanOrEqual(0.5);
    writeFileSync(join(shots, `panel-column@${scale}x.json`), JSON.stringify({ scale, columnWidth: box.column.width }));
  });

  it("sets text in the bundled Geist, Geist Mono and Fraunces", async () => {
    // An open, empty chat has no Fraunces or code text; an empty state's title and a code span are shown for the check.
    const fonts = await page.evaluate(async () => {
      const title = Object.assign(document.createElement("h2"), { className: "empty-title", textContent: "No chat open" });
      title.style.position = "fixed";
      const code = Object.assign(document.createElement("code"), { textContent: "main" });
      code.style.position = "fixed";
      document.body.append(title, code);
      // Laying it out starts the load of its font, which ready then waits for.
      void title.offsetWidth;
      void code.offsetWidth;
      await document.fonts.ready;
      const result = {
        checks: [
          document.fonts.check('14px "Geist"'),
          document.fonts.check('12.5px "Geist Mono"'),
          document.fonts.check('600 29px "Fraunces Variable"'),
        ],
        // check() is also true for a family with no faces at all, so the loaded faces are listed too.
        loaded: [...new Set([...document.fonts].filter((f) => f.status === "loaded").map((f) => f.family))].sort(),
        body: getComputedStyle(document.querySelector(".sidebar-row-title")!).fontFamily,
        title: getComputedStyle(title).fontFamily,
      };
      title.remove();
      code.remove();
      return result;
    });
    expect(fonts.checks).toEqual([true, true, true]);
    expect(fonts.loaded).toEqual(["Fraunces Variable", "Geist", "Geist Mono"]);
    expect(fonts.body.replaceAll('"', "")).toMatch(/^Geist,/);
    expect(fonts.title.replaceAll('"', "")).toMatch(/^Fraunces Variable,/);
  });

  it("clips no text except where it is marked to truncate", async () => {
    const clipped = await page.evaluate(() =>
      [...document.querySelectorAll("body *")]
        .filter((el) => [...el.childNodes].some((n) => n.nodeType === Node.TEXT_NODE && n.textContent?.trim()))
        .filter((el) => el.scrollWidth > el.clientWidth + 1 && !el.hasAttribute("data-truncate"))
        .map((el) => `${el.tagName.toLowerCase()}.${el.className}: ${el.textContent}`),
    );
    expect(clipped).toEqual([]);
  });

  it("centres each tab label and button label in its box", async () => {
    const offsets = await page.evaluate(() =>
      [...document.querySelectorAll('[role="tab"], button.btn, button.pill')].map((el) => {
        const box = el.getBoundingClientRect();
        const range = document.createRange();
        range.selectNodeContents(el);
        const label = range.getBoundingClientRect();
        return {
          label: el.textContent,
          dx: Math.abs(label.left + label.width / 2 - (box.left + box.width / 2)),
          dy: Math.abs(label.top + label.height / 2 - (box.top + box.height / 2)),
        };
      }),
    );
    expect(offsets.length).toBeGreaterThan(0);
    for (const offset of offsets) {
      expect(offset.dx, `${offset.label} across`).toBeLessThanOrEqual(0.5);
      expect(offset.dy, `${offset.label} down`).toBeLessThanOrEqual(0.5);
    }
  });

  it("keeps every text colour at 4.5:1 or more on every background", async () => {
    const pairs = await page.evaluate(() => {
      const probe = document.createElement("div");
      document.body.append(probe);
      const rendered: Record<string, [string, string]> = {};
      for (const text of ["--text", "--text-2", "--text-3"]) {
        for (const background of ["--frame", "--page", "--surface"]) {
          probe.style.color = `var(${text})`;
          probe.style.backgroundColor = `var(${background})`;
          const style = getComputedStyle(probe);
          rendered[`${text} on ${background}`] = [style.color, style.backgroundColor];
        }
      }
      probe.remove();
      return rendered;
    });
    expect(Object.keys(pairs)).toHaveLength(9);
    for (const [pair, [color, background]] of Object.entries(pairs)) {
      expect(contrast(color, background), pair).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("scrolls nothing whose content fits", async () => {
    const scrolling = await page.evaluate(() =>
      [...document.querySelectorAll("body *")]
        .filter((el) => el.scrollHeight > el.clientHeight + 1 || el.scrollWidth > el.clientWidth + 1)
        .filter((el) => !el.hasAttribute("data-truncate"))
        // A shut place in the tab row keeps its button, clipped to nothing, to open with its panel.
        .filter((el) => !el.matches(".toggle-slot:not([data-open])"))
        .map((el) => el.className),
    );
    expect(scrolling).toEqual([]);
  });

  it("shows a 10 px scrollbar on overflow without moving any content", async () => {
    for (const [panel, item] of [
      [".sidebar-list", ".sidebar-row"],
      [".chat-scroll", ".chat-space"],
    ] as const) {
      const result = await page.evaluate(
        ([panel, item]) => {
          const area = document.querySelector<HTMLElement>(panel)!;
          const first = document.querySelector(item)!;
          const edge = () => {
            const rect = first.getBoundingClientRect();
            return { left: rect.left, width: rect.width };
          };
          const before = edge();
          const filler = document.createElement("div");
          filler.style.height = "3000px";
          filler.style.flex = "none";
          area.append(filler);
          const during = edge();
          const overflowing = area.scrollHeight > area.clientHeight;
          const strip = area.offsetWidth - area.clientWidth;
          const pseudo = getComputedStyle(area, "::-webkit-scrollbar").width;
          filler.remove();
          return { before, during, after: edge(), overflowing, strip, pseudo };
        },
        [panel, item] as const,
      );
      expect(result.overflowing, panel).toBe(true);
      expect(result.strip, panel).toBe(10);
      expect(result.pseudo, panel).toBe("10px");
      expect(result.during, panel).toEqual(result.before);
      expect(result.after, panel).toEqual(result.before);
    }
  });

  it("shows the scrollbar thumb only for hover or focus, 4 px thick, 6 px under the pointer, 36 px long", async () => {
    const strip = await page.evaluate(() => {
      const list = document.querySelector<HTMLElement>(".sidebar-list")!;
      // Long enough that the thumb's natural length is far under its 36 px minimum.
      const filler = document.createElement("div");
      filler.id = "measure-filler";
      filler.style.height = "40000px";
      filler.style.flex = "none";
      list.append(filler);
      (document.activeElement as HTMLElement | null)?.blur();
      const rect = list.getBoundingClientRect();
      return { x: rect.right - 10, y: rect.top, width: 10, height: 80 };
    });
    const thumb = async () => {
      const pixels = await capture(strip);
      // Only the strip's inner 1 to 9 px: at fractional scales the outer device columns are shared
      // with the row beside it and the island's edge.
      const first = Math.ceil(pixels.scale);
      const end = Math.floor(9 * pixels.scale);
      const background = brightness(pixels, first, pixels.height - 1);
      const lit = (x: number, y: number) => brightness(pixels, x, y) > background + 4;
      const middle = Math.round(20 * pixels.scale);
      let centre = first;
      for (let x = first; x < end; x++) {
        if (brightness(pixels, x, middle) > brightness(pixels, centre, middle)) centre = x;
      }
      let any = false;
      let across = 0;
      let down = 0;
      for (let y = 0; y < pixels.height; y++) for (let x = first; x < end; x++) any ||= lit(x, y);
      for (let x = first; x < end; x++) if (lit(x, middle)) across++;
      for (let y = 0; y < pixels.height; y++) if (lit(centre, y)) down++;
      return {
        any,
        width: across / pixels.scale,
        length: down / pixels.scale,
        brightness: brightness(pixels, centre, middle) - background,
      };
    };

    const hidden = await thumb();
    await page.evaluate(() => document.querySelector<HTMLElement>(".sidebar-row")!.focus());
    const focused = await thumb();
    await page.screenshot({ path: join(shots, `sidebar-thumb@${scale}x.png`), clip: { x: 0, y: 0, width: 300, height: 300 } });
    await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
    // The headless page's own pointer; the system mouse is never involved.
    await page.mouse.move(strip.x - 100, strip.y + 40);
    const pointerOverList = await thumb();
    await page.mouse.move(strip.x + 5, strip.y + 20);
    const pointerOnThumb = await thumb();
    await page.mouse.move(WIDTH / 2, HEIGHT / 2);
    const away = await thumb();
    await page.evaluate(() => document.getElementById("measure-filler")!.remove());

    expect(hidden.any, "no thumb with nothing hovered or focused").toBe(false);
    expect(away.any, "no thumb once the pointer leaves").toBe(false);
    for (const [state, shown] of Object.entries({ focused, pointerOverList })) {
      expect(shown.width, `${state} thickness`).toBeGreaterThanOrEqual(3.5);
      expect(shown.width, `${state} thickness`).toBeLessThanOrEqual(5.5);
      expect(shown.length, `${state} length`).toBeGreaterThanOrEqual(36);
    }
    expect(pointerOnThumb.width, "thickness under the pointer").toBeGreaterThanOrEqual(5.5);
    expect(pointerOnThumb.width, "thickness under the pointer").toBeLessThanOrEqual(7.5);
    expect(pointerOnThumb.brightness).toBeGreaterThan(pointerOverList.brightness);
  });

  it("draws the selected row's hairline and shadow on both sides, unclipped by the list", async () => {
    const row = await page.evaluate(() => {
      const rect = document.querySelector(".sidebar-row-selected")!.getBoundingClientRect();
      return { left: rect.left, right: rect.right, top: rect.top, bottom: rect.bottom };
    });
    const clip = { x: row.left - 2, y: Math.round((row.top + row.bottom) / 2), width: row.right - row.left + 4, height: 2 };
    const pixels = await capture(clip);
    const edge = (x: number) => Math.max(...across(pixels, 0, x - 1 - clip.x, x + 1.5 - clip.x));
    const inside = (x: number) => brightness(pixels, Math.floor((x - clip.x) * pixels.scale), 0);
    const left = edge(row.left);
    const right = edge(row.right - 0.5);
    expect(left - inside(row.left + 4), "left hairline").toBeGreaterThanOrEqual(6);
    expect(right - inside(row.right - 4), "right hairline").toBeGreaterThanOrEqual(6);
    expect(Math.abs(left - right), "left and right hairlines match").toBeLessThanOrEqual(3);

    // Low on the row, where the shadow reaches out past its sides; the sidebar's own edge is bare frame.
    const line = await capture({ x: 0, y: Math.round(row.bottom - 6), width: row.right + 8, height: 1 });
    const frame = brightness(line, 0, 0);
    const leftShadow = Math.min(...across(line, 0, row.left - 6, row.left - 0.5));
    const rightShadow = Math.min(...across(line, 0, row.right + 0.5, row.right + 6));
    expect(rightShadow, "shadow right of the row").toBeLessThan(frame);
    expect(leftShadow, "shadow left of the row").toBeLessThan(frame);
    expect(Math.abs(leftShadow - rightShadow), "left and right shadows match").toBeLessThanOrEqual(1);
  });

  it("gives the tab focus rings 3:1 against what they are drawn on", async () => {
    const rings = await page.evaluate(() => {
      const tab = document.querySelector<HTMLElement>(".tab-selected")!;
      const close = tab.querySelector<HTMLElement>(".tab-close")!;
      const label = tab.querySelector<HTMLElement>(".tab-label")!;
      const ring = (el: HTMLElement, focused: HTMLElement) => {
        focused.focus();
        const style = getComputedStyle(el);
        return { shown: focused.matches(":focus-visible") && style.outlineStyle === "solid", color: style.outlineColor };
      };
      const result = {
        close: ring(close, close),
        label: ring(tab, label),
        tabOn: getComputedStyle(tab).backgroundColor,
        page: getComputedStyle(document.querySelector(".island")!).backgroundColor,
      };
      label.blur();
      return result;
    });
    expect(rings.close.shown).toBe(true);
    expect(contrast(rings.close.color, rings.tabOn), "close button ring on the selected tab").toBeGreaterThanOrEqual(3);
    expect(rings.label.shown).toBe(true);
    expect(contrast(rings.label.color, rings.page), "selected tab ring on the page").toBeGreaterThanOrEqual(3);
  });

  it("keeps every status mark 3:1 against the light selected tab", async () => {
    const marks = await page.evaluate(() => {
      const tab = document.querySelector<HTMLElement>(".tab-selected")!;
      const running = tab.querySelector(".status-mark-running");
      if (running === null) return undefined;
      const tabOn = getComputedStyle(tab).backgroundColor;
      return ["running", "needs_you", "finished", "failed"].map((state) => {
        const mark = running.cloneNode(true) as Element;
        mark.setAttribute("class", `status-mark status-mark-${state}`);
        running.after(mark);
        const color = getComputedStyle(mark).color;
        mark.remove();
        return { state, color, tabOn };
      });
    });
    expect(marks, "the fixture's selected tab is running").toBeDefined();
    for (const { state, color, tabOn } of marks!) {
      expect(contrast(color, tabOn), `${state} mark on the selected tab`).toBeGreaterThanOrEqual(3);
    }
  });

  it("centres each row's mark where the row's text leaves room for it", async () => {
    const rows = await page.evaluate(() =>
      [...document.querySelectorAll<HTMLElement>(".sidebar-row")].map((row) => {
        const mark = row.querySelector(".status-mark")!.getBoundingClientRect();
        const title = row.querySelector(".sidebar-row-title")!.getBoundingClientRect();
        return {
          size: mark.width,
          gap: title.left - mark.right,
          off: mark.top + mark.height / 2 - (title.top + title.height / 2),
        };
      }),
    );
    expect(rows.length).toBeGreaterThan(0);
    for (const row of rows) {
      expect(row.size).toBeCloseTo(16, 1);
      expect(row.gap).toBeCloseTo(6, 1);
      expect(Math.abs(row.off)).toBeLessThanOrEqual(0.5);
    }
  });

  it("marks the focused sidebar edge 3:1 against the frame and the island", async () => {
    const mark = await page.evaluate(() => {
      const edge = document.querySelector<HTMLElement>(".sidebar-resize")!;
      edge.focus();
      const line = getComputedStyle(edge, "::after");
      const result = {
        shown: edge.matches(":focus-visible"),
        width: line.width,
        color: line.backgroundColor,
        frame: getComputedStyle(document.body).backgroundColor,
        page: getComputedStyle(document.querySelector(".island")!).backgroundColor,
      };
      edge.blur();
      return result;
    });
    expect(mark.shown).toBe(true);
    expect(mark.width).toBe("2px");
    expect(contrast(mark.color, mark.frame), "edge mark on the frame").toBeGreaterThanOrEqual(3);
    expect(contrast(mark.color, mark.page), "edge mark on the island").toBeGreaterThanOrEqual(3);
  });

  it("resizes the sidebar from its edge between 200 and 480 px, and back to 280 on a double-click", async () => {
    const edge = () =>
      page.evaluate(() => {
        const handle = document.querySelector<HTMLElement>(".sidebar-resize")!;
        const rect = handle.getBoundingClientRect();
        const x = rect.left + rect.width / 2;
        const y = rect.top + rect.height / 2;
        return {
          x,
          y,
          width: rect.width,
          hit: handle.contains(document.elementFromPoint(x, y)),
          sidebar: document.querySelector('nav[aria-label="Sessions"]')!.getBoundingClientRect().width,
          islandLeft: document.querySelector(".island")!.getBoundingClientRect().left,
          now: handle.getAttribute("aria-valuenow"),
          stored: localStorage.getItem("feresa.sidebar.w"),
        };
      });
    // The headless page's own pointer; the system mouse is never involved.
    const drag = async (toX: number) => {
      const from = await edge();
      await page.mouse.move(from.x, from.y);
      await page.mouse.down();
      await page.mouse.move(toX, from.y, { steps: 4 });
      await page.mouse.up();
      return edge();
    };

    const start = await edge();
    expect(start.width).toBeCloseTo(6, 2);
    expect(start.x, "centred on the island's left edge").toBeCloseTo(start.islandLeft, 2);
    expect(start.hit, "nothing covers the edge").toBe(true);
    expect(start.sidebar).toBeCloseTo(280, 2);

    const wider = await drag(360);
    const widest = await drag(900);
    const narrowest = await drag(20);
    await page.mouse.dblclick(narrowest.x, narrowest.y);
    const reset = await edge();
    await page.mouse.move(WIDTH / 2, HEIGHT / 2);

    for (const [at, width] of [
      [wider, 360],
      [widest, 480],
      [narrowest, 200],
      [reset, 280],
    ] as const) {
      expect(at.sidebar, `${width}`).toBeCloseTo(width, 2);
      expect(at.islandLeft, `${width}`).toBeCloseTo(width, 2);
      expect([at.now, at.stored], `${width}`).toEqual([String(width), String(width)]);
    }
  });

  it("scrolls 20 tabs inside their strip, clear of the window buttons and the add button", async () => {
    await page.evaluate(() => {
      const list = document.querySelector('[role="tablist"]')!;
      const model = list.querySelector(".tab:not(.tab-selected)") ?? list.querySelector(".tab")!;
      while (list.querySelectorAll(".tab").length < 20) {
        const clone = model.cloneNode(true) as Element;
        clone.setAttribute("data-measure-clone", "");
        list.append(clone);
      }
    });
    await page.screenshot({ path: join(shots, `tabs-20@${scale}x.png`), clip: { x: 280, y: 0, width: WIDTH - 280, height: 80 } });
    const result = await page.evaluate(() => {
      const list = document.querySelector<HTMLElement>('[role="tablist"]')!;
      const add = document.querySelector<HTMLElement>('button[aria-label="New tab"]')!;
      const windowButtons = [...document.querySelectorAll<HTMLElement>(".titlebar-button")];
      const hit = (el: HTMLElement) => {
        const rect = el.getBoundingClientRect();
        return el.contains(document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2));
      };
      // A tab can only paint where every ancestor that clips its overflow lets it.
      const paintedRight = (tab: Element) => {
        let right = tab.getBoundingClientRect().right;
        for (let el = tab.parentElement; el; el = el.parentElement) {
          if (getComputedStyle(el).overflowX !== "visible") right = Math.min(right, el.getBoundingClientRect().right);
        }
        return right;
      };
      const measure = () => ({
        paintedRight: Math.max(...[...list.querySelectorAll(".tab")].map(paintedRight)),
        addRight: add.getBoundingClientRect().right,
        addHit: hit(add),
        togglesHit: ['button[aria-label="Sidebar"]', 'button[aria-label="Hide right panel"]'].map((label) =>
          hit(document.querySelector<HTMLElement>(`${label}:not([inert] *)`)!),
        ),
        windowButtonsHit: windowButtons.map(hit),
      });
      const atStart = measure();
      list.dispatchEvent(new WheelEvent("wheel", { deltaY: 120, bubbles: true }));
      const wheeled = list.scrollLeft > 0;
      list.scrollLeft = list.scrollWidth;
      const atEnd = { ...measure(), scrolled: list.scrollLeft > 0 };
      const result = {
        atStart,
        atEnd,
        wheeled,
        windowButtonsLeft: Math.min(...windowButtons.map((b) => b.getBoundingClientRect().left)),
        scrollbarStrip: list.offsetHeight - list.clientHeight,
        documentWidth: document.documentElement.scrollWidth,
      };
      list.scrollLeft = 0;
      for (const clone of document.querySelectorAll("[data-measure-clone]")) clone.remove();
      return result;
    });
    expect(result.atEnd.scrolled, "the strip scrolls sideways").toBe(true);
    expect(result.wheeled, "the mouse wheel scrolls the strip sideways").toBe(true);
    expect(result.scrollbarStrip, "no visible scrollbar on the strip").toBe(0);
    expect(result.documentWidth).toBe(WIDTH);
    for (const at of [result.atStart, result.atEnd]) {
      expect(at.paintedRight).toBeLessThanOrEqual(result.windowButtonsLeft);
      expect(at.addRight).toBeLessThanOrEqual(result.windowButtonsLeft);
      expect(at.addHit, "the add button is reachable").toBe(true);
      expect(at.togglesHit, "the panels' buttons are never covered").toEqual([true, true]);
      expect(at.windowButtonsHit, "the window buttons are never covered").toEqual([true, true, true]);
    }
  });

  /** Where the live button named `label` sits against the island, its top row and the tabs. */
  const placeOf = (label: string) =>
    page.evaluate((label) => {
      const rect = (el: Element) => el.getBoundingClientRect();
      const island = rect(document.querySelector(".island")!);
      const top = rect(document.querySelector(".app-top")!);
      const button = document.querySelector<HTMLElement>(`button[aria-label="${label}"]:not([inert] *)`)!;
      const box = rect(button);
      const tabs = [...document.querySelectorAll(".tab")].map((el) => rect(el).left);
      return {
        count: [...document.querySelectorAll(`button[aria-label="${label}"]`)].filter((b) => b.closest("[inert]") === null)
          .length,
        where: button.closest(".sidebar-top") ? "sidebar" : button.closest(".right-panel-head") ? "panel" : button.closest(".app-top") ? "row" : "?",
        box: { left: box.left, right: box.right, top: box.top, width: box.width, height: box.height },
        middleOffRow: Math.abs(box.top + box.height / 2 - (top.top + top.height / 2)),
        island: { left: island.left, rightInset: innerWidth - island.right },
        tabs,
        chatTop: rect(document.querySelector(".chat-view")!).top,
        hit: button.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)),
        focused: document.activeElement === button,
        shortcut: button.getAttribute("aria-keyshortcuts"),
      };
    }, label);

  /** Once the panel `edge` is all open or gone, its contents too: they slide in after its width has landed. */
  const rested = (edge: string, slot: string, shown: boolean) =>
    page.waitForFunction(
      ([edge, slot, shown]) => {
        const panel = document.querySelector(edge);
        if (shown ? panel?.getAttribute("data-motion") !== "open" : panel !== null) return false;
        // Only transitions: the stars of a working session never stop.
        return [panel, document.querySelector(slot)].every(
          (el) => el?.getAnimations({ subtree: true }).every((a) => !(a instanceof CSSTransition)) ?? true,
        );
      },
      [edge, slot, shown] as const,
    );

  /** Exact but for the rounding of a float: 34.000015 is no fault, 34.01 is. */
  const expectSize = (box: { width: number; height: number }, width: number, height: number, name?: string) => {
    expect(box.width, name).toBeCloseTo(width, 2);
    expect(box.height, name).toBeCloseTo(height, 2);
  };

  it("puts the sidebar's button in its brand row, level with the tabs, and in the tab row while it is hidden", async () => {
    const press = () =>
      page.evaluate(() => window.dispatchEvent(new KeyboardEvent("keydown", { key: "b", code: "KeyB", ctrlKey: true })));
    const sidebarRight = () =>
      page.evaluate(() => document.querySelector('nav[aria-label="Sessions"]')?.getBoundingClientRect().right ?? 0);
    const sidebarRested = (shown: boolean) => rested(".frame-sidebar", ".toggle-slot-start", shown);
    const shownAtStart = { ...(await placeOf("Sidebar")), sidebarRight: await sidebarRight() };
    await press();
    await sidebarRested(false);
    const hidden = await placeOf("Sidebar");
    await press();
    await sidebarRested(true);
    const shown = { ...(await placeOf("Sidebar")), sidebarRight: await sidebarRight() };
    // The headless page's own pointer; the system mouse is never involved.
    await page.click('button[aria-label="Sidebar"]:not([inert] *)');
    await sidebarRested(false);
    const clickedHidden = await placeOf("Sidebar");
    await page.click('button[aria-label="Sidebar"]:not([inert] *)');
    await sidebarRested(true);
    const clickedShown = { ...(await placeOf("Sidebar")), sidebarRight: await sidebarRight() };
    await page.mouse.move(WIDTH / 2, HEIGHT / 2);

    // Pressed, a button hands the keyboard to the one that takes its place.
    expect([clickedHidden.focused, clickedShown.focused]).toEqual([true, true]);
    for (const [name, at] of Object.entries({ hidden, clickedHidden })) {
      expect(at.island.left, name).toBeCloseTo(8, 2);
      expect(at.island.rightInset, name).toBeCloseTo(8, 2);
      expect([at.where, at.count, at.hit, at.shortcut], name).toEqual(["row", 1, true, "Control+B"]);
      expectSize(at.box, 34, 34, name);
      // First in the island's top row, the tabs after it at the row's gap.
      expect(at.box.left, name).toBeCloseTo(at.island.left + 1 + 8, 1);
      expect(at.tabs[0]! - at.box.right, name).toBeCloseTo(8, 1);
      expect(at.middleOffRow, name).toBeLessThanOrEqual(0.5);
    }
    for (const [name, at] of Object.entries({ shownAtStart, shown, clickedShown })) {
      expect(at.island.left, name).toBeCloseTo(280, 2);
      expect([at.where, at.count, at.hit, at.shortcut], name).toEqual(["sidebar", 1, true, "Control+B"]);
      expectSize(at.box, 34, 34, name);
      // At the brand row's right end, centred on the island's top row like the tabs.
      expect(at.sidebarRight - at.box.right, name).toBeCloseTo(10, 1);
      expect(at.middleOffRow, name).toBeLessThanOrEqual(0.5);
      // Nothing waits before the tabs.
      expect(at.tabs[0]!, name).toBeCloseTo(at.island.left + 1 + 8, 1);
    }
    for (const at of [hidden, clickedHidden, shown, clickedShown]) {
      expect(at.chatTop, "the chat's top never moves").toBeCloseTo(shownAtStart.chatTop, 2);
      // The tabs move only with the island's edge and the button that comes in before them.
      expect(at.tabs.map((left) => left - at.tabs[0]!)).toEqual(shownAtStart.tabs.map((left) => left - shownAtStart.tabs[0]!));
    }
  });

  it("puts the right panel's button over its cards, and by the window buttons while it is hidden, with the tabs held still", async () => {
    const panelRested = (shown: boolean) => rested(".right-panel-edge", ".toggle-slot-end", shown);
    // The sample chat has nothing to show in the panel, and forgets a card given to it as the panel closes.
    const giveCard = async () => {
      await page.evaluate(() => {
        const fake = (window as unknown as { feresaFake: FakeConnection }).feresaFake;
        const program = { id: "measured", kind: "background" as const, name: "npm run dev", started_ms: Date.now(), ram: 1_048_576, inside: [] };
        for (const thread_id of fake.subscribed) fake.emit("programs.changed", { thread_id, programs: [program], unsure: [] });
      });
      await page.locator(".right-panel > .panel-card").waitFor();
    };
    const panelPlace = () =>
      page.evaluate(() => {
        const rect = (el: Element) => el.getBoundingClientRect();
        const body = rect(document.querySelector(".app-body")!);
        const card = rect(document.querySelector(".right-panel > *")!);
        const minimise = rect(document.querySelector('.titlebar-button[aria-label="Minimise"]')!);
        return { bodyTop: body.top, card: { top: card.top, right: card.right }, minimiseLeft: minimise.left };
      });
    await giveCard();
    const shown = { ...(await placeOf("Hide right panel")), ...(await panelPlace()) };
    await page.click('button[aria-label="Hide right panel"]:not([inert] *)');
    await panelRested(false);
    const hidden = await placeOf("Show right panel");
    const hiddenBar = await page.evaluate(() => ({
      minimiseLeft: document.querySelector('.titlebar-button[aria-label="Minimise"]')!.getBoundingClientRect().left,
      line: (() => {
        const r = document.querySelector(".toggle-slot-end .titlebar-sep")!.getBoundingClientRect();
        return { left: r.left, width: r.width, height: r.height };
      })(),
    }));
    await page.keyboard.press("Control+Shift+B");
    await panelRested(true);
    await giveCard();
    const back = { ...(await placeOf("Hide right panel")), ...(await panelPlace()) };
    await page.mouse.move(WIDTH / 2, HEIGHT / 2);

    for (const [name, at] of Object.entries({ shown, back })) {
      expect([at.where, at.count, at.hit, at.shortcut], name).toEqual(["panel", 1, true, "Control+Shift+B"]);
      expectSize(at.box, 34, 34, name);
      // At the top of the panel, its right edge on the cards', and the first card 42 px below its top.
      expect(at.box.top, name).toBeCloseTo(at.bodyTop, 1);
      expect(at.box.right, name).toBeCloseTo(at.card.right, 1);
      expect(at.card.top - at.box.top, name).toBeCloseTo(42, 1);
    }
    expect([hidden.where, hidden.count, hidden.hit, hidden.shortcut]).toEqual(["row", 1, true, "Control+Shift+B"]);
    expect([hidden.focused, back.focused], "the keyboard moves with the button").toEqual([true, true]);
    expectSize(hidden.box, 34, 34);
    expect(hidden.middleOffRow).toBeLessThanOrEqual(0.5);
    // Just before the window buttons, a 1 px line between them.
    expect(hiddenBar.line.left - hidden.box.right).toBeCloseTo(7, 1);
    expectSize(hiddenBar.line, 1, 18);
    expect(hiddenBar.minimiseLeft - (hiddenBar.line.left + 1)).toBeCloseTo(7 + 2, 1);
    expect(hiddenBar.minimiseLeft, "the window buttons hold still").toBeCloseTo(shown.minimiseLeft, 2);
    for (const at of [hidden, back]) {
      expect(at.tabs, "the tabs hold still").toEqual(shown.tabs);
      expect(at.chatTop, "the chat's top holds still").toBeCloseTo(shown.chatTop, 2);
    }
  });

  it("lays Devices out as a named icon at the sidebar's foot, in line with GitHub's", async () => {
    const at = await page.evaluate(() => {
      const rect = (q: string) => document.querySelector(q)!.getBoundingClientRect();
      const button = document.querySelector<HTMLElement>(".sidebar-foot button")!;
      const box = button.getBoundingClientRect();
      return {
        names: [button.getAttribute("aria-label"), button.title, button.textContent],
        box: { left: box.left, width: box.width, height: box.height },
        githubLeft: rect('.sidebar-strip button[aria-label="GitHub"]').left,
        belowList: box.top - rect(".sidebar-list").bottom,
        aboveEnd: rect(".sidebar").bottom - box.bottom,
      };
    });
    expect(at.names).toEqual(["Devices", "Devices", ""]);
    expectSize(at.box, 32, 32);
    expect(at.box.left).toBeCloseTo(at.githubLeft, 1);
    expect(at.belowList).toBeCloseTo(6 + 2, 1);
    expect(at.aboveEnd).toBeGreaterThanOrEqual(0);
  });

  it("lays GitHub, Add project folder and New chat out as named icons under the brand, the first under the logo", async () => {
    const strip = await page.evaluate(() => {
      const rect = (el: Element) => el.getBoundingClientRect();
      const brand = rect(document.querySelector(".sidebar-top")!);
      const logo = rect(document.querySelector(".sidebar-mark")!);
      const buttons = [...document.querySelectorAll<HTMLElement>(".sidebar-top + .sidebar-strip button")];
      const list = rect(document.querySelector(".sidebar-list")!);
      return {
        names: buttons.map((b) => [b.getAttribute("aria-label"), b.title, b.textContent]),
        boxes: buttons.map((b) => {
          const r = rect(b);
          return { left: r.left, top: r.top, width: r.width, height: r.height };
        }),
        logoMiddle: logo.left + logo.width / 2,
        brandBottom: brand.bottom,
        listTop: list.top,
        gone: [".sidebar-github", ".sidebar-action", ".sidebar .btn"].map((q) => document.querySelectorAll(q).length),
      };
    });
    expect(strip.names).toEqual([
      ["GitHub", "GitHub", ""],
      ["Add project folder", "Add project folder", ""],
      ["New chat", "New chat", ""],
    ]);
    expect(strip.gone, "no GitHub row or full-width button").toEqual([0, 0, 0]);
    type Box = (typeof strip.boxes)[number];
    const [github, add, chat] = strip.boxes as [Box, Box, Box];
    for (const box of [github, add, chat]) expectSize(box, 32, 32);
    expect(github.left + 16).toBeCloseTo(strip.logoMiddle, 1);
    expect(add.left - (github.left + 32)).toBeCloseTo(4, 1);
    expect(chat.left - (add.left + 32)).toBeCloseTo(4, 1);
    expect(add.top).toBeCloseTo(github.top, 2);
    expect(chat.top).toBeCloseTo(github.top, 2);
    expect(github.top - strip.brandBottom).toBeCloseTo(2, 1);
    expect(strip.listTop - (github.top + 32)).toBeCloseTo(8 + 2, 1);

    // Named on hover in Feresa's own hint, and the panel buttons with their shortcuts.
    const hint = async (selector: string) => {
      await page.hover(selector);
      await page.waitForFunction(() => document.querySelector<HTMLElement>(".tooltip")?.hidden === false);
      const text = await page.evaluate(() => {
        const tip = document.querySelector<HTMLElement>(".tooltip")!;
        return [tip.firstChild?.textContent, tip.querySelector(".tooltip-keys")?.textContent ?? null];
      });
      await page.mouse.move(WIDTH / 2, HEIGHT / 2);
      await page.waitForFunction(() => document.querySelector<HTMLElement>(".tooltip")?.hidden === true);
      return text;
    };
    expect(await hint('.sidebar-strip button[aria-label="GitHub"]')).toEqual(["GitHub", null]);
    expect(await hint('.sidebar-strip button[aria-label="Add project folder"]')).toEqual(["Add project folder", null]);
    expect(await hint('.sidebar-top button[aria-label="Sidebar"]')).toEqual(["Hide sidebar", "Ctrl+B"]);
    expect(await hint('.right-panel-head button[aria-label="Hide right panel"]')).toEqual(["Hide right panel", "Ctrl+Shift+B"]);
  });
});

describe("the marks that never stop moving", () => {
  // Each by its animation, with the class of what it moves and how many of it the page below has at least.
  const marks = [
    { animation: "twinkle", moved: "twinkle", least: 3 },
    { animation: "pulsar", moved: "pulsar-ring", least: 2 },
    { animation: "issue-mark-travel", moved: "issue-mark-places", least: 1 },
    { animation: "skill-twinkle", moved: "skill-mark", least: 1 },
    { animation: "size-text-sweep", moved: "size-text-places", least: 1 },
  ];

  it("run on the compositor alone, all in the same steps", async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: 1.5 });
    const page = await context.newPage();
    // From before the page is there: Chrome writes an animation into the trace only as it starts.
    await browser.startTracing(page, { categories: ["devtools.timeline", "blink.animations"] });
    await page.goto(url);
    await page.locator(".status-mark-running").first().waitFor();
    await page.locator(".chat-row").first().waitFor();
    await page.evaluate(async () => {
      const fake = (window as unknown as { feresaFake: FakeConnection }).feresaFake;
      const pull = { kind: "pull" as const, number: 59, title: "Draft the filter", url: "https://github.com/KaiC5504/Feresa/pull/59" };
      const checks = { state: "pending" as const, passed: 1, failed: 0, pending: 2 };
      const summary = { ...pull, state: "open", draft: false, author: "KaiC5504", created_ms: 0, updated_ms: 0, comments: 0, labels: [], checks };
      const request = fake.request.bind(fake) as (method: string, params: unknown) => Promise<unknown>;
      const skill: SkillProposal = {
        id: "s-1",
        revision: 1,
        thread_id: "",
        name: "pdf-tables",
        source: "github.com/acme/skills",
        state: "open",
        files: [],
        fingerprint: "ab",
        signs: [],
        review: { type: "running", started_ms: Date.now() },
      };
      const made = [{ path: "D:\\Temp\\toast", kind: "temp", uncommitted: 0, unbranched: 0 }];
      fake.request = (async (method: string, params: unknown) => {
        if (method === "github.summary") return summary;
        if (method === "skill.get") return skill;
        if (method === "session.made_sizes") return new Promise(() => {});
        const answer = await request(method, params);
        return method === "session.delete_check" ? { ...(answer as object), made } : answer;
      }) as unknown as typeof fake.request;
      for (const session of await fake.request("session.list", {})) fake.emit("session.changed", { ...session, pull });
      const background_tasks = [{ id: "t1", kind: "command" as const, name: "Start the dev server", started_ms: Date.now() }];
      const entries = [{ text: "Draft the filter", status: "in_progress" as const }];
      const item = { id: "plan", at_ms: Date.now(), body: { type: "todo" as const, entries } };
      for (const thread_id of fake.subscribed) {
        const { seq, meta } = await fake.request("thread.open", { thread_id });
        fake.emit("thread.event", { thread_id, seq: seq + 1, event: { type: "upsert", item } });
        fake.emit("thread.event", { thread_id, seq: seq + 2, event: { type: "meta", meta: { ...meta, background_tasks } } });
        const card = { type: "skill_card" as const, skill_id: skill.id, name: skill.name, status: "done" as const };
        fake.emit("thread.event", { thread_id, seq: seq + 3, event: { type: "upsert", item: { id: "skill", at_ms: Date.now(), body: card } } });
      }
      const row = [...document.querySelectorAll(".sidebar-row")].find((r) => r.textContent?.includes("Windows toast when done"))!;
      row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 120, clientY: 300 }));
    });
    await page.getByRole("menuitem", { name: "Delete session" }).click();
    await page.locator(".size-text-places").waitFor();
    await page.locator(".skill-word-busy").waitFor();
    await page.locator(".panel-step-in_progress").waitFor();
    await page.locator(".pulsar").first().waitFor();
    await page.locator(".issue-mark-checks-pending").first().waitFor();
    // Each sets out at a time of its own and falls in with the others once it runs.
    const steps = (animation: string) =>
      page.evaluate(
        (animation) =>
          document
            .getAnimations()
            .filter((a) => (a as CSSAnimation).animationName === animation)
            .map((a) => (typeof a.startTime === "number" ? Math.abs(a.startTime - Math.round(a.startTime / 50) * 50) : Infinity)),
        animation,
      );
    for (const { animation, least } of marks) {
      await expect.poll(async () => (await steps(animation)).every((off) => off < 0.01), { message: animation }).toBe(true);
      expect((await steps(animation)).length, animation).toBeGreaterThanOrEqual(least);
    }
    const { traceEvents } = JSON.parse((await browser.stopTracing()).toString()) as {
      traceEvents: { name: string; ph: string; id2?: { local?: string }; args?: { data?: { nodeName?: string; compositeFailed?: number } } }[];
    };
    await context.close();

    const animations = traceEvents.filter((e) => e.name === "Animation");
    for (const { moved, least } of marks) {
      const seen = new Set(
        animations.filter((e) => e.ph === "b" && e.args?.data?.nodeName?.includes(moved)).map((e) => e.id2?.local),
      );
      expect(seen.size, moved).toBeGreaterThanOrEqual(least);
      const failed = animations.filter((e) => seen.has(e.id2?.local) && (e.args?.data?.compositeFailed ?? 0) !== 0);
      expect(failed, `${moved} Chrome could not composite`).toEqual([]);
    }
  });
});

import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { preview, type PreviewServer } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const SCALES = [1, 1.25, 1.5, 1.75];
const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");

let server: PreviewServer;
let browser: Browser;
let url: string;

beforeAll(async () => {
  server = await preview({ root, logLevel: "silent", preview: { host: "127.0.0.1", port: 0 } });
  url = server.resolvedUrls?.local[0] ?? "";
  browser = await chromium.launch({ channel: "chrome", headless: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  mkdirSync(shots, { recursive: true });
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
});

type Frame = { rows: number; kept: number; animations: number; opacity: number; same: boolean; focus: boolean };

/** Clicks inside the picker as a mouse does, then reads every frame painted in the 600 ms after. */
async function framesAfter(page: Page, selector: string, text: string): Promise<Frame[]> {
  const at = await page.evaluate(
    ([selector, text]) => {
      const target = [...document.querySelectorAll<HTMLElement>(`.disk-picker ${selector}`)].find((e) => e.textContent?.includes(text));
      if (target === undefined) throw new Error(`nothing to click: ${selector} ${text}`);
      const r = target.getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    },
    [selector, text] as const,
  );
  await page.mouse.move(at.x, at.y);
  // Set up before the press: an evaluate still on its way could miss it.
  await page.evaluate(() => {
    (window as unknown as { reading: Promise<Frame[]> }).reading = new Promise((resolve) => {
      const dialog = document.querySelector(".disk-picker")!;
      const scrim = document.querySelector(".disk-scrim")!;
      const before = new Set(dialog.querySelectorAll(".disk-row"));
      const out: Frame[] = [];
      let start = Infinity;
      document.addEventListener("click", () => (start = performance.now()), { once: true, capture: true });
      const read = (now: number) => {
        out.push({
          rows: dialog.querySelectorAll(".disk-row").length,
          kept: [...dialog.querySelectorAll(".disk-row")].filter((row) => before.has(row)).length,
          animations: document.getAnimations().filter((a) => {
            const on = (a.effect as KeyframeEffect).target;
            return on !== null && scrim.contains(on);
          }).length,
          opacity: Number(getComputedStyle(dialog).opacity),
          same: document.querySelector(".disk-picker") === dialog && document.querySelector(".disk-scrim") === scrim,
          focus: dialog.contains(document.activeElement),
        });
        if (now - start > 600) resolve(out);
        else requestAnimationFrame(read);
      };
      requestAnimationFrame(read);
    });
  });
  await page.mouse.click(at.x, at.y);
  return page.evaluate(() => (window as unknown as { reading: Promise<Frame[]> }).reading);
}

const open = async (page: Page, kind: "files" | "folder") => {
  await page.evaluate((kind) => void (window as unknown as { feresaPick(kind: string): void }).feresaPick(kind), kind);
  await page.locator(".disk-picker").waitFor();
  await page.waitForFunction(() => document.querySelector(".disk-picker")!.getAnimations().length === 0);
};

const layout = (page: Page) =>
  page.evaluate(() => {
    const dialog = document.querySelector<HTMLElement>(".disk-picker")!;
    const box = dialog.getBoundingClientRect();
    const middle = (el: Element) => {
      const r = el.getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    };
    const shown = [...dialog.querySelectorAll<HTMLElement>("*")].filter((e) => e.getClientRects().length > 0);
    const ownText = (e: Element) => [...e.childNodes].some((n) => n.nodeType === Node.TEXT_NODE && n.textContent?.trim());
    const list = dialog.querySelector(".disk-list")!;
    const row = dialog.querySelector(".disk-row")!;
    const left = (el: Element) => {
      const range = document.createRange();
      range.selectNodeContents(el);
      return range.getBoundingClientRect().left;
    };
    return {
      dx: box.left + box.width / 2 - innerWidth / 2,
      dy: box.top + box.height / 2 - innerHeight / 2,
      inside: box.left >= 0 && box.top >= 0 && box.right <= innerWidth && box.bottom <= innerHeight,
      clipped: shown
        .filter((e) => ownText(e) && e.scrollWidth > e.clientWidth + 1 && e.closest("[data-truncate]") === null)
        .map((e) => `${e.className}: ${e.textContent}`),
      sideways: [list, dialog.querySelector(".disk-rail")!].some((e) => e.scrollWidth > e.clientWidth),
      icons: [...dialog.querySelectorAll(".disk-icon-button")].map((b) => {
        const [a, i] = [middle(b), middle(b.querySelector("svg")!)];
        return Math.max(Math.abs(a.x - i.x), Math.abs(a.y - i.y));
      }),
      // The date heading over the dates, whatever the scrollbar takes.
      column: Math.abs(left(dialog.querySelector(".disk-column.disk-modified")!) - left(row.querySelector(".disk-modified")!)),
    };
  });

describe.each(SCALES)("the picker at display scale %s", (scale) => {
  let page: Page;

  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: scale });
    page = await context.newPage();
    await page.goto(url);
    await page.locator(".sidebar-row").first().waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
  });

  afterAll(async () => {
    await page.context().close();
  });

  it("sits_in_the_middle_with_nothing_cut_off", async () => {
    for (const kind of ["files", "folder"] as const) {
      await open(page, kind);
      const found = await layout(page);
      expect(Math.abs(found.dx)).toBeLessThanOrEqual(0.5);
      expect(Math.abs(found.dy)).toBeLessThanOrEqual(0.5);
      expect(found.inside).toBe(true);
      expect(found.clipped).toEqual([]);
      expect(found.sideways).toBe(false);
      for (const off of found.icons) expect(off).toBeLessThanOrEqual(0.5);
      expect(found.column).toBeLessThanOrEqual(1);
      await page.screenshot({ path: join(shots, `picker-${kind}@${scale}x.png`) });
      await page.keyboard.press("Escape");
      expect(await page.locator(".disk-picker").count()).toBe(0);
    }
  });

  it("no_click_makes_it_blink", async () => {
    await open(page, "files");
    for (const [what, selector, text] of [
      ["a tick", ".disk-row", "brief.pdf"],
      ["the place already shown", ".disk-place", "Downloads"],
    ] as const) {
      const frames = await framesAfter(page, selector, text);
      expect(frames.length, what).toBeGreaterThan(10);
      expect(frames.filter((f) => f.kept !== 8 || f.animations > 0 || f.opacity !== 1 || !f.focus), what).toEqual([]);
    }
    const clicks: [string, string, string][] = [
      ["a place", ".disk-place", "Documents"],
      ["a folder", ".disk-place", "D:"],
      ["a folder of thousands", ".disk-row", "Many files"],
      ["the way back", ".disk-crumb", "D:"],
    ];
    for (const [what, selector, text] of clicks) {
      const frames = await framesAfter(page, selector, text);
      expect(frames.length, what).toBeGreaterThan(10);
      expect(frames.filter((f) => !f.same || !f.focus || f.rows === 0 || f.animations > 0 || f.opacity !== 1), what).toEqual([]);
    }
    expect(await page.locator(".disk-picked").textContent()).toBe("brief.pdf");
    await page.screenshot({ path: join(shots, `picker-ticked@${scale}x.png`) });
    await page.keyboard.press("Escape");
  });
});

it("a_press_beside_the_typed_path_keeps_the_field", async () => {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  const page = await context.newPage();
  await page.goto(url);
  await page.locator(".sidebar-row").first().waitFor();
  await open(page, "files");
  const box = (await page.locator(".disk-path").boundingBox())!;
  await page.mouse.click(box.x + box.width - 20, box.y + box.height / 2);
  await page.keyboard.type("D:\\Rep");
  await page.mouse.click(box.x + box.width / 2, box.y + 3);
  await page.keyboard.type("os");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.querySelector(".disk-crumb:last-child")?.textContent === "Repos");
  await context.close();
});

it("a_press_on_its_text_leaves_the_keyboard_working", async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  await page.goto(url);
  await open(page, "files");
  const active = () => page.evaluate(() => document.querySelector(".disk-row[data-active] .disk-name")?.textContent);
  for (const text of [".disk-head h2", ".disk-foot"]) {
    const before = await active();
    await page.locator(`.disk-picker ${text}`).click({ position: { x: 10, y: 10 } });
    expect(await page.evaluate(() => getComputedStyle(document.activeElement!).outlineStyle), text).toBe("none");
    await page.keyboard.press("ArrowDown");
    expect(await active(), text).not.toBe(before);
  }
  await page.locator(".disk-picker .disk-head h2").click();
  await page.keyboard.press("Escape");
  await page.locator(".disk-picker").waitFor({ state: "detached" });
  await page.close();
});

it("fits_the_smallest_window", async () => {
  const context = await browser.newContext({ viewport: { width: 960, height: 600 }, deviceScaleFactor: 1.5 });
  const page = await context.newPage();
  await page.goto(url);
  await page.locator(".app-top").waitFor();
  await open(page, "files");
  const found = await layout(page);
  expect(found.inside).toBe(true);
  expect(found.clipped).toEqual([]);
  expect(found.sideways).toBe(false);
  await page.screenshot({ path: join(shots, "picker-small.png") });
  await context.close();
});

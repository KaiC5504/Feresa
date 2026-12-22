import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { preview, type PreviewServer } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { FakeBrowser } from "../../src/browser/fake";
import type { Hole } from "../../src/browser/shell";

const root = join(import.meta.dirname, "../..");
type Shell = { feresaBrowser: FakeBrowser };

let server: PreviewServer;
let browser: Browser;

beforeAll(async () => {
  server = await preview({ root, logLevel: "silent", preview: { host: "127.0.0.1", port: 0 } });
  browser = await chromium.launch({ channel: "chrome", headless: true });
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
});

/** The last holes asked for. */
const holes = (page: Page) =>
  page.evaluate(() => {
    const { calls } = (window as unknown as Shell).feresaBrowser;
    return (calls.findLast(([name]) => name === "holes")?.[1] ?? []) as Hole[];
  });
const boxOf = (page: Page, selector: string) =>
  page.evaluate((selector) => {
    const { x, y, width, height } = document.querySelector(selector)!.getBoundingClientRect();
    return { x, y, width, height };
  }, selector);
const frames = (page: Page, count: number) =>
  page.evaluate(async (count) => {
    for (let i = 0; i < count; i++) await new Promise((resolve) => requestAnimationFrame(resolve));
  }, count);

describe.each([1, 1.5])("Feresa's interface over a page at display scale %s", (scale) => {
  let page: Page;

  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: scale });
    page = await context.newPage();
    await page.goto(server.resolvedUrls!.local[0]!);
    await page.locator(".sidebar-row").first().waitFor();
    await page.getByRole("button", { name: "New tab" }).click();
    await page.getByRole("menuitem", { name: "Browser page" }).click();
    await page.getByRole("combobox", { name: "Address" }).fill("example.com");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => (window as unknown as Shell).feresaBrowser.calls.some(([name]) => name === "place"));
  });

  afterAll(() => page.context().close());

  it("cuts the menu's own box and corners out of the page, and fills it when the page is pressed", async () => {
    expect(await holes(page)).toEqual([]);
    await page.getByRole("button", { name: "New tab" }).click();
    await frames(page, 3);
    const radius = await page.evaluate(() => parseFloat(getComputedStyle(document.querySelector(".menu")!).borderRadius));
    expect(radius).toBeGreaterThan(0);
    expect(await holes(page)).toEqual([{ ...(await boxOf(page, ".menu")), radius }]);
    await page.evaluate(() => (window as unknown as Shell).feresaBrowser.emit.pressed());
    await frames(page, 2);
    expect(await page.locator(".menu").count()).toBe(0);
    expect(await holes(page)).toEqual([]);
  });

  it("cuts a hint out of the page while it shows", async () => {
    await page.getByRole("button", { name: "Reload" }).hover();
    await page.locator(".tooltip:not([hidden])").waitFor();
    await frames(page, 2);
    const [hole] = await holes(page);
    expect(hole).toMatchObject(await boxOf(page, ".tooltip"));
    await page.mouse.move(700, 600);
    await frames(page, 2);
    expect(await holes(page)).toEqual([]);
  });

  it("cuts nothing while the sidebar folds and comes back", async () => {
    const from = await page.evaluate(() => (window as unknown as Shell).feresaBrowser.calls.length);
    for (const _ of ["fold", "unfold"]) {
      await page.keyboard.press("Control+b");
      await page.waitForTimeout(900);
    }
    const asked = await page.evaluate(
      (from) => (window as unknown as Shell).feresaBrowser.calls.slice(from).map(([name]) => name),
      from,
    );
    expect(asked).toContain("place");
    expect(asked).not.toContain("holes");
  });

  it("shows a dialog's own box from its first frame, while the picture is still to come", async () => {
    await page.evaluate(() => {
      (window as unknown as Shell).feresaBrowser.still = () => new Promise(() => {});
    });
    await page.locator(".sidebar-row").first().click({ button: "right" });
    const seen = await page.evaluate(async () => {
      const { calls } = (window as unknown as Shell).feresaBrowser;
      [...document.querySelectorAll<HTMLElement>(".menu-item")].find((item) => item.textContent === "Rename")!.click();
      await new Promise((resolve) => requestAnimationFrame(resolve));
      const dialog = document.querySelector('[role="dialog"]')!;
      const { x, y, width, height } = dialog.getBoundingClientRect();
      const box = { x, y, width, height, radius: parseFloat(getComputedStyle(dialog).borderTopLeftRadius) };
      return { box, holes: calls.findLast(([name]) => name === "holes")?.[1] };
    });
    expect(seen.holes).toEqual([seen.box]);
    await page.waitForFunction(() => {
      const [name, holes] = (window as unknown as Shell).feresaBrowser.calls.at(-1)!;
      return name === "holes" && (holes as Hole[]).length === 0;
    });
    await page.keyboard.press("Escape");
  });

  it("puts the page's picture exactly where the page was, under the dialog", async () => {
    await page.evaluate(() => {
      const { feresaBrowser } = window as unknown as Shell;
      const canvas = document.createElement("canvas");
      [canvas.width, canvas.height] = [90, 60];
      const paint = canvas.getContext("2d")!;
      paint.fillStyle = "#3fa060";
      paint.fillRect(0, 0, 90, 60);
      feresaBrowser.still = async () => canvas.toDataURL("image/jpeg");
    });
    const area = await boxOf(page, ".page-area");
    const row = page.locator(".sidebar-row").first();
    await row.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Rename" }).click();
    await page.waitForFunction(
      () => (window as unknown as Shell).feresaBrowser.calls.findLast(([name]) => name === "place")?.[1] === null,
    );
    expect(await boxOf(page, ".page-still")).toEqual(area);
    const onTop = await page.evaluate(() => {
      const box = document.querySelector('[role="dialog"]')!.getBoundingClientRect();
      const hit = document.elementFromPoint(box.x + box.width / 2, box.y + 8);
      return hit?.closest('[role="dialog"]') !== null;
    });
    expect(onTop).toBe(true);
    await page.screenshot({ path: join(import.meta.dirname, "shots", `cover-dialog@${scale}x.png`) });
    await page.keyboard.press("Escape");
    await page.locator(".page-still").waitFor({ state: "detached" });
  });

  it("puts the cards over a page out of sight and out of reach under a dialog", async () => {
    await page.evaluate(() => {
      const { calls, emit } = (window as unknown as Shell).feresaBrowser;
      const id = calls.findLast(([name, id]) => name === "place" && id !== null)![1] as string;
      emit.ask({ id: 1, page: id, kind: "permission", site: "https://example.com", permission: "camera" });
      emit.download({ id: "d", page: id, url: "", path: "D:\\photos.zip", received: 1e6, total: 5e6, state: "running" });
    });
    await page.locator(".page-note").nth(1).waitFor();
    await page.locator(".sidebar-row").first().click({ button: "right" });
    await page.getByRole("menuitem", { name: "Rename" }).click();
    await page.locator(".page-still").waitFor();
    const onTop = await page.evaluate(() => {
      const still = document.querySelector<HTMLElement>(".page-still")!;
      const scrim = document.querySelector<HTMLElement>(".dialog-scrim")!;
      const buttons = [...document.querySelectorAll(".page-note button")];
      const at = (el: Element) => {
        const { x, y, width, height } = el.getBoundingClientRect();
        return document.elementFromPoint(x + width / 2, y + height / 2);
      };
      const pressed = buttons.map((button) => at(button) === scrim);
      scrim.style.pointerEvents = "none";
      still.style.pointerEvents = "auto";
      const drawn = buttons.map((button) => at(button) === still);
      scrim.style.pointerEvents = still.style.pointerEvents = "";
      return { pressed, drawn };
    });
    expect(onTop).toEqual({ pressed: Array(5).fill(true), drawn: Array(5).fill(true) });
    for (let i = 0; i < 12; i++) {
      await page.keyboard.press("Tab");
      expect(await page.evaluate(() => document.activeElement?.closest('[role="dialog"]') !== null)).toBe(true);
    }
    await page.screenshot({ path: join(import.meta.dirname, "shots", `cover-cards@${scale}x.png`) });
    await page.keyboard.press("Escape");
  });
});

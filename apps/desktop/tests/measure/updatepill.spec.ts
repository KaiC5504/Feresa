import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { preview, type PreviewServer } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { FakeBrowser } from "../../src/browser/fake";
import type { Hole } from "../../src/browser/shell";
import type { createFakeUpdates } from "../../src/dev/fakeUpdates";

const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");
type Shell = { feresaBrowser: FakeBrowser; feresaUpdates: ReturnType<typeof createFakeUpdates>; feresaFake: { setState(state: string): void } };

let server: PreviewServer;
let browser: Browser;

beforeAll(async () => {
  server = await preview({ root, logLevel: "silent", preview: { host: "127.0.0.1", port: 0 } });
  browser = await chromium.launch({ channel: "chrome", headless: true });
  mkdirSync(shots, { recursive: true });
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
});

const stage = (page: Page, seamless: boolean) =>
  page.evaluate((seamless) => {
    const built = { app_version: "1.0.0", built_ms: 1, with_core: true, seamless, helper_changed: false };
    (window as unknown as Shell).feresaUpdates.stage(built);
  }, seamless);
const unstage = async (page: Page) => {
  await page.evaluate(() => (window as unknown as Shell).feresaUpdates.stage(null));
  await page.locator(".app-update").waitFor({ state: "detached" });
};
const boxOf = (page: Page, selector: string) =>
  page.evaluate((selector) => {
    const { x, y, width, height } = document.querySelector(selector)!.getBoundingClientRect();
    return { x, y, width, height };
  }, selector);
/** What a press just left of the pill, just right of it and on it would reach. */
const reached = (page: Page) =>
  page.evaluate(() => {
    const pill = document.querySelector(".app-update")!;
    const { left, right, top, height } = pill.getBoundingClientRect();
    const at = (x: number) => document.elementFromPoint(x, top + height / 2)!;
    const content = document.querySelector(".app-float")!.nextElementSibling!;
    return { left: content.contains(at(left - 12)), right: content.contains(at(right + 12)), pill: pill.contains(at(left + 20)) };
  });
const THROUGH = { left: true, right: true, pill: true };

describe.each([1, 1.5])("the update pill at display scale %s", (scale) => {
  let page: Page;
  const shot = (name: string) => page.screenshot({ path: join(shots, `update-${name}@${scale}x.png`) });

  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: scale });
    page = await context.newPage();
    await page.goto(server.resolvedUrls!.local[0]!);
    await page.locator(".sidebar-row").first().waitFor();
    await page.locator(".chat-view").first().waitFor();
  });

  afterAll(() => page.context().close());

  it("floats over a chat, which keeps its place and its presses", async () => {
    const before = await boxOf(page, ".app-float + *");
    await stage(page, false);
    await page.getByText("Update ready").waitFor();
    await shot("ready");
    expect(await boxOf(page, ".app-float + *")).toEqual(before);
    expect(await reached(page)).toEqual(THROUGH);

    await page.locator(".app-update").getByRole("button", { name: "Update" }).click();
    await page.getByRole("button", { name: "Update when nothing is running" }).click();
    await page.getByText("Update waits until nothing is running").waitFor();
    await shot("waits");
    expect(await boxOf(page, ".app-float + *")).toEqual(before);
    expect(await reached(page)).toEqual(THROUGH);
    await unstage(page);
  });

  it("stays clear of a notice that shows with it", async () => {
    await stage(page, true);
    await page.evaluate(() => (window as unknown as Shell).feresaFake.setState("connecting"));
    await page.locator(".app-notices .banner").waitFor();
    const notice = await boxOf(page, ".app-notices .banner");
    await shot("with-notice");
    expect((await boxOf(page, ".app-update")).y).toBeGreaterThanOrEqual(notice.y + notice.height + 8);
    await page.evaluate(() => (window as unknown as Shell).feresaFake.setState("open"));
    await page.locator(".app-notices .banner").waitFor({ state: "detached" });
    await unstage(page);
  });

  it("floats over a web page, below its address row, and shows through it", async () => {
    await page.getByRole("button", { name: "New tab" }).click();
    await page.getByRole("menuitem", { name: "Browser page" }).click();
    await page.getByRole("combobox", { name: "Address" }).fill("example.com");
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => (window as unknown as Shell).feresaBrowser.calls.some(([name]) => name === "place"));
    const before = await boxOf(page, ".page-area");
    await stage(page, true);
    await page.locator(".app-update").waitFor();
    await page.waitForTimeout(100);
    await shot("page");
    expect(await boxOf(page, ".page-area")).toEqual(before);
    const pill = await boxOf(page, ".app-update");
    expect(pill.y).toBeGreaterThanOrEqual(before.y);
    expect(await reached(page)).toEqual(THROUGH);
    const holes = await page.evaluate(() => {
      const { calls } = (window as unknown as Shell).feresaBrowser;
      return calls.findLast(([name]) => name === "holes")?.[1] as Hole[];
    });
    expect(holes).toEqual([expect.objectContaining(pill)]);
    await unstage(page);
  });

  it("floats over the GitHub page", async () => {
    await page.getByRole("button", { name: "GitHub" }).first().click();
    await page.getByText("No project on GitHub").waitFor();
    const before = await boxOf(page, ".app-float + *");
    await stage(page, true);
    await page.locator(".app-update").waitFor();
    await shot("github");
    expect(await boxOf(page, ".app-float + *")).toEqual(before);
    expect(await reached(page)).toEqual(THROUGH);
    await unstage(page);
  });
});

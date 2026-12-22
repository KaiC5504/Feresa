import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { type PreviewServer, preview } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { FakeConnection } from "../../src/client/fake";
import { ghFake, ghProjects } from "../../src/dev/githubFixtures";

const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");
const PULL = 59;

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

describe.each([
  { width: 1440, height: 900 },
  { width: 1000, height: 600 },
])("a pull request's Files changed in a $width by $height window", (viewport) => {
  let page: Page;

  beforeAll(async () => {
    const context = await browser.newContext({ viewport, reducedMotion: "reduce" });
    page = await context.newPage();
    await page.goto(url);
    // The app's own fake core has no GitHub project, so the page is given one and its answers.
    // The files show from the kept copy until `sendFresh` answers with the long file changed.
    await page.evaluate(
      ({ github, pull, files, lists }) => {
        const fake = (window as unknown as { feresaFake: FakeConnection }).feresaFake;
        const request = fake.request.bind(fake) as (method: string, params: unknown) => Promise<unknown>;
        const answers: Record<string, (params: { kind?: "issue" | "pull"; cached?: boolean }) => unknown> = {
          "github.pull": () => pull,
          "github.pull_files": ({ cached }) => (cached ? files : fresh),
          "github.list": ({ kind }) => ({ items: lists[kind!], total: lists[kind!]!.length }),
        };
        const changed = files.map((file, i) => (i === 1 ? { ...file, added: file.added + 1 } : file));
        const fresh = new Promise((resolve) => Object.assign(window, { sendFresh: () => resolve(changed) }));
        fake.request = (async (method: string, params: { kind?: "issue" | "pull" }) =>
          answers[method]?.(params) ?? (await request(method, params))) as unknown as typeof fake.request;
        return request("project.list", {}).then((projects) => {
          for (const project of projects as object[]) fake.emit("project.changed", { ...project, github } as never);
        });
      },
      { github: ghProjects[0]!.github!, pull: ghFake.pulls![PULL]!, files: ghFake.files![PULL]!, lists: ghFake.pages! },
    );
    await page.locator('button[aria-label="GitHub"]').click();
    await page.locator(".gh-kinds button", { hasText: "Pull requests" }).click();
    await page.getByText(ghFake.pulls![PULL]!.summary.title).first().click();
    await page.getByRole("tab", { name: /^Files changed/ }).waitFor();
  });

  afterAll(async () => {
    await page.context().close();
  });

  const box = (selector: string) =>
    page.evaluate((selector) => {
      const { left, top, right, bottom, width } = document.querySelector(selector)!.getBoundingClientRect();
      return { left, top, right, bottom, width };
    }, selector);

  it("leaves the head where it was and gives the files the window's width", async () => {
    const before = [await box(".gh-item-title"), await box(".gh-subtabs")];
    await page.getByRole("tab", { name: /^Files changed/ }).click();
    await page.getByRole("tab", { name: /terminals\.rs/ }).click();
    expect([await box(".gh-item-title"), await box(".gh-subtabs")]).toEqual(before);
    const [files, whole] = [await box(".gh-files"), await box(".gh-scroll")];
    // All but the page's own scrollbar strip.
    expect(files.width).toBeCloseTo(whole.width - 10, 0);
  });

  it("shows the end of the longest line without scrolling the file down first", async () => {
    await page.screenshot({ path: join(shots, `pull-files-${viewport.width}.png`) });
    const body = await box(".gh-files .diff-body");
    expect(body.bottom, "the sideways scrollbar is in the window").toBeLessThanOrEqual((await box(".gh-scroll")).bottom);
    const scrolled = await page.evaluate(() => {
      const body = document.querySelector<HTMLElement>(".gh-files .diff-body")!;
      const bar = body.offsetHeight - body.clientHeight;
      const wide = body.scrollWidth > body.clientWidth;
      body.scrollLeft = body.scrollWidth;
      const right = Math.max(...[...body.querySelectorAll(".diff-text")].map((line) => line.getBoundingClientRect().right));
      return { bar, wide, top: body.scrollTop, past: right - (body.getBoundingClientRect().left + body.clientWidth) };
    });
    expect(scrolled.wide).toBe(true);
    expect(scrolled.bar).toBeGreaterThan(0);
    expect(scrolled.top).toBe(0);
    expect(scrolled.past).toBeLessThanOrEqual(1);
  });

  it("reaches the file's last line inside the diff", async () => {
    const last = await page.evaluate(() => {
      const body = document.querySelector<HTMLElement>(".gh-files .diff-body")!;
      body.scrollTop = body.scrollHeight;
      return [...body.querySelectorAll(".diff-line")].at(-1)!.getBoundingClientRect().bottom;
    });
    expect(last).toBeLessThanOrEqual((await box(".gh-files .diff-body")).bottom);
  });

  const scrollTop = () => page.evaluate(() => document.querySelector(".gh-files .diff-body")!.scrollTop);

  it("keeps the reader's place when a refresh changes the open file", async () => {
    await page.evaluate(() => document.querySelector(".gh-files .diff-body")!.scrollTo(0, 700));
    await page.waitForTimeout(100);
    await page.evaluate(() => (window as unknown as { sendFresh(): void }).sendFresh());
    await page.locator(".gh-files .diff-head", { hasText: "+164" }).waitFor();
    expect(await scrollTop()).toBe(700);
  });

  it("starts another file at its top, and pages it from the button that picked it", async () => {
    await page.getByRole("tab", { name: /pty\.rs/ }).click();
    await page.getByRole("tab", { name: /terminals\.rs/ }).click();
    expect(await scrollTop()).toBe(0);
    await page.keyboard.press("PageDown");
    expect(await scrollTop()).toBeGreaterThan(100);
    await page.keyboard.press("PageUp");
    expect(await scrollTop()).toBeLessThanOrEqual(1);
  });
});

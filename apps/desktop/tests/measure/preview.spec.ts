import { mkdtempSync, rmSync, writeSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { build, type PreviewServer, preview } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { FakeConnection } from "../../src/client/fake";
import { expectWithin, median, references } from "./quiet";

const root = join(import.meta.dirname, "../..");
const SESSION = "issue-view";

let outDir: string;
let server: PreviewServer;
let browser: Browser;

/** Documentation of `length` characters: headings, hand-wrapped text, lists, code and tables. */
function documentation(length: number) {
  const parts: string[] = [];
  let size = 0;
  for (let i = 0; size < length; i++) {
    const part = [
      `## Part ${i}`,
      `Some **bold** words, \`code_${i}\` and [a link](https://example.com/${i})\nthat go on in the next line of the file. ${"Then more of the same follows. ".repeat(8)}`,
      Array.from({ length: 6 }, (_, j) => `- Item ${j} of part ${i} with *a few* words`).join("\n"),
      `### More of ${i}`,
      `\`\`\`ts\n${Array.from({ length: 8 }, (_, j) => `export const value${j} = compute(${i}, "text ${j}");`).join("\n")}\n\`\`\``,
      `| Name | Value |\n|---|---|\n${Array.from({ length: 5 }, (_, j) => `| row ${j} | \`${i * j}\` |`).join("\n")}`,
      "Words after it. ".repeat(12),
    ].join("\n\n");
    parts.push(part);
    size += part.length + 2;
  }
  return `${parts.join("\n\n")}\n\n## The end\n`;
}

beforeAll(async () => {
  outDir = mkdtempSync(join(tmpdir(), "feresa-preview-"));
  await build({ root, logLevel: "silent", build: { outDir, emptyOutDir: true } });
  server = await preview({ root, logLevel: "silent", build: { outDir }, preview: { host: "127.0.0.1", port: 0 } });
  browser = await chromium.launch({ channel: "chrome", headless: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
  rmSync(outDir, { recursive: true, force: true });
});

async function open(text: string): Promise<Page> {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" });
  const page = await context.newPage();
  page.setDefaultTimeout(10_000);
  await page.addInitScript((session) => localStorage.setItem("feresa.session", session), SESSION);
  await page.goto(server.resolvedUrls?.local[0] ?? "");
  await page.evaluate(
    async ({ text, session_id }) => {
      const fake = (window as unknown as { feresaFake: FakeConnection }).feresaFake;
      const { version } = await fake.request("files.read", { session_id, path: "README.md" });
      await fake.request("files.write", { session_id, path: "README.md", text, version: version! });
    },
    { text, session_id: SESSION },
  );
  await page.getByRole("button", { name: "Files" }).last().click();
  // The editor and the preview load with the first file, and in the text its colours come late.
  await page.locator('[data-path="Cargo.toml"]').click();
  await page.locator(".cm-content").waitFor();
  await page.waitForTimeout(500);
  return page;
}

/** Clicks what `selector` finds and times the wait for the first words and the whole, and the longest standstill meanwhile. */
const timed = (page: Page, selector: string) =>
  page.evaluate(async (selector) => {
    const frame = () => new Promise<number>((resolve) => requestAnimationFrame(resolve));
    const words = () => document.querySelector(".file-preview-text h2");
    const isWhole = () => document.querySelector(".file-preview-text")?.lastElementChild?.querySelector("h2:last-child")?.textContent === "The end";
    await frame();
    const start = performance.now();
    let last = start;
    let first = 0;
    let longest = 0;
    document.querySelector<HTMLElement>(selector)!.click();
    for (let done = false; !done && last - start < 30_000; ) {
      done = isWhole();
      await frame();
      const now = performance.now();
      longest = Math.max(longest, now - last);
      last = now;
      if (first === 0 && words()) first = now - start;
    }
    return { first: Math.round(first), whole: Math.round(last - start), longest: Math.round(longest) };
  }, selector);

const README = '[data-path="README.md"]';
const OTHER = '[data-path="Cargo.toml"]';

/** After what comes into view has been laid out and has moved the rest. */
const settle = (page: Page) => page.waitForTimeout(300);

describe("the preview of a large Markdown file", () => {
  it.for([
    { size: 1_000_000, first: 250, longest: 180, back: 250 },
    { size: 5_000_000, first: 800, longest: 600, back: 900 },
  ])("of $size characters shows at once and never holds up the window", async ({ size, ...limits }, context) => {
    const fixedWork = await references(browser);
    const page = await open(documentation(size));
    const opened = await timed(page, README);
    await page.locator(OTHER).click();
    await page.locator(".file-preview-text").waitFor({ state: "detached" });
    const back = await timed(page, README);
    fixedWork.push(...(await references(browser)));
    writeSync(2, `${size}: ${JSON.stringify({ opened, back, fixedWork: median(fixedWork) })}\n`);
    await page.context().close();
    const times = [
      { what: "the first words", ms: opened.first, limit: limits.first },
      { what: "the longest standstill", ms: opened.longest, limit: limits.longest },
      { what: "coming back to it", ms: back.whole, limit: limits.back },
    ];
    expectWithin(context, times, fixedWork);
  });

  it("is spaced as if it were not in pieces, and about as high as it was taken for", async () => {
    const page = await open(`${documentation(60_000)}\n${Array.from({ length: 700 }, (_, i) => `- Item ${i} of a long list`).join("\n")}\n`);
    await page.locator(README).click();
    await page.getByText("Item 699 of a long list").waitFor({ state: "attached" });
    const found = await page.evaluate(() => {
      const root = document.querySelector<HTMLElement>(".file-preview-text")!;
      const guessed = root.offsetHeight;
      const all = document.createElement("style");
      all.textContent = ".file-preview-piece { content-visibility: visible !important; contain: layout paint; }";
      document.head.append(all);
      const between: Record<string, number[]> = { heading: [], block: [], item: [] };
      const pieces = [...root.children];
      for (const [i, piece] of pieces.entries()) {
        const next = pieces[i + 1]?.firstElementChild;
        if (!next) continue;
        const gap = next.getBoundingClientRect().top - piece.lastElementChild!.getBoundingClientRect().bottom;
        const kind = /^H\d$/.test(next.tagName) ? "heading" : piece.classList.contains("file-preview-goes-on") ? "item" : "block";
        between[kind]!.push(Math.round(gap));
      }
      return { guessed, real: root.offsetHeight, between };
    });
    await page.context().close();
    expect(found.between.heading!.length).toBeGreaterThan(3);
    expect(found.between.item!.length).toBeGreaterThan(0);
    expect(new Set(found.between.heading)).toEqual(new Set([24]));
    expect(new Set(found.between.item)).toEqual(new Set([4]));
    expect(found.guessed / found.real).toBeGreaterThan(0.75);
    expect(found.guessed / found.real).toBeLessThan(1.33);
  });

  it("stays where it was read, also when text comes in above, and goes to a heading far down", async () => {
    const text = `[down](#part-300)\n\n${documentation(400_000)}`;
    const page = await open(text);
    await timed(page, README);
    const topOf = (heading: string) =>
      page.evaluate((heading) => {
        const found = [...document.querySelectorAll(".file-preview-text h2")].find((one) => one.textContent === heading)!;
        return Math.round(found.getBoundingClientRect().top - document.querySelector(".file-preview-page")!.getBoundingClientRect().top);
      }, heading);
    await page.getByRole("link", { name: "down" }).click();
    await settle(page);
    expect(await topOf("Part 300")).toBe(10);
    await page.evaluate(() => (document.querySelector(".file-preview-page")!.scrollTop += 137));
    await settle(page);
    const before = await topOf("Part 300");
    expect(before).toBe(10 - 137);

    await page.locator(OTHER).click();
    await page.locator(".file-preview-text").waitFor({ state: "detached" });
    await page.locator(README).click();
    await settle(page);
    expect(await topOf("Part 300"), "back from another tab").toBe(before);

    await page.evaluate(
      async ({ text, session_id }) => {
        const fake = (window as unknown as { feresaFake: FakeConnection }).feresaFake;
        const { version } = await fake.request("files.read", { session_id, path: "README.md" });
        await fake.request("files.write", { session_id, path: "README.md", text, version: version! });
      },
      { text: text.replace("## Part 3\n", `## Part 3\n\n${"New words above. ".repeat(400)}\n`), session_id: SESSION },
    );
    await page.getByText("New words above.").first().waitFor({ state: "attached" });
    await settle(page);
    expect(await topOf("Part 300"), "after a change above").toBe(before);

    await page.keyboard.press("Control+f");
    await page.locator(".file-preview-find input").fill("Item 5 of part 20 with");
    await settle(page);
    const found = await page.evaluate(() => {
      const [range] = CSS.highlights.get("file-found-now") as unknown as Set<Range>;
      const box = document.querySelector(".file-preview-page")!.getBoundingClientRect();
      const { top, bottom } = range!.getBoundingClientRect();
      return { words: String(range), isInView: top >= box.top && bottom <= box.bottom };
    });
    expect(found).toEqual({ words: "Item 5 of part 20 with", isInView: true });
    await page.context().close();
  });
});

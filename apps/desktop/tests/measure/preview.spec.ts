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

const write = (page: Page, text: string) =>
  page.evaluate(
    async ({ text, session_id }) => {
      const fake = (window as unknown as { feresaFake: FakeConnection }).feresaFake;
      const { version } = await fake.request("files.read", { session_id, path: "README.md" });
      await fake.request("files.write", { session_id, path: "README.md", text, version: version! });
    },
    { text, session_id: SESSION },
  );

async function open(text: string): Promise<Page> {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, reducedMotion: "reduce" });
  const page = await context.newPage();
  page.setDefaultTimeout(10_000);
  await page.addInitScript((session) => localStorage.setItem("feresa.session", session), SESSION);
  await page.goto(server.resolvedUrls?.local[0] ?? "");
  await write(page, text);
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

/** For all of the file to be drawn, which a slow PC is still at long after the first words of it are there. */
const allDrawn = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        let timer = setTimeout(resolve, 500);
        new MutationObserver(() => {
          clearTimeout(timer);
          timer = setTimeout(resolve, 500);
        }).observe(document.querySelector(".file-preview-text")!, { childList: true });
      }),
  );

/** How far below the top of the view the first text with `words` in it begins, which is brought there first if `isRead`. */
const topOf = (page: Page, words: string, isRead = false) =>
  page.evaluate(
    ({ words, isRead }) => {
      const box = document.querySelector(".file-preview-page")!;
      const walker = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
      while (!walker.currentNode.nodeValue?.includes(words)) if (!walker.nextNode()) throw new Error(`No ${words}`);
      const range = document.createRange();
      range.selectNodeContents(walker.currentNode);
      const top = () => range.getBoundingClientRect().top - box.getBoundingClientRect().top;
      if (isRead) box.scrollTop += top() + 5;
      return top();
    },
    { words, isRead },
  );

/** A view begins at a whole pixel of the screen, and a block need not. */
const near = (place: number) => ({ asymmetricMatch: (found: number) => Math.abs(found - place) < 2, toString: () => `about ${place}` });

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
    await page.getByRole("link", { name: "down" }).click();
    await settle(page);
    const at = await topOf(page, "Part 300");
    expect(at).toBeGreaterThanOrEqual(8);
    expect(at).toBeLessThan(20);
    await page.evaluate(() => (document.querySelector(".file-preview-page")!.scrollTop += 137));
    await settle(page);
    const before = await topOf(page, "Part 300");
    expect(before).toEqual(near(at - 137));

    await page.locator(OTHER).click();
    await page.locator(".file-preview-text").waitFor({ state: "detached" });
    await page.locator(README).click();
    await settle(page);
    expect(await topOf(page, "Part 300"), "back from another tab").toEqual(near(before));

    await write(page, text.replace("## Part 3\n", `## Part 3\n\n${"New words above. ".repeat(400)}\n`));
    await page.getByText("New words above.").first().waitFor({ state: "attached" });
    await allDrawn(page);
    expect(await topOf(page, "Part 300"), "after a change above").toEqual(near(before));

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

  const added = `${"New words. ".repeat(150)}\n\n`;
  const small = documentation(12_000);
  const large = documentation(150_000);
  const list = `# List\n\n${Array.from({ length: 200 }, (_, i) => `- Item ${i}\n`).join("")}\nWords after it.\n`;
  const code = `# Code\n\n\`\`\`ts\n${Array.from({ length: 100 }, (_, i) => `line${i}();\n`).join("")}\`\`\`\n\nWords after it.\n`;
  const quote = `# Quote\n\n${Array.from({ length: 60 }, (_, i) => `> Quoted ${i}\n`).join(">\n")}\nWords after it.\n`;
  const moreCode = "// New words.\n".repeat(20);
  it.for([
    { what: "words come in above in a small file", text: small, changed: small.replace("### More of 2\n", `${added}$&`), read: "Part 5" },
    { what: "words come in above and below", text: small, changed: small.replace(/### More of [27]\n/g, `${added}$&`), read: "Part 5" },
    { what: "a part above is gone", text: small, changed: `New words.\n\n${small.slice(small.indexOf("## Part 2\n"))}`, read: "Part 5" },
    { what: "a list gets items above", text: list, changed: list.replace("- Item 5\n", "- New words.\n- More of them\n$&"), read: "Item 90" },
    { what: "code gets lines above", text: code, changed: code.replace("line5()", `${moreCode}$&`), read: "line40" },
    { what: "code gets lines below", text: code, changed: code.replace("line95()", `${moreCode}$&`), read: "line40" },
    { what: "a quote goes on", text: quote, changed: quote.replace("> Quoted 59\n", `$&>\n> ${added.trim()}\n`), read: "Quoted 20" },
    { what: "every part of a large file changes", text: large, changed: large.replaceAll("### More of", `${added}$&`), read: "Part 60" },
  ])("stays where it was read when $what, also while its tab is behind", async ({ text, changed, read }) => {
    const page = await open(text);
    await page.locator(README).click();
    await allDrawn(page);
    await topOf(page, read, true);
    await settle(page);
    const live = await topOf(page, read);
    await write(page, changed);
    await page.getByText("New words.").first().waitFor({ state: "attached" });
    await allDrawn(page);
    expect(await topOf(page, read)).toEqual(near(live));

    await write(page, text);
    await page.getByText("New words.").first().waitFor({ state: "detached" });
    await allDrawn(page);
    await topOf(page, read, true);
    await settle(page);
    const behind = await topOf(page, read);
    await page.locator(OTHER).click();
    await page.locator(".file-preview-text").waitFor({ state: "detached" });
    await write(page, changed);
    await page.locator(README).click();
    await page.getByText("New words.").first().waitFor({ state: "attached" });
    await allDrawn(page);
    expect(await topOf(page, read), "while its tab is behind").toEqual(near(behind));
    await page.context().close();
  });

  it("stays where it was read when the file changes again while it is still being drawn", async () => {
    const text = documentation(600_000);
    const page = await open(text);
    await page.locator(README).click();
    await allDrawn(page);
    await topOf(page, "Part 100", true);
    await settle(page);
    const before = await topOf(page, "Part 100");
    const changed = text.replaceAll("### More of", `${added}$&`);
    await write(page, changed);
    // The part that is read has been made anew, and stands above the old one.
    await page.waitForFunction(() => [...document.querySelectorAll(".file-preview-text h2")].filter((one) => one.textContent === "Part 100").length === 2);
    await write(page, changed.replace("## Part 3\n", "## Part 3\n\nSecond change.\n"));
    await page.getByText("Second change.").waitFor({ state: "attached" });
    await allDrawn(page);
    expect(await page.getByRole("heading", { name: "Part 100", exact: true }).count()).toBe(1);
    expect(await topOf(page, "Part 100")).toEqual(near(before));
    await page.context().close();
  });
});

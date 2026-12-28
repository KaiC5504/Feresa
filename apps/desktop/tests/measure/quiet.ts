import { writeSync } from "node:fs";
import type { Browser } from "playwright-core";
import { expect, type TestContext } from "vitest";

// What the fixed work below takes on the PC the limits were set on, with little else running there.
const REFERENCE_MS = 25.5;
/** From here on the PC, not the window, can be what takes a time over its limit. */
const BUSY = 1.1;

const tenths = (ms: number) => Math.round(ms * 10) / 10;

export const median = (values: number[]) => {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.floor(sorted.length / 2)] ?? Number.NaN;
};

/** Fixed work of the kind the window does, with nothing of Feresa in it, on a fresh page of its own. */
export async function reference(browser: Browser, scale = 1): Promise<number> {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: scale });
  try {
    const page = await context.newPage();
    return tenths(
      await page.evaluate(async () => {
        for (let i = 0; i < 4; i++) await new Promise((resolve) => requestAnimationFrame(resolve));
        const start = performance.now();
        for (let part = 0; part < 4; part++) {
          for (let i = 0; i < 150; i++) {
            const row = document.createElement("div");
            row.style.cssText = "display: flex; gap: 8px; width: 700px";
            for (let j = 0; j < 3; j++) {
              const text = document.createElement("p");
              text.textContent = `Row ${part * 150 + i}, part ${j}: ${"some words that wrap ".repeat(1 + ((i + j) % 5))}`;
              row.append(text);
            }
            document.body.append(row);
          }
          document.body.getBoundingClientRect();
        }
        return performance.now() - start;
      }),
    );
  } finally {
    await context.close();
  }
}

/** Three in a row, for before and after what a check times: never during it, as they would slow it down. */
export async function references(browser: Browser, scale = 1): Promise<number[]> {
  return [await reference(browser, scale), await reference(browser, scale), await reference(browser, scale)];
}

export type Timed = { what: string; ms: number; limit: number };

/**
 * Fails a time over its limit, unless the fixed work timed beside it was slow as well: then the check is
 * skipped and says that the PC is busy.
 */
export function expectWithin(context: TestContext, times: Timed[], fixedWork: number[]): void {
  const over = times.filter(({ ms, limit }) => !(ms <= limit));
  if (over.length === 0) return;
  const found = over.map(({ what, ms, limit }) => `${what} took ${ms} ms (limit ${limit})`).join(", ");
  const referenceMs = median(fixedWork);
  if (referenceMs >= REFERENCE_MS * BUSY) {
    const note = `Not judged: this PC is busy or slower than the one the limits are for. ${found}, and fixed work ${referenceMs} ms instead of ${REFERENCE_MS}. Run it again on a quiet PC.`;
    // Not console.warn: Vitest keeps that to itself when a coding agent runs it.
    writeSync(2, `${note}\n`);
    context.skip(note);
  }
  expect.fail(`${found}, with the PC's fixed work at ${referenceMs} ms`);
}

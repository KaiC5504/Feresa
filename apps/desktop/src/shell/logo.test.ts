import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { logoPath } from "./logo";

const root = join(import.meta.dirname, "../../../..");
const read = (path: string) => readFileSync(join(root, path), "utf8");

describe("logo", () => {
  it("smaller_sizes_have_bolder_drawings", () => {
    expect(logoPath(16)).toBe(logoPath(20));
    expect(logoPath(24)).toBe(logoPath(36));
    expect(logoPath(40)).toBe(logoPath(4096));
    expect(new Set([16, 24, 40].map(logoPath)).size).toBe(3);
  });

  it("every_drawing_fills_the_width_and_stays_on_the_grid", () => {
    for (const size of [16, 24, 48]) {
      // The last two numbers of each command: a curve's handles may lie outside the grid.
      const ends = [...logoPath(size).matchAll(/([-\d.]+) ([-\d.]+)(?= [CLZ])/g)].map((end) => [Number(end[1]), Number(end[2])]);
      const across = ends.map(([x]) => x!);
      expect(ends.length, `${size}`).toBeGreaterThan(20);
      expect(ends.flat().filter((n) => n < 0 || n > 48), `${size}`).toEqual([]);
      expect(Math.max(...across) - Math.min(...across), `${size}`).toBeGreaterThan(45);
    }
  });

  it("the_copies_outside_the_window_are_the_same_drawing", () => {
    expect(read("docs/icon/feresa-logo.svg")).toContain(`d="${logoPath(4096)}"`);
    expect(read("ios/Shared/Look.swift")).toContain(`"${logoPath(4096)}"`);
    expect(read("crates/shell/src/browser/from_chrome/extension/popup.html")).toContain(`d="${logoPath(16)}"`);
  });
});

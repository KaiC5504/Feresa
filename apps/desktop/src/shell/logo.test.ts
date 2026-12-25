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

  it("curves_join_without_a_bend_so_the_logo_stays_smooth_at_4K", () => {
    for (const size of [16, 24, 4096]) {
      const bends: number[] = [];
      let arriving: number | undefined;
      let at: number[] = [];
      for (const [, command, rest] of logoPath(size).matchAll(/([MCLZ])([^MCLZ]*)/g)) {
        const n = rest!.trim().split(" ").map(Number);
        if (command === "C" || command === "L") {
          const leaving = Math.atan2(n[1]! - at[1]!, n[0]! - at[0]!);
          if (arriving !== undefined) {
            const turn = Math.abs(leaving - arriving) * (180 / Math.PI);
            bends.push(Math.min(turn, 360 - turn));
          }
          const [x, y] = n.slice(-2) as [number, number];
          const [fromX, fromY] = command === "C" ? [n[2]!, n[3]!] : (at as [number, number]);
          arriving = Math.atan2(y - fromY, x - fromX);
        } else arriving = undefined;
        at = n.slice(-2);
      }
      expect(bends.length, `${size}`).toBeGreaterThan(30);
      // A turn of 25 degrees or more is a drawn corner.
      expect(bends.filter((turn) => turn > 0.15 && turn < 25), `${size}`).toEqual([]);
    }
  });

  it("the_copies_outside_the_window_are_the_same_drawing", () => {
    expect(read("docs/icon/feresa-logo.svg")).toContain(`d="${logoPath(4096)}"`);
    expect(read("ios/Shared/Look.swift")).toContain(`"${logoPath(4096)}"`);
    expect(read("crates/shell/src/browser/from_chrome/extension/popup.html")).toContain(`d="${logoPath(16)}"`);
  });

  it("the_iphone_icon_has_no_alpha_channel_which_the_app_store_refuses", () => {
    const icon = readFileSync(join(root, "ios/App/Assets.xcassets/AppIcon.appiconset/icon.png"));
    expect([icon.readUInt32BE(16), icon.readUInt32BE(20)]).toEqual([1024, 1024]);
    // The PNG header's colour type: 2 is RGB, 6 has alpha.
    expect(icon[25]).toBe(2);
  });
});

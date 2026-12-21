import { describe, expect, it } from "vitest";
import { finPaths } from "./fin";

const numbers = (path: string) => path.match(/-?\d+(\.\d+)?/g)!.map(Number);

describe("fin", () => {
  it("the_fin_matches_the_master_drawing_at_48_px", () => {
    const { fin, line } = finPaths(48);
    expect(fin.startsWith("M38.84 30 C")).toBe(true);
    expect(fin.endsWith("11.31 30 Z")).toBe(true);
    expect(line).toBe("M3 39 L 9 36 L 39 36 L 45 39 L 39 42 L 9 42 Z");
  });

  it("the_flat_edges_land_on_whole_pixels_at_every_size", () => {
    for (let size = 16; size <= 96; size++) {
      const { fin, line } = finPaths(size);
      const base = numbers(fin)[1]!;
      const edges = numbers(line);
      const [top, bottom] = [edges[3]!, edges[11]!];
      expect(Number.isInteger(base), `${size}`).toBe(true);
      expect(Number.isInteger(top) && Number.isInteger(bottom), `${size}`).toBe(true);
      expect(top - base, `${size}: a gap between fin and water`).toBeGreaterThanOrEqual(1);
      expect(bottom).toBeLessThanOrEqual(size);
    }
  });
});

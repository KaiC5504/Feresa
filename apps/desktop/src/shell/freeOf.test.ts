import { expect, test } from "vitest";
import { freeOf } from "./freeOf";

const area = { x: 100, y: 50, width: 800, height: 600 };

test("a page with nothing over it keeps its area", () => {
  expect(freeOf(area, [])).toEqual(area);
});

test("what is left is the largest part that no surface covers", () => {
  expect(freeOf(area, [{ x: 700, y: 40, width: 180, height: 300 }])).toEqual({ x: 100, y: 50, width: 600, height: 600 });
  expect(freeOf(area, [{ x: 120, y: 60, width: 760, height: 40 }])).toEqual({ x: 100, y: 100, width: 800, height: 550 });
  const both = freeOf(area, [
    { x: 100, y: 50, width: 100, height: 100 },
    { x: 800, y: 550, width: 100, height: 100 },
  ]);
  expect(both.width * both.height).toBe(0);
});

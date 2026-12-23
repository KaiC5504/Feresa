import type { Rect } from "../browser/shell";

/** The largest part of `area` beside, above or below all of `holes`. */
export function freeOf({ x, y, width, height }: Rect, holes: Rect[]): Rect {
  if (holes.length === 0) return { x, y, width, height };
  const [left, top] = [Math.max(x, Math.min(...holes.map((hole) => hole.x))), Math.max(y, Math.min(...holes.map((hole) => hole.y)))];
  const right = Math.min(x + width, Math.max(...holes.map((hole) => hole.x + hole.width)));
  const bottom = Math.min(y + height, Math.max(...holes.map((hole) => hole.y + hole.height)));
  const parts = [
    { x, y, width: left - x, height },
    { x: right, y, width: x + width - right, height },
    { x, y, width, height: top - y },
    { x, y: bottom, width, height: y + height - bottom },
  ];
  const size = (part: Rect) => Math.max(0, part.width) * Math.max(0, part.height);
  return parts.reduce((best, part) => (size(part) > size(best) ? part : best));
}

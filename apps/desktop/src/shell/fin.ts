// The fin and its straight water line, drawn on a 48-unit grid and redrawn for one pixel size so
// its flat edges land on whole pixels. The sidebar mark and every icon file are this drawing.

type Point = [number, number];
type Cubic = [Point, Point, Point, Point];

const LEADING: Cubic = [[41.8, 36.7], [37.3, 26.2], [30.6, 9.5], [12.1, 7.7]];
const TRAILING: Cubic = [[12.1, 7.7], [17.4, 11.4], [19, 24.8], [5.1, 36.7]];
const GRID = 48;

const lerp = (a: Point, b: Point, t: number): Point => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];

function split(c: Cubic, t: number): [Cubic, Cubic] {
  const a = lerp(c[0], c[1], t), b = lerp(c[1], c[2], t), d = lerp(c[2], c[3], t);
  const e = lerp(a, b, t), f = lerp(b, d, t), m = lerp(e, f, t);
  return [[c[0], a, e, m], [m, f, d, c[3]]];
}

function yAt(c: Cubic, t: number): number {
  const s = 1 - t;
  return s ** 3 * c[0][1] + 3 * s * s * t * c[1][1] + 3 * s * t * t * c[2][1] + t ** 3 * c[3][1];
}

/** Where a curve that only rises or only falls crosses the height y. */
function crossing(c: Cubic, y: number): number {
  const falling = yAt(c, 0) > yAt(c, 1);
  let low = 0, high = 1;
  for (let i = 0; i < 50; i++) {
    const mid = (low + high) / 2;
    if (yAt(c, mid) > y === falling) low = mid;
    else high = mid;
  }
  return (low + high) / 2;
}

export function finPaths(size: number): { fin: string; line: string } {
  const unit = size / GRID;
  const px = (v: number) => +(v * unit).toFixed(2);
  const pt = (p: Point) => `${px(p[0])} ${px(p[1])}`;
  const thick = Math.max(1, Math.round(6 * unit));
  const base = Math.round(30 * unit);
  const top = Math.max(base + thick, Math.round(36 * unit));
  const bottom = top + thick;

  const cut = base / unit;
  const lead = split(LEADING, crossing(LEADING, cut))[1];
  const trail = split(TRAILING, crossing(TRAILING, cut))[0];
  const fin = `M${px(lead[0][0])} ${base} C ${pt(lead[1])}, ${pt(lead[2])}, ${pt(lead[3])} C ${pt(trail[1])}, ${pt(trail[2])}, ${px(trail[3][0])} ${base} Z`;

  const mid = (top + bottom) / 2;
  const line = `M${px(3)} ${mid} L ${px(9)} ${top} L ${px(39)} ${top} L ${px(45)} ${mid} L ${px(39)} ${bottom} L ${px(9)} ${bottom} Z`;
  return { fin, line };
}

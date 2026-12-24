/** The dust of the New pill: grains that fly in and pack into it, drift off its edge, and blow away. */

export const GOING_MS = 1300;
const COMING_S = 1.9;
/** The canvas, in CSS pixels; the pill starts at its left, `TOP` under its upper edge. */
export const DUST = { width: 340, height: 54 };
const TOP = 14;
const MID = TOP + 13;
/** Where the pill ends. */
const END = 60;
/** Drifting dust is slow, so a picture this often is as smooth and costs a fraction. */
const DRIFT_FRAME_MS = 32;

type Grain = { x: number; y: number; phase: number; far: number; sway: number; r: number };

const clamp = (n: number) => Math.max(0, Math.min(1, n));
const smooth = (n: number) => clamp(n) ** 2 * (3 - 2 * clamp(n));

function field() {
  let seed = 77;
  const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  const grain = (from: number, make: () => Pick<Grain, "far" | "sway" | "r">): Grain => {
    let x: number;
    let y: number;
    do {
      x = from + random() * (END - from);
      y = 2 + random() * 22;
    } while (x <= 2 || Math.hypot(x - Math.max(13, Math.min(END - 11, x)), y - 13) > 11);
    return { x, y: y + TOP, phase: random(), ...make() };
  };
  const many = <T>(length: number, make: () => T) => Array.from({ length }, make);
  return {
    body: many(420, () =>
      grain(2, () => ({ far: 60 + random() * 230, sway: (random() - 0.5) * 38, r: 0.5 + random() * 0.95 })),
    ),
    edge: many(240, () => ({
      ...grain(43, () => ({ far: 40 + random() ** 1.6 * 230, sway: (random() - 0.5) * 52, r: 0.45 + random() * 1.05 })),
      period: 3.2 + random() * 4,
    })),
    holes: many(44, () => {
      const t = random() ** 0.7;
      return { x: 45 + t * 17, y: TOP + 1 + random() * 24, r: 0.8 + t * 2.3 };
    }),
    rough: many(23, () => (random() - 0.5) * 13),
  };
}
let grains: ReturnType<typeof field> | undefined;
const dust = () => (grains ??= field());

let solid: { scale: number; image: HTMLCanvasElement } | undefined;
/** The pill itself, its right side eaten into by dust. */
function pill(scale: number): HTMLCanvasElement {
  if (solid?.scale === scale) return solid.image;
  const image = document.createElement("canvas");
  image.width = DUST.width * scale;
  image.height = DUST.height * scale;
  const pen = image.getContext("2d")!;
  pen.scale(scale, scale);
  pen.fillStyle = "#fff";
  pen.beginPath();
  pen.roundRect(2, TOP + 2, END - 2, 22, 11);
  pen.fill();
  pen.globalCompositeOperation = "destination-out";
  for (const hole of dust().holes) {
    pen.beginPath();
    pen.arc(hole.x, hole.y, hole.r, 0, 7);
    pen.fill();
  }
  solid = { scale, image };
  return image;
}

/** Draws the pill `t` seconds after it began to arrive; `gone` counts from 0 to 1 as it blows away. */
function paint(pen: CanvasRenderingContext2D, word: HTMLElement, scale: number, t: number, gone: number) {
  const whole = gone > 0 ? 1 - gone : smooth(t / COMING_S) * 0.35 + clamp(t / COMING_S) * 0.65;
  /** How far from the left it is packed. */
  const front = (END * (whole * 1.6 - 1)) / 0.6;
  const { body, edge, rough } = dust();
  pen.setTransform(scale, 0, 0, scale, 0, 0);
  pen.clearRect(0, 0, DUST.width, DUST.height);
  pen.fillStyle = "#fff";
  const dot = (x: number, y: number, r: number, alpha: number) => {
    pen.globalAlpha = clamp(alpha);
    pen.beginPath();
    pen.arc(x, y, r, 0, 7);
    pen.fill();
  };
  if (front > -7) {
    pen.save();
    pen.globalAlpha = 1;
    if (whole < 1) {
      pen.beginPath();
      pen.moveTo(0, TOP + 1);
      rough.forEach((n, i) => pen.lineTo(Math.max(0, front - 5 + n), TOP + 1 + i * 1.1));
      pen.lineTo(0, TOP + 26);
      pen.clip();
    }
    pen.drawImage(pill(scale), 0, 0, DUST.width, DUST.height);
    pen.restore();
  }
  if (whole < 1) {
    for (const g of body) {
      const landed = clamp(whole * 1.6 - (g.x / END) * 0.6);
      if (landed <= 0 || (landed >= 1 && g.x < front - 14)) continue;
      const k = (1 - landed) ** 2.4;
      const sway = Math.sin(g.phase * 6.3 + k * 6) * g.sway * k * (1 - k) * 2.6;
      dot(g.x + g.far * k, MID + (g.y - MID) * (1 - k * 0.7) + sway, g.r * (1 - k * 0.45), landed * 5);
    }
  }
  for (const g of edge) {
    const cycle = (t / g.period + g.phase) % 1;
    const f = Math.max(0, (cycle - 0.4) / 0.6);
    const there = f > 0 ? smooth((whole - 0.5) / 0.35) : clamp((front - g.x + 8) / 8);
    if (there === 0) continue;
    const sway = Math.sin(g.phase * 20 + f * 6.5) * g.sway * f * (1 - f) * 2;
    const alpha = there * Math.min(cycle / 0.07, 1) * (1 - f) ** 0.75;
    dot(g.x + g.far * f ** 1.5, MID + (g.y - MID) * (1 - f * 0.75) + sway, g.r * (1 - f * 0.5), alpha);
  }
  word.style.clipPath = whole < 1 ? `inset(0 ${Math.max(0, END - front)}px 0 0)` : "";
}

type Pill = {
  canvas: HTMLCanvasElement;
  pen: CanvasRenderingContext2D;
  word: HTMLElement;
  began: number;
  left?: number;
  drawn: number;
  inView: boolean;
  watched: () => boolean;
};
const pills = new Map<Element, Pill>();
let frame: number | undefined;
let timer: ReturnType<typeof setTimeout> | undefined;
let sight: IntersectionObserver | undefined;

const moving = (one: Pill, now: number) => one.left !== undefined || now - one.began < COMING_S * 1000;

function draw(one: Pill, now: number) {
  const scale = Math.max(1, devicePixelRatio);
  if (one.canvas.width !== Math.round(DUST.width * scale)) {
    one.canvas.width = Math.round(DUST.width * scale);
    one.canvas.height = Math.round(DUST.height * scale);
  }
  one.drawn = now;
  paint(one.pen, one.word, scale, (now - one.began) / 1000, one.left === undefined ? 0 : clamp((now - one.left) / GOING_MS));
}

function tick(now: number) {
  frame = undefined;
  let moves = false;
  let drifts = false;
  for (const one of pills.values()) {
    if (!one.inView) continue;
    if (moving(one, now)) moves = true;
    // Dust that only drifts rests while the owner is not there to see it.
    else if (one.watched()) drifts = true;
    else continue;
    draw(one, now);
  }
  if (moves) run();
  else if (drifts) timer = setTimeout(run, DRIFT_FRAME_MS);
}

function run() {
  clearTimeout(timer);
  frame ??= requestAnimationFrame(tick);
}

/** How long a pill that is not to move has been there. */
const SETTLED_MS = 20_000;
const RESTING = { leave() {}, wake() {}, stop() {} };

/**
 * Keeps the pill on `canvas` drawn until the returned `stop`. A pill that `arrives` is made of dust
 * first. Its dust rests while it is not `watched`, until `wake`.
 */
export function showDust(
  canvas: HTMLCanvasElement,
  word: HTMLElement,
  { arrives, still, watched }: { arrives: boolean; still: boolean; watched: () => boolean },
) {
  const pen = canvas.getContext("2d");
  if (!pen) return RESTING;
  const now = performance.now();
  const one: Pill = { canvas, pen, word, began: arrives && !still ? now : now - SETTLED_MS, drawn: 0, inView: true, watched };
  draw(one, now);
  if (still) return RESTING;
  pills.set(canvas, one);
  sight ??= new IntersectionObserver((entries) => {
    for (const entry of entries) {
      const found = pills.get(entry.target);
      if (found !== undefined) found.inView = entry.isIntersecting;
    }
    run();
  });
  sight.observe(canvas);
  run();
  return {
    leave() {
      one.left = performance.now();
      run();
    },
    wake: run,
    stop() {
      sight?.unobserve(canvas);
      pills.delete(canvas);
    },
  };
}

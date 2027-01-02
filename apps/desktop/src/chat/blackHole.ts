/** The black hole of a compaction: the chat's lines bend, stretch and fall into it, and it ends as the mark of the finished line. */

/** As high as `.compact-live` in CompactCard.css. */
const HEIGHT = 62;
const MID = HEIGHT / 2;
/** How far the canvas reaches past its row, for the glow; as `.compact-sky` in CompactCard.css. */
const BLEED = { x: 22, y: 18 };
/** The canvas of the mark, as `.compact-mark canvas` in CompactCard.css. */
const MARK = 32;
const MARK_R = 3.1;
/** Where the mark's middle is, from the row's left. */
const MARK_X = 8;
/** Every mark is one still picture, and the live hole comes to rest as it. */
const MARK_SECONDS = 1;

/** Once it is over: first the rest falls in, then the hole collapses and its light flies to the line's mark. */
export const FALL_MS = 700;
export const COLLAPSE_MS = 950;

/** How far the lines drift in a second, and how wide the field of them is before it comes round again. */
const DRIFT = 13;
const SPAN = 1100;
const ROWS = 7;
const ROW_GAP = 7.2;
const TILT = -0.16;
const WHOLE = Math.PI * 2;

type Pen = CanvasRenderingContext2D;

const clamp = (n: number) => Math.max(0, Math.min(1, n));
export const smooth = (n: number) => clamp(n) ** 2 * (3 - 2 * clamp(n));
const out = (n: number) => 1 - (1 - clamp(n)) ** 3;
const mix = (a: number, b: number, k: number) => a + (b - a) * k;
const white = (alpha: number) => `rgb(255 255 255 / ${clamp(alpha)})`;
const frost = (alpha: number) => `rgb(194 228 255 / ${clamp(alpha)})`;

/** Rows of words, as a chat looks from afar. */
function field() {
  let seed = 23;
  const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  const words: { row: number; from: number; length: number; tone: number }[] = [];
  for (let row = 0; row < ROWS; row++) {
    let from = random() * 12;
    while (from < SPAN) {
      const length = 5 + random() ** 1.5 * 24;
      words.push({ row, from, length, tone: random() });
      from += length + (random() < 0.13 ? 16 + random() * 26 : 4);
    }
  }
  return words;
}
let words: ReturnType<typeof field> | undefined;

function glow(pen: Pen, x: number, y: number, r: number, alpha: number) {
  const light = pen.createRadialGradient(x, y, 0, x, y, r);
  light.addColorStop(0, frost(alpha));
  light.addColorStop(0.4, frost(alpha * 0.35));
  light.addColorStop(1, frost(0));
  pen.fillStyle = light;
  pen.fillRect(x - r, y - r, r * 2, r * 2);
}

function hole(pen: Pen, x: number, y: number, r: number, seconds: number, power: number) {
  if (r < 0.3) return;
  glow(pen, x, y, r * 4.4, 0.36 * power);
  const disc = (front: boolean) => {
    const start = front ? 0 : Math.PI;
    pen.save();
    pen.translate(x, y);
    pen.rotate(TILT);
    for (let i = 0; i < 7; i++) {
      const wide = r * (1.5 + i * 0.24);
      const alpha = power * (0.95 - i * 0.12);
      // Brighter on the side that turns toward the reader, as around a real one.
      const light = pen.createLinearGradient(-wide, 0, wide, 0);
      light.addColorStop(0, white(alpha));
      light.addColorStop(0.45, frost(alpha * 0.8));
      light.addColorStop(1, `rgb(112 150 184 / ${alpha * 0.55})`);
      pen.strokeStyle = light;
      pen.lineWidth = r * 0.15;
      pen.beginPath();
      pen.ellipse(0, 0, wide, wide * 0.2, 0, start, start + Math.PI);
      pen.stroke();
      const turn = (seconds * (3.4 - i * 0.3) + i * 2.1) % WHOLE;
      if (front !== turn < Math.PI) continue;
      pen.strokeStyle = white(power * 0.9);
      pen.lineWidth = r * 0.1;
      pen.beginPath();
      pen.ellipse(0, 0, wide, wide * 0.2, 0, turn, Math.min(turn + 0.7, start + Math.PI));
      pen.stroke();
    }
    pen.restore();
  };
  const ring = (far: number, width: number, colour: string | CanvasGradient) => {
    pen.strokeStyle = colour;
    pen.lineWidth = width;
    pen.beginPath();
    pen.arc(x, y, far, 0, WHOLE);
    pen.stroke();
  };
  disc(false);
  for (const [far, width, alpha] of [
    [1.42, 0.13, 0.3],
    [1.25, 0.16, 0.55],
  ] as const) {
    const light = pen.createLinearGradient(0, y - r * far, 0, y + r * far);
    light.addColorStop(0, white(alpha * power));
    light.addColorStop(0.55, frost(alpha * 0.35 * power));
    light.addColorStop(1, frost(alpha * 0.6 * power));
    ring(r * far, r * width, light);
  }
  pen.fillStyle = "#060708";
  pen.beginPath();
  pen.arc(x, y, r * 1.1, 0, WHOLE);
  pen.fill();
  ring(r * 1.1, Math.max(0.7, r * 0.09), white(0.95 * power));
  disc(true);
}

/** The lines still to fall, up to `tail` from the hole at `at`. */
function fall(pen: Pen, at: number, room: number, { seconds, share, came }: Scene) {
  const tail = room * (1 - share * 1.02);
  /** From here on the hole bends them. */
  const pull = 96 + 70 * share;
  words ??= field();
  pen.lineCap = "round";
  for (const { row, from, length, tone } of words) {
    const away = (((from - seconds * DRIFT - share * 420) % SPAN) + SPAN) % SPAN;
    const seen = clamp((tail - away) / 46) * clamp((out(came) * 1.5 - away / room) * 3);
    if (seen <= 0) continue;
    const off = (row - (ROWS - 1) / 2) * ROW_GAP;
    const steps = away < 130 ? 9 : 2;
    pen.beginPath();
    for (let i = 0; i <= steps; i++) {
      const flat = Math.min(tail, away + (length * i) / steps);
      const far = flat < pull ? pull * (flat / pull) ** 1.75 : flat;
      const dx = -Math.max(far, 0.5);
      const dy = off * mix(0.12, 1, clamp(far / pull) ** 0.62);
      const reach = Math.hypot(dx, dy);
      const turn = 2.6 * (14 / (reach + 7)) ** 2;
      const x = at + dx * Math.cos(turn) - dy * Math.sin(turn);
      const y = MID + (dx * Math.sin(turn) + dy * Math.cos(turn)) * mix(0.55, 1, clamp(reach / 40));
      if (i === 0) pen.moveTo(x, y);
      else pen.lineTo(x, y);
    }
    const close = clamp(1 - away / 170);
    pen.lineWidth = mix(2.2, 1.1, close);
    pen.strokeStyle =
      tone > 0.85 || close > 0.45
        ? frost((0.35 + 0.55 * close + tone * 0.1) * seen)
        : white((0.13 + tone * 0.25 + close * 0.35) * seen);
    pen.stroke();
  }
  pen.lineCap = "butt";
}

/** The hole at `at` falls into itself, sends out a ring, and its light flies to where the mark comes up. */
function collapse(pen: Pen, at: number, r: number, seconds: number, end: number) {
  const fallen = smooth(end / 0.2);
  const flown = smooth((end - 0.2) / 0.62);
  const born = smooth((end - 0.8) / 0.2);
  const x = mix(at, MARK_X, flown);
  const speed = Math.sin(flown * Math.PI);
  if (fallen < 1) hole(pen, at, MID, r * (1 - fallen), seconds, 1);
  const wave = clamp((end - 0.14) / 0.4);
  if (wave > 0 && wave < 1) {
    pen.strokeStyle = frost(0.8 * (1 - wave));
    pen.lineWidth = 2.5 * (1 - wave) + 0.4;
    pen.beginPath();
    pen.ellipse(at, MID, 74 * out(wave), 27 * out(wave), TILT, 0, WHOLE);
    pen.stroke();
  }
  if (speed > 0.02) {
    const trail = pen.createLinearGradient(x, 0, x + 200 * speed, 0);
    trail.addColorStop(0, frost(speed));
    trail.addColorStop(1, frost(0));
    pen.fillStyle = trail;
    pen.beginPath();
    pen.moveTo(x, MID - 2.6);
    pen.lineTo(x + 200 * speed, MID);
    pen.lineTo(x, MID + 2.6);
    pen.fill();
  }
  if (born < 1) {
    glow(pen, x, MID, 32, 0.7 * fallen * (1 - born));
    pen.fillStyle = white(fallen * (1 - born));
    pen.beginPath();
    pen.arc(x, MID, 2.6, 0, WHOLE);
    pen.fill();
  }
  if (born > 0) hole(pen, MARK_X, MID, MARK_R * born, MARK_SECONDS, 1);
}

/** The pen of `canvas`, cleared, in CSS pixels from its top left; none where nothing can be drawn. */
function fresh(canvas: HTMLCanvasElement, width: number, height: number): Pen | undefined {
  const pen = canvas.getContext("2d");
  if (!pen || width === 0) return undefined;
  const scale = Math.max(1, devicePixelRatio);
  if (canvas.width !== Math.round(width * scale) || canvas.height !== Math.round(height * scale)) {
    canvas.width = Math.round(width * scale);
    canvas.height = Math.round(height * scale);
  }
  pen.setTransform(scale, 0, 0, scale, 0, 0);
  pen.clearRect(0, 0, width, height);
  return pen;
}

export type Scene = {
  /** Where the words beside it end, from the row's left. */
  left: number;
  /** What the lines and the disc turn by. */
  seconds: number;
  /** How much has fallen in, from 0 to 1. */
  share: number;
  /** From 0 to 1 as it first comes up. */
  came: number;
  /** From 0 to 1 as it collapses into the mark. */
  end: number;
};

export function drawHole(canvas: HTMLCanvasElement, scene: Scene) {
  const width = canvas.clientWidth;
  const pen = fresh(canvas, width, HEIGHT + 2 * BLEED.y);
  if (!pen) return;
  pen.translate(BLEED.x, BLEED.y);
  const at = width - 2 * BLEED.x - 46;
  const r = (3 + 9.5 * scene.share ** 0.7) * out(scene.came);
  if (scene.end > 0) return collapse(pen, at, r, scene.seconds, scene.end);
  const room = at - scene.left;
  if (room > 0) fall(pen, at, room, scene);
  hole(pen, at, MID, r * (1 + 0.025 * Math.sin(scene.seconds * 3)), scene.seconds, out(scene.came));
}

/** The small hole before a finished line. */
export function drawMark(canvas: HTMLCanvasElement) {
  const pen = fresh(canvas, MARK, MARK);
  if (pen) hole(pen, MARK / 2, MARK / 2, MARK_R, MARK_SECONDS, 1);
}

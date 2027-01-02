/** The dust of the bar for a merge and what follows it: a white tide that fills the bar while its grains build the planet at the end. */

/** As high as `.landing-row` in LandingBar.css. */
const HEIGHT = 42;
const MID = HEIGHT / 2;
/** From the bar's right end to the planet's middle. */
const PLANET_IN = 31;
const PLANET = { scale: 1.22, r: 10.4 };
const FRAME_MS = 32;
/** How fast the tide follows a jump in the share. */
const FOLLOW_MS = 260;

const FROST = "rgb(194, 228, 255)";
const LIGHT = { bright: "#fff", dim: FROST };
/** The dust of what still has to come. */
const TONES = { plain: "#fff", again: "#ffca16", failed: "#ff9592" };
export type Tone = keyof typeof TONES;
const INK = { bright: "rgb(23, 27, 33)", dim: "rgb(58, 74, 92)" };

const clamp = (n: number) => Math.max(0, Math.min(1, n));
const smooth = (n: number) => clamp(n) ** 2 * (3 - 2 * clamp(n));

function field() {
  let seed = 77;
  const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  const many = <T>(length: number, make: (i: number) => T) => Array.from({ length }, (_, i) => make(i));
  return {
    globe: many(560, (i) => {
      const y = 1 - (2 * (i + 0.5)) / 560;
      const round = Math.sqrt(1 - y * y);
      const turn = i * 2.39996;
      return { x: Math.cos(turn) * round, y, z: Math.sin(turn) * round, lands: clamp(((y + 1) / 2) * 0.3 + random() * 0.7) };
    }),
    ring: many(330, () => ({
      turn: random() * Math.PI * 2,
      far: 13.2 + random() * 5,
      r: 0.35 + random() * 0.5,
      lands: random(),
      speed: 0.5 + random() * 0.35,
    })),
    spray: many(520, () => ({
      y: random() * HEIGHT,
      phase: random(),
      far: 16 + random() ** 1.8 * 190,
      sway: (random() - 0.5) * 34,
      r: 0.45 + random() * 1.05,
      period: 1.7 + random() * 2.8,
    })),
    river: many(210, () => ({
      y: (random() - 0.5) * 36,
      phase: random(),
      r: 0.4 + random() * 0.7,
      period: 3 + random() * 3,
      sway: (random() - 0.5) * 26,
    })),
    rough: many(43, () => (random() - 0.5) * 13),
    holes: many(64, () => ({ x: random() ** 2 * 34, y: random() * HEIGHT, r: 0.6 + random() * 1.5 })),
  };
}
let grains: ReturnType<typeof field> | undefined;
const dust = () => (grains ??= field());

type Pen = CanvasRenderingContext2D;

function dot(pen: Pen, x: number, y: number, r: number, alpha: number, colour: string) {
  if (alpha <= 0.01) return;
  pen.globalAlpha = Math.min(1, alpha);
  pen.fillStyle = colour;
  pen.beginPath();
  pen.arc(x, y, r, 0, 7);
  pen.fill();
}

/** The planet around 0, 0, `built` from 0 to 1; `ink` is for on the white. */
function planet(pen: Pen, built: number, t: number, ink: boolean) {
  const { globe, ring } = dust();
  const { bright, dim } = ink ? INK : LIGHT;
  const half = (front: boolean) => {
    for (const g of ring) {
      if (g.lands < built * 0.3) continue;
      const turn = g.turn + t * g.speed;
      const depth = Math.sin(turn) * g.far;
      if (depth > 0 !== front) continue;
      const x = Math.cos(turn) * g.far;
      const y = depth * 0.3;
      const alpha = front ? (ink ? 1 : 0.85) : ink ? 0.6 : 0.38;
      const r = g.r * (ink ? 1.1 : 1);
      dot(pen, x * TILT.cos - y * TILT.sin, x * TILT.sin + y * TILT.cos, r, alpha, g.lands > 0.6 ? bright : dim);
    }
  };
  half(false);
  if (built > 0.02) {
    let body: string | CanvasGradient = "#171b20";
    if (ink) {
      body = pen.createRadialGradient(-3.5, -4, 1, 0, 0, PLANET.r);
      body.addColorStop(0, "#fff");
      body.addColorStop(0.55, "#dfe7ef");
      body.addColorStop(1, "#8fa0b3");
    }
    pen.globalAlpha = 0.9 * smooth(built * 1.6);
    pen.fillStyle = body;
    pen.beginPath();
    pen.arc(0, 0, PLANET.r, 0, 7);
    pen.fill();
  }
  const cos = Math.cos(t * 0.5);
  const sin = Math.sin(t * 0.5);
  for (const g of globe) {
    const landed = smooth((built * 1.1 - g.lands) / 0.1);
    const z = g.z * cos - g.x * sin;
    if (landed <= 0 || z < 0) continue;
    const x = g.x * cos + g.z * sin;
    const band = 0.72 + 0.28 * Math.sin(g.y * 9 + 1.2 * Math.sin(g.y * 4 + Math.atan2(g.z, g.x) * 2));
    const light = clamp(x * -0.55 + g.y * -0.6 + z * 0.58);
    const far = PLANET.r * (1 + (1 - landed) * 0.7);
    if (ink) {
      const shade = 0.06 + (1 - light) ** 1.5 * 0.95;
      dot(pen, x * far, g.y * far, 0.3 + (1 - light) * 0.42, landed * shade * band, light < 0.35 ? bright : dim);
    } else {
      dot(pen, x * far, g.y * far, 0.34 + light * 0.52, landed * (0.1 + light * 1.05) * band, light > 0.55 ? bright : dim);
    }
  }
  half(true);
}
const TILT = { cos: Math.cos(-0.35), sin: Math.sin(-0.35) };

/** Where the words stand: one from the left up to `title`, the others from `time` to `end`. */
export type Words = { title: number; time: number; end: number };

/** `share` is how much of the bar is white, `undefined` while that is not known. Until some of it is, the dust only `flows`; once it has failed it falls. */
function paint(pen: Pen, width: number, share: number | undefined, flows: boolean, t: number, words: Words, tone: Tone) {
  const { spray, river, rough, holes } = dust();
  const end = width - PLANET_IN;
  const colour = TONES[tone];
  const falls = tone === "failed";
  const white = share !== undefined && share > 0;
  /** How far from the left the white is. */
  const front = share === undefined ? 0 : share >= 1 ? width + 90 : share * (width + 4);
  const edge = front - 5;
  /** Dust is thin where it would fly through the words. */
  const calm = (x: number, y: number) =>
    Math.abs(y - MID) < 8.5 && (x < words.title || (x > words.time && x < words.end)) ? 0.12 : 1;

  if (!white && flows) {
    for (const g of river) {
      const way = (t / g.period / 2.5 + g.phase) % 1;
      const x = way * end;
      const y = MID + g.y * (1 - way * 0.8) + Math.sin(way * 7 + g.phase * 9) * 3;
      dot(pen, x, y, g.r, calm(x, y) * 0.5 * Math.sin(way * Math.PI), colour);
    }
  }
  if (white) {
    pen.globalAlpha = 1;
    pen.fillStyle = "#fff";
    pen.beginPath();
    pen.moveTo(-1, -1);
    rough.forEach((n, i) => pen.lineTo(Math.max(0, edge + n * Math.min(1, front / 30)), i * 1.02));
    pen.lineTo(-1, HEIGHT + 1);
    pen.fill();
    pen.globalCompositeOperation = "destination-out";
    for (const h of holes) {
      const x = front - h.x - 3;
      if (x > 3 && calm(x, h.y) === 1) dot(pen, x, h.y, h.r * (1 - h.x / 90), 1, "#000");
    }
    pen.globalCompositeOperation = "source-over";
    if (front < width) {
      for (const g of spray) {
        const cycle = (t / g.period + g.phase) % 1;
        const way = Math.max(0, (cycle - 0.2) / 0.8);
        const far = Math.min(g.far, Math.max(end - front, 26));
        const x = front - 7 + g.phase * 9 + far * way ** 1.35;
        const y = (falls ? way * way * 30 : 0) + MID + (g.y - MID) * (1 - way * 0.55) + Math.sin(g.phase * 20 + way * 6) * g.sway * way * (1 - way);
        const alpha = Math.min(cycle / 0.07, 1) * (1 - way) ** 0.95 * Math.min(1, front / 24);
        dot(pen, x, y, g.r * (1 - way * 0.4), calm(x, y) * alpha, colour);
      }
    }
    if (front < end - 20 && !falls) {
      for (const g of river) {
        const cycle = (t / g.period + g.phase) % 1;
        const way = smooth(cycle);
        const x = front + (end - front) * way;
        const y = MID + g.y * (1 - smooth((way - 0.82) / 0.18)) + Math.sin(g.phase * 9 + cycle * 8) * g.sway * 0.15 * (1 - way);
        dot(pen, x, y, g.r, calm(x, y) * (0.16 + 0.6 * cycle ** 3) * Math.min(1, cycle / 0.1), colour);
      }
    }
  }

  const built = clamp((share ?? 0) / 0.93);
  const globe = (from: number, to: number, ink: boolean) => {
    if (to <= from) return;
    pen.save();
    pen.beginPath();
    pen.rect(from, 0, to - from, HEIGHT);
    pen.clip();
    if (!ink) {
      const glow = pen.createRadialGradient(end, MID, 0, end, MID, 24);
      const strength = 0.1 + 0.2 * built;
      glow.addColorStop(0, `rgb(255 255 255 / ${strength})`);
      glow.addColorStop(0.25, `rgb(194 228 255 / ${strength * 0.55})`);
      glow.addColorStop(1, "rgb(194 228 255 / 0)");
      pen.globalAlpha = 1;
      pen.fillStyle = glow;
      pen.fillRect(end - 24, 0, 48, HEIGHT);
    }
    pen.translate(end, MID);
    pen.scale(PLANET.scale, PLANET.scale);
    planet(pen, built, t, ink);
    pen.restore();
  };
  globe(white ? Math.max(0, edge) : 0, width, false);
  if (white && edge > end - 30) globe(0, Math.min(width, edge), true);
}

type Look = {
  /** From 0 to 1, asked again for every picture. */
  share: () => number | undefined;
  flows: () => boolean;
  tone: () => Tone;
  words: () => Words;
  watched: () => boolean;
  still: boolean;
  /** Told with every picture how far from the left the white is. */
  reached?: (front: number) => void;
};

/**
 * Keeps the tide on `canvas` drawn until the returned `stop`. Its dust rests while it is not
 * `watched`; `wake` draws it in any case, and lets the dust move again if it may.
 */
export function showTide(canvas: HTMLCanvasElement, look: Look) {
  const pen = canvas.getContext("2d");
  if (!pen) return { wake() {}, stop() {} };
  let frame: number | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let inView = true;
  let at: number | undefined;
  let drawn = 0;

  /** Answers whether the tide still follows a jump. */
  function draw(now: number): boolean {
    const width = canvas.clientWidth;
    if (width === 0) return false;
    const scale = Math.max(1, devicePixelRatio);
    if (canvas.width !== Math.round(width * scale) || canvas.height !== Math.round(HEIGHT * scale)) {
      canvas.width = Math.round(width * scale);
      canvas.height = Math.round(HEIGHT * scale);
    }
    const goal = look.share();
    if (goal === undefined || at === undefined || look.still || Math.abs(goal - at) < 0.002) at = goal;
    else at += (goal - at) * (1 - Math.exp((drawn - now) / FOLLOW_MS));
    drawn = now;
    pen!.setTransform(scale, 0, 0, scale, 0, 0);
    pen!.clearRect(0, 0, width, HEIGHT);
    paint(pen!, width, at, look.flows(), look.still ? 3 : now / 1000, look.words(), look.tone());
    look.reached?.((at ?? 0) * width);
    return at !== goal;
  }

  function tick(now: number) {
    frame = undefined;
    if (!inView) return;
    const follows = draw(now);
    if (follows || (!look.still && look.watched())) timer = setTimeout(wake, FRAME_MS);
  }
  function wake() {
    clearTimeout(timer);
    frame ??= requestAnimationFrame(tick);
  }

  const sight = new IntersectionObserver((entries) => {
    inView = entries.at(-1)!.isIntersecting;
    if (inView) wake();
  });
  sight.observe(canvas);
  const size = new ResizeObserver(wake);
  size.observe(canvas);
  wake();
  return {
    wake,
    stop() {
      clearTimeout(timer);
      if (frame !== undefined) cancelAnimationFrame(frame);
      frame = undefined;
      sight.disconnect();
      size.disconnect();
    },
  };
}

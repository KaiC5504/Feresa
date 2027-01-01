import { screenRatio } from "../ui/pixelRatio";

export type ScreenHere = { width: number; height: number; hz: number };

const FRAMES = 24;
/** A page that is not drawn has no rate to measure. */
const MEASURED_WITHIN = 1_000;
const USUAL_HZ = 60;

/** The rate behind the times at which frames came, of which some may have been missed. */
export function rateOf(times: number[]): number | undefined {
  const gaps = times.slice(1).map((time, i) => time - times[i]!);
  const middle = [...gaps].sort((a, b) => a - b)[gaps.length >> 1];
  if (middle === undefined || middle <= 0) return undefined;
  const usual = gaps.filter((gap) => Math.abs(gap - middle) < middle / 4);
  return Math.round(1000 / (usual.reduce((sum, gap) => sum + gap, 0) / usual.length));
}

/** The screen this window is on, in its own pixels. */
export async function measureScreen(): Promise<ScreenHere> {
  const times: number[] = [];
  await new Promise<void>((done) => {
    const late = setTimeout(done, MEASURED_WITHIN);
    const next = (time: number) => {
      times.push(time);
      if (times.length <= FRAMES) return void requestAnimationFrame(next);
      clearTimeout(late);
      done();
    };
    requestAnimationFrame(next);
  });
  return {
    width: Math.round(screen.width * screenRatio()),
    height: Math.round(screen.height * screenRatio()),
    hz: rateOf(times) ?? USUAL_HZ,
  };
}

/** The rate is measured, so it is never quite the same twice. */
export const isSameScreen = (a: ScreenHere, b: ScreenHere) =>
  a.width === b.width && a.height === b.height && Math.abs(a.hz - b.hz) <= a.hz / 20;

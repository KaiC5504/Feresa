import { type Accessor, createSignal } from "solid-js";

const TICK_MS = 30_000;

const [now, setNow] = createSignal(Date.now());
let ticking = false;

/** One clock for every relative age on screen, so they all move on the same tick. */
export function useNow(): Accessor<number> {
  if (!ticking) {
    ticking = true;
    setInterval(() => setNow(Date.now()), TICK_MS);
  }
  return now;
}

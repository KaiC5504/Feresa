import { type Accessor, createEffect, createSignal, onCleanup } from "solid-js";

const TICK_MS = 30_000;

const [now, setNow] = createSignal(Date.now());
let ticking = false;

/** One clock for every relative age on screen, so they all move on the same tick. */
export function useNow(): Accessor<number> {
  if (!ticking) {
    ticking = true;
    setNow(Date.now());
    setInterval(() => setNow(Date.now()), TICK_MS);
  }
  return now;
}

/** A clock for a time shown in seconds; it ticks only while `active`. */
export function useSeconds(active: Accessor<boolean>): Accessor<number> {
  const [seconds, setSeconds] = createSignal(Date.now());
  createEffect(() => {
    if (!active()) return;
    setSeconds(Date.now());
    const timer = setInterval(() => setSeconds(Date.now()), 1000);
    onCleanup(() => clearInterval(timer));
  });
  return seconds;
}

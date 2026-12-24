import { type Accessor, createEffect, createSignal, onCleanup } from "solid-js";

/** "10s", then "1m 3s" from a minute on and "2h 5m" from an hour on. */
export function clock(ms: number): string {
  const seconds = Math.floor(ms / 1000);
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  return minutes < 60 ? `${minutes}m ${seconds % 60}s` : `${Math.floor(minutes / 60)}h ${minutes % 60}m`;
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/**
 * "18:46" for today, "24 Dec, 18:46" for another day. Put together by hand: the first use of the
 * browser's own date formatting takes over 10 ms, which a chat would spend as it opens.
 */
export function dayTime(ms: number, now = Date.now()): string {
  const date = new Date(ms);
  const two = (n: number) => String(n).padStart(2, "0");
  const time = `${two(date.getHours())}:${two(date.getMinutes())}`;
  const today = new Date(now);
  if (date.toDateString() === today.toDateString()) return time;
  const year = date.getFullYear() === today.getFullYear() ? "" : ` ${date.getFullYear()}`;
  return `${date.getDate()} ${MONTHS[date.getMonth()]}${year}, ${time}`;
}

/** The time since `since`, kept up to date on the whole seconds counted from it. */
export function createElapsed(since: Accessor<number>): Accessor<number> {
  const [now, setNow] = createSignal(Date.now());
  const elapsed = () => Math.max(0, now() - since());
  createEffect(() => {
    const from = since();
    const untilNext = () => 1000 - (Math.max(0, Date.now() - from) % 1000);
    setNow(Date.now());
    let timer = setTimeout(function tick() {
      setNow(Date.now());
      timer = setTimeout(tick, untilNext());
    }, untilNext());
    onCleanup(() => clearTimeout(timer));
  });
  return elapsed;
}

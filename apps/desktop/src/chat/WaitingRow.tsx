import { createSignal, onCleanup } from "solid-js";
import { clock } from "./compacting";
import "./WaitingRow.css";

/**
 * Claude Code's spinner: six stars, then the same six back, so each end shows twice. The eight-spoked
 * one carries U+FE0E, or Windows draws it as a green emoji.
 */
const STARS = ["·", "✢", "✳︎", "✶", "✻", "✽"];
const FRAMES = [...STARS, ...[...STARS].reverse()];

/** The agent's turn is under way with nothing new to show yet: Claude Code's star, "Thinking…" and the seconds since `since`. */
export function WaitingRow(props: { since: number; agent: string }) {
  const [now, setNow] = createSignal(Date.now());
  const elapsed = () => Math.max(0, now() - props.since);
  // On the whole seconds counted from `since`, so the figure turns over when a second has passed.
  let timer = setTimeout(function tick() {
    setNow(Date.now());
    timer = setTimeout(tick, 1000 - (elapsed() % 1000));
  }, 1000 - (elapsed() % 1000));
  onCleanup(() => clearTimeout(timer));
  return (
    <div class="waiting">
      <span class="sr-only" role="status" data-truncate>
        {props.agent} is working
      </span>
      <span class="waiting-star" aria-hidden="true" data-truncate>
        <span class="waiting-frames">
          {FRAMES.map((star) => (
            <i>{star}</i>
          ))}
        </span>
      </span>
      <span class="waiting-word" aria-hidden="true">
        Thinking…
      </span>
      <span class="waiting-time" aria-hidden="true">
        ({clock(elapsed())})
      </span>
    </div>
  );
}

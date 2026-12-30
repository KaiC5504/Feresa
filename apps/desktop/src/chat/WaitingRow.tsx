import { clock, createElapsed } from "./clock";
import "./WaitingRow.css";

/**
 * Claude Code's spinner: six stars, then the same six back, so each end shows twice. The eight-spoked
 * one carries U+FE0E, or Windows draws it as a green emoji.
 */
const STARS = ["·", "✢", "✳︎", "✶", "✻", "✽"];
const FRAMES = [...STARS, ...[...STARS].reverse()];

/** The agent's turn is under way with nothing new to show yet: Claude Code's star, "Thinking…" or what is `doing`, and the seconds since `since`. */
export function WaitingRow(props: { since: number; agent: string; doing?: string }) {
  const elapsed = createElapsed(() => props.since);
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
        {props.doing ?? "Thinking"}…
      </span>
      <span class="waiting-time" aria-hidden="true">
        ({clock(elapsed())})
      </span>
    </div>
  );
}

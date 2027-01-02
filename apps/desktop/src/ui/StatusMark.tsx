import { createMemo, type JSX, Show } from "solid-js";
import type { SessionStatus } from "../protocol/SessionStatus";
import { Twinkle } from "./Twinkle";
import "./StatusMark.css";

/** A session's or chat's status, or that it rests while something it waits for goes on. */
export type MarkStatus = SessionStatus | "waiting";
/** What a mark can show: a status, or a turn that ended and has not been seen. */
export type MarkState = MarkStatus | "finished";

const words: Record<MarkState, string> = {
  running: "Running",
  waiting: "Waiting",
  needs_you: "Needs you",
  finished: "Finished",
  failed: "Failed",
  idle: "Idle",
};

/** The running mark's star: `r` from its centre to each tip. */
function star(x: number, y: number, r: number): string {
  const [a, b] = [0.134 * r, 0.353 * r];
  const curve = (...to: number[]) => `C${to.map((n, i) => (n + (i % 2 === 0 ? x : y)).toFixed(2)).join(" ")}`;
  return `M${x} ${(y - r).toFixed(2)}${curve(a, -b, b, -a, r, 0)}${curve(b, a, a, b, 0, r)}${curve(-a, b, -b, a, -r, 0)}${curve(-b, -a, -a, -b, 0, -r)}Z`;
}

// Each fills the 16 box with the mark's own colour.
const shapes: Record<MarkState, () => JSX.Element> = {
  running: () => (
    <>
      <Twinkle
        centre="6.6px 9.2px"
        d="M6.6 2.8C7.46 6.94 8.86 8.34 13 9.2C8.86 10.06 7.46 11.46 6.6 15.6C5.74 11.46 4.34 10.06 0.2 9.2C4.34 8.34 5.74 6.94 6.6 2.8Z"
      />
      <Twinkle
        late
        centre="13.2px 3.4px"
        d="M13.2 0.4C13.63 2.31 14.29 2.97 16.2 3.4C14.29 3.83 13.63 4.49 13.2 6.4C12.77 4.49 12.11 3.83 10.2 3.4C12.11 2.97 12.77 2.31 13.2 0.4Z"
      />
    </>
  ),
  // Each star is as large as the running one on average, which shrinks as it twinkles, and is cut out
  // from the inside: a stroke along its outline would make it larger.
  waiting: () => (
    <svg viewBox="0 0 16 16">
      <path fill-rule="evenodd" d={star(6.6, 9.2, 5.8) + star(6.6, 9.2, 3.2)} />
      <path fill-rule="evenodd" d={star(13.2, 3.4, 2.7) + star(13.2, 3.4, 1.3)} />
    </svg>
  ),
  needs_you: () => (
    <svg viewBox="0 0 16 16">
      <path d="M9.8 1.6A6.6 6.6 0 1 0 14.4 10.4A5.6 5.6 0 0 1 9.8 1.6Z" />
    </svg>
  ),
  finished: () => (
    <svg viewBox="0 0 16 16">
      <circle cx="8" cy="8" r="4.1" />
      <ellipse class="status-mark-line" cx="8" cy="8" rx="7.8" ry="2.5" transform="rotate(-24 8 8)" />
    </svg>
  ),
  failed: () => (
    <svg viewBox="0 0 16 16">
      <path d="M5.4 5.8C6.28 8.67 7.33 9.72 10.2 10.6C7.33 11.48 6.28 12.53 5.4 15.4C4.52 12.53 3.47 11.48 0.6 10.6C3.47 9.72 4.52 8.67 5.4 5.8Z" />
      <path class="status-mark-line" d="M9.6 6.4L14 2M7.4 4.8L9.6 2.6M11.2 8.6L13.4 6.4" />
    </svg>
  ),
  idle: () => (
    <svg viewBox="0 0 16 16">
      <circle cx="8" cy="8" r="2.2" />
    </svg>
  ),
};

/** A session's or chat's status as the night sky: twinkling stars, hollow stars, a moon, a ringed planet, a falling star, a point. */
export function StatusMark(props: {
  status: MarkStatus;
  unread?: boolean;
  /** Said instead of the state's own word. */
  label?: string;
}) {
  const state = createMemo<MarkState>(() => (props.status === "idle" && props.unread ? "finished" : props.status));
  let shown = false;
  return (
    <span
      class={`status-mark status-mark-${state()}`}
      role="img"
      aria-label={`${props.label ?? words[state()]}${props.unread ? ", unread" : ""}`}
    >
      <Show when={state()} keyed>
        {(now) => {
          const changed = shown;
          shown = true;
          return (
            <span
              class="status-mark-shape"
              classList={{ "status-mark-changed": changed }}
              // Left on, it would play again whenever the row is moved in the page.
              onAnimationEnd={(event) => event.currentTarget.classList.remove("status-mark-changed")}
            >
              {shapes[now]()}
            </span>
          );
        }}
      </Show>
    </span>
  );
}

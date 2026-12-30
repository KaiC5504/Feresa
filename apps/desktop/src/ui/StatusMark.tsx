import { createMemo, type JSX, Show } from "solid-js";
import type { SessionStatus } from "../protocol/SessionStatus";
import { Twinkle } from "./Twinkle";
import "./StatusMark.css";

/** What a mark can show: a status, or a turn that ended and has not been seen. */
export type MarkState = SessionStatus | "finished";

const words: Record<MarkState, string> = {
  running: "Running",
  needs_you: "Needs you",
  finished: "Finished",
  failed: "Failed",
  idle: "Idle",
};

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

/** A session's or chat's status as the night sky: twinkling stars, a moon, a ringed planet, a falling star, a point. */
export function StatusMark(props: {
  status: SessionStatus;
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

import { Show } from "solid-js";
import type { TodoStatus } from "../protocol/TodoStatus";
import { Twinkle } from "./Twinkle";
import "./PlanMark.css";

/** A four-pointed star about the centre of the 16 box. */
export const STAR =
  "M8 3.2C8.45 6.5 9.5 7.55 12.8 8C9.5 8.45 8.45 9.5 8 12.8C7.55 9.5 6.5 8.45 3.2 8C6.5 7.55 7.55 6.5 8 3.2Z";

/** A plan step's ring: empty to do, a Frost star while working, filled with a star when done. */
export function PlanMark(props: { status: TodoStatus; label?: string }) {
  return (
    <span
      class={`plan-mark plan-mark-${props.status}`}
      role={props.label === undefined ? undefined : "img"}
      aria-label={props.label}
      aria-hidden={props.label === undefined ? "true" : undefined}
    >
      <svg viewBox="0 0 16 16">
        <Show when={props.status === "done"} fallback={<circle cx="8" cy="8" r="6.6" class="plan-mark-ring" />}>
          <circle cx="8" cy="8" r="7.35" class="plan-mark-fill" />
          <path d={STAR} class="plan-mark-cut" />
        </Show>
      </svg>
      <Show when={props.status === "in_progress"}>
        <Twinkle d={STAR} />
      </Show>
    </span>
  );
}

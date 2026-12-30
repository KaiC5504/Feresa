import { type JSX, Show } from "solid-js";
import type { CheckState } from "../protocol/CheckState";
import type { GithubState } from "../protocol/GithubState";
import { fallIn } from "../ui/fallIn";
import "../ui/Icon.css";
import "./drafts.css";

function Mark(props: { label?: string; class: string; children: JSX.Element }) {
  return (
    <svg
      class={`icon ${props.class}`}
      viewBox="0 0 24 24"
      role={props.label === undefined ? undefined : "img"}
      aria-label={props.label}
      aria-hidden={props.label === undefined ? "true" : undefined}
    >
      {props.children}
    </svg>
  );
}

const stateWords: Record<GithubState, string> = {
  open: "Open",
  completed: "Closed",
  closed: "Closed",
  merged: "Merged",
};

export const stateWord = (state: GithubState) => stateWords[state];

/** A draft not yet on GitHub: the issue mark's circle, dashed. */
export function DraftMark() {
  return (
    <Mark class="issue-mark issue-mark-draft">
      <circle cx="12" cy="12" r="8" stroke-dasharray="3.2 2.6" />
    </Mark>
  );
}

/** `muted` greys it, for a state not known yet. */
export function IssueMark(props: { state: GithubState; muted?: boolean; label?: string }) {
  return (
    <Mark class={`issue-mark issue-mark-${props.muted ? "draft" : props.state}`} label={props.label}>
      <circle cx="12" cy="12" r="8" />
      {props.state === "open" ? (
        <circle cx="12" cy="12" r="1.5" fill="currentColor" />
      ) : props.state === "completed" ? (
        <path d="m8.5 12 2.5 2.5 4.5-5" />
      ) : (
        <path d="m8.5 15.5 7-7" />
      )}
    </Mark>
  );
}

export const checkWords: Record<CheckState, string> = {
  pending: "Checks running",
  success: "Checks passed",
  failure: "Checks failed",
  neutral: "Checks done",
};

const Branch = () => (
  <>
    <circle cx="6" cy="6" r="2.2" />
    <circle cx="6" cy="18" r="2.2" />
    <circle cx="18" cy="18" r="2.2" />
    <path d="M6 8.2v7.6M18 15.8V10a3 3 0 0 0-3-3h-4" />
    <path d="m13 4.5-2.5 2.5L13 9.5" />
  </>
);

/** The light's places along the branch: 1.9 s in steps of 50 ms. */
const PLACES = Array.from({ length: 38 }, (_, i) => i);
/** From one place to the next in the strip. At the mark's 18 px it is 24 px, whole device pixels at 125 and 175 % too. */
const PITCH = 32;

/**
 * The branch with a light running along it. The light is a strip of its places that steps past a window over the mark:
 * the compositor moves that alone, while a light moved along its line has the page drawn again for each frame.
 */
function ChecksRunning(props: { label?: string }) {
  return (
    <span
      class="icon issue-mark issue-mark-checks-pending"
      role={props.label === undefined ? undefined : "img"}
      aria-label={props.label}
      aria-hidden={props.label === undefined ? "true" : undefined}
    >
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <Branch />
      </svg>
      <span class="issue-mark-light">
        <svg
          class="issue-mark-places calm"
          viewBox={`0 0 ${PITCH * PLACES.length} 24`}
          aria-hidden="true"
          onAnimationStart={(event) => void fallIn(event.currentTarget)}
        >
          {PLACES.map((place) => (
            <path
              pathLength="10"
              stroke-dashoffset={3.4 - (13.4 * (place + 0.5)) / PLACES.length}
              transform={`translate(${PITCH * place})`}
              d="M18 20.4V10a3 3 0 0 0-3-3H6v13.4"
            />
          ))}
        </svg>
      </span>
    </span>
  );
}

/** With `checks`, its colour and lines say how they go: a light runs along it, it is white, or its end is a cross. */
export function PullMark(props: {
  state: GithubState;
  draft?: boolean;
  muted?: boolean;
  checks?: Exclude<CheckState, "neutral">;
  label?: string;
}) {
  const tone = () =>
    props.checks !== undefined
      ? `checks-${props.checks}`
      : props.muted || (props.draft && props.state === "open")
        ? "draft"
        : props.state;
  return (
    <Show
      when={props.checks !== "pending"}
      fallback={<ChecksRunning label={props.label} />}
    >
      <Mark class={`issue-mark issue-mark-${tone()}`} label={props.label}>
        {props.state === "merged" ? (
          <>
            <circle cx="6" cy="6" r="2.2" />
            <circle cx="6" cy="18" r="2.2" />
            <circle cx="18" cy="12" r="2.2" />
            <path d="M6 8.2v7.6M8 7.5c1.5 3 4.5 4.5 7.8 4.5" />
          </>
        ) : props.checks === "failure" ? (
          <>
            <circle cx="6" cy="6" r="2.4" />
            <circle cx="6" cy="18" r="2.4" />
            <path d="M6 8.4v7.2M18 10.4V10a3 3 0 0 0-3-3h-4" />
            <path d="m13 4.5-2.5 2.5L13 9.5" />
            <path class="issue-mark-cross" d="m15 15 6 6M21 15l-6 6" />
          </>
        ) : (
          <Branch />
        )}
      </Mark>
    </Show>
  );
}

export function ExternalMark() {
  return (
    <Mark class="">
      <path d="M14 5h5v5M19 5l-8 8M18 14v4a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h4" />
    </Mark>
  );
}

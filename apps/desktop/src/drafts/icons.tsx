import type { JSX } from "solid-js";
import type { CheckState } from "../protocol/CheckState";
import type { GithubState } from "../protocol/GithubState";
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
        <>
          <circle cx="6" cy="6" r="2.2" />
          <circle cx="6" cy="18" r="2.2" />
          <circle cx="18" cy="18" r="2.2" />
          <path d="M6 8.2v7.6M18 15.8V10a3 3 0 0 0-3-3h-4" />
          <path d="m13 4.5-2.5 2.5L13 9.5" />
          {props.checks === "pending" && (
            <path class="issue-mark-light calm" pathLength="10" d="M18 20.4V10a3 3 0 0 0-3-3H6v13.4" />
          )}
        </>
      )}
    </Mark>
  );
}

export function ExternalMark() {
  return (
    <Mark class="">
      <path d="M14 5h5v5M19 5l-8 8M18 14v4a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h4" />
    </Mark>
  );
}

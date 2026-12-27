import { createEffect, createMemo, createSignal, For, type JSX, Show } from "solid-js";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLabel } from "../protocol/GithubLabel";
import type { GithubSummary } from "../protocol/GithubSummary";
import { messageOf } from "../state/app";
import { Skeleton } from "../ui/Skeleton";
import { Avatar } from "./Avatar";
import { kindWords, stateMark, stateWord } from "./format";
import { GhIcon } from "./icons";
import { MarkdownField } from "./MarkdownField";

/** A label's own colour when GitHub gave a proper one; GitHub keeps it as six hex digits. */
export const labelColor = (color: string) => (/^[0-9a-f]{6}$/i.test(color) ? `#${color}` : undefined);

export function Label(props: { label: GithubLabel }) {
  return (
    <span class="gh-label">
      <i style={{ background: labelColor(props.label.color) }} />
      {props.label.name}
    </span>
  );
}

export function Labels(props: { labels: GithubLabel[] }) {
  return <For each={props.labels}>{(label) => <Label label={label} />}</For>;
}

export function Crumb(props: { kind: GithubKind; project: string; onBack(): void }) {
  return (
    <div class="gh-crumb">
      <button type="button" class="gh-back" onClick={() => props.onBack()}>
        <GhIcon name="back" />
        {kindWords[props.kind].many}
      </button>
      <span aria-hidden="true">·</span>
      <span>{props.project}</span>
    </div>
  );
}

/** Title, state, a line about it and the actions; it shows from the list's summary before the item loads. */
export function ItemHead(props: {
  kind: GithubKind;
  number: number;
  summary?: GithubSummary;
  line?: JSX.Element;
  actions?: JSX.Element;
}) {
  return (
    <>
      <h2 class="gh-item-title">
        <Show when={props.summary} fallback={<Skeleton width="60%" height="26px" radius="8px" />}>
          {(summary) => (
            <>
              {summary().title} <span class="gh-number">#{props.number}</span>
            </>
          )}
        </Show>
      </h2>
      <div class="gh-bar">
        <Show when={props.summary}>
          {(summary) => {
            const mark = () => stateMark(summary());
            return (
              <span class={`gh-state gh-tone-${mark().tone}`}>
                <GhIcon name={mark().icon} />
                {stateWord(summary())}
              </span>
            );
          }}
        </Show>
        {props.line}
        <span class="gh-actions">{props.actions}</span>
      </div>
    </>
  );
}

export function SkeletonRows(props: { count: number }) {
  return (
    <For each={Array.from({ length: props.count })}>
      {() => (
        <div class="gh-skeleton-row" aria-hidden="true">
          <Skeleton width="16px" height="16px" />
          <Skeleton width="55%" height="14px" />
          <Skeleton width="35%" height="11px" />
        </div>
      )}
    </For>
  );
}

/** Something that did not load, said where it would have shown, with a way to ask again. */
export function Problem(props: { message: string; onRetry(): void }) {
  return (
    <div class="gh-problem" role="alert">
      <span>{props.message}</span>
      <button type="button" class="gh-pill" onClick={() => props.onRetry()}>
        Retry
      </button>
    </div>
  );
}

/** The comment box at the end of the timeline, with Close or Reopen beside Comment. */
export function CommentBox(props: {
  kind: GithubKind;
  /** Whether the item is open now; a merged pull request offers neither. */
  state: GithubSummary["state"];
  /** The signed-in account, whose comment it will be. */
  viewer: string;
  viewerAvatar?: string;
  /** Nothing can be written or changed now. */
  locked?: boolean;
  /** Hears whether a comment is written but not sent. */
  onUnsent?(unsent: boolean): void;
  onComment(body: string): Promise<unknown>;
  onSetOpen(open: boolean): Promise<unknown>;
}) {
  const [text, setText] = createSignal("");
  const [busy, setBusy] = createSignal<"comment" | "state">();
  const [problem, setProblem] = createSignal<string>();
  const isEmpty = createMemo(() => text().trim() === "");
  createEffect(() => props.onUnsent?.(!isEmpty()));

  async function run(what: "comment" | "state", work: () => Promise<unknown>) {
    setBusy(what);
    setProblem();
    try {
      await work();
      if (what === "comment") setText("");
    } catch (error) {
      setProblem(messageOf(error));
    } finally {
      setBusy();
    }
  }

  const one = () => kindWords[props.kind].one;
  return (
    <div class="gh-reply">
      <Avatar name={props.viewer} url={props.viewerAvatar} />
      <MarkdownField
        label="Comment"
        placeholder="Add a comment. Markdown works."
        value={text()}
        readOnly={props.locked}
        onInput={setText}
        bar={
          <>
            <Show when={problem()}>{(message) => <span class="gh-error">{message()}</span>}</Show>
            <Show when={props.state !== "merged"}>
              <button
                type="button"
                class="gh-pill gh-ghost"
                disabled={busy() !== undefined || props.locked}
                onClick={() => void run("state", () => props.onSetOpen(props.state !== "open"))}
              >
                {busy() === "state"
                  ? props.state === "open"
                    ? "Closing…"
                    : "Reopening…"
                  : `${props.state === "open" ? "Close" : "Reopen"} ${one()}`}
              </button>
            </Show>
            <button
              type="button"
              class="gh-pill"
              disabled={isEmpty() || busy() !== undefined || props.locked}
              onClick={() => void run("comment", () => props.onComment(text()))}
            >
              {busy() === "comment" ? "Commenting…" : "Comment"}
            </button>
          </>
        }
      />
    </div>
  );
}

import { createMemo, createSignal, Show } from "solid-js";
import { Menu, type Point, pointAt } from "../flows/Menu";
import type { GithubClosedAs } from "../protocol/GithubClosedAs";
import type { GithubSummary } from "../protocol/GithubSummary";
import { Avatar } from "./Avatar";
import { kindWords } from "./format";
import { GhIcon } from "./icons";
import { IssuePicker } from "./IssuePicker";
import { createAsk, type ItemTools } from "./itemTools";
import { MarkdownField } from "./MarkdownField";
import type { GithubStore } from "./store";

type Why = { closed_as?: GithubClosedAs; duplicate_of?: number };

/** Close issue, and beside it why it is closed when the work is not done. */
function CloseButton(props: { store: GithubStore; projectId: string; number: number; busy: boolean; disabled: boolean; onClose(why?: Why): void }) {
  const [at, setAt] = createSignal<Point>();
  const [picking, setPicking] = createSignal<Point>();
  let arrow!: HTMLButtonElement;
  return (
    <>
      <span class="gh-split" role="group" aria-label="Close">
        <button type="button" disabled={props.disabled} onClick={() => props.onClose()}>
          {props.busy ? "Closing…" : "Close issue"}
        </button>
        <button
          ref={arrow}
          type="button"
          disabled={props.disabled}
          aria-label="Close as"
          title="Close as"
          aria-haspopup="menu"
          aria-expanded={at() !== undefined || picking() !== undefined}
          onClick={() => setAt(pointAt(arrow))}
        >
          <GhIcon name="down" />
        </button>
      </span>
      <Show when={at()}>
        {(point) => (
          <Menu
            at={point()}
            wide
            label="Close as"
            entries={[
              { label: "Completed", detail: "the work is done", icon: () => <GhIcon name="issueDone" />, onSelect: () => props.onClose({ closed_as: "completed" }) },
              { label: "Not planned", detail: "won't do it", icon: () => <GhIcon name="issueSkipped" />, onSelect: () => props.onClose({ closed_as: "not_planned" }) },
              { label: "Duplicate of…", detail: "pick the issue", icon: () => <GhIcon name="copy" />, onSelect: () => setPicking(pointAt(arrow)) },
            ]}
            onClose={() => setAt()}
          />
        )}
      </Show>
      <Show when={picking()}>
        {(point) => (
          <IssuePicker
            store={props.store}
            projectId={props.projectId}
            at={point()}
            label="Duplicate of"
            not={[props.number]}
            onPick={(issue) => props.onClose({ closed_as: "duplicate", duplicate_of: issue.number })}
            onClose={() => setPicking()}
          />
        )}
      </Show>
    </>
  );
}

/** The comment box at the end of the timeline, with Close or Reopen beside Comment. */
export function CommentBox(props: {
  store: GithubStore;
  projectId: string;
  summary: GithubSummary;
  tools: ItemTools;
  /** The signed-in account, whose comment it will be. */
  viewer: string;
  viewerAvatar?: string;
}) {
  const state = createAsk();
  const reply = () => props.tools.reply();
  const problem = () => state.problem() ?? reply().problem;
  const isEmpty = createMemo(() => reply().reply.trim() === "");
  const isOpen = () => props.summary.state === "open";
  const blocked = () => state.busy() || reply().sending === true || props.tools.frozen();
  const setOpen = (open: boolean, why?: Why) =>
    void state.run(() => props.store.setOpen(props.projectId, props.summary.kind, props.summary.number, open, why));

  return (
    <div class="gh-reply">
      <Avatar name={props.viewer} url={props.viewerAvatar} />
      <MarkdownField
        label="Comment"
        placeholder="Add a comment. Markdown works."
        value={reply().reply}
        readOnly={props.tools.frozen()}
        onInput={props.tools.setReply}
        onReady={props.tools.onReplyField}
        bar={
          <>
            <Show when={problem()}>
              {(message) => (
                <span class="gh-error" role="alert">
                  {message()}
                </span>
              )}
            </Show>
            <Show when={props.summary.state !== "merged"}>
              <Show
                when={isOpen() && props.summary.kind === "issue"}
                fallback={
                  <button type="button" class="gh-pill gh-ghost" disabled={blocked()} onClick={() => setOpen(!isOpen())}>
                    {state.busy() ? (isOpen() ? "Closing…" : "Reopening…") : `${isOpen() ? "Close" : "Reopen"} ${kindWords[props.summary.kind].one}`}
                  </button>
                }
              >
                <CloseButton
                  store={props.store}
                  projectId={props.projectId}
                  number={props.summary.number}
                  busy={state.busy()}
                  disabled={blocked()}
                  onClose={(why) => setOpen(false, why)}
                />
              </Show>
            </Show>
            <button
              type="button"
              class="gh-pill"
              disabled={isEmpty() || blocked()}
              onClick={() => void props.tools.sendReply()}
            >
              {reply().sending ? "Commenting…" : "Comment"}
            </button>
          </>
        }
      />
    </div>
  );
}

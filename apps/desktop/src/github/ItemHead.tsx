import { type JSX, onMount, Show } from "solid-js";
import type { GithubClosedAs } from "../protocol/GithubClosedAs";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubSummary } from "../protocol/GithubSummary";
import { Skeleton } from "../ui/Skeleton";
import { closedMark, stateMark, stateWord } from "./format";
import { GhIcon } from "./icons";
import { focusIfLost, type ItemTools, TITLE } from "./itemTools";

function TitleEditor(props: { tools: ItemTools; title: string; onDone(): void }) {
  let input!: HTMLInputElement;
  const edit = () => props.tools.editing(TITLE);
  const text = () => edit()?.text ?? "";
  const ready = () => text().trim() !== "" && props.tools.isChanged(TITLE, props.title) && edit()?.saving !== true && !props.tools.frozen();
  const end = () => {
    props.tools.endEdit(TITLE);
    props.onDone();
  };
  async function save() {
    if (ready() && (await props.tools.save(TITLE, props.title))) props.onDone();
  }
  onMount(() => props.tools.onField(TITLE, input));
  return (
    <>
      <div class="gh-title-edit">
        <input
          ref={input}
          class="gh-input"
          aria-label="Title"
          value={text()}
          readOnly={edit()?.saving}
          onInput={(event) => props.tools.type(TITLE, event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.isComposing) void save();
            else if (event.key === "Escape" && !props.tools.isChanged(TITLE, props.title)) end();
          }}
        />
        <button type="button" class="gh-pill gh-ghost" disabled={edit()?.saving} onClick={end}>
          Cancel
        </button>
        <button type="button" class="gh-pill gh-primary" disabled={!ready()} onClick={() => void save()}>
          {edit()?.saving ? "Saving…" : edit()?.overtaken ? "Save over it" : "Save"}
        </button>
      </div>
      <Show when={edit()?.problem}>
        {(problem) => (
          <p class="gh-error" role="alert">
            {problem()}
          </p>
        )}
      </Show>
      <Show when={edit()?.overtaken}>
        <p class="gh-title-now">
          It says now: <b>{props.title}</b>
        </p>
      </Show>
    </>
  );
}

/** Title, state, a line about it and the actions; it shows from the list's summary before the item loads. */
export function ItemHead(props: {
  kind: GithubKind;
  number: number;
  summary?: GithubSummary;
  closedAs?: GithubClosedAs;
  tools: ItemTools;
  canEdit: boolean;
  line?: JSX.Element;
  actions?: JSX.Element;
}) {
  let pencil: HTMLButtonElement | undefined;
  return (
    <>
      <Show
        when={props.tools.editing(TITLE) !== undefined}
        fallback={
          <div class="gh-title-row">
            <h2 class="gh-item-title">
              <Show when={props.summary} fallback={<Skeleton width="60%" height="26px" radius="8px" />}>
                {(summary) => (
                  <>
                    {summary().title} <span class="gh-number">#{props.number}</span>
                  </>
                )}
              </Show>
            </h2>
            <Show when={props.canEdit && !props.tools.frozen()}>
              <button
                ref={pencil}
                type="button"
                class="gh-icon-button"
                aria-label="Edit the title"
                title="Edit the title"
                onClick={() => props.tools.beginEdit(TITLE, props.summary!.title)}
              >
                <GhIcon name="pencil" />
              </button>
            </Show>
          </div>
        }
      >
        <TitleEditor tools={props.tools} title={props.summary?.title ?? ""} onDone={() => focusIfLost(pencil)} />
      </Show>
      <div class="gh-bar">
        <Show when={props.summary}>
          {(summary) => {
            const mark = () =>
              props.closedAs === undefined || summary().state === "open"
                ? { ...stateMark(summary()), word: stateWord(summary()) }
                : closedMark(props.closedAs);
            return (
              <span class={`gh-state gh-tone-${mark().tone}`}>
                <GhIcon name={mark().icon} />
                {mark().word}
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

/** What stands in the line under the title of an item that is locked or pinned. */
export function Flags(props: { pinned?: boolean; locked: boolean }) {
  return (
    <>
      <Show when={props.pinned}>
        <span class="gh-flag">
          <GhIcon name="pin" />
          Pinned
        </span>
      </Show>
      <Show when={props.locked}>
        <span class="gh-flag">
          <GhIcon name="lock" />
          Locked
        </span>
      </Show>
    </>
  );
}

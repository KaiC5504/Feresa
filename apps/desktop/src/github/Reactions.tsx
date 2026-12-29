import { createSignal, For, onMount, Show } from "solid-js";
import { createOpenMenu, itemsIn, moveFocus, type Point, pointAt } from "../flows/Menu";
import type { GithubAround } from "../protocol/GithubAround";
import type { GithubReactionKind } from "../protocol/GithubReactionKind";
import { createAsk } from "../state/ask";
import { Alert } from "../ui/Alert";
import { GhIcon } from "./icons";
import { BODY, type ItemTools } from "./itemTools";
import { REACTIONS } from "./reactionKinds";

function ReactionMenu(props: { at: Point; mine(kind: GithubReactionKind): boolean; onPick(kind: GithubReactionKind): void; onClose(): void }) {
  let list!: HTMLDivElement;
  const close = createOpenMenu(() => list, props);
  onMount(() => itemsIn(list)[0]?.focus());

  function onKeyDown(event: KeyboardEvent) {
    const across: Record<string, string> = { ArrowRight: "ArrowDown", ArrowLeft: "ArrowUp" };
    if (event.key === "Escape") close(true);
    else if (event.key === "Tab") close(false);
    else if (!moveFocus({ key: across[event.key] ?? event.key }, itemsIn(list))) return;
    event.preventDefault();
    event.stopPropagation();
  }

  return (
    <div
      ref={list}
      class="menu gh-emoji-menu ui-stack"
      role="menu"
      aria-label="React"
      aria-orientation="horizontal"
      style={{ left: `${props.at.x}px`, top: `${props.at.y}px` }}
      onKeyDown={onKeyDown}
    >
      <For each={REACTIONS}>
        {({ kind, emoji, name }) => (
          <button
            type="button"
            class="ui-center"
            role="menuitemcheckbox"
            aria-checked={props.mine(kind)}
            aria-label={name}
            title={name}
            tabIndex={-1}
            onClick={() => {
              close(true);
              props.onPick(kind);
            }}
          >
            <span class="gh-emoji">{emoji}</span>
          </button>
        )}
      </For>
    </div>
  );
}

/** The reactions a text was given, and the smiley that gives one. */
export function Reactions(props: { id: string; around: GithubAround; tools: ItemTools }) {
  const [at, setAt] = createSignal<Point>();
  const ask = createAsk();
  const given = (kind: GithubReactionKind) => props.around.reactions.find((reaction) => reaction.kind === kind);
  const mine = (kind: GithubReactionKind) => given(kind)?.mine === true;
  const canReact = () => props.around.can_react && !props.tools.frozen();
  const toggle = (kind: GithubReactionKind) =>
    void ask.run(() => props.tools.change({ type: "reaction", ...(props.id === BODY ? {} : { id: props.id }), kind, on: !mine(kind) }));

  return (
    <Show when={canReact() || props.around.reactions.length > 0}>
      <div class="gh-reactions ui-row" role="group" aria-label="Reactions">
        <For each={REACTIONS.filter(({ kind }) => given(kind) !== undefined)}>
          {({ kind, emoji, name }) => (
            <button
              type="button"
              class="gh-reaction ui-inline"
              aria-pressed={mine(kind)}
              aria-label={`${name}, ${given(kind)?.count ?? 0}`}
              title={name}
              disabled={!canReact()}
              onClick={() => toggle(kind)}
            >
              <span class="gh-emoji">{emoji}</span>
              {given(kind)?.count}
            </button>
          )}
        </For>
        <Show when={canReact()}>
          <button
            type="button"
            class="gh-reaction gh-react ui-inline"
            aria-label="Add a reaction"
            title="Add a reaction"
            aria-haspopup="menu"
            aria-expanded={at() !== undefined}
            onClick={(event) => setAt(pointAt(event.currentTarget))}
          >
            <GhIcon name="smile" />
          </button>
        </Show>
        <Alert as="span" class="gh-error" text={ask.problem()} />
      </div>
      <Show when={at()}>{(point) => <ReactionMenu at={point()} mine={mine} onPick={toggle} onClose={() => setAt()} />}</Show>
    </Show>
  );
}

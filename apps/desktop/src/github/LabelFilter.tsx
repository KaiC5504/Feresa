import { createMemo, createSignal, For, onMount, Show } from "solid-js";
import { Menu, type Point } from "../flows/Menu";
import type { GithubKind } from "../protocol/GithubKind";
import { GhIcon } from "./icons";
import { labelColor, Problem } from "./parts";
import type { GithubStore } from "./store";

/** The labels a list is narrowed to, each with a cross, and the button that picks them from the project's own. */
export function LabelFilter(props: { store: GithubStore; projectId: string; kind: GithubKind }) {
  const [at, setAt] = createSignal<Point>();
  let button!: HTMLButtonElement;
  const filter = () => props.store.filter(props.projectId, props.kind);
  const picked = () => filter().labels;
  const meta = () => props.store.meta(props.projectId);
  // A memo, so labels that came again unchanged do not redraw an open menu under the focus.
  const labels = createMemo(() => meta()?.value?.labels);
  const waiting = () => at() !== undefined && labels() === undefined && meta()?.state === "loading";
  const none = () => labels()?.length === 0;
  const pick = (names: string[]) => props.store.setFilter(props.projectId, props.kind, { ...filter(), labels: names });
  const drop = (name: string) => pick(picked().filter((n) => n !== name));
  const Dot = (dot: { name: string }) => (
    <i class="gh-dot" style={{ background: labelColor(labels()?.find((label) => label.name === dot.name)?.color ?? "") }} />
  );
  onMount(() => props.store.ensureMeta(props.projectId));

  return (
    <>
      <div class="gh-filter ui-row" role="group" aria-label="Labels">
        <For each={picked()}>
          {(name) => (
            <span class="gh-filter-label ui-inline">
              <Dot name={name} />
              <span class="ui-cut" data-truncate>{name}</span>
              <button
                type="button"
                class="icon-button"
                aria-label={`Clear ${name}`}
                title="Clear"
                onClick={() => {
                  drop(name);
                  button.focus();
                }}
              >
                <GhIcon name="cross" />
              </button>
            </span>
          )}
        </For>
        <button
          ref={button}
          type="button"
          class="gh-filter-button ui-inline"
          aria-label="Filter by label"
          aria-haspopup="menu"
          aria-expanded={waiting() || (at() !== undefined && labels() !== undefined)}
          aria-busy={waiting()}
          title={none() ? "This project has no labels" : "Filter by label"}
          disabled={none()}
          onClick={() => {
            const box = button.getBoundingClientRect();
            setAt({ x: box.left, y: box.bottom + 6 });
            props.store.ensureMeta(props.projectId);
          }}
          // Labels still on their way must not open the menu over what the focus went to.
          onBlur={() => {
            if (waiting()) setAt();
          }}
        >
          <GhIcon name="tag" />
          <Show when={picked().length === 0}>Label</Show>
        </button>
      </div>
      <Show when={at()}>
        {(point) => (
          <Show
            when={(labels()?.length ?? 0) > 0}
            fallback={
              <Show when={meta()?.state === "failed" && meta()?.message}>
                {(message) => (
                  <div class="gh-filter-problem">
                    <Problem
                      message={message()}
                      onRetry={() => {
                        button.focus();
                        props.store.ensureMeta(props.projectId);
                      }}
                    />
                  </div>
                )}
              </Show>
            }
          >
            <Menu
              at={point()}
              label="Labels"
              many
              entries={labels()!.map(({ name }) => ({
                label: name,
                checked: picked().includes(name),
                icon: () => <Dot name={name} />,
                onSelect: () => (picked().includes(name) ? drop(name) : pick([...picked(), name])),
              }))}
              onClose={() => setAt()}
            />
          </Show>
        )}
      </Show>
    </>
  );
}

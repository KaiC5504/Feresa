import { type Accessor, createMemo, For, Show } from "solid-js";
import { ChatIcon } from "../icons";
import { summarise } from "../runs";
import type { ThreadStore } from "../threadStore";
import { ItemView } from "./ItemView";

type Group = "first" | "middle" | "last" | undefined;

/** Consecutive tool steps share one card; this says where in the run an item sits. */
export function groupOf(kind: (id: string) => string | undefined, ids: string[], i: number): Group {
  const step = (j: number) => {
    const id = ids[j];
    return id !== undefined && kind(id) === "tool_step";
  };
  if (!step(i)) return undefined;
  const before = step(i - 1);
  const after = step(i + 1);
  if (before && after) return "middle";
  if (before) return "last";
  if (after) return "first";
  return undefined;
}

/**
 * Whether a run is open, kept per item in the store: a run's first item changes when older steps join it,
 * and the run stays open as long as any of its items was opened with it.
 */
export function isRunOpen(store: ThreadStore, ids: string[]): boolean {
  return ids.some((id) => store.local(id, "runOpen", false)[0]());
}

export function setRunOpen(store: ThreadStore, ids: string[], open: boolean) {
  for (const id of ids) store.local(id, "runOpen", false)[1](open);
}

/** A run of steps as one line of counts that opens to the steps themselves. */
export function StepRun(props: { ids: Accessor<string[]>; store: ThreadStore }) {
  const open = () => isRunOpen(props.store, props.ids());
  const setOpen = (change: (now: boolean) => boolean) => setRunOpen(props.store, props.ids(), change(open()));
  const summary = createMemo(() => summarise(props.ids().map((id) => props.store.item(id)())));
  return (
    <div class="run" classList={{ "run-open": open() }}>
      <button type="button" class="run-line" aria-expanded={open()} onClick={() => setOpen((now) => !now)}>
        <span class="run-icons">
          <For each={summary().icons}>
            {(name) => (
              <span class="run-icon">
                <ChatIcon name={name} />
              </span>
            )}
          </For>
        </span>
        <span class="run-text">
          <Show when={summary().text !== ""}>
            <span class="run-counts">{summary().text}</span>
          </Show>
          <Show when={summary().running}>
            {(now) => (
              <span class="run-now">
                {summary().text === "" ? "" : " · "}
                {now()}
              </span>
            )}
          </Show>
        </span>
        <ChatIcon name="chevron" class="fold-chevron" />
      </button>
      <Show when={open()}>
        <div class="run-list">
          <For each={props.ids()}>
            {(id, i) => (
              <div class="chat-row" data-item-id={id} data-group={groupOf(props.store.kindOf, props.ids(), i())}>
                <ItemView id={id} store={props.store} />
              </div>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

import { type Accessor, createMemo, For, Show } from "solid-js";
import { ChatIcon } from "../icons";
import { summarise } from "../runs";
import type { ThreadStore } from "../threadStore";
import { ItemView } from "./ItemView";

/**
 * Whether a run is open, kept per item in the store: a run's first item changes when older steps join it,
 * and the run stays open as long as any of its items was opened with it.
 */
function isRunOpen(store: ThreadStore, ids: string[]): boolean {
  return ids.some((id) => store.local(id, "runOpen", false)[0]());
}

function setRunOpen(store: ThreadStore, ids: string[], open: boolean) {
  for (const id of ids) store.local(id, "runOpen", false)[1](open);
}

/** A run of steps as one line of counts that opens to the steps themselves. */
export function StepRun(props: { ids: Accessor<string[]>; store: ThreadStore }) {
  const open = () => isRunOpen(props.store, props.ids());
  const setOpen = (change: (now: boolean) => boolean) => setRunOpen(props.store, props.ids(), change(open()));
  const summary = createMemo(() => summarise(props.ids().map((id) => props.store.item(id)())));
  return (
    <div class="run" classList={{ "run-open": open() }}>
      <button type="button" class="run-line in-row" aria-expanded={open()} onClick={() => setOpen((now) => !now)}>
        <ChatIcon name={summary().icon} />
        <span class="run-text one-line">
          <Show when={summary().text !== ""}>
            <span class="run-counts">{summary().text}</span>
          </Show>
          <Show when={summary().failed > 0}>
            <span class="run-failed"> · {summary().failed} failed</span>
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
        <Show when={summary().running === undefined && summary().failed === 0}>
          <ChatIcon name="check" class="run-check" />
        </Show>
      </button>
      <Show when={open()}>
        <div class="run-list">
          <For each={props.ids()}>
            {(id) => (
              <div class="chat-row" data-item-id={id}>
                <ItemView id={id} store={props.store} />
              </div>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

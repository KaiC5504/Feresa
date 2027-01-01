import { createComputed, createEffect, createMemo, For, on, onMount, Show } from "solid-js";
import { useIsHere } from "../devices/context";
import { prefersReducedMotion } from "../shell/panelMotion";
import { messageOf } from "../state/app";
import { Alert } from "../ui/Alert";
import { ChatIcon, type ChatIconName } from "./icons";
import { UserBubble } from "./items/UserMessage";
import "./Queue.css";
import { cancelEdit, editIn, startEdit } from "./queueEdit";
import type { ThreadStore } from "./threadStore";

/** More than this many fold to the first two. */
const SHOWN = 3;
const FOLDED = 2;

const problemOf = (store: ThreadStore, id: string) => store.local<string | undefined>(id, "queueProblem", undefined);
/** Send now was pressed and the core does not show it as given yet. */
const askedOf = (store: ThreadStore, id: string) => store.local(id, "queueAsked", false);
const hasIt = (store: ThreadStore, id: string) => {
  const { body } = store.item(id)();
  return body.type === "user_message" && body.given === true;
};
/** Claude has it and reads it after its next step, so nothing about it can change any more. */
const isGiven = (store: ThreadStore, id: string) => hasIt(store, id) || askedOf(store, id)[0]();

function attempt(store: ThreadStore, id: string, asked: Promise<void>) {
  const [, setProblem] = problemOf(store, id);
  setProblem(undefined);
  return asked.catch((error: unknown) => {
    setProblem(messageOf(error));
  });
}

/** The first message still to be handed over, which the shortcut sends. */
export const firstToSend = (store: ThreadStore) => store.queued().find((id) => !isGiven(store, id));

export function sendQueuedNow(store: ThreadStore, id: string) {
  const [, setAsked] = askedOf(store, id);
  if (isGiven(store, id)) return;
  setAsked(true);
  void attempt(
    store,
    id,
    store.sendNow(id).catch((error: unknown) => {
      setAsked(false);
      throw error;
    }),
  );
}

/** The messages that go out one by one as Claude finishes, on a line of stars in that order. */
export function Queue(props: {
  store: ThreadStore;
  threadId: string;
  /** Lays the list out at once, so a row's new place can be read before it is painted. */
  settle(): void;
}) {
  const store = props.store;
  const here = useIsHere(store);
  const edit = () => editIn(props.threadId);
  const [all, setAll] = store.local("queue", "all", false);
  const folded = createMemo(() => {
    const ids = store.queued();
    const open = edit();
    return ids.length > SHOWN && !all() && !(open !== undefined && ids.indexOf(open.itemId) >= FOLDED);
  });
  const shown = createMemo(() => (folded() ? store.queued().slice(0, FOLDED) : store.queued()));
  createComputed(
    on(store.queued, (now, before) => {
      // One more behind three that all showed is not folded away as it arrives.
      if (before !== undefined && before.length === SHOWN && now.length > SHOWN) setAll(true);
      if (now.length <= SHOWN) setAll(false);
    }),
  );

  // From here on the core says whether Claude still has them; one of an older Feresa does not, so
  // the end of the agent counts too.
  createEffect(() => {
    const ended = ["idle", "failed", "starting", "resuming"].includes(store.status());
    for (const id of store.queued()) if (ended || hasIt(store, id)) askedOf(store, id)[1](false);
  });

  let root!: HTMLDivElement;
  const rows = () => [...root.querySelectorAll<HTMLElement>("[data-queued-id]")];
  let was = new Map<string, number>();
  let focused: HTMLElement | undefined;
  createComputed(
    on(
      shown,
      () => {
        was = new Map(rows().map((row) => [row.dataset.queuedId!, row.getBoundingClientRect().top]));
        const active = document.activeElement;
        focused = active instanceof HTMLElement && root.contains(active) ? active : undefined;
      },
      { defer: true },
    ),
  );
  onMount(() =>
    createEffect(
      on(
        shown,
        () =>
          // Out of this update, as `settle` needs the new rows in the document.
          queueMicrotask(() => {
            if (!root.isConnected) return;
            props.settle();
            glide();
            refocus();
          }),
        { defer: true },
      ),
    ),
  );

  function glide() {
    if (prefersReducedMotion()) return;
    for (const row of rows()) {
      const before = was.get(row.dataset.queuedId!);
      if (before === undefined) {
        row.animate?.({ opacity: [0, 1] }, { duration: 200 });
        continue;
      }
      const moved = before - row.getBoundingClientRect().top;
      if (Math.abs(moved) < 1) continue;
      row.animate?.(
        { transform: [`translateY(${moved}px)`, "none"] },
        { duration: 300, easing: "cubic-bezier(0.22, 1, 0.36, 1)" },
      );
    }
  }

  /** A button loses the keyboard as its row changes place. */
  function refocus() {
    if (focused === undefined || document.activeElement === focused) return;
    const row = focused.closest("[data-queued-id]");
    const usable = focused.matches(":enabled") ? focused : row?.querySelector<HTMLElement>("button:enabled");
    if (root.contains(focused)) usable?.focus({ preventScroll: true });
    else if (document.activeElement === document.body)
      root.closest(".chat-view")?.querySelector<HTMLElement>(".composer-input")?.focus();
    focused = undefined;
  }

  const move = (id: string, step: -1 | 1) => {
    const others = store.queued().filter((other) => other !== id);
    const before = others[store.queued().indexOf(id) + step];
    void attempt(store, id, store.queueMove(id, before));
  };

  return (
    <div class="queue in-stack" ref={root}>
      <For each={shown()}>
        {(id, i) => {
          const given = () => isGiven(store, id);
          const [problem] = problemOf(store, id);
          const editing = () => edit()?.itemId === id;
          const tool = (label: string, icon: ChatIconName, onClick: () => void, disabled = false, move = false) => (
            <button
              type="button"
              class="chat-tool"
              classList={{ "queue-move calm": move }}
              aria-label={label}
              disabled={disabled}
              onClick={onClick}
            >
              <ChatIcon name={icon} />
            </button>
          );
          return (
            <div class="queue-item in-stack" data-queued-id={id} data-editing={editing() ? "" : undefined}>
              <UserBubble item={store.item(id)} store={store} />
              <div class="queue-tools in-row">
                <Show
                  when={here() && !editing() && !given()}
                  fallback={
                    <Show when={here()} fallback={<span class="queue-note">Queued</span>}>
                      <Show when={editing()} fallback={<span class="queue-note">Claude reads this next</span>}>
                        <span class="queue-note queue-editing">Editing in the message box</span>
                        <button
                          type="button"
                          class="queue-now"
                          onClick={() => cancelEdit(store, props.threadId, edit()!)}
                        >
                          Cancel
                        </button>
                      </Show>
                    </Show>
                  }
                >
                  <Show when={store.queued().length > 1}>
                    {tool("Move up", "up", () => move(id, -1), i() === 0, true)}
                    {tool("Move down", "down", () => move(id, 1), i() === store.queued().length - 1, true)}
                  </Show>
                  {tool("Cancel this message", "close", () => void attempt(store, id, store.queueRemove(id)))}
                  {tool(
                    "Edit in the message box",
                    "edit",
                    () => void attempt(store, id, startEdit(store, props.threadId, id)),
                    edit() !== undefined,
                  )}
                  {/* In a failed chat nothing runs that could take the message now; Retry sends it. */}
                  <Show when={store.status() !== "failed"}>
                    <button
                      type="button"
                      class="queue-now"
                      title={i() === 0 ? "Ctrl+Shift+Enter" : undefined}
                      onClick={() => sendQueuedNow(store, id)}
                    >
                      <ChatIcon name="up" />
                      Send now
                    </button>
                  </Show>
                </Show>
              </div>
              <Alert as="span" class="notice-error" text={problem()} />
            </div>
          );
        }}
      </For>
      <Show when={store.queued().length > SHOWN}>
        <button type="button" class="queue-more" aria-expanded={!folded()} onClick={() => setAll(folded())}>
          {folded() ? `Show all ${store.queued().length} queued` : "Show fewer"}
          <ChatIcon name="chev-d" class="calm" />
        </button>
      </Show>
    </div>
  );
}

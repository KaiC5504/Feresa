import { createEffect, createMemo, createSignal, For, on, onCleanup, onMount, Show } from "solid-js";
import type { Item } from "../protocol/Item";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { Pulsar } from "../ui/Pulsar";
import { Skeleton } from "../ui/Skeleton";
import "./AgentView.css";
import { ItemView } from "./items/ItemView";
import { shownStatus, stepStatusText } from "./items/shared";
import { type GoTo, LIT_MS } from "./MessageList";
import { heldReason } from "./runs";
import type { ThreadStore } from "./threadStore";

const END_SLACK = 2;
/** What stays in sight above a card gone to. */
const ABOVE = 56;

type Found = { state: "looking" | "here" | "gone" } | { state: "failed"; message: string };

/** One agent's work, live while it runs: its task, thoughts, texts and steps, and its result. `id` is its item. */
export function AgentView(props: { store: ThreadStore; id: string; goTo?: GoTo }) {
  const store = props.store;
  const [found, setFound] = createSignal<Found>({ state: "looking" });
  let left = false;
  onCleanup(() => (left = true));

  async function look() {
    let next: Found;
    try {
      next = { state: (await store.reach(props.id)) ? "here" : "gone" };
    } catch (error) {
      next = { state: "failed", message: messageOf(error) };
    }
    // Once shown it stays, whatever became of the connection.
    if (!left && found().state !== "here") setFound(next);
  }
  // Again each time the loaded part changes: a chat opened anew after a lost connection has only its end.
  createEffect(() => {
    if (store.phase() !== "ready") return;
    store.hasOlder();
    void look();
  });

  let scroller!: HTMLDivElement;
  let column!: HTMLDivElement;
  let pinned = true;
  // Where the view last scrolled itself: that event comes a frame late and is not the reader's.
  let placed = Number.NaN;
  let live = () => false;
  const observer = new ResizeObserver(() => {
    if (!pinned || !live()) return;
    scroller.scrollTop = scroller.scrollHeight - scroller.clientHeight;
    placed = scroller.scrollTop;
  });
  onMount(() => {
    observer.observe(column);
    observer.observe(scroller);
  });
  onCleanup(() => observer.disconnect());
  const onScroll = () => {
    const own = Math.abs(scroller.scrollTop - placed) < 1;
    placed = Number.NaN;
    if (!own) pinned = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= END_SLACK;
  };

  const [lit, setLit] = createSignal<string>();
  createEffect(
    on(
      () => (found().state === "here" ? props.goTo : undefined),
      (to) => {
        const part = to && [...scroller.querySelectorAll<HTMLElement>(".agent-part")].find((el) => el.dataset.itemId === to.itemId);
        if (!to || !part) return;
        pinned = false;
        scroller.scrollTop += part.getBoundingClientRect().top - scroller.getBoundingClientRect().top - ABOVE;
        setLit(to.itemId);
        const timer = setTimeout(() => setLit(undefined), LIT_MS);
        onCleanup(() => clearTimeout(timer));
      },
    ),
  );

  function Work(work: { item: Item }) {
    const agent = createMemo(() => (work.item.body.type === "subagent" ? work.item.body : undefined));
    const children = store.children(props.id);
    const runs = () => agent()?.status === "running" || agent()?.status === "pending";
    live = runs;
    /** An agent's last text is what it hands back. */
    const result = createMemo(() => {
      const last = children().at(-1);
      return agent()?.status === "done" && last !== undefined && store.kindOf(last) === "assistant_text" ? last : undefined;
    });
    const steps = () => (result() === undefined ? children() : children().slice(0, -1));
    return (
      <>
        <Show when={agent()} fallback={<ItemView id={props.id} store={store} />}>
          {(it) => (
            <Show when={it().prompt}>
              <section class="agent-task" aria-label="Task">
                <h2 class="agent-label">Task</h2>
                <p>{it().prompt}</p>
              </section>
            </Show>
          )}
        </Show>
        <For each={steps()}>{(id) => <Part id={id} store={store} lit={lit() === id} />}</For>
        <Show when={agent()}>
          {(it) => (
            <Show
              when={!runs()}
              fallback={
                <p class="agent-live in-row">
                  <Pulsar />
                  <span class="one-line" data-truncate>{it().latest_step ?? "Working"}</span>
                </p>
              }
            >
              <Show when={it().status !== "done" || result() !== undefined || it().summary}>
                <section class="agent-result" aria-label="Result">
                  <h2 class={`agent-label step-${shownStatus(it())}`}>
                    {it().status === "done" ? "Result" : stepStatusText[shownStatus(it())]}
                  </h2>
                  <Show when={result()} keyed fallback={it().summary && <p>{heldReason(it()) ?? it().summary}</p>}>
                    {(id) => <ItemView id={id} store={store} />}
                  </Show>
                </section>
              </Show>
            </Show>
          )}
        </Show>
      </>
    );
  }

  return (
    <section class="agent-view" aria-label="Agent" ref={scroller} onScroll={onScroll}>
      <div class="agent-column" ref={column}>
        <Show when={found().state === "looking"}>
          <div class="agent-loading in-stack" aria-label="Loading the agent">
            <Skeleton width="90%" />
            <Skeleton width="40%" />
            <Skeleton width="75%" />
          </div>
        </Show>
        <Show when={found().state === "here"}>
          <Work item={store.item(props.id)()} />
        </Show>
        <Show when={found().state === "gone"}>
          <p class="agent-note">This agent's work is no longer in the chat.</p>
        </Show>
        <Show when={found().state === "failed"}>
          <div class="agent-note">
            <p>This agent's work could not be loaded. {(found() as { message?: string }).message}</p>
            <Button onClick={() => void look()}>Try again</Button>
          </div>
        </Show>
      </div>
    </section>
  );
}

function Part(props: { id: string; store: ThreadStore; lit: boolean }) {
  const body = () => props.store.item(props.id)().body;
  const thought = () => {
    const now = body();
    return now.type === "thinking" ? now.text : undefined;
  };
  return (
    <div class="agent-part" classList={{ "chat-lit": props.lit }} data-item-id={props.id} data-kind={body().type}>
      <Show when={thought()} fallback={<ItemView id={props.id} store={props.store} />}>
        {(text) => <p class="agent-thought">{text()}</p>}
      </Show>
    </div>
  );
}

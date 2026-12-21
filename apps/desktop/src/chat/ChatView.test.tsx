import { cleanup, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { chatSnapshot, longThread } from "../dev/chatFixtures";
import type { ThreadSnapshot } from "../protocol/ThreadSnapshot";
import { ChatView } from "./ChatView";
import { settle, stubLayout } from "./testing";
import type { ThreadStore } from "./threadStore";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  localStorage.clear();
});

function snapshotOf(id: string): ThreadSnapshot {
  const snapshot = chatSnapshot(longThread(20).map((item) => ({ ...item, id: `${id}-${item.id}` })));
  return { ...snapshot, thread: { ...snapshot.thread, id } };
}

/** Two chats; opening "b" waits until `openB()` is called. */
function renderSwitch() {
  const conn = createFakeConnection({
    projects: [],
    sessions: [],
    threads: [],
    snapshots: { a: snapshotOf("a"), b: snapshotOf("b") },
  });
  const answer = conn.request.bind(conn);
  let openB: () => void = () => {};
  conn.request = ((method: string, params: { thread_id?: string }) => {
    if (method !== "thread.open" || params.thread_id !== "b") return answer(method as never, params as never);
    return new Promise((resolve) => (openB = () => resolve(answer(method, params as never))));
  }) as typeof conn.request;
  const [threadId, setThreadId] = createSignal("a");
  let held: ThreadStore | undefined;
  const hold = (store: ThreadStore) => {
    held = store;
    return () => {
      if (held === store) held = undefined;
    };
  };
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <ChatView threadId={threadId()} onStore={hold} />
    </ConnectionContext.Provider>
  ));
  const chats = () =>
    [...view.container.querySelectorAll<HTMLElement>(".chat-view")].map((el) => ({
      first: el.querySelector<HTMLElement>("[data-item-id]")?.dataset.itemId?.split("-")[0],
      coming: el.classList.contains("chat-coming"),
      going: el.classList.contains("chat-going"),
    }));
  const opened = (id: string) => conn.calls.filter((c) => c.method === "thread.open" && (c.params as { thread_id: string }).thread_id === id).length;
  const closed = (id: string) => conn.calls.some((c) => c.method === "thread.close" && (c.params as { thread_id: string }).thread_id === id);
  return { view, setThreadId, openB: () => openB(), chats, held: () => held, opened, closed };
}

describe("switching chats", () => {
  it("keeps_the_chat_in_view_until_the_next_has_its_items", async () => {
    const t = renderSwitch();
    await settle();
    const a = t.held();
    expect(t.chats()).toEqual([{ first: "a", coming: false, going: false }]);

    t.setThreadId("b");
    await settle();
    // The next chat's message box is there at once; its list waits unseen over the one in view.
    expect(t.chats()).toEqual([
      { first: undefined, coming: true, going: false },
      { first: "a", coming: false, going: true },
    ]);
    expect(t.view.container.querySelectorAll(".composer")).toHaveLength(2);
    expect(t.view.container.querySelector(".chat-going")?.hasAttribute("inert")).toBe(true);
    expect(t.held()).toBe(a);

    t.openB();
    await settle();
    expect(t.chats()).toEqual([{ first: "b", coming: false, going: false }]);
    expect(t.held()).not.toBe(a);
    expect(t.held()?.thread()?.id).toBe("b");
    expect(t.closed("a")).toBe(true);
  });

  it("going_back_before_the_next_opens_drops_it_and_keeps_the_first", async () => {
    const t = renderSwitch();
    await settle();
    t.setThreadId("b");
    await settle();
    t.setThreadId("a");
    await settle();
    expect(t.chats()).toEqual([{ first: "a", coming: false, going: false }]);
    expect(t.closed("b")).toBe(true);
    expect(t.closed("a")).toBe(false);
    expect(t.opened("a")).toBe(1);
  });

  it("typing_in_the_message_box_goes_on_in_the_next_chats_box", async () => {
    const t = renderSwitch();
    await settle();
    const box = () => t.view.container.querySelector<HTMLTextAreaElement>(".chat-view:not(.chat-going) .composer-input")!;
    box().focus();
    t.setThreadId("b");
    await settle();
    t.openB();
    await settle();
    expect(document.activeElement).toBe(box());
    expect(t.chats()).toEqual([{ first: "b", coming: false, going: false }]);
  });

  it("a_slow_open_shows_its_loading_state_after_a_quarter_second", async () => {
    const t = renderSwitch();
    await settle();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    t.setThreadId("b");
    await Promise.resolve();
    vi.advanceTimersByTime(249);
    expect(t.view.container.querySelectorAll(".chat-view")).toHaveLength(2);
    vi.advanceTimersByTime(1);
    expect(t.view.container.querySelectorAll(".chat-view")).toHaveLength(1);
    expect(t.view.container.querySelector(".chat-loading")).not.toBeNull();
    expect(t.held()?.phase()).toBe("loading");
  });
});

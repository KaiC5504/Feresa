import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createRoot } from "solid-js";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { CHAT_THREAD_ID, chatFixtures, chatSnapshot } from "../dev/chatFixtures";
import { PanelCards } from "../panel/PanelCards";
import type { TodoStatus } from "../protocol/TodoStatus";
import { turnRows } from "./turns";
import { makeItem, renderChat, settle, stubLayout, VIEWPORT_H } from "./testing";
import { createThreadStore } from "./threadStore";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  localStorage.clear();
});

const text = (id: string, body: string, streaming = false) =>
  makeItem(id, { type: "assistant_text", text: body, streaming });

describe("store", () => {
  it("a_delta_updates_only_its_own_item", async () => {
    const view = renderChat({
      items: [
        makeItem("u", { type: "user_message", text: "Hello", images: [], mentions: [], queued: false }),
        text("a", "First reply"),
        makeItem("t", {
          type: "tool_step",
          kind: "read",
          title: "Read",
          detail: "a.rs",
          status: "done",
          input: {},
        }),
        text("b", "Second", true),
      ],
    });
    await settle();
    const rows = [...view.container.querySelectorAll<HTMLElement>("[data-item-id]")];
    expect(rows.map((r) => r.dataset.itemId)).toEqual(["u", "a", "t", "b"]);

    const renders = new Map<string, number>();
    const observer = new MutationObserver((records) => {
      for (const record of records) {
        const node = record.target instanceof Element ? record.target : record.target.parentElement;
        const id = node?.closest<HTMLElement>("[data-item-id]")?.dataset.itemId ?? "outside";
        renders.set(id, (renders.get(id) ?? 0) + 1);
      }
    });
    observer.observe(view.container, { subtree: true, childList: true, characterData: true, attributes: true });

    view.emit({ type: "text_delta", item_id: "b", field: "text", text: " reply" });
    view.emit({ type: "text_delta", item_id: "b", field: "text", text: " grows" });
    await settle();
    await Promise.resolve();
    observer.disconnect();

    expect(view.getByText("Second reply grows")).toBeTruthy();
    expect(renders.get("b")).toBeGreaterThan(0);
    expect([...renders.keys()].filter((id) => id !== "b")).toEqual([]);
  });

  it("deltas_within_one_frame_are_applied_together", async () => {
    const view = renderChat({ items: [text("b", "A", true)] });
    await settle();
    const paragraph = () => view.container.querySelector('[data-item-id="b"] p')!;
    const seen: string[] = [];
    const observer = new MutationObserver(() => seen.push(paragraph()?.textContent ?? ""));
    observer.observe(view.container, { subtree: true, childList: true, characterData: true });
    for (const piece of ["B", "C", "D"]) view.emit({ type: "text_delta", item_id: "b", field: "text", text: piece });
    expect(paragraph().textContent).toBe("A");
    await settle();
    await Promise.resolve();
    observer.disconnect();
    expect(paragraph().textContent).toBe("ABCD");
    expect(seen.every((s) => s === "ABCD")).toBe(true);
  });

  it("a_gap_reopens_the_thread", async () => {
    const view = renderChat({ items: [text("a", "Before")] });
    await settle();
    const opens = () => view.conn.calls.filter((c) => c.method === "thread.open").length;
    expect(opens()).toBe(1);

    const snapshot = view.seed.snapshots[CHAT_THREAD_ID]!;
    snapshot.items = [text("a", "After the gap"), text("n", "New item")];
    snapshot.seq = 7;
    view.emit({ type: "text_delta", item_id: "a", field: "text", text: " lost" }, 5);
    await settle();
    await settle();

    expect(opens()).toBe(2);
    view.getByText("After the gap");
    view.getByText("New item");
    expect(view.queryByText(/lost/)).toBeNull();

    view.emit({ type: "text_delta", item_id: "n", field: "text", text: " continues" }, 8);
    await settle();
    view.getByText("New item continues");
  });

  it("a_reconnect_reopens_the_thread", async () => {
    const view = renderChat({ items: [text("a", "Before")] });
    await settle();
    view.seed.snapshots[CHAT_THREAD_ID]!.items = [text("a", "Reloaded")];
    view.conn.setState("closed");
    view.conn.setState("open");
    await settle();
    await settle();
    expect(view.conn.calls.filter((c) => c.method === "thread.open")).toHaveLength(2);
    view.getByText("Reloaded");
  });

  it("the_latest_pickers_are_kept_for_the_next_start", async () => {
    renderChat();
    await settle();
    const latest = JSON.parse(localStorage.getItem("feresa.meta.latest")!);
    expect(Object.keys(latest).sort()).toEqual(["effort", "efforts", "mode", "model", "model_efforts", "models", "modes"]);
    expect(latest.model).toBe("opus");
    expect(latest.models.map((m: { id: string }) => m.id)).toEqual(["opus", "sonnet", "haiku"]);
  });

  it("closing_the_view_stops_the_threads_events", async () => {
    const view = renderChat({ items: [text("a", "Hi")] });
    await settle();
    expect(view.conn.subscribed.has(CHAT_THREAD_ID)).toBe(true);
    cleanup();
    await settle();
    expect(view.conn.calls.filter((c) => c.method === "thread.close").map((c) => c.params)).toEqual([
      { thread_id: CHAT_THREAD_ID },
    ]);
    expect(view.conn.subscribed.has(CHAT_THREAD_ID)).toBe(false);
  });
});

describe("list", () => {
  it("only_a_window_of_a_2000_item_thread_is_in_the_document", async () => {
    const big = renderChat({ count: 2000 });
    await settle();
    await settle();
    const rows = big.container.querySelectorAll("[data-item-id]");
    expect(rows.length).toBeGreaterThan(0);
    expect(rows.length).toBeLessThan(80);
    const space = big.container.querySelector<HTMLElement>(".chat-space")!;
    expect(Number.parseFloat(space.style.height)).toBeGreaterThan(VIEWPORT_H * 10);
    // Opened at the bottom: the newest item is among those shown.
    const last = big.seed.snapshots[CHAT_THREAD_ID]!.items.at(-1)!;
    expect(big.container.querySelector(`[data-item-id="${last.id}"]`)).not.toBeNull();
  });

  it("older_items_load_at_the_top_without_a_jump", async () => {
    const view = renderChat({ count: 2000 });
    await settle();
    await settle();
    const scroller = view.container.querySelector<HTMLElement>(".chat-scroll")!;
    const items = view.seed.snapshots[CHAT_THREAD_ID]!.items;
    const firstShown = items[items.length - 300]!.id;
    expect(view.conn.calls.filter((c) => c.method === "thread.items")).toEqual([]);

    scroller.scrollTop = 0;
    fireEvent.scroll(scroller);
    await settle();
    await settle();

    expect(view.conn.calls.filter((c) => c.method === "thread.items").map((c) => c.params)).toEqual([
      { thread_id: CHAT_THREAD_ID, start: 1500, limit: 200 },
    ]);
    // The rows that went in above, at the estimated height each: the reader is moved down by exactly that.
    const rows = turnRows(view.store(), view.store().ids(), true, { stateOf: () => undefined, held: new Set(), lined: new Set() });
    const above = rows.keys.indexOf(rows.rowOf.get(firstShown)!);
    expect(above).toBeGreaterThan(0);
    expect(scroller.scrollTop).toBe(above * 96);
    const shownRow = rows.keys[above]!;
    expect(view.container.querySelector(`[data-row-id="${shownRow}"]`)).not.toBeNull();
    expect(view.container.querySelector(`[data-item-id="${items[1499]!.id}"]`)).toBeNull();
  });

  it("the_steps_stay_in_the_panel_when_they_stand_before_the_loaded_items", async () => {
    const steps = (status: TodoStatus) =>
      makeItem("steps", { type: "todo", entries: [{ text: "Fix it", status }] });
    const items = [steps("pending"), ...Array.from({ length: 320 }, (_, i) => text(`m${i}`, `Message ${i}`))];
    const seed = chatFixtures({ count: 0 });
    seed.snapshots[CHAT_THREAD_ID] = chatSnapshot(items);
    const conn = createFakeConnection(seed);
    const { store, dispose } = createRoot((dispose) => ({ store: createThreadStore(conn, CHAT_THREAD_ID), dispose }));
    const view = render(() => <PanelCards store={store} />, {
      wrapper: (props) => <ConnectionContext.Provider value={conn}>{props.children}</ConnectionContext.Provider>,
    });
    await settle();
    expect(store.ids()).toHaveLength(300);
    const card = view.getByRole("region", { name: "Progress" });
    within(card).getByText("0 of 1");

    const { seq } = seed.snapshots[CHAT_THREAD_ID]!;
    conn.emit("thread.event", { thread_id: CHAT_THREAD_ID, seq: seq + 1, event: { type: "upsert", item: steps("done") } });
    await settle();
    within(view.getByRole("region", { name: "Progress" })).getByText("1 of 1");
    expect(store.ids()).toHaveLength(300);

    await store.loadOlder();
    await settle();
    expect(store.ids()).toHaveLength(321);
    expect(store.ids()[0]).toBe("steps");
    within(view.getByRole("region", { name: "Progress" })).getByText("1 of 1");
    dispose();
  });

  it("a_chat_opens_at_its_end_without_drawing_its_first_rows", async () => {
    const drawn = new Set<string>();
    const observer = new MutationObserver((records) => {
      for (const { addedNodes } of records)
        for (const node of addedNodes)
          if (node instanceof Element)
            for (const row of [node, ...node.querySelectorAll("[data-item-id]")])
              if (row instanceof HTMLElement && row.dataset.itemId) drawn.add(row.dataset.itemId);
    });
    observer.observe(document.body, { subtree: true, childList: true });
    renderChat({ items: Array.from({ length: 200 }, (_, i) => text(`m${i}`, `Message ${i}`)) });
    await settle();
    observer.disconnect();
    expect(drawn).toContain("m199");
    expect(drawn).not.toContain("m0");
  });

  it("the_list_stays_pinned_only_when_at_the_bottom", async () => {
    const items = Array.from({ length: 30 }, (_, i) => text(`m${i}`, `Message ${i}`, i === 29));
    const view = renderChat({ items });
    await settle();
    const scroller = view.container.querySelector<HTMLElement>(".chat-scroll")!;
    const bottom = () => scroller.scrollHeight - scroller.clientHeight;
    expect(scroller.scrollTop).toBe(bottom());
    expect(view.queryByRole("button", { name: "Jump to latest" })).toBeNull();

    view.emit({ type: "upsert", item: text("m30", "Another") });
    await settle();
    expect(scroller.scrollTop).toBe(bottom());

    scroller.scrollTop = bottom() - 300;
    fireEvent.scroll(scroller);
    const before = scroller.scrollTop;
    view.emit({ type: "upsert", item: text("m31", "And another") });
    await settle();
    expect(scroller.scrollTop).toBe(before);
    const jump = view.getByRole("button", { name: "Jump to latest" });

    fireEvent.click(jump);
    await settle();
    expect(scroller.scrollTop).toBe(bottom());
    expect(view.queryByRole("button", { name: "Jump to latest" })).toBeNull();
  });
});

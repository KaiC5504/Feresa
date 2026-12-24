import { cleanup } from "@solidjs/testing-library";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { CHAT_THREAD_ID } from "../dev/chatFixtures";
import type { Item } from "../protocol/Item";
import { makeItem, renderChat, settle, stubLayout } from "./testing";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  localStorage.clear();
});

const items: Item[] = [
  makeItem("a", { type: "assistant_text", text: "The step runs are merged.", streaming: false }),
  makeItem("u", { type: "user_message", text: "/compact", images: [], mentions: [], queued: false }),
];

const rowIds = (root: HTMLElement) =>
  [...root.querySelectorAll<HTMLElement>(".chat-row")].map((row) => row.dataset.rowId);

/** The seconds on the card, which go up while a slow machine gets here. */
function expectCounting(card: Element, started_ms: number) {
  const [, minutes, seconds] = /^(\d+)m (\d+)s$/.exec(card.querySelector(".compact-time")!.textContent!)!;
  const shown = Number(minutes) * 60 + Number(seconds);
  expect(shown).toBeGreaterThanOrEqual(65);
  expect(shown).toBeLessThanOrEqual((Date.now() - started_ms) / 1000);
}

describe("compacting", () => {
  it("the_live_card_survives_a_chat_switch_and_counts_from_the_real_start", async () => {
    const started_ms = Date.now() - 65_000;
    const meta = { compacting: { started_ms, from_tokens: 522_564 } };
    let view = renderChat({ items, meta });
    await settle();
    expect(view.store().meta().compacting?.started_ms).toBe(started_ms);
    let card = view.container.querySelector(".compact-live")!;
    expect(card.textContent).toContain("Compacting");
    expectCounting(card, started_ms);

    // Switching away and back opens the chat again from what the core holds.
    cleanup();
    view = renderChat({ items, meta });
    await settle();
    expect(view.store().meta().compacting?.started_ms).toBe(started_ms);
    card = view.container.querySelector(".compact-live")!;
    expectCounting(card, started_ms);
    const count = card.querySelector(".compact-count")!.textContent!;
    expect(Number.parseInt(count, 10)).toBeLessThan(522);
    expect(count).toMatch(/^\d+k$/);
  });

  it("shows_no_count_when_the_start_count_is_unknown", async () => {
    const view = renderChat({ items, meta: { compacting: { started_ms: Date.now() } } });
    await settle();
    const card = view.container.querySelector(".compact-live")!;
    expect(card.querySelector(".compact-count")).toBeNull();
    expect(card.textContent).toContain("Compacting");
  });

  it("the_live_card_turns_into_the_finished_line_in_its_place", async () => {
    const view = renderChat({ items });
    await settle();
    const meta = view.store().meta();
    view.emit({ type: "meta", meta: { ...meta, compacting: { started_ms: Date.now(), from_tokens: 522_564 } } });
    await settle();
    const live = rowIds(view.container);
    expect(live.slice(0, -1)).toEqual(["a", "u", "turn:u"]);
    expect(view.container.querySelector(".chat-row:last-child .compact-live")).not.toBeNull();

    // A message typed now queues after it, and the card stays where the notice will land.
    view.emit({
      type: "upsert",
      item: makeItem("q", { type: "user_message", text: "Then go on", images: [], mentions: [], queued: true }),
    });
    await settle();
    const queue = rowIds(view.container);
    expect(queue.slice(0, 2)).toEqual(["a", "u"]);
    expect(queue.at(-1)).toBe("live:queue");

    view.emit({
      type: "upsert",
      item: makeItem("n", {
        type: "notice",
        kind: "compaction",
        text: "The conversation was compacted from 522564 to 35670 tokens.",
        compacted: { before: 522_564, after: 35_670, duration_ms: 14_200 },
      }),
    });
    view.emit({ type: "meta", meta });
    await settle();
    expect(rowIds(view.container)).toEqual(["a", "u", "turn:u", "n", "live:queue"]);
    expect(view.container.querySelector(".compact-live")).toBeNull();
    const done = view.container.querySelector('[data-item-id="n"] .compact-done')!;
    // The card still showed about 522k, so the figure eases down to the real end.
    const first = Number.parseInt(done.querySelectorAll("b")[1]!.textContent!, 10);
    expect(first).toBeGreaterThan(35);
    await new Promise((resolve) => setTimeout(resolve, 400));
    await settle();
    expect(done.textContent).toBe("Compacted 522k → 35k tokens · 14s");
    expect(done.querySelector(".compact-bar")).toBeNull();
    // Played once: the store no longer holds a count to ease from.
    expect(view.store().local('n', "compactLanded", undefined)[0]()).toEqual({});
    // It keeps the card's height; one more line arriving later is notice height.
    expect(done.classList.contains("compact-landed")).toBe(true);
    view.emit({
      type: "upsert",
      item: makeItem("n2", {
        type: "notice",
        kind: "compaction",
        text: "The conversation was compacted from 90000 to 20000 tokens.",
        compacted: { before: 90_000, after: 20_000, duration_ms: 3_000 },
      }),
    });
    await settle();
    expect(view.container.querySelector('[data-item-id="n2"] .compact-done')!.classList.contains("compact-landed")).toBe(
      false,
    );
  });

  it("a_real_end_above_the_shown_count_rises_to_it_instead_of_jumping", async () => {
    const view = renderChat({ items });
    await settle();
    const meta = view.store().meta();
    // Ten minutes in, the card shows its floor: 51,000 falling toward 30 % of it.
    view.emit({ type: "meta", meta: { ...meta, compacting: { started_ms: Date.now() - 600_000, from_tokens: 51_000 } } });
    await settle();
    expect(view.container.querySelector(".compact-count")!.textContent).toBe("17k");
    view.emit({
      type: "upsert",
      item: makeItem("n", {
        type: "notice",
        kind: "compaction",
        text: "The conversation was compacted from 51000 to 35670 tokens.",
        compacted: { before: 51_000, after: 35_670, duration_ms: 21_000 },
      }),
    });
    view.emit({ type: "meta", meta });
    await settle();
    const after = () => view.container.querySelectorAll('[data-item-id="n"] .compact-done b')[1]!.textContent!;
    const first = Number.parseInt(after(), 10);
    expect(first).toBeGreaterThanOrEqual(17);
    expect(first).toBeLessThan(35);
    await new Promise((resolve) => setTimeout(resolve, 300));
    await settle();
    expect(after()).toBe("35k");
    expect(view.container.querySelector('[data-item-id="n"] .compact-done')!.textContent).toBe(
      "Compacted 51k → 35k tokens · 21s",
    );
  });

  it("no_line_keeps_the_card_height_when_the_item_before_the_card_has_left_the_list", async () => {
    const earlier = makeItem("n0", {
      type: "notice",
      kind: "compaction",
      text: "The conversation was compacted from 90000 to 20000 tokens.",
      compacted: { before: 90_000, after: 20_000, duration_ms: 3_000 },
    });
    const view = renderChat({ items: [earlier, ...items] });
    await settle();
    const meta = view.store().meta();
    view.emit({ type: "meta", meta: { ...meta, compacting: { started_ms: Date.now(), from_tokens: 522_564 } } });
    await settle();

    // The chat opens again on a snapshot without "u", the item the card came after, that also ends it.
    const snapshot = view.seed.snapshots[CHAT_THREAD_ID]!;
    snapshot.items = [
      earlier,
      items[0]!,
      makeItem("n", {
        type: "notice",
        kind: "compaction",
        text: "The conversation was compacted from 522564 to 35670 tokens.",
        compacted: { before: 522_564, after: 35_670, duration_ms: 14_200 },
      }),
    ];
    snapshot.meta = meta;
    snapshot.seq = 9;
    view.emit({ type: "meta", meta }, 5);
    await settle();
    await settle();
    expect(rowIds(view.container)).toEqual(["n0", "a", "n"]);
    expect(view.container.querySelectorAll(".compact-landed")).toHaveLength(0);
  });

  it("a_finished_line_from_history_or_after_a_reload_is_notice_height", async () => {
    const view = renderChat({
      items: [
        ...items,
        makeItem("n", {
          type: "notice",
          kind: "compaction",
          text: "The conversation was compacted from 522564 to 35670 tokens.",
          compacted: { before: 522_564, after: 35_670, duration_ms: 14_200 },
        }),
      ],
    });
    await settle();
    const done = view.container.querySelector('[data-item-id="n"] .compact-done')!;
    expect(done.textContent).toBe("Compacted 522k → 35k tokens · 14s");
    expect(done.classList.contains("compact-landed")).toBe(false);
  });

  it("the_live_card_has_one_steady_status_for_screen_readers", async () => {
    const view = renderChat({ items, meta: { compacting: { started_ms: Date.now(), from_tokens: 522_564 } } });
    await settle();
    const card = view.container.querySelector(".compact-live")!;
    expect(view.getByRole("status").textContent).toBe("Compacting the conversation");
    expect(card.querySelector(".compact-count")!.getAttribute("aria-hidden")).toBe("true");
    expect(card.querySelector(".compact-side")!.getAttribute("aria-hidden")).toBe("true");
  });

  it("an_old_compaction_notice_without_figures_shows_its_text", async () => {
    const view = renderChat({
      items: [makeItem("n", { type: "notice", kind: "compaction", text: "The conversation was compacted from 44842 to 15839 tokens." })],
    });
    await settle();
    expect(view.container.querySelector(".compact-done")).toBeNull();
    expect(view.getByText("The conversation was compacted from 44842 to 15839 tokens.")).toBeTruthy();
  });

  it("a_finished_line_without_a_duration_leaves_the_time_out", async () => {
    const view = renderChat({
      items: [
        makeItem("n", {
          type: "notice",
          kind: "compaction",
          text: "The conversation was compacted from 1234567 to 999 tokens.",
          compacted: { before: 1_234_567, after: 999 },
        }),
      ],
    });
    await settle();
    expect(view.container.querySelector(".compact-done")!.textContent).toBe("Compacted 1.2M → 999 tokens");
  });
});

import { cleanup, fireEvent } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { Item } from "../protocol/Item";
import type { ReadMark } from "../protocol/ReadMark";
import type { Worked } from "../protocol/Worked";
import { addRead } from "./news";
import { makeItem, renderChat, settle, stubLayout, VIEWPORT_H } from "./testing";

/** What every row measures: two and a bit fit the viewport. */
const ROW_H = 300;

beforeAll(stubLayout);
beforeEach(() => {
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return { height: this.classList.contains("chat-row") ? ROW_H : 0 } as DOMRect;
  });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
});
afterEach(() => {
  vi.restoreAllMocks();
  cleanup();
  localStorage.clear();
});

const done: Worked = { ms: 9_000, outcome: "completed" };
const sent = (id: string, at: number, worked: Worked = done) =>
  makeItem(id, { type: "user_message", text: `Ask ${id}`, images: [], mentions: [], queued: false, worked }, { at_ms: at });
const say = (id: string, at: number) =>
  makeItem(id, { type: "assistant_text", text: "x".repeat(700), streaming: false }, { turn_id: id, at_ms: at });

async function chat(items: Item[], read: ReadMark | undefined, there = true) {
  const [present, setPresent] = createSignal(there, { equals: false });
  const view = renderChat({ items, read, present, status: "idle" });
  await settle();
  await settle();
  const scroller = view.container.querySelector<HTMLElement>(".chat-scroll")!;
  const marked = () =>
    [...view.container.querySelectorAll<HTMLElement>('[data-new="new"]')].map((line) => line.closest<HTMLElement>("[data-row-id]")!.dataset.rowId);
  const rows = () => [...view.container.querySelectorAll<HTMLElement>("[data-row-id]")].map((row) => row.dataset.rowId);
  const reads = () => view.conn.calls.filter((call) => call.method === "thread.read").map((call) => (call.params as { read: ReadMark }).read);
  const scroll = async (top: number) => {
    scroller.scrollTop = top;
    fireEvent.scroll(scroller);
    await settle();
  };
  const finish = async (...items: Item[]) => {
    for (const item of items) view.emit({ type: "upsert", item });
    await settle();
  };
  return { ...view, scroller, marked, rows, reads, scroll, finish, setPresent };
}

const four = [sent("u", 1), say("a", 10), say("b", 20), say("c", 30), say("d", 40)];

describe("what is new", () => {
  it("the_chat_opens_at_the_first_new_answer_and_none_of_the_new_ones_is_folded", async () => {
    const view = await chat(four, { to_ms: 10 });
    expect(view.rows()).toEqual(["u", "turn:u", "a", "b", "c", "d"]);
    expect(view.marked()).toEqual(["b", "c", "d"]);
    expect(view.scroller.scrollTop).toBe(3 * ROW_H - 56);
  });

  it("with_nothing_new_it_opens_at_the_end_and_folds_as_always", async () => {
    const view = await chat(four, { to_ms: 40 });
    expect(view.marked()).toEqual([]);
    expect(view.rows()).toEqual(["u", "turn:u", "a", "d"]);
    expect(view.scroller.scrollTop).toBe(4 * ROW_H - VIEWPORT_H);
    expect(view.reads()).toEqual([]);
  });

  it("a_core_that_keeps_no_mark_shows_nothing_as_new", async () => {
    const view = await chat(four, undefined);
    expect(view.marked()).toEqual([]);
  });

  it("an_answer_is_read_once_its_end_was_on_screen_and_stays_new_meanwhile", async () => {
    const view = await chat(four, { to_ms: 10 });
    // b and c end within the first screen, d does not.
    expect(view.reads().at(-1)).toEqual({ to_ms: 30 });
    await view.scroll(6 * ROW_H - VIEWPORT_H);
    expect(view.reads().at(-1)).toEqual({ to_ms: 40 });
    expect(view.marked()).toEqual(["b", "c", "d"]);
  });

  it("nothing_is_read_while_the_owner_is_not_there", async () => {
    const view = await chat(four, { to_ms: 10 }, false);
    expect(view.reads()).toEqual([]);
    view.setPresent(true);
    await settle();
    expect(view.reads().at(-1)).toEqual({ to_ms: 30 });
  });

  it("one_skipped_on_the_way_to_the_end_stays_unread", async () => {
    const many = [sent("u", 1), ...Array.from({ length: 8 }, (_, i) => say(`s${i}`, 10 * (i + 1)))];
    const view = await chat(many, { to_ms: 0 });
    const last = view.reads().at(-1)!;
    await view.scroll(10 * ROW_H - VIEWPORT_H);
    const after = view.reads().at(-1)!;
    expect(after.to_ms).toBe(last.to_ms);
    expect(after.after).toEqual(["s5", "s6", "s7"]);
  });

  it("coming_back_takes_the_mark_off_what_was_read", async () => {
    const view = await chat(four, { to_ms: 10 });
    view.setPresent(false);
    view.setPresent(true);
    await settle();
    expect(view.marked()).toEqual(["d"]);
    // The reader is scrolled up in them, so they do not fold.
    expect(view.rows()).toEqual(["u", "turn:u", "a", "b", "c", "d"]);
  });

  it("writing_back_takes_every_mark_off", async () => {
    const view = await chat(four, { to_ms: 10 });
    await view.store().send("Thanks", [], []);
    await settle();
    expect(view.marked()).toEqual([]);
  });

  it("an_answer_seen_as_it_comes_in_is_read_and_not_marked", async () => {
    const view = await chat([sent("u", 1), say("a", 10)], { to_ms: 10 });
    await view.finish(say("b", 20));
    expect(view.rows()).toEqual(["u", "turn:u", "a", "b"]);
    expect(view.marked()).toEqual([]);
  });

  it("answers_that_come_while_the_owner_is_away_are_marked_and_the_list_waits_at_the_first", async () => {
    const view = await chat([sent("u", 1), say("a", 10)], { to_ms: 10 }, false);
    await view.finish(say("b", 20));
    await view.finish(say("c", 30));
    await view.finish(say("d", 40));
    expect(view.marked()).toEqual(["b", "c", "d"]);
    expect(view.scroller.scrollTop).toBeLessThanOrEqual(3 * ROW_H - 56);
    expect(view.reads()).toEqual([]);
  });
});

it("a_mark_only_grows", () => {
  expect(addRead({ to_ms: 5, after: ["b"] }, { to_ms: 3, after: ["b", "c"] })).toEqual({ to_ms: 5, after: ["b", "c"] });
  expect(addRead({ to_ms: 5, after: ["b"] }, { to_ms: 9 })).toEqual({ to_ms: 9 });
});

import { cleanup, fireEvent } from "@solidjs/testing-library";
import { createRoot, createSignal } from "solid-js";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { Item } from "../protocol/Item";
import type { ReadMark } from "../protocol/ReadMark";
import type { Worked } from "../protocol/Worked";
import { addRead, createNews } from "./news";
import { makeItem, nextFrame, renderChat, settle, stubLayout, VIEWPORT_H } from "./testing";

/** What every row measures: two and a bit fit the viewport. */
const ROW_H = 300;

/** Reports every row's height once it is watched, as the browser does before it paints. */
class RowObserver {
  constructor(private report: ResizeObserverCallback) {}
  observe(el: Element) {
    if (!el.classList.contains("chat-row")) return;
    const entry = { target: el, borderBoxSize: [{ blockSize: ROW_H, inlineSize: 0 }] } as unknown as ResizeObserverEntry;
    queueMicrotask(() => el.isConnected && this.report([entry], this));
  }
  unobserve() {}
  disconnect() {}
}

beforeAll(() => {
  vi.stubGlobal("ResizeObserver", RowObserver);
  stubLayout();
});
afterAll(() => vi.unstubAllGlobals());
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

  it("only_the_rows_in_sight_are_drawn_for_the_first_frame_and_those_around_them_after_it", async () => {
    const many = [sent("u", 1), ...Array.from({ length: 30 }, (_, i) => say(`s${i}`, 10 * (i + 1)))];
    const view = renderChat({ items: many, read: { to_ms: 0 }, status: "idle", present: () => false });
    const rows = () => [...view.container.querySelectorAll<HTMLElement>("[data-row-id]")].map((row) => row.dataset.rowId);
    // The frame's callbacks run right before it is painted.
    await nextFrame();
    const inSight = Math.ceil(VIEWPORT_H / ROW_H) + 1;
    const first = rows();
    expect(first.length).toBeGreaterThan(0);
    expect(first.length).toBeLessThanOrEqual(inSight);
    const scroller = view.container.querySelector<HTMLElement>(".chat-scroll")!;
    /** How far below the top of the view the row `id` is. */
    const placeOf = (id: string) => {
      const above = /translateY\(([\d.]+)px\)/.exec(view.container.querySelector<HTMLElement>(".chat-window")!.style.transform)![1];
      return Number(above) + rows().indexOf(id) * ROW_H - scroller.scrollTop;
    };
    const place = placeOf("s0");
    await vi.waitFor(() => expect(rows().length).toBeGreaterThan(inSight));
    expect(rows()).toEqual(expect.arrayContaining(first));
    expect(placeOf("s0")).toBe(place);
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

  it("the_list_still_waits_at_the_first_after_many_more_have_come", async () => {
    const view = await chat([sent("u", 1), say("a", 10)], { to_ms: 10 }, false);
    for (let i = 0; i < 8; i++) await view.finish(say(`n${i}`, 20 + i));
    expect(view.scroller.scrollTop).toBe(3 * ROW_H - 56);
    view.setPresent(true);
    await settle();
    expect(view.scroller.scrollTop).toBe(3 * ROW_H - 56);
    // From here on nothing moves them, whatever comes in below.
    await view.finish(say("later", 90));
    expect(view.scroller.scrollTop).toBe(3 * ROW_H - 56);
  });

  it("one_that_comes_in_below_a_reader_scrolled_up_is_new_and_moves_nothing", async () => {
    const view = await chat(four, { to_ms: 40 });
    await view.scroll(0);
    await view.finish(say("e", 50));
    expect(view.scroller.scrollTop).toBe(0);
    expect(view.store().read()).toEqual({ to_ms: 40 });
    expect(view.rows()).toContain("e");
  });

  it("writing_from_the_first_new_answer_goes_to_the_end", async () => {
    const view = await chat([...four, say("e", 50), say("f", 60)], { to_ms: 10 });
    expect(view.scroller.scrollTop).toBe(3 * ROW_H - 56);
    const input = view.container.querySelector<HTMLTextAreaElement>("textarea")!;
    fireEvent.input(input, { target: { value: "Thanks" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await settle();
    await settle();
    expect(view.marked()).toEqual([]);
    expect(view.scroller.scrollTop).toBe(view.scroller.scrollHeight - VIEWPORT_H);
  });

  it("the_turns_first_answer_keeps_its_line_as_its_mark_goes", async () => {
    const view = await chat([sent("u", 1), say("a", 10), say("b", 20)], { to_ms: 1 });
    const lines = () => view.container.querySelectorAll('[data-row-id="a"] .answer-line').length;
    expect(lines()).toBe(1);
    await view.store().send("Thanks", [], []);
    await settle();
    expect(view.marked()).toEqual([]);
    expect(lines()).toBe(1);
  });
});

it("what_is_not_loaded_yet_is_not_read_with_what_comes_after_it", () => {
  const marks: ReadMark[] = [];
  const said = [{ id: "x", at: 80 }, { id: "y", at: 90 }];
  createRoot((dispose) => {
    const news = createNews({ read: () => ({ to_ms: 10 }), markRead: (mark: ReadMark) => void marks.push(mark) } as never, () => true);
    news.read([said[0]!], said, false);
    news.read([said[1]!], said, true);
    dispose();
  });
  expect(marks).toEqual([{ to_ms: 10, after: ["x"] }, { to_ms: 90 }]);
});

it("a_mark_only_grows", () => {
  expect(addRead({ to_ms: 5, after: ["b"] }, { to_ms: 3, after: ["b", "c"] })).toEqual({ to_ms: 5, after: ["b", "c"] });
  expect(addRead({ to_ms: 5, after: ["b"] }, { to_ms: 9 })).toEqual({ to_ms: 9 });
});

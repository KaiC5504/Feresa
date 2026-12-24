import { cleanup, fireEvent } from "@solidjs/testing-library";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import type { Item } from "../protocol/Item";
import type { ItemBody } from "../protocol/ItemBody";
import type { Worked } from "../protocol/Worked";
import { makeItem, renderChat, settle, stubLayout } from "./testing";

beforeAll(stubLayout);
afterEach(() => {
  vi.useRealTimers();
  cleanup();
  localStorage.clear();
});

const sent = (id: string, worked?: Worked, extra: Partial<Item> = {}) =>
  makeItem(id, { type: "user_message", text: `Ask ${id}`, images: [], mentions: [], queued: false, ...(worked && { worked }) }, extra);
const say = (id: string, turn = "t", at = 0) =>
  makeItem(id, { type: "assistant_text", text: `Text ${id}`, streaming: false }, { turn_id: turn, at_ms: at });
const step = (id: string, turn = "t", at = 0) =>
  makeItem(id, { type: "tool_step", kind: "command", title: `Run ${id}`, status: "done", input: {} }, { turn_id: turn, at_ms: at });
const agent = (id: string, status: "running" | "done") =>
  makeItem(id, { type: "subagent", label: `Agent ${id}`, prompt: "Look", status, background: true });
const question = (id: string) =>
  makeItem(id, { type: "question", state: "allowed", prompts: [{ header: "Pick", question: "Which?", multi_select: false, options: [] }], answers: [["One"]] } as ItemBody);
const notice = (id: string, kind: "error" | "retry" | "info", text: string) => makeItem(id, { type: "notice", kind, text });

async function chat(items: Item[], status: "idle" | "running" | "failed" = "idle") {
  const view = renderChat({ items });
  view.emit({ type: "status", status });
  await settle();
  await settle();
  const rows = () => [...view.container.querySelectorAll<HTMLElement>(".chat-row[data-row-id]")].map((row) => row.dataset.rowId);
  const line = (key: string) => view.container.querySelector<HTMLElement>(`[data-row-id="${key}"] .turn-line`);
  return { ...view, rows, line };
}

const done = (ms: number, outcome: Worked["outcome"] = "completed"): Worked => ({ ms, outcome });

describe("folded turns", () => {
  it("a_finished_turn_shows_its_time_and_its_answer_until_it_is_opened", async () => {
    const view = await chat([sent("u", done(224_000)), say("a"), step("c1"), step("c2"), say("b"), step("c3"), say("z")]);
    expect(view.rows()).toEqual(["u", "turn:u", "z"]);
    expect(view.line("turn:u")!.textContent).toBe("Worked for 3m 44s");
    expect(view.line("turn:u")!.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(view.line("turn:u")!);
    await settle();
    expect(view.rows()).toEqual(["u", "turn:u", "a", "c1", "b", "c3", "z"]);
    expect(view.line("turn:u")!.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(view.line("turn:u")!);
    await settle();
    expect(view.rows()).toEqual(["u", "turn:u", "z"]);
  });

  it("nothing_is_folded_while_the_agent_works_and_the_time_goes_up", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    const view = await chat([sent("u", { ms: 60_000, since_ms: Date.now() - 5_000 }), say("a"), step("c1"), say("b")], "running");
    expect(view.rows().slice(0, 5)).toEqual(["u", "turn:u", "a", "c1", "b"]);
    expect(view.line("turn:u")!.textContent).toBe("Working for 1m 5s");
    expect(view.line("turn:u")!.tagName).toBe("DIV");
    view.emit({ type: "upsert", item: sent("u", done(66_000)) });
    view.emit({ type: "status", status: "idle" });
    await settle();
    expect(view.rows()).toEqual(["u", "turn:u", "b"]);
    expect(view.line("turn:u")!.textContent).toBe("Worked for 1m 6s");
  });

  it("an_answer_with_no_steps_before_it_has_nothing_to_open", async () => {
    const view = await chat([sent("u", done(4_000)), say("a")]);
    expect(view.rows()).toEqual(["u", "turn:u", "a"]);
    expect(view.line("turn:u")!.tagName).toBe("DIV");
  });

  it("questions_with_their_lead_in_and_agents_still_at_work_stay_in_sight", async () => {
    const view = await chat([
      sent("u", done(9_000)),
      say("a"),
      step("c1"),
      say("lead"),
      question("q"),
      agent("over", "done"),
      step("c2"),
      agent("busy", "running"),
      say("z"),
    ]);
    expect(view.rows()).toEqual(["u", "turn:u", "lead", "q", "busy", "z"]);
    view.emit({ type: "upsert", item: agent("busy", "done") });
    await settle();
    expect(view.rows()).toEqual(["u", "turn:u", "lead", "q", "z"]);
  });

  it("a_lead_in_that_is_also_its_turns_answer_stays_in_sight", async () => {
    const said = (id: string, turn: string, length: number) =>
      makeItem(id, { type: "assistant_text", text: "x".repeat(length), streaming: false }, { turn_id: turn });
    const items = [sent("u", done(9_000)), said("a", "t1", 700), said("lead", "t2", 40), question("q"), said("b", "t3", 50), said("z", "t4", 700)];
    const view = await chat(items);
    expect(view.rows()).toEqual(["u", "turn:u", "a", "lead", "q", "z"]);
  });

  it("a_stopped_turn_says_so_and_keeps_no_half_answer", async () => {
    const view = await chat([sent("u", done(41_000, "stopped")), say("a"), step("c1")]);
    expect(view.rows()).toEqual(["u", "turn:u"]);
    expect(view.line("turn:u")!.textContent).toBe("Stopped after 41s");
  });

  it("a_failed_turn_keeps_its_error_and_retry", async () => {
    const view = await chat([sent("u", done(12_000, "failed")), notice("r", "retry", "Trying again"), step("c1"), notice("e", "error", "The network is down.")], "failed");
    expect(view.rows()).toEqual(["u", "turn:u", "e"]);
    expect(view.line("turn:u")!.textContent).toBe("Failed after 12s");
    view.getByRole("button", { name: "Retry" });
  });

  it("a_turn_a_background_agent_woke_keeps_every_answer_and_folds_only_what_was_over", async () => {
    const items = [sent("u", { ms: 5_000, since_ms: 100, outcome: "completed" }), step("c1", "t1", 10), say("a", "t1", 20), step("c2", "t2", 110), say("b", "t2", 120), step("c3", "t2", 130)];
    const view = await chat(items, "running");
    expect(view.rows().slice(0, 6)).toEqual(["u", "turn:u", "a", "c2", "b", "c3"]);
    view.emit({ type: "upsert", item: say("z", "t2", 140) });
    view.emit({ type: "upsert", item: sent("u", done(9_000)) });
    view.emit({ type: "status", status: "idle" });
    await settle();
    expect(view.rows()).toEqual(["u", "turn:u", "a", "z"]);
  });

  it("of_many_answers_the_first_the_last_and_a_longer_one_before_a_short_last_stay", async () => {
    const long = (id: string, turn: string, at: number, length: number) =>
      makeItem(id, { type: "assistant_text", text: "x".repeat(length), streaming: false }, { turn_id: turn, at_ms: at });
    const answers = [long("a", "t1", 1, 100), long("b", "t2", 2, 500), long("c", "t3", 3, 500), long("d", "t4", 4, 110)];
    const short = await chat([sent("u", done(9_000)), ...answers, long("z", "t5", 5, 100)]);
    expect(short.rows()).toEqual(["u", "turn:u", "a", "c", "z"]);
    cleanup();
    const full = await chat([sent("u", done(9_000)), ...answers, long("z", "t5", 5, 600)]);
    expect(full.rows()).toEqual(["u", "turn:u", "a", "z"]);
    fireEvent.click(full.line("turn:u")!);
    await settle();
    expect(full.rows()).toEqual(["u", "turn:u", "a", "b", "c", "d", "z"]);
  });

  it("a_line_with_the_time_parts_the_answers_and_the_first_ones_time_is_on_the_turns_line", async () => {
    const day = new Date();
    day.setHours(18, 38, 0, 0);
    const at = day.getTime();
    const view = await chat([sent("u", done(9_000)), step("c1", "t1", at), say("a", "t1", at), say("z", "t2", at + 8 * 60_000)]);
    const times = [...view.container.querySelectorAll("time")].map((time) => [time.closest<HTMLElement>("[data-row-id]")!.dataset.rowId, time.textContent]);
    expect(times).toEqual([
      ["turn:u", "18:38"],
      ["z", "18:46"],
    ]);
  });

  it("a_turn_from_before_times_were_kept_goes_by_its_items", async () => {
    const view = await chat([sent("u", undefined, { at_ms: 1_000 }), step("c1", "t", 5_000), say("z", "t", 91_000), sent("v"), say("y")]);
    expect(view.line("turn:u")!.textContent).toBe("Worked for 1m 30s");
    expect(view.rows()).toEqual(["u", "turn:u", "z", "v", "y"]);
  });

  it("a_turn_the_reader_is_scrolled_up_in_stays_open_as_it_ends", async () => {
    const long = Array.from({ length: 30 }, (_, i) => say(`s${i}`));
    const view = await chat([sent("u", { ms: 0, since_ms: Date.now() }), ...long, say("z")], "running");
    const scroller = view.container.querySelector<HTMLElement>(".chat-scroll")!;
    fireEvent.wheel(scroller, { deltaY: -100 });
    scroller.scrollTop = 0;
    fireEvent.scroll(scroller);
    await settle();
    expect(view.rows()).toContain("s1");
    view.emit({ type: "upsert", item: sent("u", done(9_000)) });
    view.emit({ type: "status", status: "idle" });
    await settle();
    expect(view.rows()).toContain("s1");
    expect(view.line("turn:u")!.getAttribute("aria-expanded")).toBe("true");
  });

  it("it_also_stays_open_when_the_next_message_goes_out_at_once", async () => {
    const long = Array.from({ length: 30 }, (_, i) => say(`s${i}`));
    const view = await chat([sent("u", { ms: 0, since_ms: Date.now() }), ...long, say("z")], "running");
    const scroller = view.container.querySelector<HTMLElement>(".chat-scroll")!;
    fireEvent.wheel(scroller, { deltaY: -100 });
    scroller.scrollTop = 0;
    fireEvent.scroll(scroller);
    await settle();
    view.emit({ type: "upsert", item: sent("u", done(9_000)) });
    view.emit({ type: "upsert", item: sent("next", { ms: 0, since_ms: Date.now() }) });
    await settle();
    expect(view.rows()).toContain("s1");
    expect(view.line("turn:u")!.getAttribute("aria-expanded")).toBe("true");
  });
});

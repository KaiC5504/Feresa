import { cleanup } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { Item } from "../protocol/Item";
import type { ItemBody } from "../protocol/ItemBody";
import { makeItem, renderChat, stubLayout } from "./testing";
import { STILL_MS } from "./waiting";

beforeAll(stubLayout);
// The chat applies what arrives once a frame, so the frames run on the test's clock too.
beforeEach(() => {
  vi.useFakeTimers({
    toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date", "requestAnimationFrame", "cancelAnimationFrame"],
  });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  localStorage.clear();
});

const FRAME = 16;
/** Lets what was sent arrive and apply on the next frame. */
const settle = () => vi.advanceTimersByTimeAsync(FRAME);
const wait = (ms: number) => vi.advanceTimersByTimeAsync(ms);

const answer = (id: string, text: string, streaming = false) => makeItem(id, { type: "assistant_text", text, streaming });
const sent = (id: string, text: string, extra: Partial<Item> = {}, queued = false) =>
  makeItem(id, { type: "user_message", text, images: [], mentions: [], queued }, extra);
const command = (id: string, status: "running" | "done"): Item =>
  makeItem(id, {
    type: "tool_step",
    kind: "command",
    title: "Run the tests",
    detail: "npm test",
    status,
    input: {},
  } as ItemBody);

const rowIds = (root: HTMLElement) =>
  [...root.querySelectorAll<HTMLElement>(".chat-row")].map((row) => row.dataset.rowId);
const waitingRow = (root: HTMLElement) => root.querySelector<HTMLElement>('.chat-row[data-row-id="live:waiting"]');

/** A chat whose last turn is over, so the next message starts one. */
async function idleChat(items: Item[] = [answer("a", "Done.")]) {
  const view = renderChat({ items });
  view.emit({ type: "status", status: "idle" });
  await settle();
  return view;
}

describe("waiting for Claude", () => {
  it("shows_at_the_end_on_the_frame_the_owners_message_lands", async () => {
    const view = await idleChat();
    expect(waitingRow(view.container)).toBeNull();

    view.emit({ type: "upsert", item: sent("u", "Why does the build fail?", { at_ms: Date.now() }) });
    view.emit({ type: "status", status: "starting" });
    await settle();
    expect(rowIds(view.container)).toEqual(["a", "u", "turn:u", "live:waiting"]);
    const row = waitingRow(view.container)!;
    expect(row.querySelector(".waiting-word")!.textContent).toBe("Thinking…");
    expect(row.querySelector(".waiting-time")!.textContent).toBe("(0s)");
    expect(row.querySelector('[role="status"]')!.textContent).toBe("Claude is working");
  });

  it("goes_on_the_frame_the_first_text_streams_in", async () => {
    const view = await idleChat();
    view.emit({ type: "upsert", item: sent("u", "Why?", { at_ms: Date.now() }) });
    view.emit({ type: "status", status: "running" });
    await settle();
    expect(waitingRow(view.container)).not.toBeNull();

    view.emit({ type: "upsert", item: answer("r", "The lock file", true) });
    await settle();
    expect(rowIds(view.container)).toEqual(["a", "u", "turn:u", "r"]);
  });

  it("goes_when_the_first_thinking_streams_in", async () => {
    const view = await idleChat();
    view.emit({ type: "upsert", item: sent("u", "Why?", { at_ms: Date.now() }) });
    view.emit({ type: "status", status: "running" });
    await settle();
    view.emit({ type: "upsert", item: makeItem("t", { type: "thinking", text: "The runner", streaming: true }) });
    await settle();
    expect(waitingRow(view.container)).toBeNull();
  });

  it("comes_back_after_the_end_of_a_turn_has_been_still_for_a_second", async () => {
    const view = await idleChat();
    view.emit({ type: "upsert", item: sent("u", "Why?", { at_ms: Date.now() }) });
    view.emit({ type: "status", status: "running" });
    view.emit({ type: "upsert", item: answer("r", "I'll look at the log.", true) });
    await settle();
    view.emit({ type: "upsert", item: answer("r", "I'll look at the log.") });
    await settle();
    expect(waitingRow(view.container)).toBeNull();
    await wait(STILL_MS - 1);
    expect(waitingRow(view.container)).toBeNull();
    await wait(1);
    const row = waitingRow(view.container)!;
    expect(rowIds(view.container).at(-1)).toBe("live:waiting");
    // It counts from when the chat went still, not from when it showed.
    expect(row.querySelector(".waiting-time")!.textContent).toBe("(1s)");
    await wait(1000);
    expect(row.querySelector(".waiting-time")!.textContent).toBe("(2s)");
  });

  it("a_quick_hand_off_from_text_to_its_step_never_shows_it", async () => {
    const view = await idleChat();
    view.emit({ type: "upsert", item: sent("u", "Why?", { at_ms: Date.now() }) });
    view.emit({ type: "status", status: "running" });
    view.emit({ type: "upsert", item: answer("r", "I'll look at the log.", true) });
    await settle();
    view.emit({ type: "upsert", item: answer("r", "I'll look at the log.") });
    await settle();
    await wait(STILL_MS / 2);
    view.emit({ type: "upsert", item: command("c", "running") });
    await settle();
    await wait(STILL_MS * 5);
    expect(waitingRow(view.container)).toBeNull();
  });

  it("a_new_row_at_the_end_starts_the_stillness_over", async () => {
    const view = await idleChat();
    view.emit({ type: "upsert", item: sent("u", "Why?", { at_ms: Date.now() }) });
    view.emit({ type: "status", status: "running" });
    view.emit({ type: "upsert", item: command("c", "running") });
    await settle();
    view.emit({ type: "upsert", item: command("c", "done") });
    await settle();
    await wait(STILL_MS);
    expect(waitingRow(view.container)).not.toBeNull();

    view.emit({ type: "upsert", item: makeItem("n", { type: "notice", kind: "retry", text: "The API was busy." }) });
    await settle();
    expect(rowIds(view.container).at(-1)).toBe("n");
    await wait(STILL_MS);
    expect(rowIds(view.container).at(-1)).toBe("live:waiting");
  });

  it("is_not_shown_while_a_step_runs_or_claude_waits_on_the_owner", async () => {
    const view = await idleChat();
    view.emit({ type: "upsert", item: sent("u", "Why?", { at_ms: Date.now() }) });
    view.emit({ type: "status", status: "running" });
    view.emit({ type: "upsert", item: command("c", "running") });
    await settle();
    await wait(STILL_MS * 3);
    expect(waitingRow(view.container)).toBeNull();

    view.emit({ type: "upsert", item: command("c", "done") });
    view.emit({
      type: "upsert",
      item: makeItem("p", {
        type: "approval",
        kind: "command",
        title: "Run gh run view?",
        detail: "gh run view 8812",
        can_allow_for_session: true,
        state: "pending",
      } as ItemBody),
    });
    view.emit({ type: "status", status: "needs_approval" });
    await settle();
    await wait(STILL_MS * 3);
    expect(waitingRow(view.container)).toBeNull();
  });

  it("a_step_running_above_an_answered_approval_keeps_it_away", async () => {
    const view = renderChat({
      items: [
        sent("u", "Run it"),
        command("c", "running"),
        makeItem("p", {
          type: "approval",
          kind: "command",
          title: "Run npm test?",
          detail: "npm test",
          can_allow_for_session: true,
          state: "allowed",
        } as ItemBody),
      ],
    });
    await settle();
    await wait(STILL_MS * 3);
    expect(waitingRow(view.container)).toBeNull();
  });

  it("a_message_queued_behind_a_running_step_does_not_bring_it", async () => {
    const view = renderChat({ items: [sent("u", "Run it"), command("c", "running"), sent("q", "Then push", {}, true)] });
    await settle();
    await wait(STILL_MS * 3);
    expect(waitingRow(view.container)).toBeNull();
  });

  it("a_queued_message_is_passed_over", async () => {
    const view = await idleChat();
    view.emit({ type: "upsert", item: sent("u", "Why?", { at_ms: Date.now() }) });
    view.emit({ type: "status", status: "running" });
    view.emit({ type: "upsert", item: command("c", "running") });
    await settle();
    view.emit({ type: "upsert", item: command("c", "done") });
    await settle();
    // Queued just after the step: the line still waits out the stillness, counting from the step.
    await wait(STILL_MS / 2);
    view.emit({ type: "upsert", item: sent("q", "Then push", { at_ms: Date.now() }, true) });
    await settle();
    expect(waitingRow(view.container)).toBeNull();
    await wait(STILL_MS / 2);
    const row = waitingRow(view.container)!;
    expect(row.querySelector(".waiting-time")!.textContent).toBe("(1s)");

    // Another one queued while the line shows leaves it as it is.
    await wait(1000);
    view.emit({ type: "upsert", item: sent("q2", "And tag it", { at_ms: Date.now() }, true) });
    await settle();
    expect(waitingRow(view.container)?.querySelector(".waiting-time")!.textContent).toBe("(2s)");
  });

  it("a_message_queued_right_after_sending_keeps_counting_from_the_sent_one", async () => {
    const view = await idleChat();
    view.emit({ type: "upsert", item: sent("u", "Why?", { at_ms: Date.now() }) });
    view.emit({ type: "status", status: "starting" });
    await settle();
    await wait(2000);
    view.emit({ type: "upsert", item: sent("q", "Then push", { at_ms: Date.now() }, true) });
    await settle();
    expect(waitingRow(view.container)?.querySelector(".waiting-time")!.textContent).toBe("(2s)");
  });

  it("is_not_shown_while_compacting", async () => {
    const view = await idleChat();
    view.emit({ type: "upsert", item: sent("u", "/compact", { at_ms: Date.now() }) });
    view.emit({ type: "status", status: "running" });
    await settle();
    const meta = view.store().meta();
    view.emit({ type: "meta", meta: { ...meta, compacting: { started_ms: Date.now(), from_tokens: 90_000 } } });
    await settle();
    expect(waitingRow(view.container)).toBeNull();
    expect(view.container.querySelector(".chat-row:last-child .compact-live")).not.toBeNull();
  });

  it("goes_when_the_turn_ends_is_stopped_or_fails", async () => {
    for (const status of ["idle", "failed"] as const) {
      const view = await idleChat();
      view.emit({ type: "upsert", item: sent("u", "Why?", { at_ms: Date.now() }) });
      view.emit({ type: "status", status: "running" });
      await settle();
      expect(waitingRow(view.container)).not.toBeNull();
      view.emit({ type: "status", status });
      await settle();
      expect(waitingRow(view.container)).toBeNull();
      cleanup();
    }
  });

  it("opening_a_chat_mid_wait_shows_it_at_once_counting_from_the_owners_message", async () => {
    const view = renderChat({ items: [answer("a", "Done."), sent("u", "Why?", { at_ms: Date.now() - 63_000 })] });
    await settle();
    expect(waitingRow(view.container)!.querySelector(".waiting-time")!.textContent).toBe("(1m 3s)");
  });

  it("opening_a_chat_still_after_a_step_shows_it_at_once", async () => {
    const view = renderChat({ items: [sent("u", "Run it"), command("c", "done")] });
    await settle();
    expect(rowIds(view.container)).toEqual(["u", "turn:u", "c", "live:waiting"]);
  });

  it("loading_older_history_leaves_it_and_its_count_alone", async () => {
    const older = Array.from({ length: 400 }, (_, i) => sent(`old-${i}`, `Line ${i}`));
    const items = [...older, sent("u", "Run it"), command("c", "done")];
    const view = renderChat({ items });
    await settle();
    await wait(2000);
    const time = () => waitingRow(view.container)?.querySelector(".waiting-time")?.textContent;
    expect(time()).toBe("(2s)");
    expect(view.store().hasOlder()).toBe(true);

    await view.store().loadOlder();
    await settle();
    expect(time()).toBe("(2s)");
  });

  it("never_shows_after_the_turn_while_only_background_agents_work", async () => {
    const view = await idleChat();
    const meta = view.store().meta();
    view.emit({ type: "meta", meta: { ...meta, background_agents: 2 } });
    await settle();
    await wait(STILL_MS * 3);
    expect(waitingRow(view.container)).toBeNull();
  });
});

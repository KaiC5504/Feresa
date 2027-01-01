import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { RpcFailure } from "../client/connection";
import type { Item } from "../protocol/Item";
import type { ItemBody } from "../protocol/ItemBody";
import { somethingOpen } from "../state/idle";
import { forgetHeldImages } from "./draftImages";
import { readEdits } from "./queueEdit";
import { makeItem, renderChat, settle, stubLayout } from "./testing";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  localStorage.clear();
  readEdits();
  forgetHeldImages();
});

const answer = makeItem("a", { type: "assistant_text", text: "Hi", streaming: false });
const message = (id: string, extra: Partial<Extract<ItemBody, { type: "user_message" }>> = {}): Item =>
  makeItem(id, { type: "user_message", text: `Say ${id}`, images: [], mentions: [], queued: true, ...extra });

async function queued(...items: Item[]) {
  const view = renderChat({ items: [answer, ...items] });
  view.emit({ type: "status", status: "running" });
  await settle();
  const ids = () => [...view.container.querySelectorAll<HTMLElement>("[data-queued-id]")].map((el) => el.dataset.queuedId);
  const row = (id: string) => within(view.container.querySelector<HTMLElement>(`[data-queued-id="${id}"]`)!);
  const asked = (method: string) =>
    view.conn.calls.filter((c) => c.method === `thread.${method}`).map(({ params }) => {
      const { thread_id: _, ...rest } = params as { thread_id: string };
      return rest;
    });
  const press = (id: string, name: string) => fireEvent.click(row(id).getByRole("button", { name }));
  const box = () => view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
  const refuse = (method: string, words: string) => {
    const request = view.conn.request.bind(view.conn);
    view.conn.request = ((name: string, params: unknown) =>
      name === `thread.${method}`
        ? Promise.reject(new RpcFailure("conflict", words))
        : request(name as "hello", params as never)) as typeof view.conn.request;
  };
  return { ...view, ids, row, asked, press, box, refuse };
}

describe("queued messages", () => {
  it("wait_after_everything_else_in_the_order_they_go_out", async () => {
    const t = await queued(message("x"), message("y"));
    expect(t.ids()).toEqual(["x", "y"]);
    t.emit({ type: "upsert", item: makeItem("b", { type: "assistant_text", text: "More", streaming: false }) });
    t.emit({ type: "moved", item_id: "y", before: "x" });
    await settle();
    expect(t.ids()).toEqual(["y", "x"]);
    const rows = () => [...t.container.querySelectorAll<HTMLElement>(".chat-row")].map((el) => el.dataset.rowId);
    expect(rows().at(-1)).toBe("live:queue");
    expect(rows().slice(0, 2)).toEqual(["a", "b"]);

    t.emit({ type: "removed", item_id: "x" });
    t.emit({ type: "upsert", item: message("y", { queued: false }) });
    await settle();
    expect(rows().slice(0, 3)).toEqual(["a", "b", "y"]);
    expect(t.ids()).toEqual([]);
  });

  it("are_cancelled_and_moved", async () => {
    const t = await queued(message("x"), message("y"), message("z"));
    expect((t.row("x").getByRole("button", { name: "Move up" }) as HTMLButtonElement).disabled).toBe(true);
    expect((t.row("z").getByRole("button", { name: "Move down" }) as HTMLButtonElement).disabled).toBe(true);
    t.press("x", "Move down");
    t.press("y", "Move down");
    t.press("z", "Move up");
    t.press("y", "Cancel this message");
    await settle();
    expect(t.asked("queue_move")).toEqual([{ item_id: "x", before: "z" }, { item_id: "y" }, { item_id: "z", before: "y" }]);
    expect(t.asked("queue_remove")).toEqual([{ item_id: "y" }]);
  });

  it("one_alone_has_no_arrows", async () => {
    const t = await queued(message("x"));
    expect(t.row("x").queryByRole("button", { name: "Move up" })).toBeNull();
  });

  it("send_now_says_claude_reads_it_next_and_offers_nothing_more", async () => {
    const t = await queued(message("x"), message("y"));
    t.press("y", "Send now");
    await settle();
    expect(t.asked("send_now")).toEqual([{ item_id: "y" }]);
    t.row("y").getByText("Claude reads this next");
    expect(t.row("y").queryByRole("button")).toBeNull();
    // Claude ended before it read it, so it waits like the others.
    t.emit({ type: "status", status: "idle" });
    await settle();
    t.row("y").getByRole("button", { name: "Send now" });
  });

  it("one_claude_has_already_still_says_so_when_the_chat_is_opened_again", async () => {
    const before = await queued(message("x"), message("y"));
    before.press("y", "Send now");
    before.emit({ type: "upsert", item: message("y", { given: true }) });
    await settle();
    before.row("y").getByText("Claude reads this next");
    cleanup();

    const t = await queued(message("y", { given: true }), message("x"));
    t.row("y").getByText("Claude reads this next");
    expect(t.row("y").queryByRole("button")).toBeNull();
    fireEvent.keyDown(document.body, { key: "Enter", ctrlKey: true, shiftKey: true });
    await settle();
    expect(t.asked("send_now")).toEqual([{ item_id: "x" }]);
    t.emit({ type: "upsert", item: message("y") });
    await settle();
    t.row("y").getByRole("button", { name: "Send now" });
  });

  it("one_handed_back_while_the_chat_runs_can_be_sent_again", async () => {
    const t = await queued(message("x"));
    t.press("x", "Send now");
    t.emit({ type: "upsert", item: message("x", { given: true }) });
    await settle();
    t.emit({ type: "upsert", item: message("x") });
    await settle();
    t.row("x").getByRole("button", { name: "Send now" });
  });

  it("a_send_now_the_core_refuses_says_why", async () => {
    const t = await queued(message("x"));
    t.refuse("send_now", "That message is not waiting any more.");
    t.press("x", "Send now");
    await settle();
    t.row("x").getByText("That message is not waiting any more.");
    t.row("x").getByRole("button", { name: "Send now" });
  });

  it("ctrl_shift_enter_sends_the_first", async () => {
    const t = await queued(message("x"), message("y"));
    expect(t.row("x").getByRole("button", { name: "Send now" }).getAttribute("title")).toBe("Ctrl+Shift+Enter");
    t.box().focus();
    expect(fireEvent.keyDown(t.box(), { key: "Enter", ctrlKey: true, shiftKey: true })).toBe(false);
    await settle();
    expect(t.asked("send_now")).toEqual([{ item_id: "x" }]);
    expect(t.asked("send")).toEqual([]);
  });

  it("ctrl_shift_enter_passes_over_one_sent_already", async () => {
    const t = await queued(message("x"), message("y"));
    t.press("x", "Send now");
    fireEvent.keyDown(document.body, { key: "Enter", ctrlKey: true, shiftKey: true });
    await settle();
    expect(t.asked("send_now")).toEqual([{ item_id: "x" }, { item_id: "y" }]);
  });

  it("in_a_failed_chat_leave_sending_to_retry", async () => {
    const t = await queued(message("x"));
    t.emit({ type: "status", status: "failed" });
    await settle();
    expect(t.queryByRole("button", { name: "Send now" })).toBeNull();
    t.row("x").getByRole("button", { name: "Cancel this message" });
  });

  it("more_than_three_fold_to_two", async () => {
    const t = await queued(message("1"), message("2"), message("3"), message("4"));
    expect(t.ids()).toEqual(["1", "2"]);
    fireEvent.click(t.getByRole("button", { name: "Show all 4 queued" }));
    expect(t.ids()).toEqual(["1", "2", "3", "4"]);
    fireEvent.click(t.getByRole("button", { name: "Show fewer" }));
    expect(t.ids()).toEqual(["1", "2"]);
    cleanup();
    // A fourth that comes while three show is not hidden as it arrives.
    const u = await queued(message("1"), message("2"), message("3"));
    u.emit({ type: "upsert", item: message("4") });
    await settle();
    expect(u.ids()).toEqual(["1", "2", "3", "4"]);
  });
});

describe("a queued message open in the message box", () => {
  const FILE = { path: "docs", folder: true };
  async function editing() {
    const t = await queued(message("x", { text: "Fix it\n\n@docs", mentions: ["docs"], attachments: [FILE] }), message("y"));
    fireEvent.input(t.box(), { target: { value: "My draft" } });
    t.press("x", "Edit in the message box");
    await settle();
    await settle();
    return t;
  }

  it("is_held_changed_and_saved_and_the_draft_comes_back", async () => {
    const t = await editing();
    expect(t.asked("queue_hold")).toEqual([{ item_id: "x", hold: true }]);
    expect(t.box().value).toBe("Fix it");
    expect(document.activeElement).toBe(t.box());
    expect(t.container.querySelectorAll(".composer .file-chip")).toHaveLength(1);
    t.row("x").getByText("Editing in the message box");
    expect(t.queryByRole("button", { name: "Stop" })).toBeNull();

    fireEvent.input(t.box(), { target: { value: "Fix it well" } });
    fireEvent.keyDown(t.box(), { key: "Enter" });
    await settle();
    expect(t.asked("queue_edit")).toEqual([
      { item_id: "x", text: "Fix it well\n\n@docs", images: [], mentions: ["docs"], attachments: [FILE] },
    ]);
    expect(t.asked("send")).toEqual([]);
    expect(t.box().value).toBe("My draft");
    expect(document.activeElement).toBe(t.box());
    t.row("x").getByRole("button", { name: "Send now" });
  });

  it("escape_leaves_it_as_it_was", async () => {
    const t = await editing();
    fireEvent.input(t.box(), { target: { value: "Something else" } });
    fireEvent.keyDown(t.box(), { key: "Escape" });
    await settle();
    expect(t.asked("queue_hold").at(-1)).toEqual({ item_id: "x", hold: false });
    expect([t.asked("queue_edit"), t.asked("stop")]).toEqual([[], []]);
    expect(t.box().value).toBe("My draft");
    t.press("x", "Edit in the message box");
    await settle();
    await settle();
    expect(t.box().value).toBe("Fix it");
  });

  it("is_not_sent_by_the_shortcut", async () => {
    const t = await editing();
    fireEvent.keyDown(t.box(), { key: "Enter", ctrlKey: true, shiftKey: true });
    await settle();
    expect(t.asked("send_now")).toEqual([]);
  });

  it("gone_meanwhile_leaves_the_changed_text_in_the_message_box", async () => {
    const t = await editing();
    fireEvent.input(t.box(), { target: { value: "Fix it well" } });
    t.emit({ type: "upsert", item: message("x", { queued: false }) });
    await settle();
    await settle();
    expect(t.box().value).toBe("Fix it well\n\nMy draft");
    t.getByText("That message went out before your change was saved. Here is your changed text.");
  });

  it("gone_meanwhile_and_unchanged_leaves_the_draft_alone", async () => {
    const t = await editing();
    t.emit({ type: "upsert", item: message("x", { queued: false }) });
    await settle();
    await settle();
    expect(t.box().value).toBe("My draft");
    expect(t.queryByRole("alert")).toBeNull();
  });

  it("gone_meanwhile_with_a_file_taken_out_leaves_the_change_in_the_message_box", async () => {
    const t = await editing();
    fireEvent.click(t.getByRole("button", { name: /^Remove/ }));
    t.emit({ type: "upsert", item: message("x", { queued: false }) });
    await settle();
    await settle();
    expect(t.box().value).toBe("Fix it\n\nMy draft");
  });

  it("is_still_open_in_a_new_window_and_holds_one_back_from_swapping_this_one", async () => {
    const t = await editing();
    fireEvent.input(t.box(), { target: { value: "Fix it well" } });
    expect(somethingOpen()).toBe(true);
    t.unmount();
    // Another chat is in view.
    expect(somethingOpen()).toBe(true);

    readEdits();
    expect(somethingOpen()).toBe(false);
    const again = await queued(message("x"));
    expect(again.asked("queue_hold")).toEqual([{ item_id: "x", hold: true }]);
    expect(again.box().value).toBe("Fix it well");
    expect(somethingOpen()).toBe(true);
    again.unmount();

    readEdits();
    const late = await queued(message("x", { queued: false }));
    await settle();
    expect(late.box().value).toBe("Fix it well\n\nMy draft");
    late.getByText("That message went out before your change was saved. Here is your changed text.");
  });

  it("comes_in_front_of_an_open_question", async () => {
    const t = await queued(message("x"));
    const prompts = [{ header: "H", question: "Where?", multi_select: false, options: [{ label: "Above", description: "" }] }];
    t.emit({ type: "upsert", item: makeItem("q", { type: "question", state: "pending", prompts }) });
    await settle();
    expect(t.queryByRole("textbox", { name: "Message" })).toBeNull();
    t.press("x", "Edit in the message box");
    await settle();
    await settle();
    expect(t.box().value).toBe("Say x");
    expect(document.activeElement).toBe(t.box());
  });

  it("a_save_the_core_refuses_keeps_the_text", async () => {
    const t = await editing();
    t.refuse("queue_edit", "Claude already has that message.");
    fireEvent.input(t.box(), { target: { value: "Fix it well" } });
    fireEvent.keyDown(t.box(), { key: "Enter" });
    await settle();
    expect(t.box().value).toBe("Fix it well");
    t.getByText("Claude already has that message.");
  });
});

import { cleanup, fireEvent } from "@solidjs/testing-library";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { CHAT_THREAD_ID } from "../dev/chatFixtures";
import type { RewindFiles } from "../protocol/RewindFiles";
import { makeItem, renderChat, settle, stubLayout } from "./testing";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  localStorage.clear();
});

const sent = (id: string) =>
  makeItem(id, { type: "user_message", text: `Ask ${id}`, images: [], mentions: [], queued: false, worked: { ms: 4_000, outcome: "completed" } });
const say = (id: string) => makeItem(id, { type: "assistant_text", text: `Text ${id}`, streaming: false }, { turn_id: id });

const items = [sent("u1"), say("a1"), sent("u2"), say("a2")];
const changed: RewindFiles = {
  type: "ready",
  changes: [
    { path: "src/a.ts", removed: false, own: false },
    { path: "new.ts", removed: true, own: false },
    { path: "mine.ts", removed: false, own: true },
  ],
};

async function chat(options: Omit<Parameters<typeof renderChat>[0] & {}, "items"> = {}, status: "idle" | "running" = "idle") {
  const view = renderChat({ items, ...options });
  view.emit({ type: "status", status });
  // What the fake core says next comes after that.
  view.seed.snapshots[CHAT_THREAD_ID]!.seq = 1;
  await settle();
  await settle();
  const button = (name: string, within: ParentNode = document) =>
    [...within.querySelectorAll<HTMLButtonElement>("button, [role='menuitem']")].find((one) => one.textContent?.startsWith(name));
  const row = (id: string) => view.container.querySelector<HTMLElement>(`[data-row-id="${id}"]`)!;
  const box = () => view.container.querySelector<HTMLTextAreaElement>(".composer-input")!;
  const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]');
  const ask = async (id: string) => {
    fireEvent.click(button("Rewind", row(id))!);
    await settle();
    return dialog()!;
  };
  const press = async (name: string, within: ParentNode = document) => {
    fireEvent.click(button(name, within)!);
    await settle();
    await settle();
  };
  const shown = () => [...view.container.querySelectorAll("[data-item-id]")].map((one) => (one as HTMLElement).dataset.itemId);
  return { ...view, button, row, box, dialog, ask, press, shown };
}

describe("rewind", () => {
  it("the_message_goes_back_to_the_box_with_its_files_until_undone", async () => {
    const view = await chat({ rewinds: { u2: changed } });
    const request = vi.spyOn(view.conn, "request");
    const dialog = await view.ask("u2");
    expect([...dialog.querySelectorAll(".rewind-files li")].map((one) => one.textContent)).toEqual([
      "src/a.tsgoes back",
      "new.tsremoved, it is new",
      "mine.tsgoes back",
    ]);
    expect(dialog.querySelector(".rewind-lost")!.textContent).toContain("mine.ts");
    await view.press("Rewind chat and files", dialog);
    expect(request).toHaveBeenCalledWith("thread.rewind", expect.objectContaining({ item_id: "u2", files: true, losing: ["mine.ts"] }));
    expect(view.dialog()).toBeNull();
    expect(view.shown()).toEqual(["u1", "a1"]);
    expect(view.box().value).toBe("Ask u2");
    expect(view.container.querySelector(".rewound-says")!.textContent).toBe("Rewound 1 message, 3 files put back");
    await view.press("Undo");
    expect(view.shown()).toEqual(["u1", "a1", "u2", "a2"]);
    expect(view.box().value).toBe("");
    expect(view.container.querySelector(".rewound")).toBeNull();
  });

  it("only_the_conversation_goes_back_when_that_is_picked_and_undo_keeps_what_was_typed", async () => {
    const view = await chat({ rewinds: { u1: changed } });
    const request = vi.spyOn(view.conn, "request");
    const dialog = await view.ask("u1");
    fireEvent.click(dialog.querySelector('input[type="radio"]')!);
    expect(dialog.querySelector(".rewind-files")).toBeNull();
    await view.press("Rewind chat", dialog);
    expect(request).toHaveBeenCalledWith("thread.rewind", expect.objectContaining({ files: false, losing: [] }));
    expect(view.container.querySelector(".rewound-says")!.textContent).toBe("Rewound 2 messages");
    fireEvent.input(view.box(), { target: { value: "Ask u1, another way" } });
    await view.press("Undo");
    expect(view.box().value).toBe("Ask u1, another way");
  });

  it("files_that_have_to_stay_say_why", async () => {
    const view = await chat({ rewinds: { u2: { type: "stay", reason: "Another chat changed them." } } });
    const dialog = await view.ask("u2");
    expect(dialog.textContent).toContain("Another chat changed them.");
    expect(dialog.querySelector("input")).toBeNull();
    expect(view.button("Rewind chat", dialog)!.textContent).toBe("Rewind chat");
  });

  it("a_rewind_that_fails_says_so_and_changes_nothing", async () => {
    const view = await chat();
    const request = view.conn.request.bind(view.conn);
    vi.spyOn(view.conn, "request").mockImplementation(((name: "thread.rewind", params: never) =>
      name === "thread.rewind" ? Promise.reject(new Error("mine.ts has changed")) : request(name, params)) as never);
    const dialog = await view.ask("u2");
    await view.press("Rewind chat", dialog);
    expect(view.dialog()!.querySelector('[role="alert"]')!.textContent).toBe("mine.ts has changed");
    expect(view.box().value).toBe("");
    expect(view.shown()).toEqual(["u1", "a1", "u2", "a2"]);
  });

  it("nothing_goes_back_while_the_agent_works", async () => {
    const view = await chat({}, "running");
    expect(view.button("Rewind")).toBeUndefined();
    view.emit({ type: "status", status: "idle" });
    await settle();
    expect(view.button("Rewind")).toBeDefined();
  });
});

describe("fork", () => {
  it("a_reply_goes_on_in_a_tab_or_a_session", async () => {
    const onFork = vi.fn(() => Promise.resolve());
    const view = await chat({ onFork });
    await view.press("Fork", view.row("a1"));
    await view.press("New tab");
    expect(onFork).toHaveBeenLastCalledWith(expect.anything(), "a1", false);
    await view.press("Fork", view.row("a1"));
    await view.press("New sessionA worktree of its own");
    expect(onFork).toHaveBeenLastCalledWith(expect.anything(), "a1", true);
  });

  it("the_menu_offers_only_what_the_project_can_do_and_a_failure_is_said", async () => {
    const onFork = vi.fn(() => Promise.reject(new Error("No room.")));
    const view = await chat({ onFork, fork: { worktree: false, files: false } });
    await view.press("Fork", view.row("a2"));
    expect(document.querySelectorAll('[role="menuitem"]')).toHaveLength(1);
    await view.press("New tab");
    expect(view.row("a2").querySelector('[role="alert"]')!.textContent).toBe("No room.");
  });

  it("the_reply_being_written_has_no_fork_yet", async () => {
    const view = await chat({ onFork: () => Promise.resolve() }, "running");
    expect(view.button("Fork", view.row("a1"))).toBeDefined();
    expect(view.button("Fork", view.row("a2"))).toBeUndefined();
  });
});

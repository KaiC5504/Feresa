import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { ConnectionContext, RpcFailure } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { CHAT_THREAD_ID, chatFixtures, chatMeta } from "../dev/chatFixtures";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import { ChatView } from "./ChatView";
import { forgetHeldImages, keepFiles } from "./draftImages";
import { chatDraftKey } from "./drafts";
import { rememberMeta } from "./metaCache";
import { makeItem, renderChat, settle, stubLayout } from "./testing";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  localStorage.clear();
  forgetHeldImages();
});

const sends = (view: ReturnType<typeof renderChat>) =>
  view.conn.calls.filter((c) => c.method === "thread.send").map((c) => c.params);

/** Makes the fake core refuse `method` from now on. */
function fail(view: ReturnType<typeof renderChat>, method: string, error: Error) {
  const request = view.conn.request.bind(view.conn);
  view.conn.request = ((name: string, params: unknown) => {
    if (name !== method) return request(name as "hello", params as never);
    view.conn.calls.push({ method: name, params });
    return Promise.reject(error);
  }) as typeof view.conn.request;
}

function type(box: HTMLTextAreaElement, value: string) {
  box.value = value;
  box.setSelectionRange(value.length, value.length);
  fireEvent.input(box);
}

/** An empty chat of its own, so no other test has left its meta cached. */
function renderNewChat(threadId: string, meta: ThreadMeta) {
  const seed = chatFixtures({ count: 0 });
  const base = seed.snapshots[CHAT_THREAD_ID]!;
  const thread = { ...base.thread, id: threadId };
  const conn = createFakeConnection({
    ...seed,
    threads: [...seed.threads, thread],
    snapshots: { ...seed.snapshots, [threadId]: { ...base, thread, meta } },
  });
  return render(() => (
    <ConnectionContext.Provider value={conn}>
      <ChatView threadId={threadId} />
    </ConnectionContext.Provider>
  ));
}

describe("composer", () => {
  it("enter_sends_and_shift_enter_does_not", async () => {
    const view = renderChat();
    await settle();
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    type(box, "First line");
    const shifted = fireEvent.keyDown(box, { key: "Enter", shiftKey: true });
    expect(shifted).toBe(true);
    await settle();
    expect(sends(view)).toEqual([]);

    type(box, "First line\nsecond");
    expect(fireEvent.keyDown(box, { key: "Enter" })).toBe(false);
    await settle();
    expect(sends(view)).toEqual([{ thread_id: "chat-thread", text: "First line\nsecond", images: [], mentions: [] }]);
    expect(box.value).toBe("");
  });

  it("a_chat_with_background_agents_working_keeps_send", async () => {
    const view = renderChat({ items: [makeItem("a", { type: "assistant_text", text: "They are working.", streaming: false })] });
    await settle();
    view.emit({ type: "status", status: "idle" });
    view.emit({ type: "meta", meta: { ...chatMeta(), background_agents: 2 } });
    await settle();
    // The turn is over: a new message goes straight to Claude, which takes it while they work.
    view.getByRole("button", { name: "Send" });
    expect(view.queryByRole("button", { name: "Stop" })).toBeNull();
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    type(box, "Check on them");
    fireEvent.keyDown(box, { key: "Enter" });
    await settle();
    expect(sends(view)).toEqual([{ thread_id: "chat-thread", text: "Check on them", images: [], mentions: [] }]);
  });

  it("send_becomes_stop_while_running", async () => {
    const view = renderChat({ items: [makeItem("a", { type: "assistant_text", text: "Hi", streaming: false })] });
    await settle();
    view.emit({ type: "status", status: "idle" });
    await settle();
    view.getByRole("button", { name: "Send" });
    expect(view.queryByRole("button", { name: "Stop" })).toBeNull();

    view.emit({ type: "status", status: "running" });
    await settle();
    expect(view.queryByRole("button", { name: "Send" })).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Stop" }));
    await settle();
    expect(view.conn.calls.filter((c) => c.method === "thread.stop")).toHaveLength(1);

    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    type(box, "Also add tests");
    fireEvent.keyDown(box, { key: "Enter" });
    await settle();
    expect(sends(view)).toEqual([{ thread_id: "chat-thread", text: "Also add tests", images: [], mentions: [] }]);
  });

  it("a_pasted_image_goes_with_the_message", async () => {
    const view = renderChat();
    await settle();
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    const file = new File([new Uint8Array([137, 80, 78, 71])], "shot.png", { type: "image/png" });
    fireEvent.paste(box, { clipboardData: { files: [file], items: [], types: ["Files"], getData: () => "" } });
    await new Promise((resolve) => setTimeout(resolve, 20));
    await settle();
    view.getByRole("button", { name: "Remove shot.png" });
    type(box, "Like this");
    fireEvent.keyDown(box, { key: "Enter" });
    await settle();
    expect(sends(view)).toEqual([
      {
        thread_id: "chat-thread",
        text: "Like this",
        images: [{ media_type: "image/png", data_base64: "iVBORw==" }],
        mentions: [],
      },
    ]);
    expect(view.queryByRole("button", { name: "Remove shot.png" })).toBeNull();
  });

  it("mention_and_slash_pickers_insert_their_pick", async () => {
    const view = renderChat();
    await settle();
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;

    type(box, "Look at @iss");
    await new Promise((resolve) => setTimeout(resolve, 250));
    await settle();
    expect(view.conn.calls.filter((c) => c.method === "files.search").at(-1)?.params).toEqual({
      session_id: "chat-session",
      query: "iss",
      limit: 20,
    });
    fireEvent.click(view.getByRole("option", { name: /src\/github\/issues.rs/ }));
    expect(box.value).toBe("Look at @src/github/issues.rs ");

    type(box, "/");
    await settle();
    view.getByRole("option", { name: /compact/ });
    type(box, "/rev");
    await settle();
    expect(view.queryByRole("option", { name: /compact/ })).toBeNull();
    fireEvent.keyDown(box, { key: "Enter" });
    expect(box.value).toBe("/review ");
    expect(sends(view)).toEqual([]);

    type(box, "/review @src/github/issues.rs ");
    fireEvent.keyDown(box, { key: "Enter" });
    await settle();
    expect(sends(view)).toEqual([
      { thread_id: "chat-thread", text: "/review @src/github/issues.rs", images: [], mentions: ["src/github/issues.rs"] },
    ]);
  });

  it("the_box_holds_attach_model_and_send_and_the_line_under_it_mode_and_remote", async () => {
    const view = renderChat();
    await settle();
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    expect(box.placeholder).toBe("Ask Claude anything. @ for files, / for commands");
    const bar = view.container.querySelector<HTMLElement>(".composer-bar")!;
    const names = [...bar.querySelectorAll("button")].map((b) => b.getAttribute("aria-label"));
    // The fixture chat is working, so Stop stands where Send goes.
    expect(names).toEqual(["Attach", "Model: Opus High", "Stop"]);
    const under = view.container.querySelector<HTMLElement>(".composer-under")!;
    const how = [...under.querySelectorAll("button")].map((b) => b.getAttribute("aria-label"));
    expect(how).toEqual(["Mode: Ask before edits", "Remote Control"]);
  });

  it("the_model_chip_shows_model_and_effort", async () => {
    const view = renderChat();
    await settle();
    const chip = view.getByRole("button", { name: "Model: Opus High" });
    expect(chip.textContent).toBe("Opus High");
    expect(chip.querySelector(".claude-mark")).not.toBeNull();
    fireEvent.click(chip);
    const opus = within(view.getByRole("group", { name: "Model" })).getByRole("menuitemradio", { name: "Opus" });
    opus.focus();
    fireEvent.keyDown(opus, { key: "ArrowRight" });
    fireEvent.click(within(view.getByRole("menu", { name: "Effort" })).getByRole("menuitemradio", { name: "Low" }));
    await settle();
    expect(view.conn.calls.filter((c) => c.method === "thread.set_model").map((c) => c.params)).toEqual([
      { thread_id: "chat-thread", model: "opus", effort: "low" },
    ]);
  });

  it("attach_adds_picked_images_like_a_paste", async () => {
    const view = renderChat();
    await settle();
    const input = view.container.querySelector<HTMLInputElement>(".composer input[type=file]")!;
    expect(input.accept).toBe("image/png,image/jpeg,image/gif,image/webp");
    expect(input.multiple).toBe(true);
    const click = vi.spyOn(input, "click").mockImplementation(() => {});
    fireEvent.click(view.getByRole("button", { name: "Attach" }));
    expect(click).toHaveBeenCalledOnce();

    const file = new File([new Uint8Array([137, 80, 78, 71])], "picked.png", { type: "image/png" });
    Object.defineProperty(input, "files", { configurable: true, value: [file] });
    fireEvent.change(input);
    await new Promise((resolve) => setTimeout(resolve, 20));
    await settle();
    view.getByRole("button", { name: "Remove picked.png" });
    fireEvent.keyDown(view.getByRole("textbox", { name: "Message" }), { key: "Enter" });
    await settle();
    expect(sends(view)).toEqual([
      { thread_id: "chat-thread", text: "", images: [{ media_type: "image/png", data_base64: "iVBORw==" }], mentions: [] },
    ]);
  });

  it("the_remote_button_toggles_remote_control", async () => {
    const view = renderChat();
    await settle();
    const remote = () => view.conn.calls.filter((c) => c.method === "thread.remote_control").map((c) => c.params);
    const button = view.getByRole("button", { name: "Remote Control" });
    expect(button.getAttribute("aria-pressed")).toBe("false");
    expect(button.hasAttribute("data-live")).toBe(false);
    expect(button.getAttribute("title")).toBe("Remote Control");

    const meta = view.seed.snapshots["chat-thread"]!.meta;
    const link = "https://claude.ai/code/session_x";
    view.emit({ type: "meta", meta: { ...meta, remote_control: { url: link } } });
    await settle();
    expect(button.hasAttribute("data-live")).toBe(true);
    // Live without a choice made here, so a click turns it off.
    expect(button.getAttribute("aria-pressed")).toBe("true");
    fireEvent.contextMenu(button);
    expect(document.activeElement).toBe(view.getByRole("menuitem", { name: "Open link" }));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement).toBe(view.getByRole("menuitem", { name: "Turn off" }));
    fireEvent.click(view.getByRole("menuitem", { name: "Turn off" }));
    await settle();
    expect(remote()).toEqual([{ thread_id: "chat-thread", enabled: false }]);
    expect(button.getAttribute("aria-pressed")).toBe("false");

    fireEvent.click(button);
    await settle();
    expect(remote()).toEqual([
      { thread_id: "chat-thread", enabled: false },
      { thread_id: "chat-thread", enabled: true },
    ]);
    expect(button.getAttribute("aria-pressed")).toBe("true");

    // No slash command stands in for it.
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    type(box, "/remote");
    await settle();
    expect(view.queryAllByRole("option").some((o) => o.textContent?.includes("/remote-control"))).toBe(false);
  });

  it("model_and_mode_pickers_show_the_choices_and_set_them", async () => {
    const view = renderChat();
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Model: Opus High" }));
    fireEvent.click(view.getByRole("menuitemradio", { name: "Sonnet" }));
    fireEvent.click(view.getByRole("button", { name: "Mode: Ask before edits" }));
    fireEvent.click(view.getByRole("menuitemradio", { name: "Plan only" }));
    await settle();
    expect(view.conn.calls.filter((c) => c.method.startsWith("thread.set_")).map((c) => [c.method, c.params])).toEqual([
      ["thread.set_model", { thread_id: "chat-thread", model: "sonnet", effort: "high" }],
      ["thread.set_mode", { thread_id: "chat-thread", mode: "plan" }],
    ]);
  });

  it("the_pickers_show_in_the_first_frame_of_an_opened_chat", async () => {
    rememberMeta(CHAT_THREAD_ID, { ...chatMeta(), model: "haiku", mode: "plan" });
    const view = renderChat();
    expect(view.getByRole("button", { name: "Model: Haiku High" })).toBeTruthy();
    expect(view.getByRole("button", { name: "Mode: Plan only" })).toBeTruthy();
    await settle();
    expect(view.getByRole("button", { name: "Model: Opus High" })).toBeTruthy();
    expect(view.getByRole("button", { name: "Mode: Ask before edits" })).toBeTruthy();
  });

  it("the_pickers_show_for_a_new_chat_before_its_agent_starts", async () => {
    rememberMeta("older-chat", { ...chatMeta(), model: "sonnet", mode: "acceptEdits" });
    let view = renderNewChat("new-chat", { ...chatMeta(), model: "sonnet", mode: "acceptEdits" });
    expect(view.getByRole("button", { name: "Model: Sonnet High" })).toBeTruthy();
    expect(view.getByRole("button", { name: "Mode: Edit without asking" })).toBeTruthy();
    cleanup();

    localStorage.clear();
    const known = { ...chatMeta(), model: "sonnet", models: [], efforts: [] };
    view = renderNewChat("first-chat", known);
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Model: sonnet" }));
    const row = view.getByRole("menuitemradio", { name: "Models appear once Claude starts" });
    expect((row as HTMLButtonElement).disabled).toBe(true);
    expect(view.getByRole("button", { name: "Mode: Ask before edits" })).toBeTruthy();
    cleanup();

    view = renderNewChat("unpicked-chat", { ...known, model: undefined });
    await settle();
    expect(view.getByRole("button", { name: "Model: Default" })).toBeTruthy();
  });

  it("the_composer_shows_no_context_line", async () => {
    const view = renderChat({ account: "subscription" });
    await settle();
    const dock = view.container.querySelector<HTMLElement>(".composer-dock")!;
    expect(within(dock).queryByText(/context/)).toBeNull();
    // Nothing under the box, so it holds no empty line's height.
    expect(dock.querySelector(".composer-meta")).toBeNull();
  });

  it("a_chat_not_on_the_subscription_still_warns", async () => {
    let view = renderChat({ account: "subscription" });
    await settle();
    expect(view.queryByText(/subscription/)).toBeNull();
    cleanup();

    view = renderChat({ account: "api_key" });
    await settle();
    const warning = view.getByText("Not on your subscription: runs on an API key");
    expect(warning.classList.contains("composer-warn")).toBe(true);
    cleanup();

    view = renderChat({ account: "other" });
    await settle();
    view.getByText("Not on your subscription: runs on another kind of account");
  });

  it("a_full_storage_does_not_break_closing_the_chat", async () => {
    const view = renderChat();
    await settle();
    const full = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("full", "QuotaExceededError");
    });
    type(view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement, "Half a thought");
    try {
      expect(() => cleanup()).not.toThrow();
    } finally {
      full.mockRestore();
    }
  });
  it("a_failed_send_shows_the_failures_own_message", async () => {
    const view = renderChat();
    await settle();
    fail(view, "thread.send", new RpcFailure("agent_missing", "Claude Code is not installed. Install it, then send again."));
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    type(box, "Hello");
    fireEvent.keyDown(box, { key: "Enter" });
    await settle();
    view.getByText("Claude Code is not installed. Install it, then send again.");
    expect(box.value).toBe("Hello");
  });

  it("a_failed_send_gives_back_its_attachments_even_after_more_typing", async () => {
    keepFiles(chatDraftKey(CHAT_THREAD_ID), [{ path: "D:\\Repos\\Apps\\Feresa\\notes.txt" }]);
    const view = renderChat();
    await settle();
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    const file = new File([new Uint8Array([137, 80, 78, 71])], "shot.png", { type: "image/png" });
    fireEvent.paste(box, { clipboardData: { files: [file], items: [], types: ["Files"], getData: () => "" } });
    await new Promise((resolve) => setTimeout(resolve, 20));
    await settle();
    view.getByRole("button", { name: "Remove notes.txt" });
    let refuse!: () => void;
    const request = view.conn.request.bind(view.conn);
    view.conn.request = ((name: string, params: unknown) => {
      if (name !== "thread.send") return request(name as "hello", params as never);
      return new Promise((_, reject) => (refuse = () => reject(new RpcFailure("internal", "Not sent."))));
    }) as typeof view.conn.request;
    type(box, "Like this");
    fireEvent.keyDown(box, { key: "Enter" });
    await settle();
    expect(view.queryByRole("button", { name: "Remove shot.png" })).toBeNull();
    type(box, "Another thought");
    refuse();
    await settle();

    expect(box.value).toBe("Another thought");
    view.getByRole("button", { name: "Remove shot.png" });
    view.getByRole("button", { name: "Remove notes.txt" });
    view.getByText("Not sent.");
  });

  it("images_feresa_cannot_send_are_refused_in_the_composer", async () => {
    const view = renderChat();
    await settle();
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    const paste = (file: File) =>
      fireEvent.paste(box, { clipboardData: { files: [file], items: [], types: ["Files"], getData: () => "" } });

    paste(new File([new Uint8Array([66, 77])], "old.bmp", { type: "image/bmp" }));
    await new Promise((resolve) => setTimeout(resolve, 20));
    await settle();
    view.getByText("Feresa can send PNG, JPEG, GIF and WebP images, not image/bmp.");
    expect(view.queryByRole("button", { name: "Remove old.bmp" })).toBeNull();

    const huge = new File([new Uint8Array([137, 80, 78, 71])], "huge.png", { type: "image/png" });
    Object.defineProperty(huge, "size", { value: 30_000_000 });
    paste(huge);
    await new Promise((resolve) => setTimeout(resolve, 20));
    await settle();
    view.getByText("That image is too large to send: the images in one message must stay under 24 MB in all.");
    expect(view.queryByRole("button", { name: "Remove huge.png" })).toBeNull();

    paste(new File([new Uint8Array([137, 80, 78, 71])], "shot.png", { type: "image/png" }));
    await new Promise((resolve) => setTimeout(resolve, 20));
    await settle();
    view.getByRole("button", { name: "Remove shot.png" });
    expect(view.queryByText(/too large|can send PNG/)).toBeNull();
  });

  it("a_message_too_large_for_the_connection_is_not_sent", async () => {
    const view = renderChat();
    await settle();
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    type(box, "x".repeat(33 * 1024 * 1024));
    fireEvent.keyDown(box, { key: "Enter" });
    await settle();
    expect(sends(view)).toEqual([]);
    view.getByText("That message is too large to send: keep it under 32 MB, images included.");
    expect(box.value.length).toBe(33 * 1024 * 1024);
  });

  it("escape_stops_a_running_turn_when_no_picker_is_open", async () => {
    const view = renderChat();
    await settle();
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    const stops = () => view.conn.calls.filter((c) => c.method === "thread.stop").length;
    view.emit({ type: "status", status: "idle" });
    await settle();
    fireEvent.keyDown(box, { key: "Escape" });
    await settle();
    expect(stops()).toBe(0);

    view.emit({ type: "status", status: "running" });
    await settle();
    type(box, "/");
    await settle();
    fireEvent.keyDown(box, { key: "Escape" });
    await settle();
    expect(stops()).toBe(0);
    expect(view.queryByRole("option", { name: /compact/ })).toBeNull();

    fireEvent.keyDown(box, { key: "Escape" });
    await settle();
    expect(stops()).toBe(1);
  });

  it("file_search_waits_for_typing_to_pause_and_a_failed_search_shows_no_files", async () => {
    const view = renderChat();
    await settle();
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    const searches = () => view.conn.calls.filter((c) => c.method === "files.search").map((c) => (c.params as { query: string }).query);
    for (const text of ["@i", "@is", "@iss"]) {
      type(box, text);
      await settle();
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
    await settle();
    expect(searches()).toEqual(["iss"]);
    view.getByRole("option", { name: /src\/github\/issues.rs/ });

    fail(view, "files.search", new RpcFailure("internal", "the walk failed"));
    type(box, "@cargo");
    await new Promise((resolve) => setTimeout(resolve, 250));
    await settle();
    expect(searches()).toEqual(["iss", "cargo"]);
    expect(view.queryByRole("option")).toBeNull();
    view.getByRole("textbox", { name: "Message" });
  });

  it("focusing_or_typing_starts_the_agent_once_until_it_fails_or_the_connection_returns", async () => {
    const view = renderChat();
    await settle();
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    const prewarms = () => view.conn.calls.filter((c) => c.method === "thread.prewarm").map((c) => c.params);
    expect(prewarms()).toEqual([]);
    fireEvent.focus(box);
    type(box, "H");
    type(box, "He");
    fireEvent.blur(box);
    fireEvent.focus(box);
    await settle();
    expect(prewarms()).toEqual([{ thread_id: "chat-thread" }]);

    view.emit({ type: "status", status: "failed" });
    await settle();
    type(box, "Hel");
    await settle();
    expect(prewarms()).toHaveLength(2);

    view.conn.setState("connecting");
    view.conn.setState("open");
    await settle();
    fireEvent.focus(box);
    await settle();
    expect(prewarms()).toHaveLength(3);
  });

  it("focusing_again_after_five_seconds_prewarms_again", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      const view = renderChat();
      await settle();
      const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
      const prewarms = () => view.conn.calls.filter((c) => c.method === "thread.prewarm");
      fireEvent.focus(box);
      fireEvent.blur(box);
      vi.advanceTimersByTime(4_000);
      fireEvent.focus(box);
      await settle();
      expect(prewarms()).toHaveLength(1);

      fireEvent.blur(box);
      vi.advanceTimersByTime(1_000);
      fireEvent.focus(box);
      await settle();
      expect(prewarms()).toHaveLength(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("a_busy_agent_shows_the_cores_words_not_core_not_answering", async () => {
    const view = renderChat();
    await settle();
    fail(view, "thread.send", new RpcFailure("agent_busy", "The agent has just stopped. Try again in a moment."));
    const box = view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    type(box, "Hello");
    fireEvent.keyDown(box, { key: "Enter" });
    await settle();
    view.getByText("The agent has just stopped. Try again in a moment.");
    expect(view.queryByText(/not answering/)).toBeNull();
    expect(box.value).toBe("Hello");
  });

  it("a_new_empty_chat_opens_with_the_text_box_focused", async () => {
    let view = renderChat({ items: [] });
    await settle();
    expect(document.activeElement).toBe(view.getByRole("textbox", { name: "Message" }));
    cleanup();
    view = renderChat();
    await settle();
    expect(document.activeElement).not.toBe(view.getByRole("textbox", { name: "Message" }));
  });

  it("the_draft_survives_a_remount", async () => {
    let view = renderChat();
    await settle();
    type(view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement, "Half a thought");
    cleanup();
    view = renderChat();
    await settle();
    expect((view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement).value).toBe("Half a thought");
  });

  it("without_a_database_pasted_images_still_survive_a_remount", async () => {
    expect(typeof indexedDB).toBe("undefined");
    let view = renderChat();
    await settle();
    const file = new File([new Uint8Array([137, 80, 78, 71])], "shot.png", { type: "image/png" });
    const box = view.getByRole("textbox", { name: "Message" });
    fireEvent.paste(box, { clipboardData: { files: [file], items: [], types: ["Files"], getData: () => "" } });
    await new Promise((resolve) => setTimeout(resolve, 20));
    await settle();
    cleanup();
    view = renderChat();
    view.getByRole("button", { name: "Remove shot.png" });
    fireEvent.click(view.getByRole("button", { name: "Remove shot.png" }));
    cleanup();
    view = renderChat();
    expect(view.queryByRole("button", { name: "Remove shot.png" })).toBeNull();
  });
});

describe("model chip before anything is known", () => {
  it("the_model_chip_reads_default_when_no_model_is_known", async () => {
    const view = renderChat({ items: [] });
    // Before the snapshot: nothing remembered, nothing reported.
    expect(view.getByRole("button", { name: /^Model: / }).getAttribute("aria-label")).not.toBe("Model: Model");
    cleanup();
    localStorage.clear();
    const { ModelPicker } = await import("./pickers/ModelPicker");
    const { render } = await import("@solidjs/testing-library");
    const chip = render(() => (
      <ModelPicker meta={{ models: [], efforts: [], modes: [], slash_commands: [], rate_limits: [], mcp_servers: [] }} agent="claude" onModel={() => {}} />
    ));
    chip.getByRole("button", { name: "Model: Default" });
  });
});

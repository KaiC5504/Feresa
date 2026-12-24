import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { App } from "../App";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { Item } from "../protocol/Item";
import type { StepStatus } from "../protocol/StepStatus";
import { makeItem, renderChat, settle, stubLayout } from "./testing";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  localStorage.clear();
});

const agent = (status: StepStatus, more: object = {}): Item =>
  makeItem("a", { type: "subagent", label: "Map it", prompt: "Map the folders", status, background: true, ...more });
const inAgent = (id: string, body: Item["body"]) => makeItem(id, body, { parent_id: "a" });
const text = (id: string, said: string) => inAgent(id, { type: "assistant_text", text: said, streaming: false });
const step = (id: string) =>
  inAgent(id, { type: "tool_step", kind: "read", title: "Read", detail: "src/a.ts", status: "done", input: {} });

const parts = (view: HTMLElement) => [...view.querySelectorAll<HTMLElement>(".agent-part")].map((el) => el.dataset.itemId);

describe("an agent's tab", () => {
  it("shows_the_work_live_then_its_last_text_as_the_result", async () => {
    const view = renderChat({
      agent: () => "a",
      items: [
        agent("running", { latest_step: "Reading src" }),
        inAgent("think", { type: "thinking", text: "Two folders matter.", streaming: false }),
        step("s1"),
      ],
    });
    await settle();
    const tab = view.getByRole("region", { name: "Agent" });
    within(within(tab).getByRole("region", { name: "Task" })).getByText("Map the folders");
    within(tab).getByText("Two folders matter.");
    within(tab).getByText("Reading src");
    expect(parts(tab)).toEqual(["think", "s1"]);

    view.emit({ type: "upsert", item: text("t1", "src holds the code.") });
    await settle();
    expect(parts(tab)).toEqual(["think", "s1", "t1"]);
    expect(within(tab).queryByRole("region", { name: "Result" })).toBeNull();

    view.emit({ type: "upsert", item: agent("done", { summary: "Agent finished" }) });
    await settle();
    expect(parts(tab)).toEqual(["think", "s1"]);
    within(within(tab).getByRole("region", { name: "Result" })).getByText("src holds the code.");
    expect(within(tab).queryByText("Agent finished")).toBeNull();
    expect(within(tab).queryByText("Reading src")).toBeNull();
  });

  it("one_that_failed_says_so_and_keeps_its_texts_with_the_work", async () => {
    const view = renderChat({ agent: () => "a", items: [agent("failed", { summary: "Out of turns" }), text("t1", "I look.")] });
    await settle();
    const tab = view.getByRole("region", { name: "Agent" });
    expect(parts(tab)).toEqual(["t1"]);
    const end = within(within(tab).getByRole("region", { name: "Result" }));
    end.getByText("Failed");
    end.getByText("Out of turns");
  });

  it("the_chat_and_what_is_typed_in_it_stay_under_the_agent", async () => {
    const [shown, setShown] = createSignal<string>();
    const view = renderChat({ agent: shown, items: [agent("running")] });
    await settle();
    const box = view.container.querySelector<HTMLTextAreaElement>(".composer-input")!;
    fireEvent.input(box, { target: { value: "half a message" } });
    setShown("a");
    await settle();
    expect(view.container.querySelector(".chat-view")!.classList.contains("chat-behind")).toBe(true);
    setShown();
    await settle();
    expect(view.queryByRole("region", { name: "Agent" })).toBeNull();
    expect(view.container.querySelector(".composer-input")).toBe(box);
    expect(box.value).toBe("half a message");
    expect(view.conn.calls.filter((c) => c.method === "thread.open")).toHaveLength(1);
  });

  it("a_question_in_the_chat_under_an_agent_takes_no_keys", async () => {
    const [shown, setShown] = createSignal<string | undefined>("a");
    const option = (label: string) => ({ label, description: "" });
    const prompts = [{ header: "Where", question: "Where?", multi_select: false, options: [option("Above"), option("Below")] }];
    const view = renderChat({
      agent: shown,
      items: [agent("running"), makeItem("q", { type: "question", state: "pending", prompts })],
    });
    await settle();
    const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
    const answers = () => view.conn.calls.filter((c) => c.method === "thread.answer_question").length;
    // Past the moment in which keys still count as typed in the message box.
    await pause(500);
    (document.activeElement as HTMLElement | null)?.blur();
    fireEvent.keyDown(document.body, { key: "1" });
    await pause(1000);
    expect(answers()).toBe(0);

    setShown();
    fireEvent.keyDown(document.body, { key: "1" });
    await pause(1000);
    expect(answers()).toBe(1);
  });

  it("an_agent_before_the_loaded_items_is_fetched_with_all_its_work", async () => {
    const later = Array.from({ length: 640 }, (_, i) => makeItem(`u${i}`, { type: "assistant_text", text: `Later ${i}`, streaming: false }));
    const view = renderChat({ agent: () => "a", items: [agent("done"), step("s1"), text("t1", "All of it."), ...later] });
    for (let i = 0; i < 8; i++) await settle();
    const tab = view.getByRole("region", { name: "Agent" });
    expect(parts(tab)).toEqual(["s1"]);
    within(within(tab).getByRole("region", { name: "Result" })).getByText("All of it.");
  });

  it("an_agent_the_chat_does_not_have_is_said_to_be_gone", async () => {
    const view = renderChat({ agent: () => "nobody", items: [agent("done")] });
    await settle();
    await settle();
    view.getByText("This agent's work is no longer in the chat.");
  });

  it("opens_from_the_running_card_beside_its_chat_and_closes_back_to_it", async () => {
    localStorage.setItem("feresa.session", "snooze");
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 1400 });
    const conn = createFakeConnection(structuredClone(fixtures));
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <App />
      </ConnectionContext.Provider>
    ));
    const card = await view.findByRole("region", { name: "Running" });
    const row = () => within(card).getByRole("button", { name: /^Review the change/ });
    const tabs = () => view.getAllByRole("tab").map((tab) => `${tab.textContent} ${tab.getAttribute("aria-selected")}`);
    expect(tabs()).toEqual(["Claude Code true"]);
    fireEvent.click(row());
    await settle();
    expect(tabs()).toEqual(["Claude Code false", "Review the change true"]);
    within(view.getByRole("region", { name: "Agent" })).getByText(/git diff main/);
    expect(row().getAttribute("aria-current")).toBe("true");

    fireEvent.click(view.getByRole("button", { name: "Close Review the change" }));
    await settle();
    expect(tabs()).toEqual(["Claude Code true"]);
    expect(view.queryByRole("region", { name: "Agent" })).toBeNull();
    expect(conn.calls.filter((c) => c.method === "thread.open")).toHaveLength(1);
  });

  it("goes_on_live_once_its_chats_tab_is_closed", async () => {
    localStorage.setItem("feresa.session", "snooze");
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 1400 });
    const conn = createFakeConnection(structuredClone(fixtures));
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <App />
      </ConnectionContext.Provider>
    ));
    const card = await view.findByRole("region", { name: "Running" });
    fireEvent.click(within(card).getByRole("button", { name: /^Review the change/ }));
    fireEvent.click(view.getByRole("tab", { name: /Claude Code/ }));
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Close Claude Code" }));
    await settle();
    const body: Item["body"] = { type: "assistant_text", text: "Still going.", streaming: false };
    const item = makeItem("late", body, { parent_id: "call-review" });
    conn.emit("thread.event", { thread_id: "snooze-claude", seq: 1, event: { type: "upsert", item } });
    await settle();
    within(view.getByRole("region", { name: "Agent" })).getByText("Still going.");

    fireEvent.click(view.getByRole("button", { name: "Close Review the change" }));
    await settle();
    expect(conn.subscribed.has("snooze-claude")).toBe(false);
  });
});

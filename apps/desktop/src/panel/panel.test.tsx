import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type Connection, ConnectionContext } from "../client/connection";
import type { ThreadStore } from "../chat/threadStore";
import type { Item } from "../protocol/Item";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import { keepLimits, PanelCards } from "./PanelCards";

afterEach(cleanup);

const baseMeta: ThreadMeta = { models: [], efforts: [], modes: [], slash_commands: [], rate_limits: [], mcp_servers: [] };

function stubStore(items: Item[], meta: Partial<ThreadMeta> = {}, children: Record<string, Item[]> = {}) {
  const [list, setList] = createSignal(items);
  const all = () => [...list(), ...Object.values(children).flat()];
  const store = {
    thread: () => ({ id: "t" }),
    reveal: vi.fn(),
    children: (id: string) => () => (children[id] ?? []).map((c) => c.id),
    ids: () => list().map((i) => i.id),
    kindOf: (id: string) => list().find((i) => i.id === id)?.body.type,
    item: (id: string) => () => all().find((i) => i.id === id)!,
    meta: () => ({ ...baseMeta, ...meta }),
  } as unknown as ThreadStore;
  return { store, setList };
}

describe("right panel cards", () => {
  it("the_usage_card_shows_rate_limits_and_context", () => {
    const { store } = stubStore([], {
      context: { used_tokens: 100_000, max_tokens: 200_000 },
      rate_limits: [{ label: "Weekly limit", used_percent: 42.4 }],
    });
    const view = render(() => <PanelCards store={store} />);
    const cards = view.getAllByRole("region").map((r) => r.getAttribute("aria-label"));
    expect(cards).toEqual(["Context", "Usage"]);
    const context = within(view.getByRole("region", { name: "Context" }));
    context.getByText("100k / 200k");
    expect(context.getByRole("meter").getAttribute("aria-valuenow")).toBe("50");
    const usage = within(view.getByRole("region", { name: "Usage" }));
    usage.getByText("Claude · Weekly limit");
    usage.getByText("42%");
    expect(usage.queryByText(/5-hour/)).toBeNull();
  });

  it("the_plan_card_hides_when_the_chat_has_no_todo", () => {
    const { store, setList } = stubStore([]);
    const view = render(() => <PanelCards store={store} />);
    expect(view.queryByRole("region", { name: "Plan" })).toBeNull();

    setList([
      {
        id: "t1",
        at_ms: 0,
        body: {
          type: "todo",
          entries: [
            { text: "Read the labels", status: "done" },
            { text: "Draft the filter", status: "in_progress" },
            { text: "Save the choice", status: "pending" },
          ],
        },
      },
    ]);
    const plan = within(view.getByRole("region", { name: "Plan" }));
    plan.getByText("3");
    expect(plan.getAllByRole("img").map((m) => m.getAttribute("aria-label"))).toEqual([
      "Done",
      "Working on it",
      "Not started",
    ]);
  });

  it("agents_in_the_loaded_history_make_no_card_of_their_own", () => {
    // Finished agents in older history once filled the card as it loaded; the card now follows
    // only what the agent reports as running.
    const { store } = stubStore([
      { id: "a1", at_ms: 0, body: { type: "subagent", label: "Find the gh calls", prompt: "", status: "done" } },
      { id: "a2", at_ms: 0, body: { type: "subagent", label: "Read the tests", prompt: "", status: "running", background: true } },
    ]);
    const view = render(() => <PanelCards store={store} />);
    expect(view.queryByRole("region", { name: "Running" })).toBeNull();
    expect(view.queryByRole("region", { name: "Agents" })).toBeNull();
  });

  it("the_context_card_opens_to_what_uses_the_context", async () => {
    const request = vi.fn(async () => ({
      used: 100_000,
      compact_at: 400_000,
      categories: [
        { name: "System tools", tokens: 12_000 },
        { name: "Messages", tokens: 80_000 },
      ],
      breakdown: [{ name: "Tool results", tokens: 50_000 }],
    }));
    const conn = { request } as unknown as Connection;
    const { store } = stubStore([], { context: { used_tokens: 100_000, max_tokens: 1_000_000 }, compact_at: 400_000 });
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <PanelCards store={store} />
      </ConnectionContext.Provider>
    ));
    const card = within(view.getByRole("region", { name: "Context" }));
    fireEvent.click(card.getByRole("button", { name: /100k \/ 400k/ }));
    await Promise.resolve();
    await Promise.resolve();
    expect(request).toHaveBeenCalledWith("thread.context", { thread_id: "t" });
    const uses = within(await view.findByRole("list", { name: "What uses it" }));
    expect(uses.getAllByRole("listitem").map((r) => r.textContent)).toEqual(["Messages80k", "System tools12k"]);
    within(view.getByRole("list", { name: "Messages" })).getByText("Tool results");
  });
});

describe("usage windows", () => {
  it("the_usage_card_shows_only_the_5_hour_and_weekly_limits", () => {
    const { store } = stubStore([], {
      rate_limits: [
        { label: "Weekly limit", used_percent: 40 },
        { label: "seven day overage included", used_percent: 25 },
        { label: "Weekly limit, Opus", used_percent: 10 },
      ],
    });
    const view = render(() => <PanelCards store={store} />);
    const usage = within(view.getByRole("region", { name: "Usage" }));
    expect(usage.getAllByRole("meter").map((m) => m.getAttribute("aria-label"))).toEqual(["Claude · Weekly limit"]);
    expect(usage.queryByText(/overage/)).toBeNull();
  });

  it("no_usage_card_when_only_other_windows_are_reported", () => {
    const { store } = stubStore([], { rate_limits: [{ label: "seven day overage included", used_percent: 25 }] });
    const view = render(() => <PanelCards store={store} />);
    expect(view.queryByRole("region", { name: "Usage" })).toBeNull();
  });
});

describe("account limits", () => {
  it("a_report_with_only_other_windows_keeps_the_saved_limits", () => {
    const saved = [
      { label: "5-hour limit", used_percent: 20 },
      { label: "Weekly limit", used_percent: 40 },
    ];
    expect(keepLimits(saved, [{ label: "seven day overage included", used_percent: 25 }])).toBe(saved);
    expect(keepLimits(saved, [])).toBe(saved);
    expect(
      keepLimits(saved, [
        { label: "Weekly limit", used_percent: 41 },
        { label: "seven day overage included", used_percent: 25 },
      ]),
    ).toEqual([{ label: "Weekly limit", used_percent: 41 }]);
    expect(keepLimits(undefined, [{ label: "seven day overage included", used_percent: 25 }])).toBeUndefined();
  });
});

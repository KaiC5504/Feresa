import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ThreadStore } from "../chat/threadStore";
import type { Item } from "../protocol/Item";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import type { TodoStatus } from "../protocol/TodoStatus";
import { PanelCards } from "./PanelCards";

afterEach(cleanup);

const baseMeta: ThreadMeta = { models: [], efforts: [], modes: [], slash_commands: [], rate_limits: [], mcp_servers: [] };

function stubStore(items: Item[], meta: Partial<ThreadMeta> = {}, children: Record<string, Item[]> = {}) {
  const [list, setList] = createSignal(items);
  const all = () => [...list(), ...Object.values(children).flat()];
  const store = {
    thread: () => ({ id: "t" }),
    reveal: vi.fn(),
    children: (id: string) => () => (children[id] ?? []).map((c) => c.id),
    stepsBefore: () => undefined,
    ids: () => list().map((i) => i.id),
    kindOf: (id: string) => list().find((i) => i.id === id)?.body.type,
    item: (id: string) => () => all().find((i) => i.id === id)!,
    meta: () => ({ ...baseMeta, ...meta }),
  } as unknown as ThreadStore;
  return { store, setList };
}

describe("right panel cards", () => {
  const todo = (...entries: [string, TodoStatus][]): Item => ({
    id: "t1",
    at_ms: 0,
    body: { type: "todo", entries: entries.map(([text, status]) => ({ text, status })) },
  });
  const states = (card: HTMLElement) => within(card).getAllByRole("img").map((mark) => mark.getAttribute("aria-label"));
  const texts = (card: HTMLElement) => within(card).getAllByRole("listitem").map((row) => row.textContent);

  it("progress_shows_each_step_and_how_many_are_done_and_hides_without_steps", () => {
    const { store, setList } = stubStore([]);
    const view = render(() => <PanelCards store={store} />);
    expect(view.queryByRole("region", { name: "Progress" })).toBeNull();

    setList([todo(["Read the labels", "done"], ["Draft the filter", "in_progress"], ["Save the choice", "pending"])]);
    const card = view.getByRole("region", { name: "Progress" });
    within(card).getByText("1 of 3");
    expect(states(card)).toEqual(["Done", "Working on it", "Not started"]);
    expect(texts(card)).toEqual(["Read the labels", "Draft the filter", "Save the choice"]);
    const lit = [...card.querySelectorAll(".panel-step-line")].map((line) => line.classList.contains("panel-step-lit"));
    expect(lit, "solid up to the step being worked on").toEqual([true, false]);

    setList([todo()]);
    expect(view.queryByRole("region", { name: "Progress" })).toBeNull();
  });

  it("a_long_list_folds_all_but_the_last_two_finished_steps", () => {
    const steps = (count: number, done: number) =>
      todo(...Array.from({ length: count }, (_, i): [string, TodoStatus] => [`Step ${i + 1}`, i < done ? "done" : "pending"]));
    const { store, setList } = stubStore([steps(12, 9)]);
    const view = render(() => <PanelCards store={store} />);
    const card = () => view.getByRole("region", { name: "Progress" });
    expect(texts(card())).toHaveLength(12);
    expect(within(card()).queryByRole("button")).toBeNull();

    setList([steps(14, 9)]);
    expect(texts(card())).toEqual(["Step 8", "Step 9", "Step 10", "Step 11", "Step 12", "Step 13", "Step 14"]);
    within(card()).getByText("9 of 14");
    const fold = within(card()).getByRole("button", { name: "7 done" });
    expect(fold.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(fold);
    expect(texts(card())).toHaveLength(14);
    expect(fold.getAttribute("aria-expanded")).toBe("true");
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
});

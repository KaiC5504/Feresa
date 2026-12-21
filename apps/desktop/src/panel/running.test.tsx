import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadStore } from "../chat/threadStore";
import type { BackgroundTask } from "../protocol/BackgroundTask";
import type { Item } from "../protocol/Item";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import { PanelCards } from "./PanelCards";
import { elapsed, ENDED_SHOWN_MS, FADE_MS, runningGroups } from "./running";

const NOW = 1_800_000_000_000;

const task = (id: string, over: Partial<BackgroundTask> = {}): BackgroundTask => ({
  id,
  kind: "command",
  name: `Task ${id}`,
  started_ms: NOW - 12_000,
  ...over,
});

describe("what the running card shows", () => {
  it("groups_agents_commands_monitors_and_workflows_in_that_order", () => {
    const groups = runningGroups(
      [
        task("m1", { kind: "monitor" }),
        task("c1"),
        task("a1", { kind: "agent" }),
        task("w1", { kind: "workflow" }),
        task("a2", { kind: "agent" }),
      ],
      NOW,
    );
    expect(groups.map((g) => [g.title, g.tasks.map((t) => t.id)])).toEqual([
      ["Agents", ["a1", "a2"]],
      ["Commands", ["c1"]],
      ["Monitors", ["m1"]],
      ["Workflows", ["w1"]],
    ]);
  });

  it("a_sub_agents_commands_and_monitors_are_left_out_but_its_agents_shown", () => {
    const groups = runningGroups(
      [
        task("a1", { kind: "agent" }),
        task("a2", { kind: "agent", by_subagent: true }),
        task("c1", { by_subagent: true }),
        task("m1", { kind: "monitor", by_subagent: true }),
        task("w1", { kind: "workflow", by_subagent: true }),
        task("o1", { kind: "other" }),
      ],
      NOW,
    );
    expect(groups.map((g) => [g.title, g.tasks.map((t) => t.id)])).toEqual([["Agents", ["a1", "a2"]]]);
  });

  it("an_ended_task_stays_while_it_shows_how_it_ended_and_fades", () => {
    const ended = task("c1", { ended: { outcome: "done", at_ms: NOW } });
    expect(runningGroups([ended], NOW + ENDED_SHOWN_MS + FADE_MS - 1)).toHaveLength(1);
    expect(runningGroups([ended], NOW + ENDED_SHOWN_MS + FADE_MS)).toHaveLength(0);
    expect(runningGroups(undefined, NOW)).toEqual([]);
  });

  it("elapsed_reads_seconds_then_minutes_then_hours", () => {
    expect(elapsed(12_400)).toBe("12s");
    expect(elapsed(184_000)).toBe("3m 4s");
    expect(elapsed(3_720_000)).toBe("1h 2m");
    expect(elapsed(-50)).toBe("0s");
  });
});

const baseMeta: ThreadMeta = { models: [], efforts: [], modes: [], slash_commands: [], rate_limits: [], mcp_servers: [] };

function stubStore(tasks: BackgroundTask[], items: Item[] = []) {
  const [meta, setMeta] = createSignal<ThreadMeta>({ ...baseMeta, background_tasks: tasks });
  const store = {
    thread: () => ({ id: "t" }),
    reveal: vi.fn(),
    stopTask: vi.fn(() => Promise.resolve()),
    ids: () => items.filter((i) => i.parent_id === undefined).map((i) => i.id),
    kindOf: (id: string) => items.find((i) => i.id === id)?.body.type,
    item: (id: string) => () => items.find((i) => i.id === id)!,
    children: () => () => [],
    meta,
  } as unknown as ThreadStore;
  return { store, setTasks: (list: BackgroundTask[]) => setMeta({ ...baseMeta, background_tasks: list }) };
}

const subagent = (id: string, parent?: string): Item => ({
  id,
  at_ms: NOW,
  parent_id: parent,
  body: { type: "subagent", label: id, prompt: "", status: "running", background: true },
});

describe("the running card", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
  });
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
  });

  it("lists_each_kind_under_its_heading_with_a_ticking_clock", () => {
    const { store } = stubStore([
      task("c1", { name: "Nap twenty seconds", detail: "sleep 20" }),
      task("a1", { kind: "agent", name: "Nap then report", detail: "general-purpose", started_ms: NOW - 184_000 }),
      task("c2", { name: "Agent nap", by_subagent: true }),
    ]);
    const view = render(() => <PanelCards store={store} />);
    const card = within(view.getByRole("region", { name: "Running" }));
    expect(card.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["Agents", "Commands"]);
    expect(card.getByText("2", { selector: ".panel-count" })).toBeTruthy();
    const rows = card.getAllByRole("listitem");
    expect(rows.map((r) => r.textContent)).toEqual(["Nap then report3m 4sgeneral-purpose", "Nap twenty seconds12ssleep 20"]);
    vi.advanceTimersByTime(3_000);
    expect(rows[1]!.textContent).toBe("Nap twenty seconds15ssleep 20");
    expect(within(rows[1]!).getByRole("img").getAttribute("aria-label")).toBe("Running");
  });

  it("an_ended_task_says_so_then_fades_and_the_card_goes_when_nothing_is_left", () => {
    const { store, setTasks } = stubStore([task("c1", { name: "cargo build" })]);
    const view = render(() => <PanelCards store={store} />);
    setTasks([task("c1", { name: "cargo build", ended: { outcome: "failed", at_ms: NOW } })]);
    const card = within(view.getByRole("region", { name: "Running" }));
    const row = card.getByRole("listitem");
    expect(row.textContent).toBe("cargo buildfailed");
    expect(card.getByText("0", { selector: ".panel-count" })).toBeTruthy();
    expect(row.classList.contains("panel-task-gone")).toBe(false);
    vi.advanceTimersByTime(ENDED_SHOWN_MS);
    expect(row.classList.contains("panel-task-gone")).toBe(true);
    vi.advanceTimersByTime(FADE_MS + 1_000);
    expect(view.queryByRole("region", { name: "Running" })).toBeNull();
  });

  it("no_card_when_nothing_runs", () => {
    const { store } = stubStore([task("c1", { by_subagent: true })]);
    const view = render(() => <PanelCards store={store} />);
    expect(view.queryByRole("region", { name: "Running" })).toBeNull();
  });

  it("clicking_an_agent_reveals_its_item_or_the_agent_that_started_it", () => {
    const { store } = stubStore(
      [
        task("a1", { kind: "agent", name: "Map the code", item_id: "toolu_a1" }),
        task("a2", { kind: "agent", name: "Read one file", item_id: "toolu_a2", by_subagent: true }),
        task("a3", { kind: "agent", name: "Not loaded", item_id: "toolu_gone" }),
        task("c1", { name: "cargo build", item_id: "toolu_c1" }),
      ],
      [subagent("toolu_a1"), subagent("toolu_a2", "toolu_a1")],
    );
    const view = render(() => <PanelCards store={store} />);
    const card = within(view.getByRole("region", { name: "Running" }));
    const buttons = card.getAllByRole("button").filter((b) => b.classList.contains("panel-task-row"));
    expect(buttons.map((b) => b.textContent?.split(/\d/)[0])).toEqual(["Map the code", "Read one file"]);
    fireEvent.click(buttons[0]!);
    expect(store.reveal).toHaveBeenLastCalledWith("toolu_a1");
    fireEvent.click(buttons[1]!);
    expect(store.reveal).toHaveBeenLastCalledWith("toolu_a1");
  });

  it("each_running_row_has_a_stop_for_that_task_alone", () => {
    const agent = task("a1", { kind: "agent", name: "Map the code", item_id: "toolu_a1" });
    const { store, setTasks } = stubStore(
      [agent, task("c1", { name: "cargo build" }), task("c2", { name: "cargo test", ended: { outcome: "done", at_ms: NOW } })],
      [subagent("toolu_a1")],
    );
    const view = render(() => <PanelCards store={store} />);
    const card = within(view.getByRole("region", { name: "Running" }));
    const stops = () => card.queryAllByRole("button", { name: /^Stop / }).map((b) => b.getAttribute("aria-label"));
    expect(stops()).toEqual(["Stop Map the code", "Stop cargo build"]);
    fireEvent.click(card.getByRole("button", { name: "Stop Map the code" }));
    expect(store.stopTask).toHaveBeenCalledWith("a1");
    expect(store.reveal).not.toHaveBeenCalled();
    fireEvent.click(card.getByRole("button", { name: "Stop cargo build" }));
    expect(store.stopTask).toHaveBeenLastCalledWith("c1");
    expect(store.stopTask).toHaveBeenCalledTimes(2);

    setTasks([agent, task("c1", { name: "cargo build", ended: { outcome: "stopped", at_ms: NOW } })]);
    expect(stops()).toEqual(["Stop Map the code"]);
    const stopped = card.getAllByRole("listitem")[1]!;
    expect(stopped.textContent).toBe("cargo buildstopped");
    vi.advanceTimersByTime(ENDED_SHOWN_MS);
    expect(stopped.classList.contains("panel-task-gone")).toBe(true);
  });

  it("a_stop_the_core_refuses_says_why_on_its_row", async () => {
    const { store } = stubStore([task("c1", { name: "cargo build" })]);
    vi.mocked(store.stopTask).mockImplementation(() => Promise.reject(new Error("Claude is busy; try again in a moment.")));
    const view = render(() => <PanelCards store={store} />);
    const card = within(view.getByRole("region", { name: "Running" }));
    fireEvent.click(card.getByRole("button", { name: "Stop cargo build" }));
    await vi.advanceTimersByTimeAsync(0);
    within(card.getAllByRole("listitem")[0]!).getByText("Claude is busy; try again in a moment.");
  });
});

import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { DeviceTask } from "../protocol/DeviceTask";
import type { DeviceTasks } from "../protocol/DeviceTasks";
import { DeviceStrip, Helping } from "./DeviceStrip";
import { createDeviceTasks, DeviceTasksContext } from "./tasksStore";

// jsdom's `structuredClone` gives objects of another realm, which a store takes for new ones each time.
beforeEach(() => vi.stubGlobal("structuredClone", (data: unknown) => data && JSON.parse(JSON.stringify(data))));

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.unstubAllGlobals();
});

const task = (over: Partial<DeviceTask> = {}): DeviceTask => ({
  id: "a",
  session_id: "here",
  command: "cargo test -p feresa-core",
  state: { type: "running" },
  silent: false,
  started_ms: Date.now() - 134_000,
  progress: { done: 212, total: 540, unit: "tests" },
  lines: ["test one ... ok", "test two ... ok"],
  ...over,
});
const build = task({ id: "b", session_id: "other", command: "npm run build", progress: undefined, lines: [] });
const on = (...tasks: DeviceTask[]): DeviceTasks => ({
  devices: [{ id: "laptop", name: "Laptop", kind: "laptop", load: fixtures.load, tasks }],
  helping: [],
});
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const none: DeviceTasks = { devices: [], helping: [] };

function setup(first: DeviceTasks) {
  const conn = createFakeConnection({ projects: [], sessions: [], threads: [], snapshots: {}, deviceTasks: first });
  const titles: Record<string, string> = { here: "Faster start", other: "Fix the tab order" };
  const Under = () => {
    const env = createDeviceTasks(conn, (id) => titles[id]);
    return (
      <DeviceTasksContext.Provider value={env}>
        <DeviceStrip session="here" />
        <Helping />
      </DeviceTasksContext.Provider>
    );
  };
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <Under />
    </ConnectionContext.Provider>
  ));
  const line = () => view.container.querySelector<HTMLElement>(".strip-line")!;
  const row = (at = 0) => view.container.querySelectorAll<HTMLElement>(".strip-task")[at]!;
  const text = (within: HTMLElement, what: string) => within.querySelector(what)?.textContent;
  return { conn, view, line, row, text };
}

const shown = (view: ReturnType<typeof setup>["view"]) => view.container.querySelector(".strip") !== null;

describe("the tasks on another device", () => {
  it("nothing_shows_until_something_runs_there_and_it_goes_after_the_last", async () => {
    const { conn, view, line } = setup(none);
    await waitFor(() => expect(conn.calls.map((c) => c.method)).toContain("device.watch_tasks"));
    expect(shown(view)).toBe(false);
    conn.emit("device.tasks_changed", on(task()));
    await settle();
    expect(line().textContent).toContain("cargo test -p feresa-core");
    conn.emit("device.tasks_changed", none);
    await settle();
    await waitFor(() => expect(shown(view)).toBe(false));
  });

  it("starts_as_one_line_and_stays_as_the_owner_left_it", async () => {
    const first = setup(on(task(), build));
    await waitFor(() => expect(shown(first.view)).toBe(true));
    const folds = () => [...first.view.container.querySelectorAll<HTMLElement>(".strip-fold")].map((f) => f.inert);
    expect(folds()).toEqual([true, false]);
    expect(first.text(first.line(), ".strip-more")).toBe("and 1 more");
    expect(first.text(first.line(), ".strip-count")).toBe("212 of 540 tests");
    expect(first.text(first.line(), ".strip-state")).toBe("2m 14s");
    fireEvent.click(first.line());
    expect(folds()).toEqual([false, true]);
    cleanup();
    const again = setup(on(task()));
    await waitFor(() => expect(shown(again.view)).toBe(true));
    expect(again.view.container.querySelector<HTMLElement>(".strip-fold")!.inert).toBe(false);
  });

  it("the_folded_line_is_about_what_went_wrong", async () => {
    const { conn, line, row, text, view } = setup(on(task(), build));
    await waitFor(() => expect(shown(view)).toBe(true));
    conn.emit("device.tasks_changed", on(task(), { ...build, silent: true }));
    await settle();
    expect([line().classList.contains("strip-silent"), text(line(), ".strip-command"), text(line(), ".strip-state")]).toEqual([
      true,
      "npm run build",
      "Not answering",
    ]);
    const failed = { ...build, state: { type: "failed", why: "Exit code 101" } as const, ended_ms: build.started_ms + 5000 };
    conn.emit("device.tasks_changed", on(task({ silent: true }), failed));
    await settle();
    expect([line().classList.contains("strip-failed"), text(line(), ".strip-state")]).toEqual([true, "Failed"]);
    expect(text(row(1), ".strip-last")).toBe("Exit code 101 after 5s");
    const why = "Laptop stopped answering, so the command was cut off.";
    conn.emit("device.tasks_changed", on(task(), { ...failed, state: { type: "failed", why } }));
    await settle();
    expect(text(row(1), ".strip-last")).toBe(why);
  });

  it("only_a_real_count_has_a_bar_and_another_sessions_task_names_it", async () => {
    const { row, text, view } = setup(on(task(), build));
    await waitFor(() => expect(shown(view)).toBe(true));
    expect([text(row(0), ".strip-last"), text(row(0), ".strip-from")]).toEqual(["test two ... ok", "from Faster start"]);
    expect(row(0).querySelector<HTMLElement>(".strip-bar i")!.style.width).toMatch(/^39\.2/);
    expect([text(row(1), ".strip-last"), text(row(1), ".strip-from")]).toEqual(["No output yet", "from Fix the tab order"]);
    expect(row(1).querySelector(".strip-bar")).toBeNull();
  });

  it("a_click_shows_its_output_and_the_square_stops_it", async () => {
    const { conn, row, text, view } = setup(on(task()));
    await waitFor(() => expect(shown(view)).toBe(true));
    expect(text(row(), ".strip-output")).toBeUndefined();
    fireEvent.click(row().querySelector(".strip-row")!);
    expect(text(row(), ".strip-output")).toBe("test one ... ok\ntest two ... ok");
    conn.emit("device.tasks_changed", on(task({ lines: ["test three ... ok"] })));
    await settle();
    expect(text(row(), ".strip-output")).toBe("test three ... ok");
    const stop = view.getByLabelText<HTMLButtonElement>("Stop cargo test -p feresa-core");
    fireEvent.click(stop);
    fireEvent.click(stop);
    await waitFor(() => expect(text(row(), ".strip-time")).toBe("Stopped"));
    expect(conn.calls.filter((c) => c.method === "device.stop_task").map((c) => c.params)).toEqual([{ task_id: "a" }]);
    expect(view.queryByLabelText("Stop cargo test -p feresa-core")).toBeNull();
    // The same row, still open.
    expect(text(row(), ".strip-output")).toBe("test one ... ok\ntest two ... ok");
  });

  it("without_an_answer_the_rings_show_no_old_numbers", async () => {
    const { conn, view } = setup(on(task()));
    await waitFor(() => expect(shown(view)).toBe(true));
    const rings = () => view.container.querySelector(".strip-rings")!.textContent;
    expect(rings()).toBe("CPU14%RAM41%Disk277 GB");
    const { load: _, ...quiet } = on(task({ silent: true })).devices[0]!;
    conn.emit("device.tasks_changed", { devices: [quiet], helping: [] });
    await settle();
    expect(rings()).toBe("CPU–RAM–Disk–");
  });

  it("the_device_that_helps_says_whose_command_it_runs", async () => {
    const { conn, view } = setup(none);
    conn.emit("device.tasks_changed", { devices: [], helping: ["Desk PC"] });
    await settle();
    await waitFor(() => expect(view.getByText("Running a command for Desk PC")).toBeTruthy());
    conn.emit("device.tasks_changed", none);
    await settle();
    expect(view.queryByText(/Running a command/)).toBeNull();
  });
});

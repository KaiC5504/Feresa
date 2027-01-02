import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { dayTime } from "../chat/clock";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadStore } from "../chat/threadStore";
import { type Connection, ConnectionContext, RpcFailure } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import type { BackgroundTask } from "../protocol/BackgroundTask";
import type { Item } from "../protocol/Item";
import type { Program } from "../protocol/Program";
import type { ProgramLeft } from "../protocol/ProgramLeft";
import type { ProgramStopped } from "../protocol/ProgramStopped";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import { PanelCards } from "./PanelCards";
import { codeOf, elapsed, ENDED_SHOWN_MS, FADE_MS, helperName, programName, runningTasks } from "./running";

const NOW = 1_800_000_000_000;

const task = (id: string, over: Partial<BackgroundTask> = {}): BackgroundTask => ({
  id,
  kind: "command",
  name: `Task ${id}`,
  started_ms: NOW - 12_000,
  ...over,
});

describe("what the running card shows", () => {
  it("lists_agents_commands_monitors_and_workflows_in_that_order", () => {
    const tasks = runningTasks(
      [
        task("m1", { kind: "monitor" }),
        task("c1"),
        task("a1", { kind: "agent" }),
        task("w1", { kind: "workflow" }),
        task("a2", { kind: "agent" }),
      ],
      NOW,
    );
    expect(tasks.map((t) => t.id)).toEqual(["a1", "a2", "c1", "m1", "w1"]);
  });

  it("a_sub_agents_commands_and_monitors_are_left_out_but_its_agents_shown", () => {
    const tasks = runningTasks(
      [
        task("a1", { kind: "agent" }),
        task("a2", { kind: "agent", by_subagent: true }),
        task("c1", { by_subagent: true }),
        task("m1", { kind: "monitor", by_subagent: true }),
        task("w1", { kind: "workflow", by_subagent: true }),
        task("o1", { kind: "other" }),
        task("o2", { kind: "other", by_subagent: true }),
        task("o3", { kind: "other", for_good: true }),
      ],
      NOW,
    );
    expect(tasks.map((t) => t.id)).toEqual(["a1", "a2", "o1"]);
  });

  it("an_ended_task_stays_while_it_shows_how_it_ended_and_fades", () => {
    const ended = task("c1", { ended: { outcome: "done", at_ms: NOW } });
    expect(runningTasks([ended], NOW + ENDED_SHOWN_MS + FADE_MS - 1)).toHaveLength(1);
    expect(runningTasks([ended], NOW + ENDED_SHOWN_MS + FADE_MS)).toHaveLength(0);
    expect(runningTasks(undefined, NOW)).toEqual([]);
  });

  it("a_command_that_goes_by_its_code_is_told_from_one_with_a_name", () => {
    const long = `for i in $(seq 1 240); do ${"x".repeat(200)}; done`;
    expect(codeOf(task("c1", { name: "Serve the page", detail: "npm run dev" }))).toBeUndefined();
    expect(codeOf(task("c1", { name: "Serve the page" }))).toBeUndefined();
    expect(codeOf(task("c1", { name: "npm run dev", detail: "npm run dev" }))).toBe("npm run dev");
    expect(codeOf(task("c1", { name: `${long}\necho hi`, detail: `${long.slice(0, 200)}…` }))).toBe(`${long}\necho hi`);
    expect(codeOf(task("a1", { kind: "agent", name: "Explore", detail: "Explore" }))).toBeUndefined();
  });

  it("what_build_tools_leave_behind_is_known_by_a_plain_name", () => {
    const named = (name: string) => helperName(program(1, { kind: "background", name }));
    expect(named("VCTIP")).toBe("Visual Studio usage reporter");
    expect(named("mspdbsrv -start -spawn")).toBe("Visual Studio build helper");
    expect(named(String.raw`dotnet C:\sdk\MSBuild.dll /nologo /nodemode:1 /nodeReuse:true`)).toBe(".NET build helper");
    expect(named("java org.gradle.launcher.daemon.bootstrap.GradleDaemon 8.5")).toBe("Gradle build helper");
    expect(named("MSBuild app.sln")).toBeUndefined();
    expect(named("python -m http.server")).toBeUndefined();
  });

  it("what_a_command_without_a_name_left_never_goes_by_its_code", () => {
    const code = "(while true; do ls; done) &";
    expect(programName(program(1, { kind: "background", name: code, from: code }))).toBe("Unnamed command");
    expect(programName(program(1, { kind: "background", name: "python -m http.server", from: code }))).toBe("python");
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
    stopTask: vi.fn(() => Promise.resolve()),
    stepsBefore: () => undefined,
    ids: () => items.filter((i) => i.parent_id === undefined).map((i) => i.id),
    kindOf: (id: string) => items.find((i) => i.id === id)?.body.type,
    item: (id: string) => () => items.find((i) => i.id === id)!,
    children: () => () => [],
    meta,
  } as unknown as ThreadStore;
  return { store, setMeta, setTasks: (list: BackgroundTask[]) => setMeta({ ...baseMeta, background_tasks: list }) };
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

  it("lists_each_by_its_name_alone_with_a_ticking_clock", () => {
    const { store } = stubStore([
      task("c1", { name: "Nap twenty seconds", detail: "sleep 20" }),
      task("a1", { kind: "agent", name: "Nap then report", detail: "general-purpose", started_ms: NOW - 184_000 }),
      task("c2", { name: "Agent nap", by_subagent: true }),
    ]);
    const view = render(() => <PanelCards store={store} />);
    const card = within(view.getByRole("region", { name: "Running" }));
    expect(card.getByText("2", { selector: ".panel-count" })).toBeTruthy();
    const rows = card.getAllByRole("listitem");
    expect(rows.map((r) => r.textContent)).toEqual(["Nap then report3m 4s", "Nap twenty seconds12s"]);
    vi.advanceTimersByTime(3_000);
    expect(rows[1]!.textContent).toBe("Nap twenty seconds15s");
    expect(within(rows[1]!).getByRole("img").getAttribute("aria-label")).toBe("Running");
  });

  it("a_command_without_a_name_does_not_show_its_code", () => {
    const { store } = stubStore([task("c1", { name: "for i in 1 2; do ls; done", detail: "for i in 1 2; do ls; done" })]);
    const view = render(() => <PanelCards store={store} />);
    const row = view.getByRole("listitem");
    expect(row.textContent).toBe("Unnamed command12s");
    expect(within(row).getByText("Unnamed command").title).toBe("for i in 1 2; do ls; done");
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

  it("lists_when_claude_wakes_by_itself_without_counting_it_as_running", () => {
    const { store, setMeta } = stubStore([]);
    const view = render(() => <PanelCards store={store} />);
    expect(view.queryByRole("region", { name: "Running" })).toBeNull();
    const at_ms = NOW + 20 * 60_000;
    const wake_ups = [
      { id: "w1", prompt: "See whether the run is through", at_ms },
      { id: "w2", prompt: "Look at the queue", at_ms, repeats: true },
    ];
    setMeta({ ...baseMeta, wake_ups });
    const card = within(view.getByRole("region", { name: "Running" }));
    const at = dayTime(at_ms, NOW);
    expect(card.getAllByRole("listitem").map((r) => r.textContent)).toEqual([
      `See whether the run is throughWakes ${at}`,
      `Look at the queueNext ${at}`,
    ]);
    expect(view.container.querySelector(".panel-count")).toBeNull();
    setMeta({ ...baseMeta, wake_ups, background_tasks: [task("c1")] });
    expect(card.getByText("1", { selector: ".panel-count" })).toBeTruthy();
  });

  it("no_card_when_nothing_runs", () => {
    const { store } = stubStore([task("c1", { by_subagent: true })]);
    const view = render(() => <PanelCards store={store} />);
    expect(view.queryByRole("region", { name: "Running" })).toBeNull();
  });

  it("clicking_an_agent_asks_for_its_tab_loaded_or_not", () => {
    const { store } = stubStore(
      [
        task("a1", { kind: "agent", name: "Map the code", item_id: "toolu_a1" }),
        task("a2", { kind: "agent", name: "Read one file", item_id: "toolu_a2", by_subagent: true }),
        task("a3", { kind: "agent", name: "Not loaded", item_id: "toolu_old" }),
        task("a4", { kind: "agent", name: "No item" }),
        task("c1", { name: "cargo build", item_id: "toolu_c1" }),
      ],
      [subagent("toolu_a1"), subagent("toolu_a2", "toolu_a1")],
    );
    const open = vi.fn();
    const view = render(() => <PanelCards store={store} shownAgent="toolu_a2" onOpenAgent={open} />);
    const card = within(view.getByRole("region", { name: "Running" }));
    const buttons = card.getAllByRole("button").filter((b) => b.classList.contains("panel-task-row"));
    expect(buttons.map((b) => b.textContent?.split(/\d/)[0])).toEqual(["Map the code", "Read one file", "Not loaded"]);
    expect(buttons.map((b) => b.getAttribute("aria-current"))).toEqual([null, "true", null]);
    fireEvent.click(buttons[1]!);
    expect(open).toHaveBeenLastCalledWith("toolu_a2", "Read one file");
    fireEvent.click(buttons[2]!);
    expect(open).toHaveBeenLastCalledWith("toolu_old", "Not loaded");
  });

  it("each_running_row_has_a_stop_for_that_task_alone", () => {
    const agent = task("a1", { kind: "agent", name: "Map the code", item_id: "toolu_a1" });
    const { store, setTasks } = stubStore(
      [agent, task("c1", { name: "cargo build" }), task("c2", { name: "cargo test", ended: { outcome: "done", at_ms: NOW } })],
      [subagent("toolu_a1")],
    );
    const open = vi.fn();
    const view = render(() => <PanelCards store={store} onOpenAgent={open} />);
    const card = within(view.getByRole("region", { name: "Running" }));
    const stops = () => card.queryAllByRole("button", { name: /^Stop / }).map((b) => b.getAttribute("aria-label"));
    expect(stops()).toEqual(["Stop Map the code", "Stop cargo build"]);
    fireEvent.click(card.getByRole("button", { name: "Stop Map the code" }));
    expect(store.stopTask).toHaveBeenCalledWith("a1");
    expect(open).not.toHaveBeenCalled();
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

const MB = 1024 ** 2;

const program = (pid: number, over: Partial<Program> = {}): Program => ({
  id: String(pid),
  pid,
  kind: "command",
  name: `Program ${pid}`,
  started_ms: NOW - 12_000,
  cpu: 3.2,
  ram: 412 * MB,
  inside: [
    { id: String(pid + 1), pid: pid + 1, name: "node vite", cpu: 2.4, ram: 301 * MB },
    { id: String(pid), pid, name: "npm run dev", ram: 27 * MB },
  ],
  ...over,
});

describe("the programs of the running card", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
  });
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
  });

  const settle = () => vi.advanceTimersByTimeAsync(0);

  async function show(tasks: BackgroundTask[], programs: Program[], programsLeft?: Record<string, ProgramLeft[]>, over?: Partial<Connection>) {
    const conn = createFakeConnection({
      projects: [],
      sessions: [],
      threads: [],
      snapshots: {},
      programs: { t: { programs, unsure: [] } },
      programsLeft,
    });
    const made = stubStore(tasks);
    const view = render(() => (
      <ConnectionContext.Provider value={Object.assign(conn, over)}>
        <PanelCards store={made.store} />
      </ConnectionContext.Provider>
    ));
    await settle();
    const card = () => within(view.getByRole("region", { name: "Running" }));
    const row = (name: string) => card().getAllByRole("listitem").find((li) => li.textContent!.startsWith(name))!;
    const stops = () => conn.calls.filter((c) => c.method === "programs.stop").map((c) => c.params);
    return { ...made, conn, view, card, row, stops };
  }

  const build = task("c1", { name: "Serve", detail: "npm run dev", item_id: "call" });

  it("a_command_shows_what_it_uses_once_it_is_opened", async () => {
    const { card, row, conn } = await show(
      [build, task("c2", { name: "Nap", item_id: "other" }), task("a1", { kind: "agent", name: "Look", item_id: "call" })],
      [program(10, { item_id: "call" })],
    );
    expect(conn.calls.filter((c) => c.method === "programs.watch").map((c) => c.params)).toEqual([{ thread_id: "t" }]);
    expect(row("Nap").textContent).toBe("Nap12s");
    expect(row("Look").textContent).toBe("Look12s");
    const button = card().getByRole("button", { name: /^Serve/ });
    const inside = row("Serve").querySelector<HTMLElement>(".panel-inside")!;
    expect([button.getAttribute("aria-expanded"), inside.inert]).toEqual(["false", true]);
    fireEvent.click(button);
    expect([button.getAttribute("aria-expanded"), inside.inert]).toEqual(["true", false]);
    expect([...inside.querySelectorAll("li")].map((li) => li.textContent)).toEqual(["CPU and RAM3%412 MB"]);
  });

  it("what_outlives_its_command_makes_the_card_and_is_stopped_there", async () => {
    const { card, row, stops, view } = await show([], [program(20, { kind: "background", name: "python -m http.server", from: "Check the page", title: "Check the page" })]);
    expect(card().getByText("1", { selector: ".panel-count" })).toBeTruthy();
    expect(row("Check").querySelector(".panel-task-row")!.textContent).toBe("Check the page12s");
    fireEvent.click(card().getByRole("button", { name: "Stop Check the page" }));
    expect(row("Check").textContent).toContain("stopping");
    await settle();
    expect(stops()).toEqual([{ thread_id: "t", program: "20" }]);
    expect(row("Check").textContent).toContain("stopped");
    await vi.advanceTimersByTimeAsync(ENDED_SHOWN_MS + FADE_MS + 1_000);
    expect(view.queryByRole("region", { name: "Running" })).toBeNull();
  });

  it("what_a_build_left_behind_is_one_quiet_line_that_is_not_counted", async () => {
    const helper = (pid: number, name: string) => program(pid, { kind: "background", name, title: "Build it" });
    const { card, row, stops, view } = await show([], [helper(20, "VCTIP"), helper(30, "mspdbsrv -start -spawn")]);
    expect(card().getByRole("heading").textContent).toBe("Running");
    const line = row("2 leftovers from building");
    expect(line.querySelector(".panel-task-row")!.textContent).toBe("2 leftovers from building");
    fireEvent.click(card().getByRole("button", { name: "2 leftovers from building" }));
    expect([...line.querySelectorAll(".panel-inside li")].map((li) => li.textContent)).toEqual([
      "Visual Studio usage reporter3%412 MB",
      "Visual Studio build helper3%412 MB",
    ]);
    fireEvent.click(card().getByRole("button", { name: /^Stop 2/ }));
    await settle();
    expect(stops().map((it) => (it as { program: string }).program)).toEqual(["20", "30"]);
    expect(row("Leftovers").textContent).toContain("stopped");
    await vi.advanceTimersByTimeAsync(ENDED_SHOWN_MS + FADE_MS + 1_000);
    expect(view.queryByRole("region", { name: "Running" })).toBeNull();
  });

  it("a_leftover_that_cannot_be_stopped_is_named_whatever_the_others_say", async () => {
    const helper = (pid: number, name: string) => program(pid, { kind: "background", name, title: "Build it" });
    const left = { name: "mspdbsrv -start", pid: 30, why: "Access is denied." };
    const { card, conn } = await show([], [helper(20, "VCTIP"), helper(30, "mspdbsrv -start")], { "30": [left] });
    const request = conn.request.bind(conn) as (method: string, params: unknown) => Promise<unknown>;
    conn.request = ((method: string, params: { program?: string }) =>
      params.program === "20" ? Promise.reject(new RpcFailure("not_found", "gone")) : request(method, params)) as typeof conn.request;
    fireEvent.click(card().getByRole("button", { name: /^Stop 2/ }));
    await settle();
    card().getByText("Still running: mspdbsrv -start (30). Access is denied.");
  });

  it("two_programs_one_command_left_are_told_apart_on_hover", async () => {
    const server = (pid: number, name: string) => program(pid, { kind: "background", name, title: "Start the servers" });
    const { card } = await show([], [server(20, "node api"), server(30, "node web")]);
    expect(card().getAllByText("Start the servers").map((it) => it.title)).toEqual(["node api", "node web"]);
  });

  it("one_that_ended_by_itself_says_how_and_one_never_shown_running_is_left_out", async () => {
    const ended = (code: number) => ({ at_ms: NOW, code });
    const { card, row, conn } = await show([], [program(20, { kind: "background", name: "good" }), program(30, { kind: "background", name: "bad" })]);
    conn.emit("programs.changed", {
      thread_id: "t",
      programs: [
        program(20, { kind: "background", name: "good", ended: ended(0), inside: [] }),
        program(30, { kind: "background", name: "bad", ended: ended(3), inside: [] }),
        program(40, { kind: "background", name: "unseen", ended: ended(0), inside: [] }),
      ],
      unsure: [],
    });
    await settle();
    expect(card().getAllByRole("listitem")).toHaveLength(2);
    expect(row("good").textContent).toContain("done");
    expect(row("bad").textContent).toContain("failed");
  });

  it("a_stop_that_leaves_something_names_it_and_never_says_stopped", async () => {
    const left = { name: "adb logcat", pid: 20, why: "Access is denied." };
    const { card, row } = await show([], [program(20, { kind: "background", name: "adb logcat" })], { "20": [left] });
    fireEvent.click(card().getByRole("button", { name: "Stop adb" }));
    await settle();
    expect(card().getAllByText("Still running: adb logcat (20). Access is denied.")).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(ENDED_SHOWN_MS + FADE_MS + 1_000);
    expect(row("adb").textContent).not.toContain("stopped");
    expect(row("adb").classList.contains("panel-task-ended")).toBe(false);
  });

  it("a_stopped_task_ends_its_program_too_and_is_not_stopped_while_that_runs_on", async () => {
    const left = { name: "npm run dev", pid: 10, why: "It did not end in time." };
    const { store, setTasks, card, row, stops } = await show([build], [program(10, { item_id: "call" })], { "10": [left] });
    fireEvent.click(card().getByRole("button", { name: "Stop Serve" }));
    await settle();
    expect(store.stopTask).toHaveBeenCalledWith("c1");
    expect(stops()).toEqual([{ thread_id: "t", program: "10" }]);
    setTasks([{ ...build, ended: { outcome: "stopped", at_ms: NOW } }]);
    expect(row("Serve").textContent).not.toContain("stopped");
    setTasks([]);
    card().getByText("Still running: npm run dev (10). It did not end in time.");
  });

  it("a_task_is_not_called_stopped_before_its_programs_ended", async () => {
    const { conn, setTasks, card, row } = await show([build], [program(10, { item_id: "call" })]);
    let end = (_: ProgramStopped) => {};
    conn.request = (() => new Promise((done) => (end = done))) as typeof conn.request;
    fireEvent.click(card().getByRole("button", { name: "Stop Serve" }));
    await settle();
    setTasks([{ ...build, ended: { outcome: "stopped", at_ms: Date.now() } }]);
    expect(row("Serve").textContent).toContain("stopping");
    end({ name: "Serve", ended: 1, left: [] });
    await settle();
    expect(row("Serve").textContent).toContain("stopped");
  });

  it("a_program_claude_code_ended_itself_is_no_problem", async () => {
    const { store, conn, card, row } = await show([build], [program(10, { item_id: "call" })]);
    vi.mocked(store.stopTask).mockImplementation(async () => {
      conn.request = () => Promise.reject(new RpcFailure("not_found", "gone"));
    });
    fireEvent.click(card().getByRole("button", { name: "Stop Serve" }));
    await settle();
    expect(row("Serve").querySelector(".panel-reset")).toBeNull();
  });

  it("what_feresa_cannot_tell_is_said_once_at_the_end", async () => {
    const { conn, view } = await show([build], []);
    conn.emit("programs.changed", { thread_id: "t", programs: [], unsure: ["Windows hides one."] });
    await settle();
    expect(view.container.querySelector(".panel-unsure")!.textContent).toBe("Windows hides one.");
  });

  it("a_core_without_programs_leaves_the_card_as_it_was", async () => {
    const request = vi.fn(() => Promise.reject(new RpcFailure("bad_request", "Unknown method.")));
    const { store, card, row } = await show([build], [], undefined, { request });
    expect(row("Serve").textContent).toBe("Serve12s");
    fireEvent.click(card().getByRole("button", { name: "Stop Serve" }));
    await settle();
    expect(store.stopTask).toHaveBeenCalledWith("c1");
    expect(request).toHaveBeenCalledTimes(1);
  });
});

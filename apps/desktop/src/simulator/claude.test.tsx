import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { App } from "../App";
import { createFakeBrowser } from "../browser/fake";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { MacCommand } from "../protocol/MacCommand";
import type { MacProgram } from "../protocol/MacProgram";
import type { PageAnswer } from "../protocol/PageAnswer";
import type { SimulatorTask } from "../protocol/SimulatorTask";
import type { Thread } from "../protocol/Thread";
import type { Simulator, SimulatorOrder, SimulatorPart, SimulatorShell, SimulatorState } from "./shell";

vi.mock("../chat/ChatView", () => ({ ChatView: () => document.createElement("section") }));
const screen = vi.hoisted(() => ({ still: 10_000, picture: "x".repeat(20_000), changes: 0 }));
vi.mock("./screen", () => ({
  createScreen: () => ({
    take() {},
    picture: () => `data:image/jpeg;base64,${screen.picture}`,
    changes: () => screen.changes,
    stillFor: () => screen.still,
    close() {},
  }),
}));

const SESSION = "issue-view";
const THREAD = "issue-view-claude";
const [A, B] = ["A", "B"].map((letter) => letter.repeat(8)) as [string, string];
const mac: Simulator[] = [
  { udid: A, name: "iPhone 18 Pro", system: "iOS 27.2", pad: false, on: false },
  { udid: B, name: "Feresa iPhone", system: "iOS 27.2", pad: false, on: false },
];

async function show(tabs: object = {}) {
  localStorage.setItem("feresa.session", SESSION);
  localStorage.setItem("feresa.tabs", JSON.stringify({ [SESSION]: { front: `chat:${THREAD}`, closed: [], diffs: [], pages: [], ...tabs } }));
  const conn = createFakeConnection(structuredClone(fixtures));
  const asked = vi.spyOn(conn, "request");
  let tell: (state: SimulatorState) => void = () => {};
  let part: (part: SimulatorPart) => void = () => {};
  let use: (used: { port: number; udid: string }) => void = () => {};
  let close: (closed: { what: MacProgram }) => void = () => {};
  const orders: SimulatorOrder[] = [];
  const shell = {
    list: vi.fn(async () => mac),
    show: vi.fn(async (udid: string) => {
      tell({ udid, state: "running" });
      part({ udid, kind: "size", data: new TextEncoder().encode(JSON.stringify({ width: 1000, height: 2000 })) });
    }),
    rest: vi.fn(async () => {}),
    finish: vi.fn(async () => {}),
    leave: vi.fn(async () => {}),
    shut: vi.fn(async () => {}),
    order: vi.fn(async (_: string, order: SimulatorOrder) => void orders.push(order)),
    save: vi.fn(async () => "a.png"),
    watch: vi.fn(async () => {}),
    copy: vi.fn(async () => {}),
    onState(handler: typeof tell) {
      const before = tell;
      tell = (state) => (before(state), handler(state));
      return () => {};
    },
    onUsed: (handler: typeof use) => ((use = handler), () => {}),
    onClosed: (handler: typeof close) => ((close = handler), () => {}),
    onPart(handler: typeof part) {
      const before = part;
      part = (one) => (before(one), handler(one));
      return () => {};
    },
  } satisfies SimulatorShell;
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App browser={createFakeBrowser()} simulators={shell} />
    </ConnectionContext.Provider>
  ));
  await view.findByRole("tablist");
  await new Promise((done) => setTimeout(done, 0));
  let id = 0;
  const answers = () =>
    new Map(asked.mock.calls.flatMap(([method, params]) => {
      if (method !== "browser.answer") return [];
      const { id, answer } = params as { id: number; answer: PageAnswer };
      return [[id, answer] as const];
    }));
  const command: MacCommand = { thread_id: THREAD, session_id: SESSION, port: 4001, what: "Take pictures of the app" };
  return {
    ...view,
    shell,
    orders,
    asked,
    ask(task: SimulatorTask) {
      const mine = ++id;
      conn.emit("simulator.asked", { id: mine, thread_id: THREAD, session_id: SESSION, task });
      return waitFor(() => answers().get(mine) ?? Promise.reject(new Error("no answer")), { timeout: 3_000 });
    },
    state: (state: SimulatorState) => tell(state),
    commands: (...now: Partial<MacCommand>[]) => conn.emit("mac.commands", { commands: now.map((one) => ({ ...command, ...one })) }),
    closes: (what: MacProgram) => close({ what }),
    uses: (udid: string, port = 4001) => use({ port, udid }),
    ends: async (change: Partial<Thread> = {}) => {
      const thread = (await conn.request("thread.list", { session_id: SESSION })).find(({ id }) => id === THREAD)!;
      conn.emit("thread.changed", { ...thread, status: "idle", ...change });
    },
    tab: () => view.queryAllByRole("tab").find((tab) => /iPhone|simulator/.test(tab.textContent ?? "")),
    front: () => view.getAllByRole("tab").find((tab) => tab.getAttribute("aria-selected") === "true")?.textContent,
    preview: () => view.queryByRole("region", { name: "Claude's simulator" }),
  };
}

beforeEach(() => {
  localStorage.clear();
  window.innerWidth = 1440;
  Object.assign(screen, { still: 10_000, picture: "x".repeat(20_000), changes: 0 });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({} as never);
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("claude_opens_one_behind_the_chat_and_its_unseen_tab_goes_with_the_turn", async () => {
  const app = await show();
  const front = app.front();
  const answer = await app.ask({ tool: "open", simulator: "iphone 18 pro" });
  expect(answer).toEqual({ text: expect.stringContaining(A), image: { media_type: "image/jpeg", data_base64: screen.picture } });
  expect(app.shell.show).toHaveBeenCalledWith(A, true);
  expect(app.front()).toBe(front);
  expect(app.tab()!.querySelector(".claude-mark")).not.toBeNull();
  expect(within(app.preview()!).getByText("iPhone 18 Pro")).toBeTruthy();
  await app.ends({ background_agents: 2, background_commands: 1 });
  expect(app.tab()).toBeTruthy();
  await app.ends({ background_agents: 1, background_commands: 1 });
  await waitFor(() => expect(app.tab()).toBeUndefined());
  expect(app.shell.leave).toHaveBeenCalledWith(A);
  // Else it would be shut down as its tab goes.
  expect(app.shell.finish.mock.invocationCallOrder[0]).toBeLessThan(app.shell.leave.mock.invocationCallOrder[0]!);
  expect(app.preview()).toBeNull();
});

it("a_tab_the_owner_looked_at_stays_after_the_turn", async () => {
  const app = await show();
  await app.ask({ tool: "open", simulator: A });
  fireEvent.click(within(app.preview()!).getByRole("button", { name: "Open the simulator" }));
  expect(app.front()).toBe("iPhone 18 Pro");
  await app.ends();
  expect(app.tab()).toBeTruthy();
  expect(app.shell.leave).not.toHaveBeenCalled();
  expect(app.tab()!.querySelector(".claude-mark")).toBeNull();
  await waitFor(() => expect(app.shell.finish.mock.calls).toEqual([[A, true]]));
  await app.ends({ status: "running" });
  await waitFor(() => expect(app.shell.finish).toHaveBeenLastCalledWith(A, false));
  await app.ends();
  await waitFor(() => expect(app.shell.finish).toHaveBeenLastCalledWith(A, true));
});

it("one_the_owner_opened_is_not_finished_with_when_claude_is", async () => {
  const app = await show({ simulator: true, front: `simulator:${SESSION}` });
  fireEvent.click(await app.findByRole("button", { name: /iPhone 18 Pro/ }));
  await app.ask({ tool: "open", simulator: A });
  await app.ends();
  await waitFor(() => expect(app.tab()!.querySelector(".claude-mark")).toBeNull());
  expect(app.shell.finish).not.toHaveBeenCalled();
});

it("one_the_owner_took_over_is_finished_with_once_it_is_given_back", async () => {
  const app = await show();
  await app.ask({ tool: "open", simulator: A });
  fireEvent.click(within(app.preview()!).getByRole("button", { name: "Open the simulator" }));
  let now = 1e6;
  vi.spyOn(performance, "now").mockImplementation(() => (now += 1000));
  const card = () => within(app.getByRole("group", { name: "Claude on this simulator" }));
  fireEvent.click(card().getByRole("button", { name: "Take over" }));
  await app.ends();
  await new Promise((done) => setTimeout(done, 20));
  expect(app.shell.finish).not.toHaveBeenCalled();
  fireEvent.click(card().getByRole("button", { name: "Give back" }));
  await waitFor(() => expect(app.shell.finish).toHaveBeenLastCalledWith(A, true));
});

it("a_scripts_simulator_is_finished_with_even_when_the_tab_shows_another", async () => {
  const app = await show({ simulator: true, front: `simulator:${SESSION}` });
  fireEvent.click(await app.findByRole("button", { name: /iPhone 18 Pro/ }));
  app.commands({});
  await waitFor(() => expect(app.shell.watch).toHaveBeenLastCalledWith([4001]));
  app.uses(B);
  await app.ends();
  await new Promise((done) => setTimeout(done, 20));
  expect(app.shell.finish).not.toHaveBeenCalled();
  app.commands();
  await waitFor(() => expect(app.shell.finish.mock.calls).toEqual([[B, true]]));
});

it("a_tap_lands_where_the_picture_shows_it", async () => {
  const app = await show();
  await app.ask({ tool: "open", simulator: A });
  // The picture is 500 by 1000.
  const tapped = await app.ask({ tool: "act", action: "tap", at: "250,200" });
  expect(tapped.text).toContain("Tapped 250,200.");
  expect(app.orders.filter((order) => order.do === "touch")).toEqual([
    { do: "touch", phase: "down", x: 0.5, y: 0.2, edge: 0 },
    { do: "touch", phase: "up", x: 0.5, y: 0.2, edge: 0 },
  ]);
  const beside = await app.ask({ tool: "act", action: "tap", at: "600,200" });
  expect(beside).toEqual({ failed: true, text: expect.stringContaining("500 by 1000") });
  expect(app.orders).toHaveLength(2);
});

it("one_feresa_only_let_go_of_is_still_finished_with_when_the_chat_is_done", async () => {
  const app = await show();
  await app.ask({ tool: "open", simulator: A });
  app.state({ udid: A, state: "off", why: "It was out of view for 30 minutes." });
  await app.ends();
  await waitFor(() => expect(app.shell.finish.mock.calls).toEqual([[A, true]]));
  app.state({ udid: A, state: "off", isShut: true });
  await waitFor(() => expect(app.shell.finish).toHaveBeenLastCalledWith(A, false));
});

it("text_is_typed_by_key_and_pasted_when_a_key_is_missing", async () => {
  const app = await show();
  await app.ask({ tool: "open", simulator: A });
  await app.ask({ tool: "act", action: "type", text: "aB" });
  const keys = () => app.orders.splice(0).flatMap((order) => (order.do === "key" ? [`${order.down ? "+" : "-"}${order.usage.toString(16)}`] : []));
  expect(keys()).toEqual(["+4", "-4", "+e1", "+5", "-5", "-e1"]);
  await app.ask({ tool: "act", action: "type", text: "番剧" });
  expect(app.shell.copy).toHaveBeenCalledWith(A, "番剧");
  expect(keys()).toEqual(["+e3", "+19", "-19", "-e3"]);
});

it("without_a_name_and_without_one_of_the_projects_own_claude_is_asked_which", async () => {
  const app = await show();
  app.shell.list.mockResolvedValue([mac[0]!]);
  expect(await app.ask({ tool: "open" })).toEqual({ failed: true, text: expect.stringContaining("iPhone 18 Pro (iOS 27.2)") });
  expect(await app.ask({ tool: "look" })).toEqual({ failed: true, text: expect.stringContaining("simulator_open") });
  expect(app.tab()).toBeUndefined();
});

it("one_the_owner_took_over_is_refused_until_it_is_given_back", async () => {
  const app = await show();
  await app.ask({ tool: "open", simulator: A });
  fireEvent.click(within(app.preview()!).getByRole("button", { name: "Open the simulator" }));
  let now = 1e6;
  vi.spyOn(performance, "now").mockImplementation(() => (now += 1000));
  const card = () => within(app.getByRole("group", { name: "Claude on this simulator" }));
  fireEvent.click(card().getByRole("button", { name: "Take over" }));
  expect(await app.ask({ tool: "act", action: "tap", at: "1,1" })).toMatchObject({ failed: true, text: expect.stringContaining("took the simulator over") });
  expect(app.orders).toEqual([]);
  fireEvent.click(card().getByRole("button", { name: "Shorten" }));
  expect(app.queryByRole("group", { name: "Claude on this simulator" })).toBeNull();
  const logo = app.getByRole("button", { name: "Show Claude's card" });
  expect(logo.closest("[role=toolbar]")).not.toBeNull();
  fireEvent.click(logo);
  fireEvent.click(card().getByRole("button", { name: "Give back" }));
  vi.mocked(performance.now).mockRestore();
  expect((await app.ask({ tool: "look" })).failed).toBeUndefined();
});

it("a_commands_simulator_opens_its_tab_which_stays_until_the_command_ends", async () => {
  const app = await show();
  app.commands({});
  await waitFor(() => expect(app.shell.watch).toHaveBeenLastCalledWith([4001]));
  expect(app.tab()).toBeUndefined();
  app.uses(B);
  await waitFor(() => expect(app.tab()?.textContent).toContain("Feresa iPhone"));
  expect(within(app.preview()!).getByText("Take pictures of the app")).toBeTruthy();
  await app.ends();
  expect(app.tab()).toBeTruthy();
  app.commands();
  await waitFor(() => expect(app.tab()).toBeUndefined());
});

it("a_command_that_outlives_its_turn_opens_the_tab_too", async () => {
  const app = await show();
  app.commands({});
  await app.ends();
  app.uses(B);
  await waitFor(() => expect(app.tab()?.textContent).toContain("Feresa iPhone"));
  app.commands();
  await waitFor(() => expect(app.tab()).toBeUndefined());
});

it("one_whose_tab_was_closed_while_a_command_used_it_begins_anew", async () => {
  const app = await show();
  app.commands({});
  app.uses(B);
  await waitFor(() => expect(app.shell.show).toHaveBeenCalledTimes(1));
  fireEvent.click(app.getByRole("button", { name: "Close Feresa iPhone" }));
  await waitFor(() => expect(app.shell.rest).toHaveBeenCalledWith(B, true));
  await app.ask({ tool: "open", simulator: B });
  expect(app.shell.show).toHaveBeenCalledTimes(2);
});

it("what_is_closed_on_the_mac_is_told_to_the_chats_connected_now_or_just_before", async () => {
  const app = await show();
  app.closes("simulator");
  app.commands({ thread_id: "other", port: 1 }, {});
  await waitFor(() => expect(app.shell.watch).toHaveBeenLastCalledWith([1, 4001]));
  app.commands({ thread_id: "other", port: 1 });
  await waitFor(() => expect(app.shell.watch).toHaveBeenLastCalledWith([1]));
  const told = () => app.asked.mock.calls.filter(([method]) => method === "mac.closed").map(([, params]) => params);
  app.closes("emulator");
  expect(told()).toEqual([{ thread_id: "other", what: "emulator" }, { thread_id: THREAD, what: "emulator" }]);
  const now = performance.now();
  const clock = vi.spyOn(performance, "now").mockReturnValue(now + 31_000);
  app.closes("simulator");
  clock.mockRestore();
  expect(told().slice(2)).toEqual([{ thread_id: "other", what: "simulator" }]);
});

it("typing_stops_when_the_owner_takes_over", async () => {
  const app = await show();
  await app.ask({ tool: "open", simulator: B });
  const answer = app.ask({ tool: "act", action: "type", text: "a".repeat(200) });
  await waitFor(() => expect(app.orders.length).toBeGreaterThan(2));
  fireEvent.click(within(app.preview()!).getByRole("button", { name: "Open the simulator" }));
  vi.spyOn(performance, "now").mockReturnValue(1e6);
  fireEvent.click(app.getByRole("button", { name: "Take over" }));
  expect((await answer).failed).toBe(true);
  await new Promise((done) => setTimeout(done, 60));
  const typed = app.orders.length;
  await new Promise((done) => setTimeout(done, 100));
  expect(app.orders.length).toBe(typed);
  expect(typed).toBeLessThan(400);
});

it("a_command_never_takes_the_tab_from_the_simulator_the_owner_picked", async () => {
  const app = await show({ simulator: true, front: `simulator:${SESSION}` });
  fireEvent.click(await app.findByRole("button", { name: /iPhone 18 Pro/ }));
  app.commands({});
  await waitFor(() => expect(app.shell.watch).toHaveBeenLastCalledWith([4001]));
  app.uses(B);
  await new Promise((done) => setTimeout(done, 20));
  expect(app.tab()!.textContent).toContain("iPhone 18 Pro");
  expect(app.shell.leave).not.toHaveBeenCalled();
  expect(await app.ask({ tool: "open", simulator: B })).toEqual({ failed: true, text: expect.stringContaining("The owner has iPhone 18 Pro open") });
});

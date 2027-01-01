import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { createFakeBrowser, type FakeBrowser } from "../browser/fake";
import type { Download, PageState } from "../browser/shell";
import { ConnectionContext } from "../client/connection";
import { RpcFailure } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import type { Session } from "../protocol/Session";
import type { Thread } from "../protocol/Thread";
import type { AppShell, UpdateReady, UpdateShell } from "../shell/host";
import { runningSummary, takeHandover } from "./update";

// The chat has its own tests; here it only takes the space.
vi.mock("../chat/ChatView", () => ({ ChatView: () => document.createElement("div") }));

const settle = () => vi.advanceTimersByTimeAsync(0);
const windowOnly: UpdateReady = {
  app_version: "0.2.0",
  built_ms: 1,
  with_core: false,
  seamless: false,
  helper_changed: false,
};
/** Its window can come while the pages stay in this one. */
const leavesPages: UpdateReady = { ...windowOnly, leaves_pages: true };
const withCore: UpdateReady = { ...windowOnly, with_core: true };
const seamless: UpdateReady = { ...windowOnly, with_core: true, seamless: true };
/** Its core warms up beside the running one, and the window is the same. */
const coreAlone: UpdateReady = { ...seamless, no_gap: true, in_place: true, same_window: true };
const RESTART_BODY = "Agents and terminals stop and carry on after the restart.";

function session(id: string, status: Session["status"]): Session {
  return {
    id,
    project_id: "p1",
    title: `Session ${id}`,
    workdir: "D:\\Repos\\Apps\\Feresa",
    pinned: false,
    archived: false,
    unread: false,
    status,
    position: id === "s1" ? 0 : 1,
    created_ms: 0,
    updated_ms: id === "s1" ? 20 : 10,
  };
}

function show(
  ready: UpdateReady | null,
  {
    shutdownFails = false,
    relaunchFails = 0,
    sessions = [session("s1", "running"), session("s2", "idle")],
    olderCore = false,
    takenBack = undefined as (() => Promise<{ all: boolean }>) | undefined,
    rolledBack = false,
    brought = undefined as boolean | undefined,
    browser = undefined as FakeBrowser | undefined,
    threads = [] as Thread[],
    nextCoreFails = false,
    noMoment = false,
  } = {},
) {
  const conn = createFakeConnection({
    projects: [{ id: "p1", name: "Feresa", path: "D:\\Repos\\Apps\\Feresa", is_git: true, position: 0, collapsed: false, created_ms: 0 }],
    sessions,
    threads,
    snapshots: {},
    terminals: [
      { id: "term1", session_id: "s2", title: "pwsh", shell: "pwsh", status: "running", created_ms: 0 },
      { id: "term2", session_id: "s2", title: "pwsh", shell: "pwsh", status: "exited", exit_code: 0, created_ms: 0 },
    ],
  });
  if (rolledBack) Object.assign(conn, { rolledBack: () => true });
  const steps: string[] = [];
  const work = { agents: sessions.filter((s) => s.status === "running").length, moves: 0, commands: 0, files: 0, screens: 0, arriving: false };
  const request = conn.request.bind(conn);
  conn.request = async (method, params) => {
    if (method === "core.at_work") return { ...work } as Awaited<ReturnType<typeof conn.request<typeof method>>>;
    if (method === "core.handover") {
      const { next } = params as { next?: number };
      steps.push(next === undefined ? "handover" : `handover to ${next}`);
      if (noMoment) throw new RpcFailure("conflict", "Feresa has work under way.");
      // A core from before protocol 4 answers an unknown method this way.
      if (olderCore) throw new RpcFailure("bad_request", "Unknown method `core.handover`.");
    }
    if (method === "core.shutdown") {
      steps.push("shutdown");
      if (shutdownFails) throw new Error("The core did not answer.");
    }
    if (method === "core.taken_back" && takenBack !== undefined) return takenBack() as ReturnType<typeof conn.request<typeof method>>;
    return request(method, params);
  };
  conn.changeOver = async ({ port }, handOver) => {
    await handOver();
    steps.push(`over to ${port}`);
  };
  let asked = () => {};
  let staged = (_: UpdateReady) => {};
  let failures = relaunchFails;
  const pageReady = vi.fn(async () => {});
  const updates: UpdateShell = {
    updateStatus: async () => ready,
    onUpdateReady: (handler) => {
      staged = handler;
      return () => {};
    },
    onUpdateAsked: (handler) => {
      asked = handler;
      return () => {};
    },
    swapUpdate: async ({ with_core, seamless }) => {
      steps.push(with_core ? "swap with core" : "swap window");
      return seamless;
    },
    nextCore: async () => {
      steps.push("next core");
      if (nextCoreFails) throw new Error("The new core reads the data differently: sessions");
      return { pid: 7, port: 7007, token: "next" };
    },
    coreChanged: async () => void steps.push("core changed"),
    undoUpdate: async () => void steps.push("undo"),
    relaunch: async (takeOver, pagesStay) => {
      steps.push(takeOver ? (pagesStay ? "take over, pages stay" : "take over") : "relaunch");
      if (failures-- > 0) throw new Error("The new Feresa closed before it showed. Nothing was changed.");
    },
    swapInterface: async (_withCore, handOver) => {
      await handOver();
      steps.push("in place");
    },
    updateSettled: async () => void steps.push("settled"),
    pageReady,
  };
  let quit = () => {};
  const shell: AppShell = {
    notify: async () => {},
    exit: async () => void steps.push("exit"),
    toFront: () => Promise.resolve(),
    onToast: () => () => {},
    onQuit: (handler) => {
      quit = handler;
      return () => {};
    },
  };
  const { container } = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App updates={updates} broughtByUpdate={brought} shell={shell} browser={browser} />
    </ConnectionContext.Provider>
  ));
  // The pill lies beside the app, not in it.
  const view = { container, ...within(document.body) };
  const stage = (build: UpdateReady) => {
    ready = build;
    staged(build);
  };
  return { view, steps, work, conn, updates, stage, trayAsks: () => asked(), quit: () => quit(), pageReady };
}

const chat: Thread = {
  id: "t1",
  session_id: "s1",
  title: "Chat",
  agent: "claude",
  status: "idle",
  unread: false,
  created_ms: 0,
  updated_ms: 0,
};

const pageState = (id: string, change: Partial<PageState> = {}): PageState => ({
  id,
  url: `https://${id}.test/`,
  title: `Page ${id}`,
  loading: false,
  can_go_back: false,
  can_go_forward: false,
  zoom: 1,
  full_screen: false,
  gone: false,
  ...change,
});

const download = (id: string, change: Partial<Download> = {}): Download => ({
  id,
  page: "a",
  url: `https://a.test/${id}`,
  path: `D:\\Downloads\\${id}`,
  received: 1,
  total: 10,
  state: "running",
  ...change,
});

/** Session s1 with its chat, and pages a and b open; the tab named `front` is in front. */
async function showPages(front: "Chat" | "Page a" | "Page b", ready: UpdateReady | null, options: Parameters<typeof show>[1] = {}) {
  const pages = ["a", "b"].map((id) => ({ id, url: `https://${id}.test/`, title: `Page ${id}` }));
  localStorage.setItem("feresa.session", "s1");
  localStorage.setItem("feresa.tabs", JSON.stringify({ s1: { front: "page:a", closed: [], diffs: [], pages } }));
  const browser = createFakeBrowser();
  const app = show(ready, { threads: [chat], ...options, browser });
  await settle();
  fireEvent.click(app.view.getByRole("tab", { name: "Page b" }));
  await settle();
  for (const id of ["a", "b"]) browser.emit.state(pageState(id));
  const goTo = (tab: string) => fireEvent.click(app.view.getByRole("tab", { name: tab }));
  goTo(front);
  await settle();
  return { ...app, browser, goTo, settled: () => browser.calls.filter(([name]) => name === "settle").length };
}

beforeEach(() => {
  localStorage.clear();
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("update", () => {
  it("running_summary_says_what_a_restart_interrupts", () => {
    expect(runningSummary(2, 1)).toBe("2 agents working, 1 terminal");
    expect(runningSummary(1, 0)).toBe("1 agent working");
    expect(runningSummary(0, 3)).toBe("3 terminals");
    expect(runningSummary(0, 0)).toBe("");
    expect(runningSummary(0, 0, 0, 0, 1)).toBe("1 file transfer");
    expect(runningSummary(1, 0, 1, 1)).toBe("1 agent working, 1 session moving, 1 session being deleted");
  });

  it("no_notice_without_a_staged_build_and_the_old_programs_go_once_connected", async () => {
    const { view, steps } = show(null);
    await settle();
    expect(view.queryByRole("button", { name: "Update" })).toBeNull();
    expect(steps).toEqual(["settled"]);
  });

  it("the_page_says_once_when_its_content_is_up_for_a_window_taking_over", async () => {
    const { pageReady } = show(null);
    await vi.advanceTimersByTimeAsync(100);
    expect(pageReady).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(pageReady).toHaveBeenCalledTimes(1);
  });

  it("a_window_only_update_puts_itself_in_once_the_window_is_left_alone", async () => {
    const { view, steps } = show(windowOnly);
    await settle();
    expect(view.queryByRole("button", { name: "Update" })).toBeNull();

    await vi.advanceTimersByTimeAsync(3_000);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "a" }));
    await vi.advanceTimersByTimeAsync(4_500);
    expect(steps).toEqual(["settled"]);

    await vi.advanceTimersByTimeAsync(1_000);
    expect(steps).toEqual(["settled", "swap window", "take over"]);
    expect(view.queryByRole("dialog")).toBeNull();
  });

  it("out_of_focus_it_goes_in_a_moment_after_the_last_input", async () => {
    vi.mocked(document.hasFocus).mockReturnValue(false);
    const { steps } = show(windowOnly);
    await vi.advanceTimersByTimeAsync(1_500);
    expect(steps).toEqual(["settled", "swap window", "take over"]);
  });

  it("an_open_menu_a_held_button_or_a_half_typed_answer_holds_it_back", async () => {
    const { steps } = show(windowOnly);
    await settle();
    const menu = document.body.appendChild(Object.assign(document.createElement("div"), { role: "menu" }));
    menu.setAttribute("role", "menu");
    await vi.advanceTimersByTimeAsync(10_000);
    menu.remove();

    window.dispatchEvent(new MouseEvent("pointerdown"));
    await vi.advanceTimersByTimeAsync(10_000);
    window.dispatchEvent(new MouseEvent("pointerup"));

    const answer = document.body.appendChild(document.createElement("textarea"));
    answer.value = "Use the second";
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["settled"]);

    answer.remove();
    await vi.advanceTimersByTimeAsync(5_500);
    expect(steps).toEqual(["settled", "swap window", "take over"]);
  });

  it("a_delete_under_way_and_then_its_failure_hold_it_back", async () => {
    const { view, steps, conn } = show(windowOnly);
    const request = conn.request.bind(conn);
    let refuse!: () => void;
    conn.request = (method, params) =>
      method === "session.delete"
        ? new Promise((_, reject) => (refuse = () => reject(new Error("Git is busy."))))
        : request(method, params);
    await settle();
    fireEvent.contextMenu(view.getByRole("option", { name: /Session s2/ }));
    fireEvent.click(view.getByRole("menuitem", { name: "Delete session" }));
    await settle();
    fireEvent.click(within(view.getByRole("dialog")).getByRole("button", { name: "Delete session" }));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(view.queryByRole("dialog")).toBeNull();
    expect(steps).toEqual(["settled"]);

    refuse();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["settled"]);
    fireEvent.click(view.getByRole("button", { name: "Dismiss" }));
    await vi.advanceTimersByTimeAsync(6_000);
    expect(steps).toEqual(["settled", "swap window", "take over"]);
  });

  it("one_that_fails_says_so_then_waits_for_the_button_which_relaunches_the_plain_way", async () => {
    const { view, steps } = show(windowOnly, { relaunchFails: 1 });
    await vi.advanceTimersByTimeAsync(5_500);
    within(view.getByRole("alert")).getByText(
      "Feresa could not update itself. The new Feresa closed before it showed. Nothing was changed.",
    );
    expect(localStorage.getItem("feresa.handover")).toBeNull();

    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["settled", "swap window", "take over"]);
    fireEvent.click(within(view.getByRole("status")).getByRole("button", { name: "Update" }));
    await settle();
    expect(steps).toEqual(["settled", "swap window", "take over", "swap window", "relaunch"]);
  });

  it("the_new_window_comes_back_as_the_old_one_was_and_says_it_updated", async () => {
    const first = show(windowOnly);
    await settle();
    fireEvent.click(first.view.getByRole("button", { name: "Sidebar" }));
    await vi.advanceTimersByTimeAsync(5_500);
    expect(first.steps).toEqual(["settled", "swap window", "take over"]);
    cleanup();

    const second = show(null);
    await settle();
    within(second.view.getByRole("status")).getByText("Updated, nothing was stopped");
    expect(second.view.getByRole("button", { name: "Sidebar" }).getAttribute("aria-expanded")).toBe("false");
    // Updated behind the owner's other work, it waits until the window is in front.
    vi.mocked(document.hasFocus).mockReturnValue(false);
    await vi.advanceTimersByTimeAsync(20_000);
    second.view.getByText("Updated, nothing was stopped");
    vi.mocked(document.hasFocus).mockReturnValue(true);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(second.view.queryByText("Updated, nothing was stopped")).toBeNull();
    cleanup();

    // Only the window the update started reads it.
    const third = show(null);
    await settle();
    expect(third.view.queryByText("Updated, nothing was stopped")).toBeNull();
    expect(third.view.getByRole("button", { name: "Sidebar" }).getAttribute("aria-expanded")).toBe("true");
  });

  it("the_older_interface_loading_again_meanwhile_says_nothing_and_leaves_the_word_to_the_new_window", async () => {
    const first = show(windowOnly);
    await settle();
    fireEvent.click(first.view.getByRole("button", { name: "Sidebar" }));
    await vi.advanceTimersByTimeAsync(5_500);
    expect(first.steps).toEqual(["settled", "swap window", "take over"]);
    cleanup();

    const again = show(null, { brought: false });
    await settle();
    expect(again.view.queryByText("Updated, nothing was stopped")).toBeNull();
    expect(again.view.getByRole("button", { name: "Sidebar" }).getAttribute("aria-expanded")).toBe("false");
    cleanup();

    const next = show(null, { brought: true });
    await settle();
    within(next.view.getByRole("status")).getByText("Updated, nothing was stopped");
    expect(next.view.getByRole("button", { name: "Sidebar" }).getAttribute("aria-expanded")).toBe("false");
  });

  it("an_open_start_page_comes_back_after_the_update", async () => {
    localStorage.setItem("feresa.handover", JSON.stringify({ startIn: "p1", at: Date.now() }));
    const { view } = show(null);
    await settle();
    view.getByRole("region", { name: "New session" });
  });

  it("a_handover_left_by_an_update_that_never_finished_is_ignored", () => {
    localStorage.setItem("feresa.handover", JSON.stringify({ sidebarHidden: true, at: 1_000 }));
    expect(takeHandover(true, 1_000 + 3 * 60_000)).toBeUndefined();
    expect(localStorage.getItem("feresa.handover")).toBeNull();
    localStorage.setItem("feresa.handover", JSON.stringify({ sidebarHidden: true, startIn: "p1", at: 1_000 }));
    expect(takeHandover(true, 2_000)).toEqual({ sidebarHidden: true, startIn: "p1", nothingStopped: false, handedOver: false });
  });

  it("an_update_with_the_core_waits_for_the_owner", async () => {
    const { view, steps, trayAsks } = show(withCore);
    await vi.advanceTimersByTimeAsync(10_000);
    const notice = within(view.getByRole("status"));
    notice.getByRole("button", { name: "Update" });
    expect(steps).toEqual(["settled"]);

    trayAsks();
    await settle();
    const dialog = within(view.getByRole("dialog", { name: "Update and restart Feresa?" }));
    dialog.getByText(`Running now: 1 agent working, 1 terminal. ${RESTART_BODY}`);
    expect(steps).toEqual(["settled"]);

    fireEvent.click(dialog.getByRole("button", { name: "Update and restart" }));
    await settle();
    expect(steps).toEqual(["settled", "swap with core", "shutdown", "take over"]);
  });

  it("the_confirm_leaves_out_a_turn_that_waits_in_a_moved_session", async () => {
    const away: Session = { ...session("s1", "running"), place: { type: "moved", device_id: "d1", device: "Laptop" } };
    const { view, trayAsks } = show(withCore, { sessions: [away, session("s2", "idle")] });
    await settle();
    trayAsks();
    await settle();
    within(view.getByRole("dialog", { name: "Update and restart Feresa?" })).getByText(
      `Running now: 1 terminal. ${RESTART_BODY}`,
    );
  });

  it("a_core_that_will_not_stop_puts_the_old_programs_back", async () => {
    const { view, steps } = show(withCore, { shutdownFails: true });
    await settle();
    fireEvent.click(within(view.getByRole("status")).getByRole("button", { name: "Update" }));
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Update and restart" }));
    await settle();

    expect(steps).toEqual(["settled", "swap with core", "shutdown", "undo"]);
    within(view.getByRole("dialog")).getByText("The core did not answer.");
  });

  it("the_confirm_says_when_nothing_is_running", async () => {
    const { view } = show(withCore, { sessions: [session("s1", "idle")] });
    await settle();
    fireEvent.click(within(view.getByRole("status")).getByRole("button", { name: "Update" }));
    await settle();
    const dialog = within(view.getByRole("dialog"));
    dialog.getByText(`Nothing is running now. ${RESTART_BODY}`);
    expect(dialog.queryByRole("button", { name: "Update when nothing is running" })).toBeNull();
  });

  it("a_seamless_update_asks_nothing_and_hands_over", async () => {
    const { view, steps } = show(seamless);
    await vi.advanceTimersByTimeAsync(10_000);
    const notice = within(view.getByRole("status"));
    notice.getByRole("button", { name: "Update" });
    expect(steps).toEqual(["settled"]);

    fireEvent.click(notice.getByRole("button", { name: "Update" }));
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(steps).toEqual(["settled", "swap with core", "handover", "take over"]);
    expect(JSON.parse(localStorage.getItem("feresa.handover")!)).toMatchObject({ nothingStopped: true });
    cleanup();

    const tray = show(seamless);
    await settle();
    tray.trayAsks();
    await settle();
    expect(tray.view.queryByRole("dialog")).toBeNull();
    expect(tray.steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  it("an_older_core_without_handover_gets_shutdown", async () => {
    const { view, steps } = show(seamless, { olderCore: true });
    await settle();
    fireEvent.click(within(view.getByRole("status")).getByRole("button", { name: "Update" }));
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(steps).toEqual(["settled", "swap with core", "handover", "shutdown", "take over"]);
  });

  it("a_restart_update_offers_to_wait_for_quiet", async () => {
    const { view, steps } = show(withCore);
    await settle();
    fireEvent.click(within(view.getByRole("status")).getByRole("button", { name: "Update" }));
    await settle();
    const dialog = within(view.getByRole("dialog", { name: "Update and restart Feresa?" }));
    dialog.getByRole("button", { name: "Update and restart" });
    fireEvent.click(dialog.getByRole("button", { name: "Update when nothing is running" }));
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();

    const waiting = within(view.getByRole("status"));
    waiting.getByText("Update waits until nothing is running");
    expect(view.queryByRole("button", { name: "Update" })).toBeNull();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["settled"]);

    fireEvent.click(waiting.getByRole("button", { name: "Update now" }));
    await settle();
    fireEvent.click(within(view.getByRole("dialog")).getByRole("button", { name: "Update and restart" }));
    await settle();
    expect(steps).toEqual(["settled", "swap with core", "shutdown", "take over"]);
  });

  it("waiting_for_quiet_updates_once_nothing_runs", async () => {
    const { view, steps, conn } = show(withCore);
    await settle();
    fireEvent.click(within(view.getByRole("status")).getByRole("button", { name: "Update" }));
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Update when nothing is running" }));
    await vi.advanceTimersByTimeAsync(4_000);
    expect(steps).toEqual(["settled"]);

    conn.emit("session.changed", session("s1", "idle"));
    await vi.advanceTimersByTimeAsync(4_000);
    expect(steps).toEqual(["settled"]);

    await conn.request("terminal.close", { terminal_id: "term1" });
    await vi.advanceTimersByTimeAsync(2_000);
    expect(steps).toEqual(["settled", "swap with core", "shutdown", "take over"]);
    expect(JSON.parse(localStorage.getItem("feresa.handover")!).nothingStopped).toBeFalsy();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["settled", "swap with core", "shutdown", "take over"]);
  });

  it("after_a_seamless_update_the_pill_says_nothing_was_stopped", async () => {
    const first = show(seamless);
    await settle();
    fireEvent.click(within(first.view.getByRole("status")).getByRole("button", { name: "Update" }));
    await settle();
    cleanup();

    const second = show(null);
    await settle();
    within(second.view.getByRole("status")).getByText("Updated, nothing was stopped");
    expect(second.view.queryByText("Feresa updated.")).toBeNull();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(second.view.queryByText("Updated, nothing was stopped")).toBeNull();
  });

  it("after_a_handed_over_update_whose_core_stopped_something_the_pill_does_not_say_otherwise", async () => {
    const first = show(seamless);
    await settle();
    fireEvent.click(within(first.view.getByRole("status")).getByRole("button", { name: "Update" }));
    await settle();
    cleanup();

    let answer = (_: { all: boolean }) => {};
    const second = show(null, { takenBack: () => new Promise((resolve) => (answer = resolve)) });
    await vi.advanceTimersByTimeAsync(10_000);
    expect(second.view.queryByRole("status")).toBeNull();
    answer({ all: false });
    await settle();
    within(second.view.getByRole("status")).getByText("Feresa updated.");
    expect(second.view.queryByText("Updated, nothing was stopped")).toBeNull();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(second.view.queryByText("Feresa updated.")).toBeNull();
  });

  it("a_window_only_update_says_nothing_was_stopped_without_asking_the_core", async () => {
    localStorage.setItem("feresa.handover", JSON.stringify({ nothingStopped: true, at: Date.now() }));
    const takenBack = vi.fn(async () => ({ all: false }));
    const { view } = show(null, { takenBack });
    await settle();
    within(view.getByRole("status")).getByText("Updated, nothing was stopped");
    expect(takenBack).not.toHaveBeenCalled();
  });

  it("a_restart_that_turns_out_seamless_hands_over", async () => {
    const { view, steps, updates } = show(withCore);
    const swap = updates.swapUpdate;
    updates.swapUpdate = async (offered) => {
      await swap(offered);
      return true;
    };
    await settle();
    fireEvent.click(within(view.getByRole("status")).getByRole("button", { name: "Update" }));
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Update and restart" }));
    await settle();
    expect(steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  it("after_a_restart_update_the_pill_says_feresa_updated", async () => {
    const first = show(withCore, { sessions: [session("s1", "idle")] });
    await settle();
    fireEvent.click(within(first.view.getByRole("status")).getByRole("button", { name: "Update" }));
    await settle();
    fireEvent.click(first.view.getByRole("button", { name: "Update and restart" }));
    await settle();
    expect(first.steps).toEqual(["settled", "swap with core", "shutdown", "take over"]);
    cleanup();

    const second = show(null);
    await settle();
    within(second.view.getByRole("status")).getByText("Feresa updated.");
    expect(second.view.queryByText("Updated, nothing was stopped")).toBeNull();
  });

  it("a_rolled_back_update_says_so", async () => {
    const { view } = show(null, { rolledBack: true });
    await settle();
    const words = "The update did not work, so Feresa went back to the version before. Nothing was stopped.";
    const alert = within(view.getByRole("alert"));
    alert.getByText(words);
    await vi.advanceTimersByTimeAsync(60_000);
    view.getByText(words);
    fireEvent.click(alert.getByRole("button", { name: "Dismiss" }));
    expect(view.queryByText(words)).toBeNull();
  });
});

const HANDED_OVER = { scroll: {}, owing: [] };
const WENT_IN = ["settled", "swap window", "take over"];
const MINUTE = 60_000;
const listed = (dialog: ReturnType<typeof within>) => dialog.queryAllByRole("listitem").map((item: HTMLElement) => item.textContent);

/** A page has a status of its own beside it. */
const updateBar = () => within(document.querySelector<HTMLElement>(".app-update")!);

describe("an update without a gap", () => {
  const goesIn = ["settled", "swap with core", "next core", "handover to 7", "over to 7007", "core changed"];

  it("a_core_alone_changes_by_itself_while_an_agent_works_and_the_owner_types", async () => {
    const { view, steps, conn } = show(coreAlone, { takenBack: async () => ({ all: true }) });
    await settle();
    const typing = setInterval(() => fireEvent.keyDown(document.body, { key: "a" }), 100);
    await vi.advanceTimersByTimeAsync(3_000);
    clearInterval(typing);
    expect(steps).toEqual(goesIn);
    expect(conn.state()).toBe("open");
    expect(view.queryByRole("button", { name: "Update" })).toBeNull();
    expect(view.getByText("Updated, nothing was stopped")).toBeTruthy();
    await vi.advanceTimersByTimeAsync(6_000);
    expect(view.queryByText("Updated, nothing was stopped")).toBeNull();
  });

  it("the_window_that_stayed_takes_the_next_update_too", async () => {
    const { steps, stage } = show(coreAlone);
    await vi.advanceTimersByTimeAsync(3_000);
    expect(steps).toEqual(goesIn);
    stage({ ...coreAlone, built_ms: 2 });
    await vi.advanceTimersByTimeAsync(3_000);
    expect(steps).toEqual([...goesIn, ...goesIn.slice(1)]);
  });

  it("it_goes_in_while_a_page_is_in_front", async () => {
    const { steps, settled } = await showPages("Page a", coreAlone);
    await vi.advanceTimersByTimeAsync(3_000);
    expect(steps).toEqual(goesIn);
    expect(settled()).toBe(0);
  });

  it("with_a_new_interface_too_it_waits_until_the_window_is_left_alone", async () => {
    const { steps } = show({ ...coreAlone, same_window: false });
    await settle();
    fireEvent.keyDown(document.body, { key: "a" });
    await vi.advanceTimersByTimeAsync(500);
    expect(steps).toEqual(["settled"]);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(steps).toEqual(["settled", "swap with core", "next core", "handover to 7", "in place"]);
  });

  it("a_core_that_reads_the_data_differently_waits_for_the_button_and_goes_in_with_the_gap", async () => {
    const { view, steps } = show(coreAlone, { nextCoreFails: true });
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["settled", "swap with core", "next core", "undo"]);
    fireEvent.click(view.getByRole("button", { name: "Update" }));
    await settle();
    expect(steps.slice(4)).toEqual(["swap with core", "handover", "in place"]);
  });

  it("a_core_that_is_asked_things_all_the_time_is_tried_again_later", async () => {
    const { view, steps } = show(coreAlone, { noMoment: true });
    const tried = ["swap with core", "next core", "handover to 7", "undo"];
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["settled", ...tried]);
    expect(view.queryByRole("button", { name: "Update" })).toBeNull();
    await vi.advanceTimersByTimeAsync(30_000);
    expect(steps).toEqual(["settled", ...tried, ...tried]);
  });

  it("a_command_of_another_device_or_its_screen_holds_it_back", async () => {
    const { steps, work } = show(coreAlone);
    for (const one of ["commands", "screens"]) {
      Object.assign(work, { [one]: 1 });
      await vi.advanceTimersByTimeAsync(10_000);
      expect(steps).toEqual(["settled"]);
      Object.assign(work, { [one]: 0 });
    }
    await vi.advanceTimersByTimeAsync(3_000);
    expect(steps).toEqual(goesIn);
  });
});

describe("an update with pages open", () => {
  it("an_update_waits_while_a_page_is_in_front", async () => {
    const { steps, view, goTo } = await showPages("Page a", windowOnly);
    vi.mocked(document.hasFocus).mockReturnValue(false);
    await vi.advanceTimersByTimeAsync(5 * MINUTE);
    expect(steps).toEqual(["settled"]);
    expect(view.queryByRole("button", { name: "Update" })).toBeNull();

    // A new page has nothing yet, and is in front all the same.
    fireEvent.click(view.getByRole("button", { name: "New tab" }));
    fireEvent.click(view.getByRole("menuitem", { name: "Browser" }));
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);

    goTo("Chat");
    await vi.advanceTimersByTimeAsync(1_500);
    expect(steps).toEqual(WENT_IN);
  });

  /** Whether the pages are in the window from before an update; it goes once they come over. */
  function elsewhere(browser: ReturnType<typeof createFakeBrowser>, steps: string[], areThere: boolean) {
    let come = () => {};
    browser.elsewhere = {
      are: () => areThere,
      mayStay: () => !areThere,
      since: 0,
      async comeHome() {
        areThere = false;
        steps.push("home");
        come();
      },
      onHome(handler) {
        come = handler;
        return () => {};
      },
    };
  }

  it.each([
    ["Page a", undefined],
    ["Page a", "playing"],
    ["Chat", "typed"],
    ["Chat", "downloading"],
    ["Chat", "popup"],
  ] as const)("a_page_stays_in_the_window_from_before_and_holds_nothing_back: %s in front, %s", async (front, holds) => {
    const { steps, browser, stage } = await showPages(front, null);
    elsewhere(browser, steps, false);
    if (holds !== undefined) browser.emit.state(pageState("b", { holds }));
    stage(leavesPages);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["settled", "swap window", "take over, pages stay"]);
  });

  it("a_build_that_does_not_know_how_pages_stay_waits_for_them", async () => {
    const { steps, browser, stage } = await showPages("Chat", null);
    elsewhere(browser, steps, false);
    browser.emit.state(pageState("b", { holds: "typed" }));
    stage(windowOnly);
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);
  });

  it.each([windowOnly, leavesPages])("a_pressed_update_takes_nothing_from_a_page_in_the_window_from_before: %o", async (build) => {
    const { steps, browser, stage, trayAsks } = await showPages("Chat", null);
    elsewhere(browser, steps, true);
    browser.emit.state(pageState("b", { holds: "typed" }));
    stage(build);
    await settle();
    trayAsks();
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);

    browser.emit.state(pageState("b"));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps.slice(0, 3)).toEqual(["settled", "home", "swap window"]);
  });

  it("pages_stay_where_they_are_when_one_begins_to_hold_something_while_they_hand_over", async () => {
    const { steps, browser, stage } = await showPages("Chat", null);
    elsewhere(browser, steps, true);
    const { settle: handOver } = browser;
    let isHandedOver = () => {};
    browser.settle = async (tabs) => {
      await new Promise<void>((resolve) => (isHandedOver = resolve));
      return handOver(tabs);
    };
    stage(windowOnly);
    await vi.advanceTimersByTimeAsync(1_000);
    browser.emit.state(pageState("b", { holds: "typed" }));
    isHandedOver();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(steps).toEqual(["settled"]);
  });

  it("claudes_work_in_a_page_still_holds_back_an_update_that_leaves_the_pages", async () => {
    const { steps, browser, stage } = await showPages("Chat", null);
    elsewhere(browser, steps, false);
    browser.emit.state(pageState("b", { holds: "claude" }));
    stage(leavesPages);
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);
  });

  it("pages_that_hold_nothing_come_along", async () => {
    const { steps, browser, stage } = await showPages("Chat", null);
    elsewhere(browser, steps, false);
    stage(leavesPages);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(WENT_IN);
  });

  it("a_window_whose_pages_are_still_in_the_one_before_is_replaced_only_once_they_have_come_over", async () => {
    const { steps, browser, stage } = await showPages("Page a", null);
    elsewhere(browser, steps, true);
    browser.emit.state(pageState("b", { holds: "typed" }));
    stage(windowOnly);
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);
  });

  it("an_update_waits_for_a_page_with_typed_text_behind_a_chat", async () => {
    const { steps, browser } = await showPages("Chat", windowOnly);
    for (const holds of ["claude", "typed", "playing", "downloading", "popup"] as const) {
      browser.emit.state(pageState("b", { holds }));
      await vi.advanceTimersByTimeAsync(MINUTE);
      expect(steps, holds).toEqual(["settled"]);
    }
    browser.emit.state(pageState("b"));
    await vi.advanceTimersByTimeAsync(1_000);
    expect(steps).toEqual(WENT_IN);
  });

  it("an_address_typed_and_not_sent_goes_along", async () => {
    const first = await showPages("Page a", windowOnly);
    const box = (view: typeof first.view) => view.getByRole("combobox", { name: "Address" }) as HTMLInputElement;
    fireEvent.input(box(first.view), { target: { value: "half an addr" } });
    first.goTo("Page b");
    // The page's own address says nothing that would be lost.
    fireEvent.input(box(first.view), { target: { value: "https://b.test/" } });
    first.goTo("Chat");
    await vi.advanceTimersByTimeAsync(5_500);
    expect(first.steps).toEqual(WENT_IN);
    expect(JSON.parse(localStorage.getItem("feresa.handover")!).typed).toEqual({ a: "half an addr" });
    cleanup();

    const { view } = show(null, { browser: createFakeBrowser(), threads: [chat] });
    await settle();
    fireEvent.click(view.getByRole("tab", { name: "Page a" }));
    await settle();
    expect(box(view).value).toBe("half an addr");
  });

  it("an_address_the_page_could_not_open_goes_along_too", async () => {
    const { steps, view, browser, goTo } = await showPages("Page a", windowOnly);
    browser.go = async () => {
      throw new Error("The browser did not start.");
    };
    fireEvent.click(view.getByRole("button", { name: "New tab" }));
    fireEvent.click(view.getByRole("menuitem", { name: "Browser" }));
    const box = view.getByRole("combobox", { name: "Address" }) as HTMLInputElement;
    fireEvent.input(box, { target: { value: "localhost:5173" } });
    fireEvent.submit(box.form!);
    await settle();
    goTo("Chat");
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(WENT_IN);
    expect(Object.values(JSON.parse(localStorage.getItem("feresa.handover")!).typed)).toEqual(["localhost:5173"]);
  });

  it("a_download_goes_on_holding_it_once_its_page_is_closed", async () => {
    const { steps, view, browser, trayAsks } = await showPages("Chat", windowOnly);
    browser.emit.download(download("big.zip"));
    fireEvent.click(view.getByRole("button", { name: "Close Page a" }));
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);
    trayAsks();
    await settle();
    updateBar().getByText("Update waits for the download of big.zip");
    expect(updateBar().queryByRole("button")).toBeNull();

    browser.emit.download(download("big.zip", { state: "done" }));
    await vi.advanceTimersByTimeAsync(5_500);
    expect(steps).toEqual(WENT_IN);
  });

  it("a_popup_holds_it_before_its_first_word_and_a_tab_a_link_opened_does_not", async () => {
    const { steps, browser } = await showPages("Chat", windowOnly);
    browser.emit.opened({ id: "pop", opener: "a", url: "https://sign-in.test/", behind: true, native: true });
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);
    cleanup();
    localStorage.clear();

    const linked = await showPages("Chat", windowOnly);
    linked.browser.emit.opened({ id: "tab", opener: "a", url: "https://linked.test/", behind: true });
    await vi.advanceTimersByTimeAsync(5_500);
    expect(linked.steps).toEqual(WENT_IN);
  });

  it("after_10_minutes_of_waiting_update_ready_shows", async () => {
    const { steps, view, browser, goTo } = await showPages("Page a", windowOnly);
    await vi.advanceTimersByTimeAsync(8 * MINUTE);
    // A look at the chat in between starts nothing over.
    goTo("Chat");
    window.dispatchEvent(new MouseEvent("pointerup"));
    await vi.advanceTimersByTimeAsync(3_000);
    goTo("Page b");
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(view.queryByRole("button", { name: "Update" })).toBeNull();
    await vi.advanceTimersByTimeAsync(MINUTE);
    updateBar().getByRole("button", { name: "Update" });
    expect(steps).toEqual(["settled"]);

    // Nothing is lost by it, so the button asks nothing.
    fireEvent.click(updateBar().getByRole("button", { name: "Update" }));
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(steps).toEqual(WENT_IN);
    expect(browser.calls.at(-1)).toEqual(["settle"]);
  });

  it("update_ready_goes_again_when_no_page_holds_it_and_it_puts_itself_in", async () => {
    const { steps, view, goTo } = await showPages("Page a", windowOnly);
    await vi.advanceTimersByTimeAsync(11 * MINUTE);
    view.getByRole("button", { name: "Update" });
    goTo("Chat");
    expect(view.queryByRole("button", { name: "Update" })).toBeNull();
    await vi.advanceTimersByTimeAsync(500);
    expect(steps).toEqual(WENT_IN);
  });

  it("a_pressed_update_waits_for_a_page_and_then_goes_in_by_itself", async () => {
    const { steps, view, browser, trayAsks } = await showPages("Page a", windowOnly);
    browser.emit.state(pageState("b", { holds: "typed" }));
    trayAsks();
    await settle();
    updateBar().getByText("Update waits for what is typed in “Page b”");
    fireEvent.click(updateBar().getByRole("button", { name: "Show page" }));
    await settle();
    expect(view.getByRole("tab", { name: "Page b" }).getAttribute("aria-selected")).toBe("true");
    expect(view.queryByRole("dialog")).toBeNull();

    for (const [holds, words] of [
      ["playing", "Update waits until “Page b” stops playing"],
      ["claude", "Update waits until Claude is done in “Page b”"],
      ["downloading", "Update waits for the download from “Page b”"],
      ["popup", "Update waits until “Page b” closes"],
    ] as const) {
      browser.emit.state(pageState("b", { holds }));
      await vi.advanceTimersByTimeAsync(MINUTE);
      updateBar().getByText(words);
      expect(steps).toEqual(["settled"]);
    }

    // The page stays in front: the owner has pressed Update.
    browser.emit.state(pageState("b"));
    await vi.advanceTimersByTimeAsync(5_500);
    expect(steps).toEqual(WENT_IN);
  });

  it("an_update_that_changes_only_the_interface_waits_for_no_page", async () => {
    const { steps, browser } = await showPages("Page a", { ...windowOnly, in_place: true });
    browser.emit.state(pageState("a", { holds: "playing" }));
    browser.emit.state(pageState("b", { holds: "claude" }));
    await vi.advanceTimersByTimeAsync(5_500);
    expect(steps).toEqual(["settled", "swap window", "in place"]);
    cleanup();
    localStorage.clear();

    const handedOver = await showPages("Page a", { ...seamless, in_place: true });
    handedOver.browser.emit.state(pageState("a", { holds: "typed" }));
    fireEvent.click(updateBar().getByRole("button", { name: "Update" }));
    await settle();
    expect(handedOver.steps).toEqual(["settled", "swap with core", "handover", "in place"]);
  });

  it("an_interface_goes_between_two_things_claude_asks_of_a_page", async () => {
    const { steps, conn, browser, updates } = await showPages("Chat", { ...windowOnly, in_place: true });
    let answer = () => {};
    browser.use = () => new Promise((resolve) => (answer = () => resolve({ text: "Done." })));
    const ask = (id: number) =>
      conn.emit("browser.asked", { id, thread_id: "t1", session_id: "s1", task: { tool: "read", page: "a" } });
    ask(1);
    await vi.advanceTimersByTimeAsync(20_000);
    expect(steps).toEqual(["settled", "swap window"]);

    // Another one as the old interface is about to go.
    const swap = updates.swapInterface;
    updates.swapInterface = async (withCore, handOver) => {
      updates.swapInterface = swap;
      ask(2);
      for (let i = 0; i < 10; i++) await Promise.resolve();
      return swap(withCore, handOver);
    };
    answer();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(steps).toEqual(["settled", "swap window"]);
    answer();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(steps).toEqual(["settled", "swap window", "in place"]);
  });

  it("a_core_update_waits_for_a_page_the_same_way", async () => {
    const restart = await showPages("Chat", withCore);
    restart.browser.emit.state(pageState("a", { holds: "downloading" }));
    fireEvent.click(updateBar().getByRole("button", { name: "Update" }));
    await settle();
    const dialog = within(restart.view.getByRole("dialog", { name: "Update and restart Feresa?" }));
    dialog.getByText(`Running now: 1 agent working, 1 terminal. ${RESTART_BODY}`);
    fireEvent.click(dialog.getByRole("button", { name: "Update and restart" }));
    await vi.advanceTimersByTimeAsync(MINUTE);
    updateBar().getByText("Update waits for the download from “Page a”");
    expect(restart.steps).toEqual(["settled"]);
    restart.browser.emit.state(pageState("a"));
    await vi.advanceTimersByTimeAsync(1_000);
    expect(restart.steps).toEqual(["settled", "swap with core", "shutdown", "take over"]);
    cleanup();
    localStorage.clear();

    const handedOver = await showPages("Chat", seamless);
    handedOver.browser.emit.state(pageState("a", { holds: "downloading" }));
    fireEvent.click(updateBar().getByRole("button", { name: "Update" }));
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(handedOver.steps).toEqual(["settled"]);
    handedOver.browser.emit.state(pageState("a"));
    await vi.advanceTimersByTimeAsync(1_000);
    expect(handedOver.steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  it("an_update_waiting_until_nothing_runs_waits_for_a_page_too", async () => {
    const { view, steps, conn, browser, goTo } = await showPages("Page a", withCore);
    fireEvent.click(updateBar().getByRole("button", { name: "Update" }));
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Update when nothing is running" }));
    conn.emit("session.changed", session("s1", "idle"));
    await conn.request("terminal.close", { terminal_id: "term1" });
    await vi.advanceTimersByTimeAsync(MINUTE);
    goTo("Chat");
    browser.emit.state(pageState("a", { holds: "typed" }));
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);

    browser.emit.state(pageState("a"));
    await vi.advanceTimersByTimeAsync(2_000);
    expect(steps).toEqual(["settled", "swap with core", "shutdown", "take over"]);
  });

  it("with_no_page_nothing_changes", async () => {
    const browser = createFakeBrowser();
    const { view, steps } = show(windowOnly, { browser, threads: [chat] });
    await vi.advanceTimersByTimeAsync(4_500);
    expect(steps).toEqual(["settled"]);
    await vi.advanceTimersByTimeAsync(500);
    expect(steps).toEqual(WENT_IN);
    expect(view.queryByRole("dialog")).toBeNull();
    expect(browser.calls).toEqual([]);
    expect(JSON.parse(localStorage.getItem("feresa.handover")!)).not.toHaveProperty("scroll");
  });

  it("sign_ins_are_saved_before_the_new_window_starts", async () => {
    const { steps, browser } = await showPages("Chat", windowOnly);
    browser.settle = async () => {
      steps.push("saving");
      await new Promise((resolve) => setTimeout(resolve, 1_000));
      steps.push("saved");
      return HANDED_OVER;
    };
    await vi.advanceTimersByTimeAsync(7_000);
    expect(steps).toEqual(["settled", "saving", "saved", "swap window", "take over"]);
  });

  it("one_that_would_go_in_by_itself_stays_out_until_the_pages_are_kept", async () => {
    const { browser, steps, view } = await showPages("Chat", windowOnly);
    browser.settle = () => new Promise(() => {});
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);
    browser.settle = async () => {
      throw new Error("The disk is full.");
    };
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);
    expect(view.queryByRole("alert")).toBeNull();
    browser.settle = async () => HANDED_OVER;
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(WENT_IN);
  });

  it("a_pressed_one_waits_for_a_page_that_has_not_answered_and_then_goes_in", async () => {
    const { browser, steps } = await showPages("Chat", seamless);
    browser.settle = async () => ({ scroll: {}, owing: ["a"] });
    fireEvent.click(updateBar().getByRole("button", { name: "Update" }));
    await settle();
    updateBar().getByText("Update waits until “Page a” answers");
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["settled"]);
    browser.settle = async () => HANDED_OVER;
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  it("what_the_owner_starts_while_the_pages_settle_puts_it_off", async () => {
    const { steps, view, browser, goTo } = await showPages("Chat", windowOnly);
    let answer = () => {};
    browser.settle = () => new Promise((resolve) => (answer = () => resolve(HANDED_OVER)));
    await vi.advanceTimersByTimeAsync(5_000);
    goTo("Page a");
    answer();
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);

    goTo("Chat");
    await vi.advanceTimersByTimeAsync(500);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "a" }));
    answer();
    await vi.advanceTimersByTimeAsync(3_000);
    expect(steps).toEqual(["settled"]);
    await vi.advanceTimersByTimeAsync(2_500);
    answer();
    await settle();
    expect(steps).toEqual(WENT_IN);
    expect(view.queryByRole("alert")).toBeNull();
  });

  it("a_press_while_the_pages_settle_puts_it_in_once", async () => {
    const { steps, browser, trayAsks } = await showPages("Chat", windowOnly);
    const answers: (() => void)[] = [];
    browser.settle = () => new Promise((resolve) => answers.push(() => resolve(HANDED_OVER)));
    await vi.advanceTimersByTimeAsync(5_000);
    trayAsks();
    await settle();
    answers.forEach((answer) => answer());
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(WENT_IN);
  });

  it("one_pressed_for_a_page_that_fails_is_offered_again_the_plain_way", async () => {
    const { steps, view } = await showPages("Page a", windowOnly, { relaunchFails: 1 });
    await vi.advanceTimersByTimeAsync(11 * MINUTE);
    fireEvent.click(view.getByRole("button", { name: "Update" }));
    await settle();
    within(view.getByRole("alert")).getByText(/Feresa could not update\./);
    fireEvent.click(view.getByRole("button", { name: "Update" }));
    await settle();
    expect(steps).toEqual([...WENT_IN, "swap window", "relaunch"]);
  });

  it("pages_come_back_at_their_scroll", async () => {
    const first = await showPages("Chat", windowOnly);
    first.browser.settle = async () => ({ scroll: { a: 1200, b: 40, gone: 7 }, owing: [] });
    await vi.advanceTimersByTimeAsync(5_000);
    expect(first.steps).toEqual(WENT_IN);
    cleanup();

    // The chat is still in front, so this window opens no page before the next update.
    const second = createFakeBrowser();
    show(windowOnly, { browser: second, threads: [chat] });
    await vi.advanceTimersByTimeAsync(5_000);
    expect(second.calls).toEqual([]);
    cleanup();

    const third = createFakeBrowser();
    const { view } = show(null, { browser: third, threads: [chat] });
    await settle();
    const opened = () => third.calls.filter(([name]) => name === "open");
    fireEvent.click(view.getByRole("tab", { name: "Page a" }));
    await settle();
    fireEvent.click(view.getByRole("tab", { name: "Page b" }));
    await settle();
    expect(opened()).toEqual([
      ["open", "a", "https://a.test/", 1200],
      ["open", "b", "https://b.test/", 40],
    ]);
    expect(takeHandover()).toBeUndefined();
  });

  it("a_position_is_kept_for_a_page_that_is_not_open_and_dropped_when_the_page_goes_elsewhere", async () => {
    localStorage.setItem("feresa.handover", JSON.stringify({ scroll: { a: 1200, b: 40 }, at: Date.now() }));
    const { steps, browser } = await showPages("Chat", windowOnly);
    browser.emit.state(pageState("b", { url: "https://b.test/next" }));
    await vi.advanceTimersByTimeAsync(8_500);
    expect(steps).toEqual(WENT_IN);
    expect(JSON.parse(localStorage.getItem("feresa.handover")!).scroll).toEqual({ a: 1200 });
  });

  it("a_build_that_restarts_the_core_was_not_agreed_to_by_a_press_for_one_that_does_not", async () => {
    const { steps, view, browser, stage } = await showPages("Chat", seamless);
    browser.emit.state(pageState("a", { holds: "typed" }));
    fireEvent.click(updateBar().getByRole("button", { name: "Update" }));
    await settle();
    stage({ ...withCore, built_ms: 2 });
    await vi.advanceTimersByTimeAsync(1_000);
    updateBar().getByRole("button", { name: "Update" });
    browser.emit.state(pageState("a"));
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);
  });

  it("one_that_comes_while_the_pages_settle_is_asked_about_too", async () => {
    const { steps, view, browser, stage } = await showPages("Chat", seamless);
    let answer = () => {};
    browser.settle = () => new Promise((resolve) => (answer = () => resolve(HANDED_OVER)));
    fireEvent.click(updateBar().getByRole("button", { name: "Update" }));
    await settle();
    stage({ ...withCore, built_ms: 2 });
    answer();
    await settle();
    expect(steps).toEqual(["settled"]);
    view.getByRole("dialog", { name: "Update and restart Feresa?" });
    expect(view.queryByRole("alert")).toBeNull();
  });

  it("a_newer_build_of_the_same_kind_goes_in_without_another_question", async () => {
    const { steps, view, browser, stage } = await showPages("Chat", seamless);
    browser.emit.state(pageState("a", { holds: "typed" }));
    fireEvent.click(updateBar().getByRole("button", { name: "Update" }));
    await settle();
    stage({ ...seamless, built_ms: 2 });
    browser.emit.state(pageState("a"));
    await vi.advanceTimersByTimeAsync(5_500);
    expect(steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  it("a_delete_started_during_the_swap_calls_it_off", async () => {
    const { steps, view, conn, updates } = await showPages("Chat", windowOnly);
    const request = conn.request.bind(conn);
    let done!: () => void;
    conn.request = (async (method: string, params: never) => {
      if (method === "session.delete") await new Promise<void>((resolve) => (done = resolve));
      return request(method as "session.delete", params);
    }) as typeof conn.request;
    onSwap(updates, async () => {
      fireEvent.contextMenu(view.getByRole("option", { name: /Session s2/ }));
      fireEvent.click(view.getByRole("menuitem", { name: "Delete session" }));
      await settle();
      fireEvent.click(within(view.getByRole("dialog")).getByRole("button", { name: "Delete session" }));
    });
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled", "swap window", "undo"]);
    done();
    await vi.advanceTimersByTimeAsync(5_500);
    expect(steps).toEqual(["settled", "swap window", "undo", "swap window", "take over"]);
  });

  it("a_page_that_comes_to_the_front_during_the_swap_calls_it_off", async () => {
    const { steps, view, updates, goTo } = await showPages("Chat", windowOnly);
    const swap = updates.swapUpdate;
    updates.swapUpdate = async (offered) => {
      const seamless = await swap(offered);
      goTo("Page a");
      return seamless;
    };
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled", "swap window", "undo"]);
    expect(view.queryByRole("alert")).toBeNull();
    expect(view.queryByRole("button", { name: "Update" })).toBeNull();

    updates.swapUpdate = swap;
    goTo("Chat");
    await vi.advanceTimersByTimeAsync(5_500);
    expect(steps).toEqual(["settled", "swap window", "undo", "swap window", "take over"]);
  });

  /** Page a in front, and a core restart left until nothing runs, which is so at once. */
  async function leftUntilQuiet(front: "Chat" | "Page a") {
    const app = await showPages(front, withCore);
    fireEvent.click(updateBar().getByRole("button", { name: "Update" }));
    await settle();
    fireEvent.click(app.view.getByRole("button", { name: "Update when nothing is running" }));
    app.conn.emit("session.changed", session("s1", "idle"));
    await app.conn.request("terminal.close", { terminal_id: "term1" });
    return app;
  }

  it("a_terminal_opened_while_the_pages_settle_puts_a_restart_off", async () => {
    const { steps, view, conn, browser } = await leftUntilQuiet("Chat");
    let answer = () => {};
    browser.settle = () => new Promise((resolve) => (answer = () => resolve(HANDED_OVER)));
    await vi.advanceTimersByTimeAsync(2_000);
    const terminal = await conn.request("terminal.create", { session_id: "s2" });
    answer();
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);
    view.getByText("Update waits until nothing is running");

    await conn.request("terminal.close", { terminal_id: terminal.id });
    await vi.advanceTimersByTimeAsync(2_000);
    answer();
    await settle();
    expect(steps).toEqual(["settled", "swap with core", "shutdown", "take over"]);
  });

  const sent: UpdateReady = { ...seamless, sent_from: "Desk PC" };

  it("one_another_device_sent_goes_in_by_itself_once_nothing_works_here", async () => {
    const { view, steps, work } = show(sent);
    await vi.advanceTimersByTimeAsync(20_000);
    expect(steps).toEqual(["settled"]);
    expect(view.queryByRole("button", { name: "Update" })).toBeNull();

    // The other session has a terminal open, which the helper keeps.
    work.agents = 0;
    await vi.advanceTimersByTimeAsync(4_000);
    expect(steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  it("a_sent_one_waits_for_a_command_of_another_device_and_for_the_owner", async () => {
    const { steps, work } = show(sent, { sessions: [session("s2", "idle")] });
    work.commands = 1;
    await vi.advanceTimersByTimeAsync(20_000);
    expect(steps).toEqual(["settled"]);

    work.commands = 0;
    for (let typed = 0; typed < 5; typed++) {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "a" }));
      await vi.advanceTimersByTimeAsync(4_000);
    }
    expect(steps).toEqual(["settled"]);
    await vi.advanceTimersByTimeAsync(4_000);
    expect(steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  it("a_sent_one_waits_for_files_on_their_way_to_another_device", async () => {
    const { steps, work } = show(sent, { sessions: [session("s2", "idle")] });
    work.files = 1;
    await vi.advanceTimersByTimeAsync(20_000);
    expect(steps).toEqual(["settled"]);
    work.files = 0;
    await vi.advanceTimersByTimeAsync(4_000);
    expect(steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  it("a_sent_one_that_restarts_the_core_waits_for_an_open_terminal", async () => {
    const { steps } = show({ ...sent, seamless: false }, { sessions: [session("s2", "idle")] });
    await vi.advanceTimersByTimeAsync(30_000);
    expect(steps).toEqual(["settled"]);
  });

  it("an_agent_that_starts_during_the_swap_calls_a_sent_one_off", async () => {
    const { steps, work, updates } = show(sent, { sessions: [session("s2", "idle")] });
    onSwap(updates, () => (work.agents = 1));
    await vi.advanceTimersByTimeAsync(20_000);
    expect(steps).toEqual(["settled", "swap with core", "undo"]);
  });

  it("a_sent_one_waits_while_the_next_one_arrives", async () => {
    const { steps, work } = show(sent, { sessions: [session("s2", "idle")] });
    work.arriving = true;
    await vi.advanceTimersByTimeAsync(20_000);
    expect(steps).toEqual(["settled"]);
  });

  it("a_sent_one_that_fails_holds_back_neither_the_next_nor_another_try", async () => {
    const { view, steps, updates, stage } = show(sent, { sessions: [session("s2", "idle")] });
    const swap = updates.swapUpdate;
    const failing = vi.fn(async () => Promise.reject(new Error("The staged build is still being written.")));
    updates.swapUpdate = failing;
    await vi.advanceTimersByTimeAsync(60_000);
    expect(failing).toHaveBeenCalledTimes(1);
    expect(view.queryByRole("alert")).toBeNull();
    view.getByRole("button", { name: "Update" });
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(failing).toHaveBeenCalledTimes(2);

    updates.swapUpdate = swap;
    stage({ ...sent, built_ms: 2 });
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  const REFUSED = "The update changed since it was offered. Look at it again, then update.";
  /** Refuses as the shell does: a swap that would cost the owner more than was offered, saying what is staged. */
  function refuseHarsherThanOffered({ updates, stage }: Pick<ReturnType<typeof show>, "updates" | "stage">, staged: UpdateReady) {
    const swap = updates.swapUpdate;
    updates.swapUpdate = async (offered) => {
      if (staged.with_core !== offered.with_core || (offered.seamless && !staged.seamless)) {
        stage(staged);
        throw new Error(REFUSED);
      }
      return swap(offered);
    };
  }
  /** Runs `then` once, when the programs have been swapped. */
  function onSwap(updates: UpdateShell, then: () => unknown) {
    const swap = updates.swapUpdate;
    updates.swapUpdate = async (offered) => {
      const seamless = await swap(offered);
      updates.swapUpdate = swap;
      await then();
      return seamless;
    };
  }

  it("a_restart_left_until_quiet_goes_in_when_the_core_can_hand_over", async () => {
    const unseen = await leftUntilQuiet("Chat");
    refuseHarsherThanOffered(unseen, seamless);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(unseen.steps).toEqual(["settled", "swap with core", "shutdown", "take over"]);
    cleanup();
    localStorage.clear();

    const told = await leftUntilQuiet("Chat");
    told.stage(seamless);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(told.steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  it("a_restart_left_until_quiet_that_was_heard_of_as_a_handover_goes_in_at_the_next_look", async () => {
    const app = await leftUntilQuiet("Chat");
    refuseHarsherThanOffered(app, withCore);
    app.stage(seamless);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(app.steps).toEqual(["settled"]);
    expect(app.view.queryByRole("alert")).toBeNull();
    app.view.getByText("Update waits until nothing is running");
    await vi.advanceTimersByTimeAsync(2_000);
    expect(app.steps).toEqual(["settled", "swap with core", "shutdown", "take over"]);
    expect(app.view.queryByRole("alert")).toBeNull();
  });

  it("a_build_refused_twice_or_for_another_reason_gives_up_and_says_why", async () => {
    const twice = await leftUntilQuiet("Chat");
    const tries = vi.fn();
    twice.updates.swapUpdate = async () => {
      tries();
      twice.stage(withCore);
      // Offered as a handover again before the next look.
      setTimeout(() => twice.stage(seamless), 500);
      throw new Error(REFUSED);
    };
    twice.stage(seamless);
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(tries).toHaveBeenCalledTimes(2);
    within(twice.view.getByRole("alert")).getByText(`Feresa could not update. ${REFUSED}`);
    cleanup();
    localStorage.clear();

    const full = await leftUntilQuiet("Chat");
    full.stage(seamless);
    full.updates.swapUpdate = async () => {
      throw new Error("The data could not be backed up.");
    };
    await vi.advanceTimersByTimeAsync(2_000);
    within(full.view.getByRole("alert")).getByText("Feresa could not update. The data could not be backed up.");
    within(full.view.getByRole("status")).getByRole("button", { name: "Update" });
  });

  it("an_agent_or_a_terminal_started_during_the_swap_calls_a_restart_off", async () => {
    const { steps, view, updates, conn } = await leftUntilQuiet("Chat");
    onSwap(updates, () => conn.emit("session.changed", session("s1", "running")));
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled", "swap with core", "undo"]);
    view.getByText("Update waits until nothing is running");

    let terminal = "";
    onSwap(updates, async () => {
      terminal = (await conn.request("terminal.create", { session_id: "s2" })).id;
    });
    conn.emit("session.changed", session("s1", "idle"));
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled", "swap with core", "undo", "swap with core", "undo"]);
    expect(view.queryByRole("alert")).toBeNull();

    await conn.request("terminal.close", { terminal_id: terminal });
    await vi.advanceTimersByTimeAsync(2_000);
    expect(steps.slice(5)).toEqual(["swap with core", "shutdown", "take over"]);
  });

  it("an_agent_that_starts_while_the_terminals_are_listed_counts_as_running", async () => {
    const { steps, view, updates, conn } = await leftUntilQuiet("Chat");
    const request = conn.request.bind(conn);
    onSwap(updates, () => {
      conn.request = async (method, params) => {
        const answer = await request(method, params);
        if (method === "terminal.list") conn.emit("session.changed", session("s1", "running"));
        return answer;
      };
    });
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled", "swap with core", "undo"]);
    view.getByText("Update waits until nothing is running");
  });

  it("an_agent_started_during_the_swap_is_handed_over", async () => {
    const { steps, updates, stage, conn } = await leftUntilQuiet("Chat");
    stage(seamless);
    onSwap(updates, () => conn.emit("session.changed", session("s1", "running")));
    await vi.advanceTimersByTimeAsync(2_000);
    expect(steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  it("a_handover_left_until_quiet_waits_for_a_delete_under_way", async () => {
    const { steps, view, stage, conn } = await leftUntilQuiet("Chat");
    stage(seamless);
    const request = conn.request.bind(conn);
    let done!: () => void;
    conn.request = (async (method: string, params: never) => {
      if (method === "session.delete") await new Promise<void>((resolve) => (done = resolve));
      return request(method as "session.delete", params);
    }) as typeof conn.request;
    fireEvent.contextMenu(view.getByRole("option", { name: /Session s2/ }));
    fireEvent.click(view.getByRole("menuitem", { name: "Delete session" }));
    await settle();
    fireEvent.click(within(view.getByRole("dialog")).getByRole("button", { name: "Delete session" }));
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);
    view.getByText("Update waits until nothing is running");
    done();
    await vi.advanceTimersByTimeAsync(2_000);
    expect(steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  it("a_restart_agreed_to_asks_nothing_more_when_the_core_can_hand_over", async () => {
    const { steps, view, stage } = await showPages("Chat", withCore);
    fireEvent.click(within(view.getByRole("status")).getByRole("button", { name: "Update" }));
    await settle();
    stage(seamless);
    fireEvent.click(within(view.getByRole("dialog")).getByRole("button", { name: "Update and restart" }));
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(steps).toEqual(["settled", "swap with core", "handover", "take over"]);
  });

  it("a_restart_called_off_during_the_swap_goes_on_waiting", async () => {
    const { steps, view, updates, goTo } = await leftUntilQuiet("Chat");
    const swap = updates.swapUpdate;
    updates.swapUpdate = async (offered) => {
      const seamless = await swap(offered);
      goTo("Page a");
      return seamless;
    };
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled", "swap with core", "undo"]);
    view.getByText("Update waits until nothing is running");
    updates.swapUpdate = swap;
    goTo("Chat");
    await vi.advanceTimersByTimeAsync(2_000);
    expect(steps.slice(3)).toEqual(["swap with core", "shutdown", "take over"]);
  });

  it("a_restart_only_a_page_holds_shows_update_ready_after_10_minutes", async () => {
    const { steps, view, conn } = await leftUntilQuiet("Page a");
    await vi.advanceTimersByTimeAsync(9 * MINUTE);
    view.getByText("Update waits until nothing is running");
    expect(view.queryByRole("button", { name: "Update" })).toBeNull();
    await vi.advanceTimersByTimeAsync(MINUTE + 2_000);
    view.getByRole("button", { name: "Update" });
    expect(view.queryByText("Update waits until nothing is running")).toBeNull();

    // With an agent at work again it is not the page alone.
    conn.emit("session.changed", session("s1", "running"));
    await vi.advanceTimersByTimeAsync(2_000);
    view.getByText("Update waits until nothing is running");
    conn.emit("session.changed", session("s1", "idle"));
    await vi.advanceTimersByTimeAsync(2_000);
    fireEvent.click(updateBar().getByRole("button", { name: "Update" }));
    await settle();
    const dialog = within(view.getByRole("dialog", { name: "Update and restart Feresa?" }));
    dialog.getByText(`Nothing is running now. ${RESTART_BODY}`);
    fireEvent.click(dialog.getByRole("button", { name: "Update and restart" }));
    await settle();
    expect(steps).toEqual(["settled", "swap with core", "shutdown", "take over"]);
  });

  it("one_pressed_from_the_tray_that_fails_is_offered_the_plain_way_at_once", async () => {
    const { steps, view, trayAsks } = await showPages("Page a", windowOnly, { relaunchFails: 1 });
    trayAsks();
    await settle();
    view.getByRole("alert");
    fireEvent.click(updateBar().getByRole("button", { name: "Update" }));
    await settle();
    expect(steps).toEqual([...WENT_IN, "swap window", "relaunch"]);
  });

  it("a_paused_download_holds_it_only_when_it_cannot_go_on_after_a_restart", async () => {
    const { steps, view, browser, trayAsks } = await showPages("Chat", windowOnly);
    browser.emit.download(download("ours.zip", { state: "paused", resumes: true }));
    browser.emit.download(download("small.zip", { state: "paused" }));
    await vi.advanceTimersByTimeAsync(MINUTE);
    expect(steps).toEqual(["settled"]);
    trayAsks();
    await settle();
    updateBar().getByText("Update waits for the download of small.zip");
    browser.emit.download(download("small.zip", { state: "cancelled" }));
    await vi.advanceTimersByTimeAsync(5_500);
    expect(steps).toEqual(WENT_IN);
  });

  it("a_paused_download_the_list_heard_of_first_holds_it_too", async () => {
    const { view, browser, trayAsks } = await showPages("Page a", windowOnly);
    browser.downloads = async () => [download("small.zip", { page: "closed", state: "paused" })];
    fireEvent.click(view.getByRole("button", { name: "Browser menu" }));
    fireEvent.click(view.getByRole("menuitem", { name: "Downloads" }));
    await settle();
    view.getByRole("group", { name: "small.zip" });
    trayAsks();
    await settle();
    updateBar().getByText("Update waits for the download of small.zip");
  });

  it("a_scroll_that_is_no_number_is_left_out", () => {
    localStorage.setItem("feresa.handover", JSON.stringify({ scroll: { a: 12, b: "far", c: null }, at: 1_000 }));
    expect(takeHandover(true, 2_000)?.scroll).toEqual({ a: 12 });
    localStorage.setItem("feresa.handover", JSON.stringify({ scroll: "all", at: 1_000 }));
    expect(takeHandover(true, 2_000)?.scroll).toBeUndefined();
  });
});

describe("quit", () => {
  const STOPS_ONE = "This download is not finished, and Quit stops it:";
  const idle = { sessions: [session("s1", "idle")] };

  it("quit_names_a_running_download", async () => {
    const { view, steps, browser, quit } = await showPages("Chat", null, idle);
    browser.downloads = async () => [
      download("big.zip"),
      download("later.zip", { state: "paused", resumes: true }),
      download("done.zip", { state: "done" }),
    ];
    quit();
    await settle();
    let dialog = within(view.getByRole("dialog", { name: "Quit Feresa?" }));
    dialog.getByText(STOPS_ONE);
    expect(listed(dialog)).toEqual(["big.zip"]);
    expect(dialog.queryByText(/still working/)).toBeNull();
    expect(steps).toEqual(["settled"]);
    fireEvent.click(dialog.getByRole("button", { name: "Quit" }));
    await settle();
    expect(steps).toEqual(["settled", "shutdown", "exit"]);
    cleanup();

    const busy = await showPages("Chat", null);
    busy.browser.downloads = async () => [download("big.zip"), download("second.zip")];
    busy.quit();
    await settle();
    dialog = within(busy.view.getByRole("dialog", { name: "Quit Feresa?" }));
    dialog.getByText("1 agent is still working. Quit stops them; they carry on next time Feresa starts.");
    dialog.getByText("These downloads are not finished, and Quit stops them:");
    expect(listed(dialog)).toEqual(["big.zip", "second.zip"]);
  });

  it("quit_names_a_paused_download_that_cannot_go_on", async () => {
    const { view, browser, quit } = await showPages("Chat", null, idle);
    browser.emit.download(download("small.zip", { state: "paused" }));
    browser.emit.download(download("ours.zip", { state: "paused", resumes: true }));
    quit();
    await settle();
    expect(listed(within(view.getByRole("dialog", { name: "Quit Feresa?" })))).toEqual(["small.zip"]);
  });

  it("nothing_else_about_pages_is_asked", async () => {
    const { steps, view, browser, quit } = await showPages("Page a", null, idle);
    browser.emit.state(pageState("b", { holds: "typed" }));
    browser.downloads = async () => [download("later.zip", { state: "paused", resumes: true })];
    quit();
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(steps).toEqual(["settled", "shutdown", "exit"]);
  });

  it("a_download_heard_of_is_named_when_the_shell_does_not_answer", async () => {
    const { view, browser, quit } = await showPages("Chat", null, idle);
    browser.emit.download(download("done.zip"));
    browser.emit.download(download("done.zip", { state: "done" }));
    browser.emit.download(download("big.zip"));
    browser.downloads = () => new Promise(() => {});
    quit();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(listed(within(view.getByRole("dialog", { name: "Quit Feresa?" })))).toEqual(["big.zip"]);
  });

  it("the_name_of_a_download_cannot_turn_its_ending_around", async () => {
    const { view, browser, quit } = await showPages("Chat", null);
    browser.emit.download(download("photo\u202Egpj.exe"));
    quit();
    await settle();
    expect(listed(within(view.getByRole("dialog")))).toEqual(["photogpj.exe"]);
  });

  it("a_download_is_named_with_the_core_gone_too", async () => {
    const { view, steps, conn, browser, quit } = await showPages("Chat", null);
    browser.downloads = async () => [download("big.zip")];
    conn.setState("closed");
    quit();
    await settle();
    const dialog = within(view.getByRole("dialog", { name: "Quit Feresa?" }));
    expect(dialog.queryByText(/still working/)).toBeNull();
    fireEvent.click(dialog.getByRole("button", { name: "Quit" }));
    await settle();
    expect(steps).toEqual(["settled", "exit"]);
  });
});

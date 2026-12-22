import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ConnectionContext } from "../client/connection";
import { RpcFailure } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import type { Session } from "../protocol/Session";
import type { UpdateReady, UpdateShell } from "../shell/host";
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
const withCore: UpdateReady = { ...windowOnly, with_core: true };
const seamless: UpdateReady = { ...windowOnly, with_core: true, seamless: true };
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
    rolledBack = false,
  } = {},
) {
  const conn = createFakeConnection({
    projects: [{ id: "p1", name: "Feresa", path: "D:\\Repos\\Apps\\Feresa", is_git: true, position: 0, collapsed: false, created_ms: 0 }],
    sessions,
    threads: [],
    snapshots: {},
    terminals: [
      { id: "term1", session_id: "s2", title: "pwsh", shell: "pwsh", status: "running", created_ms: 0 },
      { id: "term2", session_id: "s2", title: "pwsh", shell: "pwsh", status: "exited", exit_code: 0, created_ms: 0 },
    ],
  });
  if (rolledBack) Object.assign(conn, { rolledBack: () => true });
  const steps: string[] = [];
  const request = conn.request.bind(conn);
  conn.request = async (method, params) => {
    if (method === "core.handover") {
      steps.push("handover");
      // A core from before protocol 4 answers an unknown method this way.
      if (olderCore) throw new RpcFailure("bad_request", "Unknown method `core.handover`.");
    }
    if (method === "core.shutdown") {
      steps.push("shutdown");
      if (shutdownFails) throw new Error("The core did not answer.");
    }
    return request(method, params);
  };
  let asked = () => {};
  let failures = relaunchFails;
  const pageReady = vi.fn(async () => {});
  const updates: UpdateShell = {
    updateStatus: async () => ready,
    onUpdateReady: () => () => {},
    onUpdateAsked: (handler) => {
      asked = handler;
      return () => {};
    },
    swapUpdate: async (withCore) => void steps.push(withCore ? "swap with core" : "swap window"),
    undoUpdate: async () => void steps.push("undo"),
    relaunch: async (takeOver) => {
      steps.push(takeOver ? "take over" : "relaunch");
      if (failures-- > 0) throw new Error("The new Feresa closed before it showed. Nothing was changed.");
    },
    updateSettled: async () => void steps.push("settled"),
    pageReady,
  };
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App updates={updates} />
    </ConnectionContext.Provider>
  ));
  return { view, steps, conn, trayAsks: () => asked(), pageReady };
}

beforeEach(() => {
  localStorage.clear();
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("update", () => {
  it("running_summary_says_what_a_restart_interrupts", () => {
    expect(runningSummary(2, 1)).toBe("2 agents working, 1 terminal");
    expect(runningSummary(1, 0)).toBe("1 agent working");
    expect(runningSummary(0, 3)).toBe("3 terminals");
    expect(runningSummary(0, 0)).toBe("");
    expect(runningSummary(1, 0, 1, 1)).toBe("1 agent working, 1 session moving, 1 session being deleted");
  });

  it("no_notice_without_a_staged_build_and_the_old_programs_go_once_connected", async () => {
    const { view, steps } = show(null);
    await settle();
    expect(view.queryByText("Update ready")).toBeNull();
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
    expect(view.queryByText("Update ready")).toBeNull();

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

  it("an_open_start_page_comes_back_after_the_update", async () => {
    localStorage.setItem("feresa.handover", JSON.stringify({ startIn: "p1", at: Date.now() }));
    const { view } = show(null);
    await settle();
    view.getByRole("region", { name: "New session" });
  });

  it("a_handover_left_by_an_update_that_never_finished_is_ignored", () => {
    localStorage.setItem("feresa.handover", JSON.stringify({ sidebarHidden: true, at: 1_000 }));
    expect(takeHandover(1_000 + 3 * 60_000)).toBeUndefined();
    expect(localStorage.getItem("feresa.handover")).toBeNull();
    localStorage.setItem("feresa.handover", JSON.stringify({ sidebarHidden: true, startIn: "p1", at: 1_000 }));
    expect(takeHandover(2_000)).toEqual({ sidebarHidden: true, startIn: "p1", nothingStopped: false });
  });

  it("an_update_with_the_core_waits_for_the_owner_and_says_chats_restart", async () => {
    const { view, steps, trayAsks } = show(withCore);
    await vi.advanceTimersByTimeAsync(10_000);
    const notice = within(view.getByRole("status"));
    notice.getByText("Update ready");
    notice.getByText("Running chats restart and pick up again.");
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
    notice.getByText("Update ready");
    expect(notice.queryByText("Running chats restart and pick up again.")).toBeNull();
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
    expect(view.queryByText("Update ready")).toBeNull();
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

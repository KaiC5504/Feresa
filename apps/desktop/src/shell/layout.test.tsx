import { cleanup, fireEvent, render, waitForElementToBeRemoved, within } from "@solidjs/testing-library";
import { createSignal, type JSX } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { Thread } from "../protocol/Thread";
import { logoPath } from "./logo";
import { Frame } from "./Frame";
import { Island } from "./Island";
import { createPanelMotion } from "./panelMotion";
import { createPanelSize, RightPanel } from "./RightPanel";
import { Sidebar } from "./Sidebar";
import { TabStrip } from "./TabStrip";

// The chat has its own tests; here it only has to show that a chat is open and hand out a store.
let chatLimits: (() => unknown) | undefined;
vi.mock("../chat/ChatView", () => ({
  ChatView(props: { threadId: string; limits?: unknown; onStore?(store: unknown): () => void }) {
    chatLimits = () => props.limits;
    props.onStore?.({
      thread: () => undefined,
      ids: () => [],
      stepsBefore: () => undefined,
      kindOf: () => undefined,
      meta: () => ({ rate_limits: [{ label: "Weekly limit", used_percent: 18 }], context: { used_tokens: 84_200, max_tokens: 200_000 } }),
    });
    const el = document.createElement("section");
    el.setAttribute("aria-label", "Chat");
    el.textContent = props.threadId;
    return el;
  },
}));

const MINUTE = 60_000;

function renderApp(pickFolder?: () => Promise<string | undefined>) {
  return render(() => (
    <ConnectionContext.Provider value={createFakeConnection(fixtures)}>
      <App pickFolder={pickFolder} />
    </ConnectionContext.Provider>
  ));
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

function project(id: string, name: string): Project {
  return { id, name, path: `D:\\Repos\\Apps\\${name}`, is_git: true, position: 0, collapsed: false, created_ms: 0 };
}

function session(id: string, projectId: string, extra: Partial<Session> = {}): Session {
  return {
    id,
    project_id: projectId,
    title: `Session ${id}`,
    workdir: `D:\\Repos\\Apps\\${projectId}`,
    worktree: { branch: `branch-${id}`, base: "main", made_by_feresa: true },
    branch: `branch-${id}`,
    pinned: false,
    archived: false,
    unread: false,
    status: "idle",
    position: 0,
    created_ms: 0,
    updated_ms: Date.now(),
    ...extra,
  };
}

const projects = [project("p1", "Feresa"), project("p2", "CanvasAlert")];

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("sidebar", () => {
  it("sidebar_groups_sessions_under_their_project_with_a_count", () => {
    const [sessions, setSessions] = createSignal([
      session("s1", "p1"),
      session("s2", "p1"),
      session("s3", "p1"),
      session("s4", "p2"),
    ]);
    const view = render(() => (
      <Sidebar projects={projects} sessions={sessions()} onSelect={() => {}} onNewSession={() => {}} />
    ));

    let headers = view.getAllByRole("heading");
    expect(headers).toHaveLength(2);
    within(headers[0]!).getByText("Feresa");
    within(headers[0]!).getByText("3");
    within(headers[1]!).getByText("CanvasAlert");
    within(headers[1]!).getByText("1");

    setSessions((list) => list.map((s) => (s.id === "s2" ? { ...s, pinned: true } : s)));

    headers = view.getAllByRole("heading");
    expect(headers).toHaveLength(3);
    within(headers[0]!).getByText("Pinned");
    within(headers[0]!).getByText("1");
    within(headers[1]!).getByText("2");
    within(view.getByRole("listbox", { name: /^Pinned/ })).getByRole("option", { name: /Session s2/ });
    const feresa = within(view.getByRole("listbox", { name: /^Feresa/ }));
    expect(feresa.queryByRole("option", { name: /Session s2/ })).toBeNull();
    expect(feresa.getAllByRole("option")).toHaveLength(2);
  });

  it("selecting_a_row_calls_onSelect_with_the_session_id", () => {
    const onSelect = vi.fn();
    const view = render(() => (
      <Sidebar
        projects={projects}
        sessions={[session("s1", "p1"), session("s2", "p1")]}
        selected="s1"
        onSelect={onSelect}
        onNewSession={() => {}}
      />
    ));

    expect(view.getByRole("option", { name: /Session s1/ }).getAttribute("aria-selected")).toBe("true");
    expect(view.getByRole("option", { name: /Session s2/ }).getAttribute("aria-selected")).toBe("false");
    fireEvent.click(view.getByRole("option", { name: /Session s2/ }));
    expect(onSelect).toHaveBeenCalledExactlyOnceWith("s2");
  });

  it("a_session_row_shows_its_status_dot_title_branch_and_age", () => {
    const view = render(() => (
      <Sidebar
        projects={[project("p1", "Feresa"), project("p3", "Lockbox")]}
        sessions={[
          session("s1", "p1", {
            title: "Typing lag under load",
            status: "needs_you",
            worktree: undefined,
            branch: "perf-typing",
            // Ages read a clock that ticks every 30 s, so the row reads 4m however late in the run this is.
            updated_ms: Date.now() - 4 * MINUTE - 30_000,
          }),
          session("s2", "p3", {
            title: "Lock screen on resume",
            workdir: "D:\\Repos\\Tools\\Lockbox",
            worktree: undefined,
            branch: undefined,
          }),
        ]}
        onSelect={() => {}}
        onNewSession={() => {}}
      />
    ));

    const row = within(view.getByRole("option", { name: /Typing lag under load/ }));
    expect(row.getByRole("img", { name: "Needs you" }).classList.contains("status-mark-needs_you")).toBe(true);
    row.getByText("Typing lag under load");
    row.getByText("perf-typing");
    row.getByText("4m");

    within(view.getByRole("option", { name: /Lock screen on resume/ })).getByText("Lockbox");
  });
});

describe("sidebar rows", () => {
  it("the_row_mark_follows_the_session_status", () => {
    const [sessions, setSessions] = createSignal([session("s1", "p1", { status: "running", branch: "perf-typing" })]);
    const view = render(() => (
      <Sidebar projects={projects} sessions={sessions()} onSelect={() => {}} onNewSession={() => {}} />
    ));
    const mark = () => within(view.getByRole("option", { name: /Session s1/ })).getByRole("img");
    expect(mark().getAttribute("aria-label")).toBe("Running");
    expect(mark().classList.contains("status-mark-running")).toBe(true);
    for (const [status, label] of [
      ["needs_you", "Needs you"],
      ["failed", "Failed"],
      ["idle", "Idle"],
    ] as const) {
      setSessions((list) => list.map((s) => ({ ...s, status })));
      expect(mark().getAttribute("aria-label")).toBe(label);
      expect(mark().classList.contains(`status-mark-${status}`)).toBe(true);
    }
  });

  it("a_row_shows_the_branch_and_its_project_header_a_folder_icon", () => {
    const view = render(() => (
      <Sidebar
        projects={projects}
        sessions={[
          session("s1", "p1", { branch: "main", worktree: undefined }),
          session("s2", "p1", { branch: undefined, worktree: undefined, workdir: "D:\\Repos\\Apps\\Feresa" }),
        ]}
        onSelect={() => {}}
        onNewSession={() => {}}
      />
    ));
    within(view.getByRole("option", { name: /Session s1/ })).getByText("main");
    within(view.getByRole("option", { name: /Session s2/ })).getByText("Feresa");
    const header = view.getByRole("heading", { name: /^Feresa/ });
    expect(header.querySelector(".sidebar-folder")).not.toBeNull();
  });
});

describe("tab strip", () => {
  it("the_tab_strip_marks_the_selected_tab_and_reports_close_and_add", () => {
    const onSelect = vi.fn();
    const onClose = vi.fn();
    const onAdd = vi.fn();
    const view = render(() => (
      <TabStrip
        tabs={[
          { id: "a", label: "Claude Code" },
          { id: "b", label: "Codex" },
          { id: "c", label: "Issues", badge: 12 },
        ]}
        selected="b"
        onSelect={onSelect}
        onClose={onClose}
        onAdd={onAdd}
      />
    ));

    expect(view.getByRole("tab", { name: "Codex" }).getAttribute("aria-selected")).toBe("true");
    expect(view.getByRole("tab", { name: "Claude Code" }).getAttribute("aria-selected")).toBe("false");
    within(view.getByRole("tab", { name: "Issues 12" })).getByText("12");

    fireEvent.click(view.getByRole("tab", { name: "Claude Code" }));
    expect(onSelect).toHaveBeenCalledExactlyOnceWith("a");

    fireEvent.click(view.getByRole("button", { name: "Close Issues" }));
    expect(onClose).toHaveBeenCalledExactlyOnceWith("c");
    expect(onSelect).toHaveBeenCalledOnce();

    fireEvent.click(view.getByRole("button", { name: "New tab" }));
    expect(onAdd).toHaveBeenCalledExactlyOnceWith(view.getByRole("button", { name: "New tab" }));
  });

  it("closing_a_tab_hands_the_focus_to_its_neighbour_and_keeps_the_other_tabs", () => {
    const [tabs, setTabs] = createSignal([
      { id: "a", label: "Claude Code" },
      { id: "b", label: "Codex" },
      { id: "c", label: "Issues" },
    ]);
    const close = (id: string) => setTabs((all) => all.filter((t) => t.id !== id));
    const view = render(() => (
      <TabStrip tabs={tabs()} selected="a" onSelect={() => {}} onClose={close} onAdd={() => {}} />
    ));
    const first = view.getByRole("tab", { name: "Claude Code" });

    view.getByRole("button", { name: "Close Codex" }).focus();
    fireEvent.click(view.getByRole("button", { name: "Close Codex" }));
    expect(document.activeElement).toBe(view.getByRole("tab", { name: "Issues" }));

    fireEvent.click(view.getByRole("button", { name: "Close Issues" }));
    expect(document.activeElement).toBe(first);

    setTabs([{ id: "a", label: "Renamed" }]);
    expect(view.getByRole("tab", { name: "Renamed" })).toBe(first);

    fireEvent.click(view.getByRole("button", { name: "Close Renamed" }));
    expect(document.activeElement).toBe(view.getByRole("button", { name: "New tab" }));
  });
});

describe("chat tabs", () => {
  it("a_background_chat_tab_shows_its_status_and_unread_in_one_mark", () => {
    const view = render(() => (
      <TabStrip
        tabs={[
          { id: "a", label: "Front" },
          { id: "b", label: "Busy", status: "running" },
          { id: "c", label: "Asking", status: "needs_you", unread: true },
          { id: "d", label: "Broke", status: "failed" },
          { id: "e", label: "Ended", unread: true },
        ]}
        selected="a"
        onSelect={() => {}}
        onClose={() => {}}
        onAdd={() => {}}
      />
    ));

    expect(within(view.getByRole("tab", { name: /Front/ })).queryAllByRole("img")).toHaveLength(0);
    const busy = within(view.getByRole("tab", { name: /Busy/ }));
    expect(busy.getByRole("img", { name: "Running" }).classList.contains("status-mark-running")).toBe(true);
    const asking = view.getByRole("tab", { name: /Asking/ });
    const mark = within(asking).getByRole("img");
    expect(mark.getAttribute("aria-label")).toBe("Needs you, unread");
    expect(mark.classList.contains("status-mark-needs_you")).toBe(true);
    expect(asking.textContent).toBe("Asking");
    expect(mark.nextSibling?.textContent).toBe("Asking");
    expect(
      within(view.getByRole("tab", { name: /Broke/ }))
        .getByRole("img", { name: "Failed" })
        .classList.contains("status-mark-failed"),
    ).toBe(true);
    expect(
      within(view.getByRole("tab", { name: /Ended/ }))
        .getByRole("img", { name: "Finished, unread" })
        .classList.contains("status-mark-finished"),
    ).toBe(true);
  });

  it("a_chat_with_background_agents_working_shows_as_running", async () => {
    // The core reports the session running; each Claude chat's turn is over, with one background agent left.
    const working = {
      ...fixtures,
      sessions: fixtures.sessions.map((s) => ({ ...s, status: "running" as const })),
      threads: fixtures.threads.map((t) => (t.agent === "claude" ? { ...t, status: "idle" as const, background_agents: 1 } : t)),
    };
    const view = render(() => (
      <ConnectionContext.Provider value={createFakeConnection(working)}>
        <App />
      </ConnectionContext.Provider>
    ));
    await view.findByRole("region", { name: "Chat" });
    const tab = within(view.getByRole("tablist").querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')!);
    expect(tab.getByRole("img", { name: "Running" }).classList.contains("status-mark-running")).toBe(true);
    const row = within(view.getByRole("option", { selected: true }));
    expect(row.getByRole("img", { name: "Running" })).toBeTruthy();
  });

  it("a_chat_that_waits_has_the_hollow_stars_and_its_row_says_for_what", async () => {
    const waiting = { what: "Test what changed" };
    const seed = {
      ...fixtures,
      sessions: fixtures.sessions.map((s) => ({ ...s, status: "running" as const, waiting })),
      threads: fixtures.threads.map((t) => ({ ...t, status: "idle" as const, background_agents: 1, waiting })),
    };
    const view = render(() => (
      <ConnectionContext.Provider value={createFakeConnection(seed)}>
        <App />
      </ConnectionContext.Provider>
    ));
    await view.findByRole("region", { name: "Chat" });
    const tab = within(view.getByRole("tablist").querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')!);
    expect(tab.getByRole("img", { name: "Waiting" }).classList.contains("status-mark-waiting")).toBe(true);
    const row = within(view.getByRole("option", { selected: true }));
    expect(row.getByRole("img", { name: "Waiting" })).toBeTruthy();
    expect(row.getByText("Waits for Test what changed").title).toBe("Waits for Test what changed");
  });

  it("a_session_with_an_unread_chat_says_so_in_its_one_mark", () => {
    const view = render(() => (
      <Sidebar
        projects={projects}
        sessions={[
          session("s1", "p1", { title: "Seen" }),
          session("s2", "p1", { title: "Ended" }),
          session("s3", "p1", { title: "Asking", status: "needs_you" }),
        ]}
        unread={new Set(["s2", "s3"])}
        onSelect={() => {}}
        onNewSession={() => {}}
      />
    ));

    const mark = (title: RegExp) => within(view.getByRole("option", { name: title })).getByRole("img");
    expect(mark(/Seen/).getAttribute("aria-label")).toBe("Idle");
    expect(mark(/Ended/).getAttribute("aria-label")).toBe("Finished, unread");
    expect(mark(/Ended/).classList.contains("status-mark-finished")).toBe(true);
    expect(mark(/Asking/).getAttribute("aria-label")).toBe("Needs you, unread");
    expect(mark(/Asking/).classList.contains("status-mark-needs_you")).toBe(true);
  });
});

/** A frame with a stand-in sidebar, shown while `shown` holds. */
function TestFrame(props: { shown?: () => boolean; children: JSX.Element }) {
  const motion = createPanelMotion(props.shown ?? (() => true));
  return (
    <Frame motion={motion} sidebar={<nav aria-label="Sessions">sessions</nav>}>
      {props.children}
    </Frame>
  );
}

describe("frame", () => {
  it("frame_hides_the_sidebar_as_its_motion_closes", async () => {
    const [hidden, setHidden] = createSignal(false);
    const view = render(() => (
      <TestFrame shown={() => !hidden()}>
        <Island>
          <p>chat</p>
        </Island>
      </TestFrame>
    ));
    const frame = view.container.firstElementChild!;
    expect(view.getByRole("navigation", { name: "Sessions" })).toBeTruthy();
    expect(frame.children).toHaveLength(2);

    setHidden(true);

    // It eases shut first, then goes.
    expect(frame.firstElementChild!.getAttribute("data-motion")).toBe("closing");
    await waitForElementToBeRemoved(() => view.queryByRole("navigation", { name: "Sessions" }));
    expect(frame.getAttribute("data-sidebar")).toBe("hidden");
    expect(frame.children).toHaveLength(1);
    expect(frame.firstElementChild!.contains(view.getByText("chat"))).toBe(true);
  });

  it("ctrl_b_toggles_the_sidebar", async () => {
    const view = renderApp();
    await view.findByRole("navigation", { name: "Sessions" });

    fireEvent.keyDown(window, { key: "b", code: "KeyB", ctrlKey: true });
    await waitForElementToBeRemoved(() => view.queryByRole("navigation", { name: "Sessions" }));

    fireEvent.keyDown(window, { key: "b", code: "KeyB", ctrlKey: true });
    expect(view.getByRole("navigation", { name: "Sessions" })).toBeTruthy();
  });

  it("the_chat_gets_the_account_limits_a_chat_reported", async () => {
    const view = renderApp();
    await view.findByRole("region", { name: "Chat" });
    expect(chatLimits?.()).toEqual([{ label: "Weekly limit", used_percent: 18 }]);
  });

  it("the_right_panel_shows_for_a_chat_and_hides_with_its_button", async () => {
    window.innerWidth = 1440;
    const view = renderApp();
    await view.findByRole("region", { name: "Chat" });
    const panel = view.getByRole("complementary", { name: "Session details" });

    fireEvent.click(within(panel).getByRole("button", { name: "Hide right panel" }));
    expect(localStorage.getItem("feresa.panel")).toBe("hidden");
    await waitForElementToBeRemoved(() => view.queryByRole("complementary", { name: "Session details" }));
    expect(view.getByRole("button", { name: "Show right panel" }).getAttribute("aria-pressed")).toBe("false");

    fireEvent.keyDown(window, { key: "B", code: "KeyB", ctrlKey: true, shiftKey: true });
    view.getByRole("complementary", { name: "Session details" });
    expect(view.getByRole("button", { name: "Hide right panel" }).getAttribute("aria-pressed")).toBe("true");
    expect(localStorage.getItem("feresa.panel")).toBe("shown");
  });

  it("the_panel_hides_itself_below_1180_px", async () => {
    window.innerWidth = 1440;
    const view = renderApp();
    await view.findByRole("region", { name: "Chat" });
    view.getByRole("complementary", { name: "Session details" });

    window.innerWidth = 1100;
    fireEvent(window, new Event("resize"));
    await waitForElementToBeRemoved(() => view.queryByRole("complementary", { name: "Session details" }));
    // Hidden by the window, not the owner: no button waits for it in the tab row.
    expect(view.queryByRole("button", { name: /right panel/ })).toBeNull();

    window.innerWidth = 1180;
    fireEvent(window, new Event("resize"));
    view.getByRole("complementary", { name: "Session details" });
  });

  it("an_open_session_shows_no_title_header", async () => {
    const view = renderApp();
    await view.findByRole("region", { name: "Chat" });

    expect(view.queryByRole("heading", { level: 1 })).toBeNull();
    expect(view.container.querySelector("header")).toBeNull();
  });

  it("the_sidebar_strip_holds_github_and_add_project_folder_as_named_icons", async () => {
    const pickFolder = vi.fn(async () => "D:\\Repos\\Apps\\Sona");
    const view = renderApp(pickFolder);
    const nav = within(await view.findByRole("navigation", { name: "Sessions" }));
    await view.findByRole("region", { name: "Chat" });

    expect(view.queryByRole("button", { name: "New session" })).toBeNull();
    expect(view.getAllByRole("button", { name: /project folder/ })).toHaveLength(1);
    const github = nav.getByRole("button", { name: "GitHub" });
    const add = nav.getByRole("button", { name: "Add project folder" });
    // Icons only, in one strip right under the brand, each named on hover.
    const strip = github.parentElement!;
    expect(strip.previousElementSibling?.classList.contains("sidebar-top")).toBe(true);
    expect(strip.contains(add)).toBe(true);
    expect(github.compareDocumentPosition(add) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    for (const [button, name] of [
      [github, "GitHub"],
      [add, "Add project folder"],
    ] as const) {
      expect(button.textContent, name).toBe("");
      expect(button.title, name).toBe(name);
    }

    fireEvent.click(add);
    await settle();
    expect(pickFolder).toHaveBeenCalledOnce();
    nav.getByRole("heading", { name: /^Sona/ });
  });

  it("the_sidebar_resizes_with_the_keyboard_and_remembers", () => {
    const show = () =>
      render(() => (
        <TestFrame>
          <p>chat</p>
        </TestFrame>
      ));
    let view = show();
    let handle = view.getByRole("separator", { name: "Resize sidebar" });
    const frame = () => view.container.firstElementChild as HTMLElement;
    expect(handle.getAttribute("aria-orientation")).toBe("vertical");
    expect([handle.getAttribute("aria-valuemin"), handle.getAttribute("aria-valuemax")]).toEqual(["200", "480"]);
    expect(handle.getAttribute("aria-valuenow")).toBe("280");
    expect(handle.tabIndex).toBe(0);

    fireEvent.keyDown(handle, { key: "ArrowRight" });
    fireEvent.keyDown(handle, { key: "ArrowRight" });
    expect(handle.getAttribute("aria-valuenow")).toBe("312");
    expect(frame().style.getPropertyValue("--sidebar-w")).toBe("312px");
    expect(localStorage.getItem("feresa.sidebar.w")).toBe("312");

    cleanup();
    view = show();
    handle = view.getByRole("separator", { name: "Resize sidebar" });
    expect(handle.getAttribute("aria-valuenow")).toBe("312");
    expect(frame().style.getPropertyValue("--sidebar-w")).toBe("312px");

    for (let i = 0; i < 20; i++) fireEvent.keyDown(handle, { key: "ArrowLeft" });
    expect(handle.getAttribute("aria-valuenow")).toBe("200");
    for (let i = 0; i < 30; i++) fireEvent.keyDown(handle, { key: "ArrowRight" });
    expect(handle.getAttribute("aria-valuenow")).toBe("480");
    expect(localStorage.getItem("feresa.sidebar.w")).toBe("480");
  });

  it("double_click_on_the_edge_puts_the_sidebar_back_to_280", () => {
    localStorage.setItem("feresa.sidebar.w", "400");
    const view = render(() => (
      <TestFrame>
        <p>chat</p>
      </TestFrame>
    ));
    const handle = view.getByRole("separator", { name: "Resize sidebar" });
    expect(handle.getAttribute("aria-valuenow")).toBe("400");

    fireEvent.dblClick(handle);
    expect(handle.getAttribute("aria-valuenow")).toBe("280");
    expect((view.container.firstElementChild as HTMLElement).style.getPropertyValue("--sidebar-w")).toBe("280px");
    expect(localStorage.getItem("feresa.sidebar.w")).toBe("280");
  });

  function Panel() {
    const size = createPanelSize();
    return (
      <RightPanel size={size} motion={createPanelMotion(() => true)} session="s1">
        {() => <p>cards</p>}
      </RightPanel>
    );
  }

  it("the_right_panel_resizes_from_its_left_edge_and_remembers", () => {
    const show = () => render(() => <Panel />);
    let view = show();
    let handle = view.getByRole("separator", { name: "Resize right panel" });
    const width = () => (view.container.firstElementChild as HTMLElement).style.width;
    expect([handle.getAttribute("aria-valuemin"), handle.getAttribute("aria-valuemax")]).toEqual(["280", "560"]);
    expect(handle.getAttribute("aria-valuenow")).toBe("360");
    expect(width()).toBe("360px");

    // The edge is on the left: moving it left makes the panel wider.
    fireEvent.keyDown(handle, { key: "ArrowLeft" });
    fireEvent.keyDown(handle, { key: "ArrowLeft" });
    expect(handle.getAttribute("aria-valuenow")).toBe("392");
    expect(width()).toBe("392px");
    expect(localStorage.getItem("feresa.panel.w")).toBe("392");

    cleanup();
    view = show();
    handle = view.getByRole("separator", { name: "Resize right panel" });
    expect(width()).toBe("392px");
    for (let i = 0; i < 20; i++) fireEvent.keyDown(handle, { key: "ArrowRight" });
    expect(handle.getAttribute("aria-valuenow")).toBe("280");
    for (let i = 0; i < 30; i++) fireEvent.keyDown(handle, { key: "ArrowLeft" });
    expect(handle.getAttribute("aria-valuenow")).toBe("560");

    fireEvent.dblClick(handle);
    expect(width()).toBe("360px");
    expect(localStorage.getItem("feresa.panel.w")).toBe("360");
  });

  it("dragging_the_panel_edge_left_widens_it", () => {
    const view = render(() => <Panel />);
    const handle = view.getByRole("separator", { name: "Resize right panel" });
    handle.setPointerCapture = () => {};
    fireEvent.pointerDown(handle, { button: 0, clientX: 900, pointerId: 1 });
    expect(handle.hasAttribute("data-dragging")).toBe(true);
    fireEvent.pointerMove(handle, { clientX: 860, pointerId: 1 });
    expect(handle.getAttribute("aria-valuenow")).toBe("400");
    fireEvent.pointerMove(handle, { clientX: 1200, pointerId: 1 });
    expect(handle.getAttribute("aria-valuenow")).toBe("280");
    fireEvent(handle, new Event("lostpointercapture"));
    expect(handle.hasAttribute("data-dragging")).toBe(false);
    expect(localStorage.getItem("feresa.panel.w")).toBe("280");
  });

  it("the_sidebar_button_sits_on_the_sidebar_and_waits_in_the_tab_row_while_it_is_hidden", async () => {
    const view = renderApp();
    const nav = await view.findByRole("navigation", { name: "Sessions" });
    const own = within(nav).getByRole("button", { name: "Sidebar" });
    expect(own.closest(".sidebar-top")).not.toBeNull();
    expect([own.getAttribute("aria-expanded"), own.title, own.getAttribute("aria-keyshortcuts")]).toEqual([
      "true",
      "Hide sidebar",
      "Control+B",
    ]);
    // The tab row's waits out of reach while the sidebar shows.
    expect(view.getAllByRole("button", { name: "Sidebar" })).toEqual([own]);

    own.focus();
    fireEvent.click(own);
    await waitForElementToBeRemoved(() => view.queryByRole("navigation", { name: "Sessions" }));
    const inRow = view.getByRole("button", { name: "Sidebar" });
    expect(inRow.closest(".app-top")).not.toBeNull();
    expect(inRow.compareDocumentPosition(view.getByRole("tablist")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect([inRow.getAttribute("aria-expanded"), inRow.title]).toEqual(["false", "Show sidebar"]);
    expect(document.activeElement, "the keyboard moves with the button").toBe(inRow);

    fireEvent.click(inRow);
    const back = within(view.getByRole("navigation", { name: "Sessions" })).getByRole("button", { name: "Sidebar" });
    expect(back.getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(back);
    expect(view.getAllByRole("button", { name: "Sidebar" })).toEqual([back]);
  });

  it("the_right_panel_button_sits_on_the_panel_and_waits_by_the_window_buttons_while_it_is_hidden", async () => {
    window.innerWidth = 1440;
    const view = renderApp();
    await view.findByRole("region", { name: "Chat" });
    const panel = view.getByRole("complementary", { name: "Session details" });
    const own = within(panel).getByRole("button", { name: "Hide right panel" });
    expect(own.compareDocumentPosition(panel.querySelector(".right-panel")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect([own.title, own.getAttribute("aria-keyshortcuts")]).toEqual(["Hide right panel", "Control+Shift+B"]);
    expect(view.getAllByRole("button", { name: /right panel/ })).toEqual([own]);

    own.focus();
    fireEvent.click(own);
    await waitForElementToBeRemoved(() => view.queryByRole("complementary", { name: "Session details" }));
    const inRow = view.getByRole("button", { name: "Show right panel" });
    // Before the window buttons, with a line between.
    expect(inRow.closest(".titlebar")).not.toBeNull();
    expect(inRow.nextElementSibling?.classList.contains("titlebar-sep")).toBe(true);
    expect(document.activeElement).toBe(inRow);

    fireEvent.click(inRow);
    const back = within(view.getByRole("complementary", { name: "Session details" })).getByRole("button", {
      name: "Hide right panel",
    });
    expect(document.activeElement).toBe(back);
    expect(view.getAllByRole("button", { name: /right panel/ })).toEqual([back]);
  });

  it("the_panel_shortcuts_leave_the_keyboard_in_the_chat", async () => {
    window.innerWidth = 1440;
    const view = renderApp();
    const box = await view.findByRole("region", { name: "Chat" });
    box.tabIndex = -1;
    box.focus();

    fireEvent.keyDown(window, { key: "b", code: "KeyB", ctrlKey: true });
    await waitForElementToBeRemoved(() => view.queryByRole("navigation", { name: "Sessions" }));
    fireEvent.keyDown(window, { key: "b", code: "KeyB", ctrlKey: true });
    fireEvent.keyDown(window, { key: "B", code: "KeyB", ctrlKey: true, shiftKey: true });
    await waitForElementToBeRemoved(() => view.queryByRole("complementary", { name: "Session details" }));
    fireEvent.keyDown(window, { key: "B", code: "KeyB", ctrlKey: true, shiftKey: true });
    view.getByRole("complementary", { name: "Session details" });
    expect(document.activeElement).toBe(box);
  });

  it("a_right_panel_the_owner_hid_has_no_button_while_a_page_without_it_is_in_front", async () => {
    window.innerWidth = 1440;
    const view = renderApp();
    await view.findByRole("region", { name: "Chat" });
    fireEvent.keyDown(window, { key: "B", code: "KeyB", ctrlKey: true, shiftKey: true });
    await waitForElementToBeRemoved(() => view.queryByRole("complementary", { name: "Session details" }));
    view.getByRole("button", { name: "Show right panel" });

    fireEvent.click(view.getAllByRole("button", { name: /^New session in / })[0]!);
    await settle();
    const start = view.getByRole("region", { name: "New session" });
    expect(view.queryByRole("button", { name: /right panel/ })).toBeNull();
    fireEvent.keyDown(within(start).getByRole("textbox", { name: "Message" }), { key: "Escape" });
    expect(view.queryByRole("region", { name: "New session" })).toBeNull();
    view.getByRole("button", { name: "Show right panel" });

    fireEvent.click(view.getByRole("button", { name: "GitHub" }));
    await settle();
    expect(view.queryByRole("button", { name: /right panel/ })).toBeNull();
  });
});

describe("fake connection", () => {
  it("fake_connection_records_calls_and_delivers_events", async () => {
    const connection = createFakeConnection({ projects, sessions: [], threads: [], snapshots: {} });

    await expect(connection.request("project.list", {})).resolves.toEqual(projects);
    expect(connection.calls).toEqual([{ method: "project.list", params: {} }]);

    const thread: Thread = {
      id: "t1",
      session_id: "s1",
      agent: "claude",
      title: "Claude Code",
      status: "running",
      unread: false,
      created_ms: 0,
      updated_ms: 0,
    };
    const handler = vi.fn();
    const unsubscribe = connection.on("thread.changed", handler);
    connection.emit("thread.changed", thread);
    await Promise.resolve();
    expect(handler).toHaveBeenCalledExactlyOnceWith(thread);

    unsubscribe();
    connection.emit("thread.changed", { ...thread, title: "Renamed" });
    await Promise.resolve();
    expect(handler).toHaveBeenCalledOnce();
  });
});

describe("brand", () => {
  it("the_sidebar_shows_the_logo_next_to_the_name", () => {
    const view = render(() => <Sidebar projects={[]} sessions={[]} onSelect={() => {}} onNewSession={() => {}} />);
    const mark = view.container.querySelector(".sidebar-top svg.sidebar-mark");
    expect(mark).not.toBeNull();
    expect((mark as SVGElement).style.width).toBe("24px");
    expect(mark!.querySelector("path")!.getAttribute("d")).toBe(logoPath(24));
  });
});

describe("PC load in the right panel", () => {
  it("stays_under_the_scrolling_cards_and_goes_with_the_panel", async () => {
    window.innerWidth = 1440;
    const conn = createFakeConnection(fixtures);
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <App />
      </ConnectionContext.Provider>
    ));
    await settle();
    const readout = view.getByRole("group", { name: "PC load" });
    const cards = view.container.querySelector(".right-panel")!;
    expect(cards.contains(readout)).toBe(false);
    expect(cards.compareDocumentPosition(readout) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    within(readout).getByText("535 GB");

    fireEvent.click(view.getByRole("button", { name: "Hide right panel" }));
    await waitForElementToBeRemoved(() => view.queryByRole("group", { name: "PC load" }));
    const asked = conn.calls.filter((c) => c.method === "load.watch");
    expect(asked.map((c) => c.params)).toEqual([{ on: true }, { on: false }]);
  });
});

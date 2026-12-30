import { createRoot } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { Thread } from "../protocol/Thread";
import { NotConnected, RpcFailure } from "../client/connection";
import { type AppState, createAppState, holdSends, StartFailed, type TabRef } from "./app";
import type { MenuEntry } from "../flows/Menu";
import { newTabMenu } from "../flows/NewChat";
import { chatDraftKey, returnedTo } from "../chat/drafts";
import { tabKey } from "./tabs";

/** A key press in the window, which says the owner is there. */
const use = () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Shift" }));

type Seed = Parameters<typeof createFakeConnection>[0];

let running: (() => void)[] = [];

function start(seed: Seed = fixtures, conn: FakeConnection = createFakeConnection(seed)) {
  let state!: AppState;
  createRoot((dispose) => {
    running.push(dispose);
    state = createAppState(conn);
  });
  return { conn, state };
}

/** Lets every pending fake request and the work chained on it finish. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const chat = (id: string): TabRef => ({ kind: "chat", id });
/** Each open tab as its chat's id, or its key for any other tab. */
const ids = (state: AppState) => state.tabs().map((t) => (t.kind === "chat" ? t.id : tabKey(t)));

type NewTabMenu = ReturnType<typeof newTabMenu>;

/** The + menu in words: by group, or as one list where there are no groups. */
function said(menu: NewTabMenu) {
  const words = (entries: MenuEntry[]) => entries.map((e) => ("label" in e ? e.label : "heading" in e ? `# ${e.heading}` : "-"));
  return "groups" in menu ? Object.fromEntries(menu.groups.map((g) => [g.label, words(g.entries)])) : words(menu.entries);
}

function pick(menu: NewTabMenu, label: string) {
  const entries = "groups" in menu ? menu.groups.flatMap((g) => g.entries) : menu.entries;
  const found = entries.find((e) => "label" in e && e.label === label);
  if (found === undefined || !("onSelect" in found)) throw new Error(`no ${label} in the + menu`);
  found.onSelect();
}

const called = (conn: FakeConnection, method: string) => conn.calls.filter((c) => c.method === method);

function project(id: string, name: string): Project {
  return { id, name, path: `D:\\Repos\\Apps\\${name}`, is_git: true, position: 0, collapsed: false, created_ms: 0 };
}

function session(id: string, projectId: string, extra: Partial<Session> = {}): Session {
  return {
    id,
    project_id: projectId,
    title: `Session ${id}`,
    workdir: `D:\\Repos\\Apps\\${projectId}`,
    pinned: false,
    archived: false,
    unread: false,
    status: "idle",
    position: 0,
    created_ms: 0,
    updated_ms: 0,
    ...extra,
  };
}

/**
 * A fake whose replies to the named methods are read when asked but held until released, as the core
 * answers a list outside its store lock: events for later changes can arrive before the reply.
 */
function heldReplies(methods: string[]) {
  const conn = createFakeConnection(fixtures);
  const request = conn.request.bind(conn);
  const held: (() => void)[] = [];
  let holding = false;
  conn.request = async (method, params) => {
    const reply = request(method, params);
    if (holding && methods.includes(method)) await new Promise<void>((resolve) => held.push(resolve));
    return reply;
  };
  return {
    conn,
    hold: () => (holding = true),
    release() {
      holding = false;
      for (const resolve of held.splice(0)) resolve();
    },
  };
}

beforeEach(() => localStorage.clear());

afterEach(() => {
  for (const dispose of running) dispose();
  running = [];
  vi.restoreAllMocks();
});

function chatRecord(id: string, sessionId: string, extra: Partial<Thread> = {}): Thread {
  return {
    id,
    session_id: sessionId,
    agent: "claude",
    title: `Chat ${id}`,
    status: "idle",
    unread: false,
    created_ms: 0,
    updated_ms: 0,
    ...extra,
  };
}

describe("app state", () => {
  it("lists_load_and_follow_events", async () => {
    const { conn, state } = start();
    expect(state.lists().state).toBe("loading");
    await settle();

    expect(state.lists().state).toBe("ready");
    expect(state.projects().map((p) => p.id)).toEqual(["feresa", "canvasalert", "lockbox"]);
    expect(state.sessions()).toHaveLength(8);

    conn.emit("project.changed", project("sona", "Sona"));
    conn.emit("session.changed", session("new-one", "sona", { title: "First go" }));
    conn.emit("session.changed", { ...fixtures.sessions[2]!, title: "Renamed elsewhere" });
    await settle();
    expect(state.projects().map((p) => p.id)).toContain("sona");
    expect(state.sessions().find((s) => s.id === "new-one")?.title).toBe("First go");
    expect(state.sessions().find((s) => s.id === fixtures.sessions[2]!.id)?.title).toBe("Renamed elsewhere");

    conn.emit("session.removed", { session_id: "new-one" });
    await settle();
    expect(state.sessions().some((s) => s.id === "new-one")).toBe(false);

    // Removing a project brings no event for its sessions: they go with it.
    conn.emit("project.removed", { project_id: "canvasalert" });
    await settle();
    expect(state.projects().some((p) => p.id === "canvasalert")).toBe(false);
    expect(state.sessions().some((s) => s.project_id === "canvasalert")).toBe(false);

    expect(called(conn, "project.list")).toHaveLength(1);
    expect(called(conn, "session.list")).toHaveLength(1);

    conn.setState("connecting");
    await settle();
    expect(called(conn, "project.list")).toHaveLength(1);
    conn.setState("open");
    await settle();
    expect(called(conn, "project.list")).toHaveLength(2);
    expect(called(conn, "session.list")).toHaveLength(2);
  });

  it("a_session_picked_in_place_of_one_that_went_stays_when_another_lands_at_the_top", async () => {
    localStorage.setItem("feresa.session", "snooze");
    const { conn, state } = start();
    await settle();
    expect(state.selectedSession()?.id).toBe("snooze");

    conn.emit("session.changed", { ...fixtures.sessions.find((s) => s.id === "snooze")!, archived: true });
    await settle();
    expect(state.selectedSession()?.id).toBe("widget-date");
    conn.emit("session.changed", session("made-elsewhere", "canvasalert", { position: -1 }));
    await settle();
    expect(state.selectedSession()?.id).toBe("widget-date");

    conn.emit("session.removed", { session_id: "widget-date" });
    await settle();
    expect(state.selectedSession()?.id).toBe("made-elsewhere");
  });

  it("a_first_session_picked_at_start_stays_when_another_lands_at_the_top", async () => {
    localStorage.setItem("feresa.session", "long-gone");
    const { conn, state } = start();
    await settle();
    expect(state.selectedSession()?.id).toBe("issue-view");
    conn.emit("session.changed", session("made-elsewhere", "feresa", { pinned: true, pinned_position: -1 }));
    await settle();
    expect(state.selectedSession()?.id).toBe("issue-view");
  });

  it("a_list_reply_never_undoes_an_event_that_arrived_while_it_was_on_its_way", async () => {
    const lists = heldReplies(["project.list", "session.list"]);
    const { conn, state } = start(fixtures, lists.conn);
    await settle();

    lists.hold();
    conn.setState("connecting");
    conn.setState("open");
    await settle();
    expect(called(conn, "session.list")).toHaveLength(2);
    // Changes made after the held replies were read, as another window would make them.
    conn.emit("session.changed", session("made-meanwhile", "feresa", { title: "Made meanwhile", updated_ms: 1 }));
    conn.emit("session.changed", { ...fixtures.sessions[3]!, title: "Renamed meanwhile", status: "running" });
    conn.emit("session.removed", { session_id: "resume" });
    conn.emit("project.removed", { project_id: "lockbox" });
    await settle();
    lists.release();
    await settle();

    const ids = state.sessions().map((s) => s.id);
    expect(ids).toContain("made-meanwhile");
    expect(state.sessions().find((s) => s.id === "toast")).toMatchObject({
      title: "Renamed meanwhile",
      status: "running",
    });
    expect(ids).not.toContain("resume");
    expect(state.projects().map((p) => p.id)).toEqual(["feresa", "canvasalert"]);
    expect(ids).not.toContain("lock-after-sleep");
  });

  it("a_chat_list_reply_keeps_a_newer_chat_change", async () => {
    const chats = heldReplies(["thread.list"]);
    const { conn, state } = start(fixtures, chats.conn);
    await settle();

    chats.hold();
    conn.setState("connecting");
    conn.setState("open");
    await settle();
    expect(called(conn, "thread.list")).toHaveLength(2);
    const claude = fixtures.threads.find((t) => t.id === "issue-view-claude")!;
    conn.emit("thread.changed", { ...claude, title: "Retitled meanwhile", status: "idle" });
    await settle();
    chats.release();
    await settle();

    expect(state.thread("issue-view-claude")).toMatchObject({
      title: "Retitled meanwhile",
      status: "idle",
    });
  });

  it("a_change_reply_never_undoes_a_newer_event", async () => {
    const changes = heldReplies(["session.update"]);
    const { conn, state } = start(fixtures, changes.conn);
    await settle();

    changes.hold();
    const renaming = state.renameSession("toast", "New name");
    await settle();
    // The turn that started after the rename: its event is newer than the rename's reply.
    conn.emit("session.changed", { ...fixtures.sessions[3]!, title: "New name", status: "running" });
    await settle();
    changes.release();
    await renaming;
    await settle();

    expect(state.sessions().find((s) => s.id === "toast")).toMatchObject({ title: "New name", status: "running" });
  });

  it("a_damaged_tab_memory_is_dropped_rather_than_breaking_the_tabs", async () => {
    localStorage.setItem(
      "feresa.tabs",
      JSON.stringify({ "issue-view": { closed: null, front: 7 }, toast: 5, resume: { closed: ["x", 3] } }),
    );
    const { state } = start();
    await settle();

    expect(ids(state)).toEqual(["issue-view-claude", "issue-view-codex"]);
    expect(state.frontTab()).toEqual(chat("issue-view-claude"));
    state.closeTab(chat("issue-view-codex"));
    expect(state.closedTabs().map((t) => t.id)).toEqual(["issue-view-codex"]);
  });

  it("sessions_group_under_projects_in_their_own_order_with_pinned_first", async () => {
    const { conn, state } = start({
      projects: [project("p1", "Feresa"), { ...project("p2", "Lockbox"), position: -1 }],
      sessions: [
        session("old", "p1", { position: 1, updated_ms: 10 }),
        session("new", "p1", { position: 0, updated_ms: 30 }),
        session("pinned-old", "p2", { position: 4, updated_ms: 5, pinned: true }),
        session("pinned-new", "p1", { position: 2, updated_ms: 40, pinned: true }),
        session("hidden", "p1", { position: 5, updated_ms: 50, archived: true }),
        session("lock", "p2", { position: 3, updated_ms: 20 }),
      ],
      threads: [],
      snapshots: {},
    });
    await settle();

    const ids = () => ({
      pinned: state.groups().pinned.map((s) => s.id),
      projects: state.groups().projects.map((g) => [g.project.id, g.sessions.map((s) => s.id)]),
    });
    expect(ids()).toEqual({
      pinned: ["pinned-new", "pinned-old"],
      projects: [
        ["p2", ["lock"]],
        ["p1", ["new", "old"]],
      ],
    });

    // Activity does not move a session; only its place does.
    conn.emit("session.changed", session("old", "p1", { position: 1, updated_ms: 60 }));
    conn.emit("session.changed", session("lock", "p2", { position: 3, updated_ms: 20, pinned: true }));
    await settle();
    expect(ids()).toEqual({
      pinned: ["pinned-new", "lock", "pinned-old"],
      projects: [
        ["p2", []],
        ["p1", ["new", "old"]],
      ],
    });
    conn.emit("session.changed", session("old", "p1", { position: -1, updated_ms: 60 }));
    await settle();
    expect(ids().projects[1]).toEqual(["p1", ["old", "new"]]);
  });

  it("a_new_order_and_a_fold_show_at_once_and_are_kept_by_the_core", async () => {
    const seed: Seed = {
      projects: [project("p1", "Feresa"), { ...project("p2", "Lockbox"), position: 1 }],
      sessions: [
        session("a", "p1", { position: 0 }),
        session("b", "p1", { position: 1 }),
        session("c", "p1", { position: 2 }),
      ],
      threads: [],
      snapshots: {},
    };
    const { conn, state } = start(seed);
    await settle();
    const shown = (s: AppState) => ({
      projects: s.groups().projects.map((g) => [g.project.id, g.project.collapsed]),
      sessions: s.groups().projects.find((g) => g.project.id === "p1")!.sessions.map((x) => x.id),
    });

    const moving = state.reorderSessions(["c", "a", "b"]);
    void state.reorderProjects(["p2", "p1"]);
    void state.collapseProject("p1", true);
    expect(shown(state)).toEqual({
      projects: [
        ["p2", false],
        ["p1", true],
      ],
      sessions: ["c", "a", "b"],
    });
    await moving;
    await settle();
    expect(called(conn, "session.reorder")[0]!.params).toEqual({ session_ids: ["c", "a", "b"] });

    // A window opened later on the same core finds them as they were left.
    const reopened = start(seed, conn).state;
    await settle();
    expect(shown(reopened)).toEqual(shown(state));
  });

  it("a_reorder_the_core_refuses_goes_back", async () => {
    const { conn, state } = start({
      projects: [project("p1", "Feresa")],
      sessions: [session("a", "p1", { position: 0 }), session("b", "p1", { position: 1 })],
      threads: [],
      snapshots: {},
    });
    await settle();
    const request = conn.request.bind(conn);
    conn.request = (method, params) =>
      method === "session.reorder" ? Promise.reject(new Error("refused")) : request(method, params);
    const order = () => state.groups().projects[0]!.sessions.map((s) => s.id);

    const moving = state.reorderSessions(["b", "a"]);
    expect(order()).toEqual(["b", "a"]);
    await expect(moving).rejects.toThrow("refused");
    expect(order()).toEqual(["a", "b"]);
  });

  it("an_earlier_move_or_fold_landing_late_does_not_undo_a_newer_one", async () => {
    const { conn, state } = start({
      projects: [project("p1", "Feresa")],
      sessions: [session("a", "p1", { position: 0 }), session("b", "p1", { position: 1 }), session("c", "p1", { position: 2 })],
      threads: [],
      snapshots: {},
    });
    await settle();
    // The second of each pair is held at the core until released, so only the first one's events land.
    const request = conn.request.bind(conn);
    const seen = new Map<string, number>();
    const held: (() => void)[] = [];
    conn.request = async (method, params) => {
      const n = (seen.get(method) ?? 0) + 1;
      seen.set(method, n);
      if (n === 2) await new Promise<void>((resolve) => held.push(resolve));
      return request(method, params);
    };
    const order = () => state.groups().projects[0]!.sessions.map((s) => s.id);
    const folded = () => state.groups().projects[0]!.project.collapsed;

    const moves = [state.reorderSessions(["b", "a", "c"]), state.reorderSessions(["b", "c", "a"])];
    const folds = [state.collapseProject("p1", true), state.collapseProject("p1", false)];
    await settle();
    expect(order()).toEqual(["b", "c", "a"]);
    expect(folded()).toBe(false);

    for (const release of held) release();
    await Promise.all([...moves, ...folds]);
    await settle();
    expect(order()).toEqual(["b", "c", "a"]);
    expect(folded()).toBe(false);
  });

  it("a_refused_fold_puts_back_only_the_fold", async () => {
    const { conn, state } = start({
      projects: [project("p1", "Feresa"), { ...project("p2", "Lockbox"), position: 1 }],
      sessions: [],
      threads: [],
      snapshots: {},
    });
    await settle();
    const request = conn.request.bind(conn);
    let refuse!: () => void;
    let release!: () => void;
    conn.request = async (method, params) => {
      if (method === "project.update")
        await new Promise<void>((_, reject) => (refuse = () => reject(new Error("refused"))));
      if (method === "project.reorder") await new Promise<void>((resolve) => (release = resolve));
      return request(method, params);
    };
    const shown = () => state.groups().projects.map((g) => [g.project.id, g.project.collapsed]);

    const folding = state.collapseProject("p1", true);
    const moving = state.reorderProjects(["p2", "p1"]);
    refuse();
    await expect(folding).rejects.toThrow("refused");
    expect(shown()).toEqual([
      ["p2", false],
      ["p1", false],
    ]);
    release();
    await moving;
    await settle();
    expect(shown()).toEqual([
      ["p2", false],
      ["p1", false],
    ]);
  });

  it("a_fold_stays_shown_while_its_call_is_on_its_way", async () => {
    const { conn, state } = start({
      projects: [project("p1", "Feresa"), { ...project("p2", "Lockbox"), position: 1 }],
      sessions: [],
      threads: [],
      snapshots: {},
    });
    await settle();
    const request = conn.request.bind(conn);
    let release!: () => void;
    conn.request = async (method, params) => {
      if (method === "project.update") await new Promise<void>((resolve) => (release = resolve));
      return request(method, params);
    };
    const shown = () => state.groups().projects.map((g) => [g.project.id, g.project.collapsed]);

    const folding = state.collapseProject("p1", true);
    await state.reorderProjects(["p2", "p1"]);
    await settle();
    expect(shown()).toEqual([
      ["p2", false],
      ["p1", true],
    ]);
    release();
    await folding;
    await settle();
    expect(shown()).toEqual([
      ["p2", false],
      ["p1", true],
    ]);
  });

  it("a_reload_during_a_fold_does_not_make_the_fold_the_cores_value", async () => {
    const lists = heldReplies(["project.list", "session.list"]);
    const { conn, state } = start(fixtures, lists.conn);
    await settle();
    const request = conn.request.bind(conn);
    let refuse!: () => void;
    conn.request = async (method, params) => {
      if (method === "project.update")
        await new Promise<void>((_, reject) => (refuse = () => reject(new Error("refused"))));
      return request(method, params);
    };
    const folded = () => state.projects().find((p) => p.id === "feresa")!.collapsed;

    const folding = state.collapseProject("feresa", true);
    lists.hold();
    const reloading = state.reload();
    await settle();
    // The core still has it open, and says so after the reload's reply was read.
    conn.emit("project.changed", { ...fixtures.projects[0]!, name: "Feresa app", collapsed: false });
    await settle();
    lists.release();
    await reloading;
    expect(folded()).toBe(true);

    refuse();
    await expect(folding).rejects.toThrow("refused");
    expect(folded()).toBe(false);
  });

  it("a_move_the_core_places_otherwise_shows_the_cores_places_once_it_is_answered", async () => {
    const { conn, state } = start({
      projects: [project("p1", "Feresa")],
      sessions: [session("a", "p1", { position: 0 }), session("b", "p1", { position: 1 }), session("c", "p1", { position: 2 })],
      threads: [],
      snapshots: {},
    });
    await settle();
    const request = conn.request.bind(conn);
    let release!: () => void;
    // This core's answer is the events below, not the fake's own reorder.
    conn.request = async (method, params) => {
      if (method !== "session.reorder") return request(method, params);
      await new Promise<void>((resolve) => (release = resolve));
      return {} as never;
    };
    const order = () => state.groups().projects[0]!.sessions.map((s) => s.id);

    const moving = state.reorderSessions(["c", "a", "b"]);
    expect(order()).toEqual(["c", "a", "b"]);
    // The core puts the rows in another order than the window guessed, and says so before it answers.
    conn.emit("session.changed", session("a", "p1", { position: 5 }));
    conn.emit("session.changed", session("b", "p1", { position: 3 }));
    conn.emit("session.changed", session("c", "p1", { position: 4 }));
    await settle();
    expect(order()).toEqual(["c", "a", "b"]);
    release();
    await moving;
    await settle();
    expect(order()).toEqual(["b", "c", "a"]);
  });

  it("an_earlier_move_answered_during_a_newer_one_keeps_what_the_core_said", async () => {
    const { conn, state } = start({
      projects: [project("p1", "Feresa")],
      sessions: [session("a", "p1", { position: 0 }), session("b", "p1", { position: 1 }), session("c", "p1", { position: 2 })],
      threads: [],
      snapshots: {},
    });
    await settle();
    const request = conn.request.bind(conn);
    let release!: () => void;
    let refuse!: () => void;
    let moves = 0;
    // The first move's answer is the events below; the second one is refused.
    conn.request = async (method, params) => {
      if (method !== "session.reorder") return request(method, params);
      moves += 1;
      if (moves === 1) {
        await new Promise<void>((resolve) => (release = resolve));
        return {} as never;
      }
      return new Promise<never>((_, reject) => (refuse = () => reject(new Error("refused"))));
    };
    const order = () => state.groups().projects[0]!.sessions.map((s) => s.id);

    const first = state.reorderSessions(["c", "a", "b"]);
    conn.emit("session.changed", session("a", "p1", { position: 5 }));
    conn.emit("session.changed", session("b", "p1", { position: 3 }));
    conn.emit("session.changed", session("c", "p1", { position: 4 }));
    await settle();
    const second = state.reorderSessions(["a", "b", "c"]);
    expect(order()).toEqual(["a", "b", "c"]);
    release();
    await first;
    await settle();
    expect(order()).toEqual(["a", "b", "c"]);
    refuse();
    await expect(second).rejects.toThrow("refused");
    expect(order()).toEqual(["b", "c", "a"]);
  });

  it("opening_an_empty_session_creates_a_claude_chat", async () => {
    const { conn, state } = start({
      projects: [project("p1", "Feresa")],
      sessions: [session("full", "p1", { position: 0 }), session("empty", "p1", { position: 1 })],
      threads: [
        {
          id: "t1",
          session_id: "full",
          agent: "codex",
          title: "Codex",
          status: "idle",
          unread: false,
          created_ms: 0,
          updated_ms: 0,
        },
      ],
      snapshots: {},
    });
    await settle();

    expect(state.selectedSession()?.id).toBe("full");
    expect(ids(state)).toEqual(["t1"]);
    expect(called(conn, "thread.create")).toHaveLength(0);

    state.selectSession("empty");
    state.selectSession("full");
    state.selectSession("empty");
    await settle();

    expect(called(conn, "thread.create")).toEqual([
      { method: "thread.create", params: { session_id: "empty", agent: "claude" } },
    ]);
    expect(state.tabs()).toHaveLength(1);
    const created = state.tabs()[0]!;
    expect(created.kind === "chat" && state.thread(created.id)?.agent).toBe("claude");
    expect(state.frontTab()).toEqual(created);
  });

  it("a_start_whose_chat_is_slow_to_make_gets_exactly_one_chat_in_front", async () => {
    // The project's first session: nothing selected names a session, so the new one is picked as
    // soon as it exists, and opening it lists no chats before the start's own chat is made.
    const conn = createFakeConnection({ projects: [project("p1", "Feresa")], sessions: [], threads: [], snapshots: {} });
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "thread.create") await new Promise((resolve) => setTimeout(resolve, 5));
      return request(method, params);
    };
    const { state } = start(undefined, conn);
    await settle();
    const { threadId, sent } = await state.startSession("p1", {
      worktree: false,
      agent: "claude",
      text: "Hello",
      images: [],
      mentions: [],
    }).made;
    await sent;
    await new Promise((resolve) => setTimeout(resolve, 20));

    expect(called(conn, "thread.create")).toHaveLength(1);
    expect(state.tabs()).toEqual([chat(threadId)]);
    expect(state.frontTab()).toEqual(chat(threadId));
    expect(called(conn, "thread.send").map((c) => c.params)).toEqual([
      { thread_id: threadId, text: "Hello", images: [], mentions: [] },
    ]);
  });

  it("a_start_in_the_projects_folder_does_not_show_the_branch_of_a_session_in_a_worktree", async () => {
    const at = (id: string, extra: Partial<Session>) => ({ ...session(id, "p1"), workdir: project("p1", "Feresa").path, ...extra });
    const sessions = [at("s1", { works_in: "D:\\w\\topic", branch: "topic" }), at("s2", { branch: "main" })];
    const conn = createFakeConnection({ projects: [project("p1", "Feresa")], sessions, threads: [], snapshots: {} });
    const { state } = start(undefined, conn);
    await settle();
    const started = state.startSession("p1", { worktree: false, agent: "claude", text: "Hi", images: [], mentions: [] });
    expect(state.sessions().find((s) => s.id === started.sessionId)?.branch).toBe("main");
    await started.made;
  });

  it("a_start_shows_its_session_and_chat_at_once_and_the_made_ones_take_their_place", async () => {
    const conn = createFakeConnection({ projects: [project("p1", "Feresa")], sessions: [], threads: [], snapshots: {} });
    const request = conn.request.bind(conn);
    let release!: () => void;
    const held = new Promise<void>((resolve) => (release = resolve));
    let haveCopied!: () => void;
    const copied = new Promise<void>((resolve) => (haveCopied = resolve));
    conn.request = async (method, params) => {
      if (method === "thread.create") await held;
      if (method === "session.create") await copied;
      return request(method, params);
    };
    const { state } = start(undefined, conn);
    await settle();
    const started = state.startSession("p1", {
      worktree: true,
      agent: "claude",
      text: "Fix the login form",
      images: [],
      mentions: [],
    });
    expect(state.selectedSession()).toMatchObject({ id: started.sessionId, title: "Fix the login form", status: "running" });
    expect(state.tabs()).toEqual([chat(started.threadId)]);
    expect(state.thread(started.threadId)).toMatchObject({ title: "Fix the login form", status: "starting" });
    expect(state.standIn(started.sessionId) && state.standIn(started.threadId)).toBe(true);
    const store = state.standInStore(started.threadId)!;
    expect(store.item(store.ids()[0]!)().body).toMatchObject({ type: "user_message", text: "Fix the login form" });

    conn.emit("session.making", { project_id: "p1", step: { type: "copying", files: 1 } });
    await settle();
    expect(store.making()).toBe("Copying 1 file");
    haveCopied();

    // The session the core made stays out of the list while its stand-in shows.
    await settle();
    expect(called(conn, "session.create")).toHaveLength(1);
    expect(store.making()).toBeUndefined();
    expect(state.sessions().map((s) => s.id)).toEqual([started.sessionId]);
    // What was typed in the stand-in's box goes with it.
    localStorage.setItem(chatDraftKey(started.threadId), "And the tests");
    store.dispose();
    await Promise.resolve();

    release();
    const made = await started.made;
    expect(state.sessions().map((s) => s.id)).toEqual([made.sessionId]);
    expect(state.selectedSession()?.id).toBe(made.sessionId);
    expect(state.standIn(started.sessionId)).toBe(false);
    expect(state.tabs()).toEqual([chat(made.threadId)]);
    expect(returnedTo(chatDraftKey(made.threadId))?.text).toBe("And the tests");
    expect(localStorage.getItem(chatDraftKey(started.threadId))).toBeNull();
  });

  for (const outcome of ["made", "refused"] as const)
    it(`a_session_asked_for_while_a_start_holds_it_back_shows_once_the_start_is_${outcome}`, async () => {
      const conn = createFakeConnection({
        projects: [project("p1", "Feresa")],
        sessions: [session("s1", "p1")],
        threads: [chatRecord("t1", "s1")],
        snapshots: {},
      });
      const request = conn.request.bind(conn);
      let release!: () => void;
      const held = new Promise<void>((resolve) => (release = resolve));
      conn.request = async (method, params) => {
        if (method === "session.create") {
          await held;
          if (outcome === "refused") throw new RpcFailure("internal", "No room on the disk.");
        }
        return request(method, params);
      };
      const { state } = start(undefined, conn);
      await settle();
      const started = state.startSession("p1", { worktree: false, agent: "claude", text: "Hi", images: [], mentions: [] });
      started.made.catch(() => {});
      conn.emit("session.changed", session("x", "p1", { position: -1 }));
      conn.emit("thread.changed", chatRecord("tx", "x"));
      await settle();
      expect(state.showChat("x", "tx")).toBe(true);
      await settle();
      expect(state.selectedSession()?.id).toBe(started.sessionId);

      release();
      await settle();
      await settle();
      await settle();
      expect(state.selectedSession()?.id).toBe("x");
    });

  it("a_start_the_core_could_not_make_goes_and_puts_back_what_was_shown", async () => {
    const conn = createFakeConnection({
      projects: [project("p1", "Feresa")],
      sessions: [session("s1", "p1")],
      threads: [chatRecord("t1", "s1")],
      snapshots: {},
    });
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "session.create") throw new RpcFailure("internal", "Feresa could not write to its data folder.");
      return request(method, params);
    };
    const { state } = start(undefined, conn);
    await settle();
    state.selectSession("s1");
    const started = state.startSession("p1", { worktree: false, agent: "claude", text: "Hi", images: [], mentions: [] });
    expect(state.selectedSession()?.id).toBe(started.sessionId);
    await expect(started.made).rejects.toThrow("Feresa could not write to its data folder.");
    expect(state.sessions().map((s) => s.id)).toEqual(["s1"]);
    expect(state.selectedSession()?.id).toBe("s1");
    expect(state.thread(started.threadId)).toBeUndefined();
  });

  it("a_start_that_fails_hands_back_what_was_sent_and_typed_in_its_chat_meanwhile", async () => {
    const conn = createFakeConnection({ projects: [project("p1", "Feresa")], sessions: [], threads: [], snapshots: {} });
    const request = conn.request.bind(conn);
    let refuse!: () => void;
    const refused = new Promise<void>((resolve) => (refuse = resolve));
    conn.request = async (method, params) => {
      if (method === "session.create") {
        await refused;
        throw new RpcFailure("internal", "No room");
      }
      return request(method, params);
    };
    const { state } = start(undefined, conn);
    await settle();
    const started = state.startSession("p1", { worktree: true, agent: "claude", text: "Hi", images: [], mentions: [] });
    const store = state.standInStore(started.threadId)!;
    const followUp = store.send("And the tests", [], []);
    localStorage.setItem(chatDraftKey(started.threadId), "Also the docs");
    store.dispose();

    refuse();
    const failed = await started.made.catch((error: unknown) => error);
    expect(failed).toBeInstanceOf(StartFailed);
    expect((failed as StartFailed).shown).toBe(true);
    expect((failed as StartFailed).after.map((draft) => draft.text)).toEqual(["And the tests", "Also the docs"]);
    // It came back to the start page, so the box it was sent from has nothing to put back.
    await expect(followUp).resolves.toBeUndefined();
    expect(localStorage.getItem(chatDraftKey(started.threadId))).toBeNull();
  });

  it("two_starts_in_one_project_each_show_the_session_they_made_as_it_is_made", async () => {
    const conn = createFakeConnection({ projects: [project("p1", "Feresa")], sessions: [], threads: [], snapshots: {} });
    const request = conn.request.bind(conn);
    let release!: () => void;
    const slow = new Promise<void>((resolve) => (release = resolve));
    conn.request = async (method, params) => {
      if (method === "session.create" && (params as { worktree?: boolean }).worktree) await slow;
      return request(method, params);
    };
    const { state } = start(undefined, conn);
    await settle();
    const plain = { agent: "claude" as const, images: [], mentions: [] };
    const first = state.startSession("p1", { ...plain, worktree: true, text: "Slow one" });
    const second = state.startSession("p1", { ...plain, worktree: false, text: "Quick one" });
    const quick = await second.made;
    expect(new Set(state.sessions().map((s) => s.id))).toEqual(new Set([quick.sessionId, first.sessionId]));
    expect(state.selectedSession()?.id).toBe(quick.sessionId);

    release();
    const made = await first.made;
    expect(new Set(state.sessions().map((s) => s.id))).toEqual(new Set([quick.sessionId, made.sessionId]));
    expect(state.selectedSession()?.id).toBe(quick.sessionId);
  });

  it("a_start_whose_chat_could_not_be_made_reuses_its_session", async () => {
    const conn = createFakeConnection({ projects: [project("p1", "Feresa")], sessions: [], threads: [], snapshots: {} });
    const request = conn.request.bind(conn);
    let refuse = true;
    conn.request = async (method, params) => {
      if (method === "thread.create" && refuse) {
        refuse = false;
        throw new Error("No room");
      }
      return request(method, params);
    };
    const { state } = start(undefined, conn);
    await settle();
    const first = { worktree: false, agent: "claude" as const, text: "Hi", images: [], mentions: [] };
    await expect(state.startSession("p1", first).made).rejects.toThrow("No room");
    const { threadId, sent } = await state.startSession("p1", first).made;
    await sent;
    await settle();
    expect(called(conn, "session.create")).toHaveLength(1);
    expect(state.thread(threadId)?.session_id).toBe(state.selectedSession()?.id);
  });

  it("a_failed_start_the_owner_archived_is_not_reused", async () => {
    const conn = createFakeConnection({ projects: [project("p1", "Feresa")], sessions: [], threads: [], snapshots: {} });
    const request = conn.request.bind(conn);
    let refuse = true;
    conn.request = async (method, params) => {
      if (method === "thread.create" && refuse) {
        refuse = false;
        throw new Error("No room");
      }
      return request(method, params);
    };
    const { state } = start(undefined, conn);
    await settle();
    const first = { worktree: false, agent: "claude" as const, text: "Hi", images: [], mentions: [] };
    await expect(state.startSession("p1", first).made).rejects.toThrow("No room");
    const left = state.sessions()[0]!.id;
    await state.archiveSession(left);
    const { threadId, sent } = await state.startSession("p1", first).made;
    await sent;
    await settle();
    expect(called(conn, "session.create")).toHaveLength(2);
    const used = state.sessions().find((s) => s.id === state.thread(threadId)?.session_id);
    expect(used?.id).not.toBe(left);
    expect(used?.archived).toBe(false);
  });

  it("a_start_waits_for_the_deletes_in_its_project_so_the_branch_name_is_free", async () => {
    const issue = { kind: "issue" as const, number: 9, title: "Cleanup", url: "https://github.com/kaic/feresa/issues/9" };
    const { conn, hold, release } = heldReplies(["session.delete"]);
    const { state } = start(undefined, conn);
    await settle();
    hold();
    const deleted = state.deleteSession("worktree-cleanup", { deleteBranch: true, force: false });
    expect(state.sessions().some((s) => s.id === "worktree-cleanup")).toBe(false);
    // As the core has it until the delete is done.
    conn.emit("session.changed", fixtures.sessions.find((s) => s.id === "worktree-cleanup")!);
    expect(state.sessions().some((s) => s.id === "worktree-cleanup")).toBe(false);

    const picks = { worktree: true, agent: "claude" as const, text: "Hi", images: [], mentions: [] };
    const again = state.startSession("feresa", { ...picks, from: issue });
    const elsewhere = state.startSession("canvasalert", picks);
    await elsewhere.made;
    expect(called(conn, "session.create").map((c) => c.params)).toEqual([
      expect.objectContaining({ project_id: "canvasalert" }),
    ]);
    release();
    await deleted;
    await (await again.made).sent;
    expect(called(conn, "session.create")).toHaveLength(2);
  });

  it("a_start_never_reuses_a_session_being_deleted", async () => {
    const conn = createFakeConnection({ projects: [project("p1", "Feresa")], sessions: [], threads: [], snapshots: {} });
    const request = conn.request.bind(conn);
    let refuse = true;
    let release!: () => void;
    conn.request = async (method, params) => {
      if (method === "thread.create" && refuse) {
        refuse = false;
        throw new Error("No room");
      }
      if (method === "session.delete") await new Promise<void>((resolve) => (release = resolve));
      return request(method, params);
    };
    const { state } = start(undefined, conn);
    await settle();
    const plain = { worktree: false, agent: "claude" as const, text: "Hi", images: [], mentions: [] };
    await expect(state.startSession("p1", plain).made).rejects.toThrow("No room");
    const left = state.sessions()[0]!.id;
    const deleted = state.deleteSession(left);
    const again = await state.startSession("p1", plain).made;
    expect(again.sessionId).not.toBe(left);
    release();
    await deleted;
    expect(state.sessions().map((s) => s.id)).toEqual([again.sessionId]);
  });

  it.each([true, false])("a_delete_whose_answer_is_lost_is_settled_by_the_next_lists", async (done) => {
    const conn = createFakeConnection(fixtures);
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method !== "session.delete") return request(method, params);
      if (done) await request(method, params);
      conn.setState("connecting");
      throw new NotConnected("the connection to the core dropped");
    };
    // The event is lost with the connection.
    const on = conn.on.bind(conn);
    conn.on = (event, handler) => (event === "session.removed" ? () => {} : on(event, handler));
    const { state } = start(undefined, conn);
    await settle();
    const outcome = state.deleteSession("snooze").then(
      () => "deleted",
      (error: Error) => error.message,
    );
    await settle();
    expect(state.sessions().some((s) => s.id === "snooze")).toBe(false);
    conn.setState("open");
    expect(await outcome).toBe(done ? "deleted" : "the connection to the core dropped");
    expect(state.sessions().some((s) => s.id === "snooze")).toBe(!done);
  });

  it("a_plain_start_never_reuses_a_failed_start_from_an_issue", async () => {
    const conn = createFakeConnection({ projects: [project("p1", "Feresa")], sessions: [], threads: [], snapshots: {} });
    const request = conn.request.bind(conn);
    let refuse = true;
    conn.request = async (method, params) => {
      if (method === "thread.create" && refuse) {
        refuse = false;
        throw new Error("No room");
      }
      return request(method, params);
    };
    const { state } = start(undefined, conn);
    await settle();
    const plain = { worktree: true, agent: "claude" as const, text: "Hi", images: [], mentions: [] };
    const from = { kind: "issue" as const, number: 58, title: "Crash", url: "https://github.com/kaic/feresa/issues/58" };
    await expect(state.startSession("p1", { ...plain, from }).made).rejects.toThrow("No room");
    const { threadId, sent } = await state.startSession("p1", plain).made;
    await sent;
    await settle();
    expect(called(conn, "session.create")).toHaveLength(2);
    const used = state.sessions().find((s) => s.id === state.thread(threadId)?.session_id);
    expect(used?.issue).toBeUndefined();

    // The issue's leftover was not used, so a later start from the same issue still takes it.
    const again = await state.startSession("p1", { ...plain, from }).made;
    await again.sent;
    expect(called(conn, "session.create")).toHaveLength(2);
    expect(state.sessions().find((s) => s.id === state.thread(again.threadId)?.session_id)?.issue?.number).toBe(58);
  });

  it("a_retry_from_the_same_issue_reuses_its_failed_start", async () => {
    const conn = createFakeConnection({ projects: [project("p1", "Feresa")], sessions: [], threads: [], snapshots: {} });
    const request = conn.request.bind(conn);
    let refusals = 2;
    conn.request = async (method, params) => {
      if (method === "thread.create" && refusals > 0) {
        refusals -= 1;
        throw new Error("No room");
      }
      return request(method, params);
    };
    const { state } = start(undefined, conn);
    await settle();
    const issue = { kind: "issue" as const, number: 12, title: "Crash", url: "https://github.com/kaic/feresa/issues/12" };
    const fromIssue = { worktree: true, agent: "claude" as const, text: "Hi", images: [], mentions: [], from: issue };
    await expect(state.startSession("p1", fromIssue).made).rejects.toThrow("No room");
    // A pull request with the same number is another start.
    const pull = { ...issue, kind: "pull" as const, url: "https://github.com/kaic/feresa/pull/12" };
    await expect(state.startSession("p1", { ...fromIssue, from: pull }).made).rejects.toThrow("No room");
    expect(called(conn, "session.create")).toHaveLength(2);
    const { threadId, sent } = await state.startSession("p1", { ...fromIssue, from: pull }).made;
    await sent;
    expect(called(conn, "session.create")).toHaveLength(2);
    expect(state.sessions().find((s) => s.id === state.thread(threadId)?.session_id)?.pull?.number).toBe(12);
  });

  it("two_failed_starts_in_one_project_are_each_reused_by_their_own_retry", async () => {
    const conn = createFakeConnection({ projects: [project("p1", "Feresa")], sessions: [], threads: [], snapshots: {} });
    const request = conn.request.bind(conn);
    let refusals = 2;
    conn.request = async (method, params) => {
      if (method === "thread.create" && refusals > 0) {
        refusals -= 1;
        throw new Error("No room");
      }
      return request(method, params);
    };
    const { state } = start(undefined, conn);
    await settle();
    const issue = { kind: "issue" as const, number: 12, title: "Crash", url: "https://github.com/kaic/feresa/issues/12" };
    const pull = { ...issue, kind: "pull" as const, url: "https://github.com/kaic/feresa/pull/12" };
    const fromIssue = { worktree: true, agent: "claude" as const, text: "Hi", images: [], mentions: [], from: issue };
    await expect(state.startSession("p1", fromIssue).made).rejects.toThrow("No room");
    await expect(state.startSession("p1", { ...fromIssue, from: pull }).made).rejects.toThrow("No room");
    expect(called(conn, "session.create")).toHaveLength(2);

    const sessionOf = (threadId: string) => state.sessions().find((s) => s.id === state.thread(threadId)?.session_id);
    const again = await state.startSession("p1", fromIssue).made;
    await again.sent;
    expect(sessionOf(again.threadId)?.issue?.number).toBe(12);
    const retried = await state.startSession("p1", { ...fromIssue, from: pull }).made;
    await retried.sent;
    expect(sessionOf(retried.threadId)?.pull?.number).toBe(12);
    expect(called(conn, "session.create")).toHaveLength(2);
  });

  it("the_start_sends_its_picks_ahead_of_the_message", async () => {
    localStorage.setItem("feresa.meta.latest", JSON.stringify({ model: "opus", effort: "high", mode: "default" }));
    const conn = createFakeConnection({ projects: [project("p1", "Feresa")], sessions: [], threads: [], snapshots: {} });
    const { state } = start(undefined, conn);
    await settle();
    const base = { worktree: false, agent: "claude" as const, text: "Go", images: [], mentions: [] };
    // Even picks equal to the browser's last meta are sent: the core may have seeded the chat otherwise.
    const same = await state.startSession("p1", { ...base, model: "opus", effort: "high", mode: "default" }).made;
    await same.sent;
    expect(called(conn, "thread.set_model").map((c) => c.params)).toEqual([
      { thread_id: same.threadId, model: "opus", effort: "high" },
    ]);
    expect(called(conn, "thread.set_mode").map((c) => c.params)).toEqual([{ thread_id: same.threadId, mode: "default" }]);

    const picked = await state.startSession("p1", { ...base, model: "sonnet", effort: "low", mode: "plan" }).made;
    await picked.sent;
    const order = conn.calls
      .filter((c) => c.method.startsWith("thread.set_") || c.method === "thread.send")
      .slice(3)
      .map((c) => [c.method, c.params]);
    expect(order).toEqual([
      ["thread.set_model", { thread_id: picked.threadId, model: "sonnet", effort: "low" }],
      ["thread.set_mode", { thread_id: picked.threadId, mode: "plan" }],
      ["thread.send", { thread_id: picked.threadId, text: "Go", images: [], mentions: [] }],
    ]);
  });

  it("the_chat_in_front_is_marked_read_when_the_window_has_focus", async () => {
    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    const { conn, state } = start({
      projects: [project("p1", "Feresa")],
      sessions: [session("s1", "p1", { updated_ms: 20 }), session("s2", "p1", { updated_ms: 10 })],
      threads: [
        chatRecord("front", "s1", { unread: true }),
        chatRecord("behind", "s1", { unread: true }),
        chatRecord("other", "s2", { unread: true }),
      ],
      snapshots: {},
    });
    await settle();
    expect(state.frontTab()).toEqual(chat("front"));
    expect(called(conn, "thread.mark_read")).toHaveLength(0);
    // The core says which sessions are unread, so one whose chats were never loaded is marked too.
    expect([...state.unreadSessions()].sort()).toEqual(["s1", "s2"]);

    window.dispatchEvent(new Event("focus"));
    use();
    await settle();
    expect(called(conn, "thread.mark_read")).toEqual([
      { method: "thread.mark_read", params: { thread_id: "front" } },
    ]);
    expect(state.thread("front")?.unread).toBe(false);
    expect(state.unreadSessions().has("s1")).toBe(true);

    state.selectTab(chat("behind"));
    await settle();
    expect(called(conn, "thread.mark_read").map((c) => c.params)).toEqual([
      { thread_id: "front" },
      { thread_id: "behind" },
    ]);
    expect(state.unreadSessions().has("s1")).toBe(false);

    // An alert for the chat in front marks it unread; it is read again at once.
    conn.emit("thread.changed", chatRecord("behind", "s1", { unread: true, updated_ms: 5 }));
    await settle();
    expect(called(conn, "thread.mark_read")).toHaveLength(3);

    window.dispatchEvent(new Event("blur"));
    conn.emit("thread.changed", chatRecord("behind", "s1", { unread: true, updated_ms: 6 }));
    conn.emit("session.changed", session("s1", "p1", { updated_ms: 20, unread: true }));
    await settle();
    expect(called(conn, "thread.mark_read")).toHaveLength(3);
    expect(state.unreadSessions().has("s1")).toBe(true);
  });

  describe("a_chat_left_open", () => {
    let clock: number;
    beforeEach(() => {
      clock = 1_000_000;
      vi.spyOn(Date, "now").mockImplementation(() => clock);
      vi.spyOn(document, "hasFocus").mockReturnValue(true);
    });
    const finish = (conn: FakeConnection, updated_ms: number) => {
      conn.emit("thread.changed", chatRecord("front", "s1", { unread: true, updated_ms }));
      conn.emit("session.changed", session("s1", "p1", { updated_ms: 20 + updated_ms, unread: true }));
    };
    const left = (unread = false) =>
      start({
        projects: [project("p1", "Feresa")],
        sessions: [session("s1", "p1", { updated_ms: 20 })],
        threads: [chatRecord("front", "s1", { unread })],
        snapshots: {},
      });

    it("a_chat_left_open_is_read_only_after_input_in_the_last_2_minutes", async () => {
      const { conn, state } = left();
      await settle();
      use();
      clock += 2 * 60_000;
      finish(conn, 5);
      await settle();
      expect(called(conn, "thread.mark_read")).toHaveLength(1);

      clock += 1;
      finish(conn, 6);
      await settle();
      expect(called(conn, "thread.mark_read")).toHaveLength(1);
      expect(state.thread("front")?.unread).toBe(true);
      // Only the phone is told: a mark here would go at the first move of the mouse.
      expect(state.unreadChat("front")).toBe(false);
      expect(state.unreadSessions().has("s1")).toBe(false);
    });

    it("the_next_input_marks_it_read", async () => {
      const { conn, state } = left(true);
      await settle();
      expect(called(conn, "thread.mark_read")).toHaveLength(0);

      use();
      expect(called(conn, "thread.mark_read").map((c) => c.params)).toEqual([{ thread_id: "front" }]);
      await settle();
      expect(state.thread("front")?.unread).toBe(false);
      use();
      await settle();
      expect(called(conn, "thread.mark_read")).toHaveLength(1);
    });

    it("the_window_taking_focus_by_itself_marks_nothing", async () => {
      const { conn } = left();
      await settle();
      finish(conn, 5);
      window.dispatchEvent(new Event("blur"));
      window.dispatchEvent(new Event("focus"));
      await settle();
      expect(called(conn, "thread.mark_read")).toHaveLength(0);
    });
  });

  it("the_phone_page_covers_the_chat_and_takes_turns_with_github", async () => {
    const { state } = start();
    await settle();
    state.showPhone();
    expect([state.phone(), state.covered(), state.github()]).toEqual([true, true, undefined]);
    state.showGithub();
    expect(state.phone()).toBe(false);
    expect(state.github()).toBeDefined();
    state.showPhone();
    expect(state.github()).toBeUndefined();
    state.selectSession("toast");
    expect([state.phone(), state.covered()]).toEqual([false, false]);
    state.showPhone();
    state.showPhone(false);
    expect(state.phone()).toBe(false);
  });

  it("a_chat_being_watched_never_shows_as_unread_while_the_core_is_told", async () => {
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
    const { conn, state } = start({
      projects: [project("p1", "Feresa")],
      sessions: [session("s1", "p1", { updated_ms: 20 })],
      threads: [chatRecord("front", "s1"), chatRecord("behind", "s1")],
      snapshots: {},
    });
    await settle();
    expect(state.frontTab()).toEqual(chat("front"));

    // The turn's end comes before the core has heard that the owner saw it.
    conn.emit("thread.changed", chatRecord("front", "s1", { unread: true, updated_ms: 5 }));
    conn.emit("session.changed", session("s1", "p1", { updated_ms: 21, unread: true }));
    await settle();
    expect(state.thread("front")?.unread).toBe(true);
    expect(state.unreadChat("front")).toBe(false);
    expect(state.unreadSessions().has("s1")).toBe(false);

    conn.emit("thread.changed", chatRecord("behind", "s1", { unread: true, updated_ms: 6 }));
    conn.emit("session.changed", session("s1", "p1", { updated_ms: 22, unread: true }));
    await settle();
    expect(state.unreadChat("behind")).toBe(true);
    expect(state.unreadSessions().has("s1")).toBe(true);

    window.dispatchEvent(new Event("blur"));
    await settle();
    expect(state.unreadChat("front")).toBe(true);
  });

  it("a_reconnect_keeps_the_tabs_while_the_lists_reload", async () => {
    const conn = createFakeConnection(fixtures);
    const request = conn.request.bind(conn);
    let gate: Promise<void> = Promise.resolve();
    conn.request = async (method, params) => {
      if (method === "thread.list") await gate;
      return request(method, params);
    };
    const { state } = start(fixtures, conn);
    await settle();
    expect(ids(state)).toEqual(["issue-view-claude", "issue-view-codex"]);

    let release!: () => void;
    gate = new Promise((resolve) => (release = resolve));
    conn.setState("connecting");
    conn.setState("open");
    await settle();
    // The lists are back and the chats are still on their way: the chat in front stays mounted.
    expect(called(conn, "project.list")).toHaveLength(2);
    expect(ids(state)).toEqual(["issue-view-claude", "issue-view-codex"]);
    expect(state.frontTab()).toEqual(chat("issue-view-claude"));
    release();
    await settle();
    expect(called(conn, "thread.list")).toHaveLength(2);
    expect(ids(state)).toEqual(["issue-view-claude", "issue-view-codex"]);
  });

  it("tabs_are_per_session_and_the_front_tab_is_remembered", async () => {
    const first = start();
    await settle();
    const { state } = first;

    // Nothing remembered yet: the first session in sidebar order, with its first tab in front.
    expect(state.selectedSession()?.id).toBe("issue-view");
    expect(ids(state)).toEqual(["issue-view-claude", "issue-view-codex"]);
    expect(state.frontTab()).toEqual(chat("issue-view-claude"));

    state.selectTab(chat("issue-view-codex"));
    state.selectSession("toast");
    await settle();
    expect(ids(state)).toEqual(["toast-claude"]);
    expect(state.frontTab()).toEqual(chat("toast-claude"));

    state.selectSession("issue-view");
    await settle();
    expect(state.frontTab()).toEqual(chat("issue-view-codex"));

    // Closing a tab hides it; the chat itself stays and can be opened again.
    state.closeTab(chat("issue-view-codex"));
    expect(ids(state)).toEqual(["issue-view-claude"]);
    expect(state.frontTab()).toEqual(chat("issue-view-claude"));
    expect(state.closedTabs().map((t) => t.id)).toEqual(["issue-view-codex"]);
    await settle();
    expect(called(first.conn, "thread.close")).toEqual([
      { method: "thread.close", params: { thread_id: "issue-view-codex" } },
    ]);
    await expect(first.conn.request("thread.list", { session_id: "issue-view" })).resolves.toHaveLength(2);

    state.openTab("issue-view-codex");
    expect(ids(state)).toEqual(["issue-view-claude", "issue-view-codex"]);
    expect(state.frontTab()).toEqual(chat("issue-view-codex"));

    // A fresh start restores the last session and its front tab.
    const again = start();
    await settle();
    expect(again.state.selectedSession()?.id).toBe("issue-view");
    expect(again.state.frontTab()).toEqual(chat("issue-view-codex"));
  });

  it("the_plus_menu_opens_a_terminal_tab", async () => {
    const { conn, state } = start();
    await settle();
    const menu = newTabMenu(state, { newChat() {}, newTerminal: () => void state.openTerminal("issue-view") });
    expect(said(menu)).toEqual({ New: ["Chat", "Terminal"] });
    pick(menu, "Terminal");
    await settle();

    const [created] = called(conn, "terminal.create");
    expect(created?.params).toEqual({ session_id: "issue-view" });
    const front = state.frontTab();
    expect(front?.kind).toBe("terminal");
    expect(ids(state)).toEqual(["issue-view-claude", "issue-view-codex", tabKey(front!)]);
    expect(front?.kind === "terminal" && state.terminal(front.id)?.title).toBe("Terminal");
  });

  it("the_plus_menu_groups_what_is_there_and_offers_only_closed_chats_when_away", async () => {
    const { state } = start();
    await settle();
    const [openGodot, openSimulator, openScreen, openHost] = [vi.fn(), vi.fn(), vi.fn(), vi.fn()];
    const bare = { newChat() {}, newTerminal() {}, newPage() {} };
    const all = { ...bare, openGodot, openSimulator, screens: [{ id: "d1", name: "Laptop" }], openScreen, hosts: ["vps", "backup-box"], openHost };
    const New = ["Chat", "Terminal", "Browser"];
    const Devices = ["# Screen", "Laptop", "# SSH", "vps", "backup-box"];
    expect(said(newTabMenu(state, { ...bare, screens: [], hosts: [] }))).toEqual({ New });
    expect(said(newTabMenu(state, { ...bare, openSimulator, hosts: ["vps"] }))).toEqual({ New, Apps: ["Simulator"], Devices: ["# SSH", "vps"] });
    expect(said(newTabMenu(state, all))).toEqual({ New, Apps: ["Godot", "Simulator"], Devices });

    const codex = state.thread("issue-view-codex")!.title;
    state.closeTab(chat("issue-view-codex"));
    const menu = newTabMenu(state, all);
    expect(said(menu)).toEqual({ New, Apps: ["Godot", "Simulator"], Devices, Closed: [codex] });
    const away = newTabMenu(state, { ...all, reached: false });
    expect(said(away)).toEqual(["# Closed chats", codex]);

    for (const name of ["Godot", "Simulator", "Laptop", "vps"]) pick(menu, name);
    expect(openGodot).toHaveBeenCalledOnce();
    expect(openSimulator).toHaveBeenCalledOnce();
    expect(openScreen).toHaveBeenCalledExactlyOnceWith("d1");
    expect(openHost).toHaveBeenCalledExactlyOnceWith("vps");
    pick(away, codex);
    expect(state.frontTab()).toEqual(chat("issue-view-codex"));
  });

  it("a_host_has_a_tab_while_it_is_reached_and_its_terminal_takes_the_place", async () => {
    const { conn, state } = start();
    await settle();
    const before = ids(state);
    const opening = state.openTerminal("issue-view", "vps");
    const waiting = state.frontTab()!;
    expect(waiting.kind === "host" && state.hostOnTheWay(waiting.id)).toBe("vps");
    await opening;
    expect(called(conn, "terminal.create")[0]?.params).toEqual({ session_id: "issue-view", host: "vps" });
    const front = state.frontTab()!;
    expect(front.kind === "terminal" && state.terminal(front.id)).toMatchObject({ title: "vps", host: "vps" });
    expect(ids(state)).toEqual([...before, tabKey(front)]);

    const second = state.openTerminal("issue-view", "backup-box");
    state.selectTab(front);
    await second;
    expect(state.frontTab()).toEqual(front);
    expect(state.tabs().filter((tab) => tab.kind === "terminal")).toHaveLength(2);
    expect(state.tabs().filter((tab) => tab.kind === "host")).toEqual([]);
  });

  it("a_host_that_fails_or_is_closed_on_the_way_leaves_no_tab", async () => {
    const { conn, state } = start();
    await settle();
    const before = ids(state);
    const front = state.frontTab();
    const closed = state.openTerminal("issue-view", "vps");
    state.closeTab(state.frontTab()!);
    await closed;
    await settle();
    expect(ids(state)).toEqual(before);
    expect(called(conn, "terminal.close")).toHaveLength(1);

    const request = conn.request.bind(conn);
    conn.request = (method, params) =>
      method === "terminal.create" ? Promise.reject(new Error("vps does not answer.")) : request(method, params);
    state.selectTab(front!);
    await expect(state.openTerminal("issue-view", "vps")).rejects.toThrow("vps does not answer.");
    expect(ids(state)).toEqual(before);
    expect(state.frontTab()).toBeDefined();
  });

  it("closing_a_terminal_tab_closes_the_terminal", async () => {
    const { conn, state } = start();
    await settle();
    await state.openTerminal("issue-view");
    const front = state.frontTab()!;
    expect(front.kind).toBe("terminal");

    state.closeTab(front);
    expect(ids(state)).toEqual(["issue-view-claude", "issue-view-codex"]);
    expect(state.frontTab()).toEqual(chat("issue-view-codex"));
    // A terminal is not a closed chat to bring back.
    expect(state.closedTabs()).toEqual([]);
    await settle();
    expect(called(conn, "terminal.close")).toEqual([
      { method: "terminal.close", params: { terminal_id: front.kind === "terminal" ? front.id : "" } },
    ]);
    await expect(conn.request("terminal.list", { session_id: "issue-view" })).resolves.toEqual([]);
  });

  it("a_send_in_the_gap_goes_once_after_reconnect", async () => {
    vi.useFakeTimers();
    try {
      const conn = createFakeConnection(fixtures);
      const chat = holdSends(conn);
      const message = { thread_id: "toast-claude", text: "carry on", images: [], mentions: [] };

      conn.setState("connecting");
      const sent = chat.request("thread.send", message);
      await vi.advanceTimersByTimeAsync(3_000);
      expect(called(conn, "thread.send")).toEqual([]);
      conn.setState("open");
      await expect(sent).resolves.toMatchObject({ item_id: expect.any(String) });
      expect(called(conn, "thread.send")).toHaveLength(1);

      // The old core refuses what comes after its handover, or has already closed the connection.
      const request = conn.request.bind(conn);
      const refusals = [
        new RpcFailure("unavailable", "Feresa is updating."),
        new RpcFailure("unavailable", "the connection to the core dropped"),
      ];
      const delivered: string[] = [];
      conn.request = async (method, params) => {
        const refusal = method === "thread.stop" ? refusals.shift() : undefined;
        if (refusal !== undefined) throw refusal;
        if (method === "thread.stop") delivered.push(method);
        return request(method, params);
      };
      const stopped = chat.request("thread.stop", { thread_id: "toast-claude" });
      await vi.advanceTimersByTimeAsync(500);
      expect(delivered).toEqual([]);
      conn.setState("connecting");
      await vi.advanceTimersByTimeAsync(1_000);
      conn.setState("open");
      await vi.advanceTimersByTimeAsync(0);
      expect(delivered).toEqual([]);
      conn.setState("closed");
      await vi.advanceTimersByTimeAsync(1_000);
      conn.setState("open");
      await expect(stopped).resolves.toEqual({});
      expect(delivered).toEqual(["thread.stop"]);

      // Only what reaches an agent waits; anything else goes as it is.
      conn.setState("connecting");
      await expect(chat.request("thread.prewarm", { thread_id: "toast-claude" })).resolves.toEqual({});
    } finally {
      vi.useRealTimers();
    }
  });

  it("a_send_still_disconnected_after_ten_seconds_fails", async () => {
    vi.useFakeTimers();
    try {
      const conn = createFakeConnection(fixtures);
      const chat = holdSends(conn);
      conn.setState("connecting");
      const retry = chat.request("thread.retry", { thread_id: "toast-claude" });
      const failed = expect(retry).rejects.toMatchObject({
        code: "unavailable",
        message: "Feresa's core is reconnecting. Send again once it is back.",
      });
      await vi.advanceTimersByTimeAsync(9_900);
      conn.setState("closed");
      await vi.advanceTimersByTimeAsync(100);
      await failed;
      conn.setState("open");
      await vi.advanceTimersByTimeAsync(0);
      expect(called(conn, "thread.retry")).toEqual([]);

      // A core that keeps refusing while the connection stays up fails the same way.
      conn.request = async () => {
        throw new RpcFailure("unavailable", "Feresa is updating.");
      };
      const answer = chat.request("thread.answer_plan", { thread_id: "toast-claude", item_id: "p", approve: true });
      const refused = expect(answer).rejects.toMatchObject({ code: "unavailable" });
      await vi.advanceTimersByTimeAsync(10_000);
      await refused;

      // Any other refusal is the core's answer, given at once.
      conn.request = async () => {
        throw new RpcFailure("not_found", "That chat does not exist.");
      };
      await expect(chat.request("thread.stop", { thread_id: "gone" })).rejects.toMatchObject({ code: "not_found" });
    } finally {
      vi.useRealTimers();
    }
  });
});

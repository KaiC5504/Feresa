import { createRoot, createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createFakeConnection } from "../client/fake";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { Thread } from "../protocol/Thread";
import type { ThreadAlert } from "../protocol/ThreadAlert";
import type { Notification, ToastAction } from "../shell/host";
import { type AppState, createAppState } from "./app";
import { createNotifier } from "./notify";

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const project: Project = { id: "p1", name: "Feresa", path: "D:\Repos\Apps\Feresa", is_git: true, position: 0, collapsed: false, created_ms: 0 };

function session(id: string, updated_ms: number): Session {
  return {
    id,
    project_id: "p1",
    title: `Session ${id}`,
    workdir: project.path,
    pinned: false,
    archived: false,
    unread: false,
    status: "idle",
    position: -updated_ms,
    created_ms: 0,
    updated_ms,
  };
}

function chat(id: string, sessionId: string): Thread {
  return {
    id,
    session_id: sessionId,
    agent: "claude",
    title: `Chat ${id}`,
    status: "idle",
    unread: false,
    created_ms: 0,
    updated_ms: 0,
  };
}

function alert(threadId: string, sessionId: string, extra: Partial<ThreadAlert> = {}): ThreadAlert {
  return { thread_id: threadId, session_id: sessionId, kind: "finished", text: "All tests pass", ...extra };
}

let running: (() => void)[] = [];

function start(focused = true, covered: () => boolean = () => false) {
  vi.spyOn(document, "hasFocus").mockReturnValue(focused);
  const conn = createFakeConnection({
    projects: [project],
    sessions: [session("s1", 20), session("s2", 10)],
    threads: [chat("front", "s1"), chat("behind", "s1"), chat("away", "s2")],
    snapshots: {},
  });
  const shown: Notification[] = [];
  let toast: (action: ToastAction) => void = () => {};
  const shell = {
    notify: vi.fn(async (n: Notification) => void shown.push(n)),
    onToast: (handler: (action: ToastAction) => void) => {
      toast = handler;
      return () => {};
    },
  };
  let clock = 1_000_000;
  let state!: AppState;
  createRoot((dispose) => {
    running.push(dispose);
    state = createAppState(conn, covered);
    createNotifier(conn, state, shell, () => clock);
  });
  return {
    conn,
    state,
    shown,
    click: (action: ToastAction) => toast(action),
    later: (ms: number) => (clock += ms),
  };
}

beforeEach(() => localStorage.clear());

afterEach(() => {
  for (const dispose of running) dispose();
  running = [];
  vi.restoreAllMocks();
});

describe("notifications", () => {
  it("no_toast_for_the_chat_in_front_with_focus", async () => {
    const { conn, state, shown } = start(true);
    await settle();
    expect(state.frontTab()).toEqual({ kind: "chat", id: "front" });

    conn.emit("thread.alert", alert("front", "s1"));
    await settle();
    expect(shown).toEqual([]);

    window.dispatchEvent(new Event("blur"));
    conn.emit("thread.alert", alert("front", "s1"));
    await settle();
    expect(shown).toHaveLength(1);
  });

  it("a_chat_left_open_gets_no_toast_and_stays_unread_for_the_phone", async () => {
    const { conn, shown } = start(true);
    await settle();
    conn.emit("thread.changed", { ...chat("front", "s1"), unread: true, updated_ms: 5 });
    conn.emit("thread.alert", alert("front", "s1"));
    await settle();
    expect(shown).toEqual([]);
    expect(conn.calls.filter((c) => c.method === "thread.mark_read")).toEqual([]);
  });

  it("the_chat_in_front_is_not_seen_while_the_start_page_covers_it", async () => {
    const [covered, setCovered] = createSignal(true);
    const { conn, state, shown } = start(true, covered);
    await settle();
    expect(state.frontTab()).toEqual({ kind: "chat", id: "front" });
    conn.emit("thread.changed", { ...chat("front", "s1"), unread: true, updated_ms: 5 });
    conn.emit("thread.alert", alert("front", "s1"));
    await settle();
    expect(shown).toHaveLength(1);
    expect(conn.calls.filter((c) => c.method === "thread.mark_read")).toEqual([]);

    setCovered(false);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await settle();
    expect(conn.calls.filter((c) => c.method === "thread.mark_read")).toHaveLength(1);
  });

  it("a_failed_allow_can_be_pressed_again", async () => {
    const { conn, click } = start(true);
    await settle();
    const request = conn.request.bind(conn);
    let refuse = true;
    conn.request = async (method, params) => {
      if (method === "thread.answer_approval" && refuse) {
        refuse = false;
        conn.calls.push({ method, params });
        throw new Error("Not now");
      }
      return request(method, params);
    };
    click({ thread_id: "front", item_id: "a1", action: "allow" });
    await settle();
    click({ thread_id: "front", item_id: "a1", action: "allow" });
    await settle();
    expect(conn.calls.filter((c) => c.method === "thread.answer_approval")).toHaveLength(2);
  });

  it("a_background_chat_alert_shows_a_toast", async () => {
    const { conn, shown } = start(true);
    await settle();

    conn.emit("thread.alert", alert("behind", "s1", { kind: "approval", item_id: "ap1", text: "Wants to run tests" }));
    conn.emit("thread.alert", alert("away", "s2", { kind: "failed", text: "Claude Code stopped." }));
    await settle();
    expect(shown).toEqual([
      { title: "Chat behind", body: "Wants to run tests", thread_id: "behind", kind: "approval", item_id: "ap1" },
      // Its session's chats were never loaded, so the session names it.
      { title: "Session s2", body: "Claude Code stopped.", thread_id: "away", kind: "failed", item_id: undefined },
    ]);
  });

  it("allow_on_a_toast_answers_the_approval_once", async () => {
    const { conn, click } = start(false);
    await settle();
    conn.emit("thread.alert", alert("behind", "s1", { kind: "approval", item_id: "ap1", text: "Wants to run tests" }));
    await settle();

    click({ thread_id: "behind", item_id: "ap1", action: "allow" });
    click({ thread_id: "behind", item_id: "ap1", action: "allow" });
    click({ thread_id: "behind", item_id: "ap2", action: "deny" });
    await settle();
    expect(conn.calls.filter((c) => c.method === "thread.answer_approval").map((c) => c.params)).toEqual([
      { thread_id: "behind", item_id: "ap1", decision: "allowed" },
      { thread_id: "behind", item_id: "ap2", decision: "denied" },
    ]);
  });

  it("clicking_a_toast_selects_its_session_and_chat", async () => {
    const { conn, state, click } = start(false);
    await settle();
    conn.emit("thread.alert", alert("away", "s2"));
    await settle();

    click({ thread_id: "away", action: "open" });
    await settle();
    expect(state.selectedSession()?.id).toBe("s2");
    expect(state.frontTab()).toEqual({ kind: "chat", id: "away" });
  });

  it("a_toast_for_a_deleted_chat_opens_feresa_quietly", async () => {
    const { conn, state, click } = start(false);
    await settle();
    conn.emit("thread.alert", alert("away", "s2"));
    await settle();
    await conn.request("session.delete", { session_id: "s2" });
    await settle();

    expect(() => click({ thread_id: "away", action: "open" })).not.toThrow();
    click({ thread_id: "never-seen", action: "open" });
    await settle();
    expect(state.selectedSession()?.id).toBe("s1");
    expect(state.frontTab()).toEqual({ kind: "chat", id: "front" });
  });

  it("finished_toasts_are_spaced_ten_seconds_per_chat", async () => {
    const { conn, shown, later } = start(false);
    await settle();
    const send = async (threadId: string, extra: Partial<ThreadAlert> = {}) => {
      conn.emit("thread.alert", alert(threadId, "s1", extra));
      await settle();
    };

    await send("behind");
    later(4_000);
    await send("behind");
    await send("front");
    await send("behind", { kind: "question", item_id: "q1", text: "Which branch?" });
    later(6_000);
    await send("behind");
    expect(shown.map((n) => [n.thread_id, n.kind])).toEqual([
      ["behind", "finished"],
      ["front", "finished"],
      ["behind", "question"],
      ["behind", "finished"],
    ]);
  });
});

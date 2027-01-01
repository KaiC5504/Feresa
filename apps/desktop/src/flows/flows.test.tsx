import { cleanup, fireEvent, render, waitFor, waitForElementToBeRemoved, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { type Connection, ConnectionContext, NotConnected, RpcFailure } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { createFakeDisk } from "../dev/fakeDisk";
import { fixtures } from "../dev/fixtures";
import { pick } from "../picker/request";
import { forgetHeldImages, keepFiles } from "../chat/draftImages";
import { chatDraftKey, returnedTo } from "../chat/drafts";
import type { MadeCheck } from "../protocol/MadeCheck";
import type { Notification, ToastAction } from "../shell/host";

const chat = vi.hoisted(() => ({ connection: undefined as Connection | undefined }));

// It needs a canvas, which jsdom lacks, and its code can arrive while a test still runs.
vi.mock("../terminal/TerminalView", () => ({ TerminalView: () => null }));

// The chat has its own tests; here it only has to show which chat is in front and what it was given.
vi.mock("../chat/ChatView", async () => {
  const { useConnection } = await import("../client/connection");
  const { createRenderEffect } = await import("solid-js");
  return {
    // One view takes each chat in turn, as the real one does.
    ChatView(props: { threadId: string }) {
      chat.connection = useConnection();
      const el = document.createElement("div");
      el.dataset.testid = "chat";
      createRenderEffect(() => (el.textContent = props.threadId));
      return el;
    },
  };
});

type Seed = Parameters<typeof createFakeConnection>[0];

function show(seed: Seed = fixtures, pickFolder: () => Promise<string | undefined> = async () => undefined) {
  const conn = createFakeConnection(seed);
  const shown: Notification[] = [];
  let toast: (action: ToastAction) => void = () => {};
  const shell = {
    notify: async (n: Notification) => void shown.push(n),
    onToast: (handler: (action: ToastAction) => void) => {
      toast = handler;
      return () => {};
    },
    onQuit: () => () => {},
    exit: async () => {},
  };
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App pickFolder={pickFolder} shell={shell as never} />
    </ConnectionContext.Provider>
  ));
  return { conn, view, shown, toast: (action: ToastAction) => toast(action) };
}

/** Makes the fake core hold its answers to `method` until `release` is called. */
function hold(conn: FakeConnection, method: string) {
  const request = conn.request.bind(conn);
  const waiting: (() => void)[] = [];
  conn.request = async (name, params) => {
    if (name === method) await new Promise<void>((resolve) => waiting.push(resolve));
    return request(name, params);
  };
  return () => waiting.splice(0).forEach((resolve) => resolve());
}

function fail(conn: FakeConnection, method: string, message: string) {
  const request = conn.request.bind(conn);
  conn.request = async (name, params) => {
    if (name === method) throw new Error(message);
    return request(name, params);
  };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const called = (conn: FakeConnection, method: string) => conn.calls.filter((c) => c.method === method);
const press = (code: string, extra: Partial<KeyboardEventInit> = {}) =>
  fireEvent.keyDown(window, { code, key: code.replace(/^Key/, "").toLowerCase(), ctrlKey: true, ...extra });

beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  forgetHeldImages();
});

describe("flows", () => {
  it("add_project_conflict_selects_the_existing_one", async () => {
    const empty = show({ projects: [], sessions: [], threads: [], snapshots: {} });
    await settle();
    // With no project the island holds the one invitation to add a folder.
    expect(empty.view.getAllByRole("button", { name: "Add a project folder" })).toHaveLength(1);
    cleanup();

    const picks = ["d:/repos/apps/canvasalert/", "D:\\Repos\\Apps\\Sona", "Sona", undefined];
    const pickFolder = vi.fn(async () => picks.shift());
    const { conn, view } = show(fixtures, pickFolder);
    await settle();
    const add = () => fireEvent.click(view.getByRole("button", { name: "Add project folder" }));

    add();
    await settle();
    expect(called(conn, "project.add")).toHaveLength(1);
    expect(view.getByRole("option", { name: /Snooze from the notification/ }).getAttribute("aria-selected")).toBe(
      "true",
    );
    expect(view.queryByRole("alert")).toBeNull();

    add();
    await settle();
    view.getByRole("heading", { name: /^Sona/ });
    view.getByText("No sessions in Sona yet");

    add();
    await settle();
    expect(view.getByRole("alert").textContent).toBe("Give the full path of the folder, not Sona.");

    // Cancelling the picker sends nothing and clears the old message.
    add();
    await settle();
    expect(called(conn, "project.add")).toHaveLength(3);
    expect(view.queryByRole("alert")).toBeNull();
  });

  it("add_project_opens_feresas_own_picker_and_holds_the_shortcuts_behind_it", async () => {
    const conn = createFakeConnection(fixtures);
    const disk = createFakeDisk();
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <App pickFolder={async () => (await pick("folder"))[0]} disk={disk} />
      </ConnectionContext.Provider>
    ));
    await settle();
    const add = view.getByRole("button", { name: "Add project folder" });
    add.focus();
    fireEvent.click(add);
    await settle();
    await settle();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(add);
    fireEvent.click(add);
    await settle();
    await settle();
    const dialog = view.getByRole("dialog", { name: "Add project folder" });
    press("KeyN");
    expect(view.queryByRole("textbox", { name: "Message" })).toBeNull();
    fireEvent.click(within(within(dialog).getByRole("navigation")).getByRole("button", { name: "D:" }));
    await settle();
    fireEvent.click(within(dialog).getByRole("option", { name: /Repos/ }));
    await settle();
    fireEvent.click(within(dialog).getByRole("button", { name: "Add Repos" }));
    await settle();
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(called(conn, "project.add").map((c) => c.params)).toEqual([{ path: "D:\\Repos" }]);
  });

  it("delete_session_asks_first_and_cancel_does_nothing", async () => {
    const { conn, view } = show();
    await settle();
    const row = () => view.queryByRole("option", { name: /Lock again after sleep/ });

    fireEvent.contextMenu(row()!);
    fireEvent.click(view.getByRole("menuitem", { name: "Delete session" }));
    let dialog = view.getByRole("dialog", { name: /Lock again after sleep/ });
    within(dialog).getByText(/The folder and its files stay/);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(called(conn, "session.delete")).toHaveLength(0);
    expect(row()).not.toBeNull();

    fireEvent.contextMenu(row()!);
    fireEvent.click(view.getByRole("menuitem", { name: "Delete session" }));
    dialog = view.getByRole("dialog", { name: /Lock again after sleep/ });
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(view.queryByRole("dialog")).toBeNull();

    fireEvent.contextMenu(row()!);
    fireEvent.click(view.getByRole("menuitem", { name: "Delete session" }));
    dialog = view.getByRole("dialog", { name: /Lock again after sleep/ });
    await settle();
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete session" }));
    await settle();
    expect(called(conn, "session.delete")).toEqual([{ method: "session.delete", params: { session_id: "lock-after-sleep" } }]);
    expect(view.queryByRole("dialog")).toBeNull();
    expect(row()).toBeNull();

    // Removing a project asks the same way.
    fireEvent.click(view.getByRole("button", { name: "More for Lockbox" }));
    fireEvent.click(view.getByRole("menuitem", { name: "Remove project" }));
    dialog = view.getByRole("dialog", { name: /Lockbox/ });
    within(dialog).getByText(/The folder and its files stay/);
    expect(within(dialog).queryByRole("listitem")).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await settle();
    expect(called(conn, "project.remove")).toHaveLength(0);
    view.getByRole("heading", { name: /Lockbox/ });
  });

  it("the_banner_shows_while_not_open", async () => {
    const { conn, view } = show();
    await settle();
    expect(view.queryByText("Reconnecting to Feresa's core")).toBeNull();

    conn.setState("connecting");
    view.getByText("Reconnecting to Feresa's core");
    // A send made while the core is away waits for it.
    const sent = chat.connection!.request("thread.send", {
      thread_id: "issue-view-claude",
      text: "hi",
      images: [],
      mentions: [],
    });
    await settle();
    expect(called(conn, "thread.send")).toHaveLength(0);

    conn.setState("open");
    await sent;
    await settle();
    expect(view.queryByText("Reconnecting to Feresa's core")).toBeNull();
    expect(called(conn, "thread.send")).toHaveLength(1);
  });

  it("double_clicking_a_tab_renames_the_chat", async () => {
    const { conn, view } = show();
    await settle();
    const threadId = view.getByTestId("chat").textContent;

    fireEvent.dblClick(view.getAllByRole("tab")[0]!);
    const dialog = within(view.getByRole("dialog", { name: "Rename chat" }));
    fireEvent.input(dialog.getByRole("textbox", { name: "Name" }), { target: { value: "  Typing lag  " } });
    fireEvent.click(dialog.getByRole("button", { name: "Rename" }));
    await settle();

    view.getByRole("tab", { name: /Typing lag/ });
    expect(view.queryByRole("dialog")).toBeNull();
    expect(called(conn, "thread.rename")).toEqual([
      { method: "thread.rename", params: { thread_id: threadId, title: "Typing lag" } },
    ]);

    fireEvent.contextMenu(view.getByRole("tab", { name: /Typing lag/ }), { clientX: 40, clientY: 30 });
    fireEvent.click(view.getByRole("menuitem", { name: "Close" }));
    expect(view.queryByRole("tab", { name: /Typing lag/ })).toBeNull();
  });

  it("shortcuts_do_what_they_say", async () => {
    const { conn, view } = show();
    await settle();
    const front = () => view.getByTestId("chat").textContent;
    const tabs = () => view.getAllByRole("tab").map((t) => t.textContent);

    // One button can be reached at a time, wherever the sidebar is; the other waits inert.
    const sidebarShown = () =>
      view
        .getAllByRole("button", { name: "Sidebar" })
        .filter((b) => b.closest("[inert]") === null)
        .map((b) => [b.closest(".app-top") === null ? "on the sidebar" : "in the tab row", b.getAttribute("aria-expanded")]);
    press("KeyB");
    expect(sidebarShown()).toEqual([["in the tab row", "false"]]);
    press("KeyB", { repeat: true });
    expect(sidebarShown()).toEqual([["in the tab row", "false"]]);
    press("KeyB");
    expect(sidebarShown()).toEqual([["on the sidebar", "true"]]);
    view.getByRole("navigation", { name: "Sessions" });

    expect(front()).toBe("issue-view-claude");
    press("Tab", { key: "Tab" });
    expect(front()).toBe("issue-view-codex");
    press("Tab", { key: "Tab" });
    expect(front()).toBe("issue-view-claude");
    press("Tab", { key: "Tab", shiftKey: true });
    expect(front()).toBe("issue-view-codex");

    press("KeyT");
    await settle();
    expect(called(conn, "thread.create")).toEqual([
      { method: "thread.create", params: { session_id: "issue-view", agent: "claude" } },
    ]);
    expect(tabs()).toHaveLength(3);
    const created = front();
    expect(created).not.toMatch(/^issue-view/);

    press("KeyW");
    await settle();
    expect(tabs()).toHaveLength(2);
    expect(called(conn, "thread.close")).toEqual([{ method: "thread.close", params: { thread_id: created } }]);

    // A new session starts as a page of its own; nothing is made until its first message.
    press("KeyN");
    await settle();
    view.getByRole("region", { name: "New session" });
    expect(called(conn, "session.create")).toHaveLength(0);
  });
  it("failed_actions_say_why_in_plain_words", async () => {
    const conn = createFakeConnection(fixtures);
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "session.create" || method === "project.remove")
        throw new RpcFailure("internal", "Feresa could not write to its data folder.");
      return request(method, params);
    };
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <App />
      </ConnectionContext.Provider>
    ));
    await settle();

    press("KeyN");
    await settle();
    const sent = within(view.getByRole("region", { name: "New session" }));
    const typed = sent.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    fireEvent.input(typed, { target: { value: "Fix the login" } });
    fireEvent.keyDown(typed, { key: "Enter" });
    await settle();
    // The session could not be made: the start page is back with the message and why.
    const page = within(view.getByRole("region", { name: "New session" }));
    const box = page.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    expect(page.getByRole("alert").textContent).toBe("Feresa could not write to its data folder.");
    expect(box.value).toBe("Fix the login");
    fireEvent.keyDown(box, { key: "Escape" });
    expect(view.queryByRole("region", { name: "New session" })).toBeNull();

    // A failed removal keeps the question open and says why inside it.
    fireEvent.click(view.getByRole("button", { name: "More for Lockbox" }));
    fireEvent.click(view.getByRole("menuitem", { name: "Remove project" }));
    const dialog = view.getByRole("dialog", { name: /Lockbox/ });
    fireEvent.click(within(dialog).getByRole("button", { name: "Remove project" }));
    await settle();
    expect(within(dialog).getByRole("alert").textContent).toBe("Feresa could not write to its data folder.");
    view.getByRole("button", { name: "More for Lockbox" });
  });
  it("a_running_removal_cannot_be_dismissed", async () => {
    const conn = createFakeConnection(fixtures);
    const request = conn.request.bind(conn);
    let release!: () => void;
    conn.request = async (method, params) => {
      if (method === "project.remove") await new Promise<void>((resolve) => (release = resolve));
      return request(method, params);
    };
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <App />
      </ConnectionContext.Provider>
    ));
    await settle();

    fireEvent.click(view.getByRole("button", { name: "More for Lockbox" }));
    fireEvent.click(view.getByRole("menuitem", { name: "Remove project" }));
    const dialog = view.getByRole("dialog", { name: /Lockbox/ });
    const remove = within(dialog).getByRole("button", { name: "Remove project" });
    remove.focus();
    fireEvent.click(remove);
    await settle();
    expect(document.activeElement).toBe(dialog);
    expect(fireEvent.keyDown(dialog, { key: "Tab" })).toBe(false);
    expect(document.activeElement).toBe(dialog);

    // While the request runs, the question stays: its answer, or its failure, is shown in it.
    fireEvent.keyDown(dialog, { key: "Escape" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    fireEvent.pointerDown(dialog.parentElement!);
    expect(view.getByRole("dialog")).toBe(dialog);
    expect(within(dialog).getByRole("button", { name: "Cancel" }).hasAttribute("disabled")).toBe(true);

    release();
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(view.queryByRole("heading", { name: /Lockbox/ })).toBeNull();
  });

  it("the_banner_says_what_went_wrong_and_promises_nothing_once_closed", async () => {
    const conn = createFakeConnection(fixtures);
    const [lastError, setLastError] = createSignal<string | undefined>();
    const view = render(() => (
      <ConnectionContext.Provider value={Object.assign(conn, { lastError })}>
        <App />
      </ConnectionContext.Provider>
    ));
    await settle();

    setLastError("the core on port 51234 did not accept the connection");
    conn.setState("connecting");
    const status = () => view.getByRole("status").textContent;
    expect(status()).toBe("Reconnecting to Feresa's core. The core on port 51234 did not accept the connection.");

    setLastError("the core refused this app: protocol 2 is not spoken here");
    conn.setState("closed");
    expect(status()).toBe("Not connected to Feresa's core. The core refused this app: protocol 2 is not spoken here.");
    expect(status()).not.toMatch(/Reconnecting|again/);

    setLastError(undefined);
    conn.setState("open");
    expect(view.queryByRole("status")).toBeNull();
  });
});

describe("new session", () => {
  const startPage = (view: ReturnType<typeof show>["view"]) => view.queryByRole("region", { name: "New session" });
  const open = async (view: ReturnType<typeof show>["view"], project: string) => {
    fireEvent.click(view.getByRole("button", { name: `New session in ${project}` }));
    await settle();
    return within(startPage(view)!);
  };

  it("the_plus_opens_the_start_page_without_creating_a_session", async () => {
    const { conn, view } = show();
    await settle();
    const page = await open(view, "CanvasAlert");
    page.getByRole("heading", { name: "New session" });
    page.getByText("CanvasAlert", { selector: ".start-project" });
    const box = page.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    expect(box.placeholder).toBe("Type / for commands");
    expect(document.activeElement).toBe(box);
    expect(view.queryByRole("tab")).toBeNull();

    // The draft stays with the project; leaving makes nothing.
    fireEvent.input(box, { target: { value: "Half a thought" } });
    fireEvent.blur(box);
    fireEvent.click(view.getByRole("option", { name: /Snooze from the notification/ }));
    await settle();
    expect(startPage(view)).toBeNull();
    const again = await open(view, "CanvasAlert");
    expect((again.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement).value).toBe("Half a thought");
    fireEvent.keyDown(again.getByRole("textbox", { name: "Message" }), { key: "Escape" });
    expect(startPage(view)).toBeNull();
    expect(called(conn, "session.create")).toHaveLength(0);
    expect(called(conn, "thread.create")).toHaveLength(0);
  });

  it("send_creates_the_session_with_worktree_and_sends_the_message", async () => {
    const { conn, view } = show();
    await settle();
    const page = await open(view, "Feresa");
    fireEvent.click(page.getByRole("button", { name: "Worktree" }));
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Fix the login" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    await settle();
    await settle();

    const [create] = called(conn, "session.create");
    expect(create?.params).toEqual({ project_id: "feresa", worktree: true });
    expect(called(conn, "thread.create")[0]?.params).toMatchObject({ agent: "claude" });
    const [thread] = view.getAllByTestId("chat").map((c) => c.textContent);
    expect(called(conn, "thread.send")).toEqual([
      { method: "thread.send", params: { thread_id: thread, text: "Fix the login", images: [], mentions: [] } },
    ]);
    expect(startPage(view)).toBeNull();
    const selected = view.getAllByRole("option").find((o) => o.getAttribute("aria-selected") === "true");
    expect(selected?.textContent).toMatch(/New session/);
    expect(localStorage.getItem("feresa.newSession.draft.feresa")).toBeNull();
  });

  it("a_failed_first_send_moves_to_the_chat_and_keeps_the_text_there", async () => {
    const { conn, view } = show();
    await settle();
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "thread.send") throw new RpcFailure("internal", "The agent could not start.");
      return request(method, params);
    };
    const page = await open(view, "Feresa");
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Fix the login" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    await settle();
    await settle();

    expect(startPage(view)).toBeNull();
    const [thread] = view.getAllByTestId("chat").map((c) => c.textContent!);
    expect(called(conn, "thread.create")[0]).toBeDefined();
    expect(localStorage.getItem(chatDraftKey(thread!))).toBe("Fix the login");
    expect(returnedTo(chatDraftKey(thread!))?.problem).toBe("The agent could not start.");
    expect(called(conn, "session.create")).toHaveLength(1);
  });

  it("a_failed_first_send_gives_back_its_chips_as_they_showed", async () => {
    const logo = { path: "D:\Repos\Apps\Feresa\docs\logo.svg", thumb: "data:image/png;base64,AAAA" };
    keepFiles("feresa.newSession.draft.feresa", [logo]);
    const { conn, view } = show();
    await settle();
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "thread.send") throw new RpcFailure("internal", "The agent could not start.");
      return request(method, params);
    };
    const page = await open(view, "Feresa");
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Look at this" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    await settle();
    await settle();

    const [thread] = view.getAllByTestId("chat").map((c) => c.textContent!);
    expect(returnedTo(chatDraftKey(thread!))?.files).toEqual([logo]);
  });

  it("a_failed_first_send_in_a_worktree_gives_back_chips_from_the_worktree", async () => {
    const outside = { path: "C:\\Users\\me\\notes.txt" };
    // An untracked screenshot is in the project folder only; the worktree has no copy of it.
    const untracked = { path: "D:\\Repos\\Apps\\Feresa\\shot.png" };
    keepFiles("feresa.newSession.draft.feresa", [{ path: "D:\\Repos\\Apps\\Feresa\\docs\\logo.svg" }, outside, untracked]);
    const { conn, view } = show({ ...fixtures, files: ["docs/logo.svg"] });
    await settle();
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "thread.send") throw new RpcFailure("internal", "The agent could not start.");
      return request(method, params);
    };
    const page = await open(view, "Feresa");
    fireEvent.click(page.getByRole("button", { name: "Worktree" }));
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Look at this" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    await settle();
    await settle();

    const [thread] = view.getAllByTestId("chat").map((c) => c.textContent!);
    const files = returnedTo(chatDraftKey(thread!))?.files ?? [];
    expect(files).toHaveLength(3);
    expect(files[0]?.path).toMatch(/^D:\\Repos\\Apps\\Feresa-worktrees\\fake-session-\d+\\docs\\logo\.svg$/);
    expect(files[1]).toEqual(outside);
    expect(files[2]).toEqual(untracked);
  });

  it("a_worktree_first_send_lost_with_the_connection_waits_then_gives_everything_back_at_once", async () => {
    const chip = { path: "D:\\Repos\\Apps\\Feresa\\docs\\logo.svg" };
    keepFiles("feresa.newSession.draft.feresa", [chip]);
    const { conn, view } = show({ ...fixtures, files: ["docs/logo.svg"] });
    await settle();
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "thread.send") {
        conn.setState("closed");
        throw new NotConnected("the connection to the core dropped");
      }
      if (method === "files.exist" || method === "files.search") return new Promise(() => {});
      return request(method, params);
    };
    const page = await open(view, "Feresa");
    fireEvent.click(page.getByRole("button", { name: "Worktree" }));
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Look at this" } });
    vi.useFakeTimers();
    try {
      fireEvent.click(page.getByRole("button", { name: "Send" }));
      await vi.advanceTimersByTimeAsync(0);
      const reconnecting = "Feresa's core is reconnecting. Send again once it is back.";
      // A send in the gap waits for the core to come back, the stand-in showing the message meanwhile.
      expect(view.getAllByTestId("chat").map((c) => c.textContent)).toEqual([expect.stringMatching(/^starting-/)]);

      await vi.advanceTimersByTimeAsync(10_000);
      const [thread] = view.getAllByTestId("chat").map((c) => c.textContent!);
      const back = returnedTo(chatDraftKey(thread!));
      expect(back?.problem).toBe(reconnecting);
      expect(back?.text).toBe("Look at this");
      expect(back?.files).toEqual([chip]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("a_failed_first_send_in_the_project_folder_gives_back_chips_as_they_were", async () => {
    const chip = { path: "D:/Repos/Apps/Feresa/docs/logo.svg" };
    keepFiles("feresa.newSession.draft.feresa", [chip]);
    const { conn, view } = show({ ...fixtures, files: ["docs/logo.svg"] });
    await settle();
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "thread.send") throw new RpcFailure("internal", "The agent could not start.");
      return request(method, params);
    };
    const page = await open(view, "Feresa");
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Look at this" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    await settle();
    await settle();

    const [thread] = view.getAllByTestId("chat").map((c) => c.textContent!);
    expect(returnedTo(chatDraftKey(thread!))?.files).toEqual([chip]);
  });

  it("send_shows_the_new_session_and_its_chat_at_once_while_the_core_makes_them", async () => {
    const { conn, view } = show();
    await settle();
    const release = hold(conn, "session.create");
    const page = await open(view, "Feresa");
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Fix the login form" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    // On the same frame: no start page, the chat in its place, and the session selected in the sidebar.
    expect(startPage(view)).toBeNull();
    const [standIn] = view.getAllByTestId("chat").map((c) => c.textContent!);
    expect(standIn).toMatch(/^starting-/);
    const selected = view.getAllByRole("option").find((o) => o.getAttribute("aria-selected") === "true");
    expect(selected?.textContent).toMatch(/Fix the login form/);
    expect(view.getByRole("tab", { name: /Fix the login form/ })).toBeTruthy();

    release();
    await settle();
    await settle();
    expect(called(conn, "session.create")).toHaveLength(1);
    const [made] = view.getAllByTestId("chat").map((c) => c.textContent!);
    expect(called(conn, "thread.send").map((c) => c.params)).toEqual([
      { thread_id: made, text: "Fix the login form", images: [], mentions: [] },
    ]);
    // The made session took the stand-in's place: one row, selected.
    const rows = view.getAllByRole("option").filter((o) => o.getAttribute("aria-selected") === "true");
    expect(rows).toHaveLength(1);
    expect(view.queryAllByRole("option").some((o) => o.textContent?.includes("Fix the login form") && o !== rows[0])).toBe(false);
    expect(startPage(view)).toBeNull();
  });

  const refuseLater = (conn: FakeConnection) => {
    const request = conn.request.bind(conn);
    let refuse!: () => void;
    const refused = new Promise<void>((resolve) => (refuse = resolve));
    conn.request = async (method, params) => {
      if (method === "session.create") {
        await refused;
        throw new RpcFailure("internal", "No room on the disk.");
      }
      return request(method, params);
    };
    return refuse;
  };

  it("a_start_that_fails_after_the_owner_moved_on_says_so_and_keeps_the_message_for_the_start_page", async () => {
    const { conn, view } = show();
    await settle();
    const refuse = refuseLater(conn);
    const page = await open(view, "Feresa");
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Fix the login form" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    fireEvent.click(view.getByRole("option", { name: /Lock again after sleep/ }));

    refuse();
    await settle();
    await settle();
    // The owner stays where they went; the start page waits with the message.
    expect(startPage(view)).toBeNull();
    expect(view.getByRole("option", { name: /Lock again after sleep/ }).getAttribute("aria-selected")).toBe("true");
    expect(view.getByRole("alert").textContent).toBe(
      "The new session in Feresa could not be made: No room on the disk. Its message is back on the start page.",
    );
    const again = await open(view, "Feresa");
    expect((again.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement).value).toBe("Fix the login form");
  });

  it("a_start_that_fails_while_another_page_is_in_front_leaves_that_page_alone", async () => {
    const { conn, view } = show();
    await settle();
    const refuse = refuseLater(conn);
    const page = await open(view, "Feresa");
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Fix the login form" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    const other = await open(view, "CanvasAlert");
    fireEvent.input(other.getByRole("textbox", { name: "Message" }), { target: { value: "Snooze for an hour" } });

    refuse();
    await settle();
    await settle();
    const still = within(startPage(view)!);
    still.getByText("CanvasAlert", { selector: ".start-project" });
    expect((still.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement).value).toBe("Snooze for an hour");
    expect(view.getByRole("alert").textContent).toBe(
      "The new session in Feresa could not be made: No room on the disk. Its message is back on the start page.",
    );
    const back = await open(view, "Feresa");
    expect((back.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement).value).toBe("Fix the login form");
  });

  it("a_start_that_fails_while_the_github_page_is_in_front_leaves_it_there", async () => {
    const { conn, view } = show();
    await settle();
    const refuse = refuseLater(conn);
    const page = await open(view, "Feresa");
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Fix the login form" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    fireEvent.click(view.getByRole("button", { name: "GitHub" }));

    refuse();
    await settle();
    await settle();
    expect(startPage(view)).toBeNull();
    view.getByRole("region", { name: "GitHub" });
    expect(view.getByRole("alert").textContent).toMatch(/could not be made: No room on the disk/);
  });

  it("a_start_that_fails_with_its_own_start_page_in_front_over_github_needs_no_notice", async () => {
    const { conn, view } = show();
    await settle();
    const refuse = refuseLater(conn);
    const page = await open(view, "Feresa");
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Fix the login form" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    fireEvent.click(view.getByRole("button", { name: "GitHub" }));
    const again = await open(view, "Feresa");
    fireEvent.input(again.getByRole("textbox", { name: "Message" }), { target: { value: "And the signup form" } });

    refuse();
    await settle();
    await settle();
    const back = within(startPage(view)!);
    expect((back.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement).value).toBe(
      "Fix the login form\n\nAnd the signup form",
    );
    expect(view.getAllByRole("alert").map((a) => a.textContent)).toEqual(["No room on the disk."]);
  });

  it("a_failed_start_puts_its_message_before_what_is_typed_on_the_start_page_since", async () => {
    const { conn, view } = show();
    await settle();
    const refuse = refuseLater(conn);
    const page = await open(view, "Feresa");
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Fix the login form" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    const next = await open(view, "Feresa");
    const box = next.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
    fireEvent.input(box, { target: { value: "And the signup form" } });

    refuse();
    await settle();
    await settle();
    const back = startPage(view)!;
    expect((within(back).getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement).value).toBe(
      "Fix the login form\n\nAnd the signup form",
    );
    expect(within(back).getByRole("alert").textContent).toBe("No room on the disk.");
  });

  it("the_start_page_pickers_carry_to_the_new_chat", async () => {
    localStorage.setItem(
      "feresa.meta.latest",
      JSON.stringify({
        model: "opus",
        effort: "high",
        mode: "default",
        models: [
          { id: "opus", label: "Opus" },
          { id: "sonnet", label: "Sonnet" },
        ],
        efforts: [
          { id: "high", label: "High" },
          { id: "low", label: "Low" },
        ],
        modes: [
          { id: "default", label: "Ask before edits" },
          { id: "plan", label: "Plan" },
        ],
      }),
    );
    const { conn, view } = show();
    await settle();
    const page = await open(view, "Feresa");
    // Context and limits belong to a chat, and there is none yet.
    expect(document.querySelector(".composer-under .meters")).toBeNull();
    fireEvent.click(page.getByRole("button", { name: "Model: Opus High" }));
    fireEvent.click(page.getByRole("menuitemradio", { name: "Sonnet" }));
    page.getByRole("button", { name: "Model: Sonnet High" });
    fireEvent.click(page.getByRole("button", { name: "Mode: Ask before edits" }));
    fireEvent.click(page.getByRole("menuitemradio", { name: "Plan" }));
    page.getByRole("button", { name: "Mode: Plan" });
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Plan it" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    await settle();
    await settle();
    const [thread] = view.getAllByTestId("chat").map((c) => c.textContent);
    expect(
      conn.calls.filter((c) => c.method.startsWith("thread.set_") || c.method === "thread.send").map((c) => c.method),
    ).toEqual(["thread.set_model", "thread.set_mode", "thread.send"]);
    expect(called(conn, "thread.set_model")[0]?.params).toEqual({ thread_id: thread, model: "sonnet", effort: "high" });
    expect(called(conn, "thread.set_mode")[0]?.params).toEqual({ thread_id: thread, mode: "plan" });
  });

  it("the_start_page_shows_the_owners_picks_never_plan_and_sends_what_it_shows", async () => {
    const modes = [
      { id: "auto", label: "Auto" },
      { id: "acceptEdits", label: "Edit without asking" },
      { id: "plan", label: "Plan" },
    ];
    // The last chat seen reported Plan and Opus; the owner never picked anything in this browser.
    localStorage.setItem(
      "feresa.meta.latest",
      JSON.stringify({ model: "opus", effort: "high", mode: "plan", models: [{ id: "opus", label: "Opus" }], efforts: [{ id: "high", label: "High" }], modes }),
    );
    let { conn, view } = show();
    await settle();
    let page = await open(view, "Feresa");
    expect(page.queryByRole("button", { name: "Mode: Plan" })).toBeNull();
    page.getByRole("button", { name: "Mode: Auto" });
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Go" } });
    fireEvent.click(page.getByRole("button", { name: "Send" }));
    await settle();
    await settle();
    expect(called(conn, "thread.set_mode").map((c) => (c.params as { mode: string }).mode)).toEqual(["auto"]);
    expect(called(conn, "thread.set_model").map((c) => (c.params as { model: string }).model)).toEqual(["opus"]);
    cleanup();

    // A pick of the owner's wins over the last chat's report, as it does in the core.
    localStorage.setItem("feresa.meta.picks", JSON.stringify({ model: "opus", effort: "high", mode: "acceptEdits" }));
    ({ conn, view } = show());
    await settle();
    page = await open(view, "Feresa");
    page.getByRole("button", { name: "Mode: Edit without asking" });
  });

  it("the_right_panel_and_its_toggle_go_and_come_back_at_once_with_the_start_page", async () => {
    window.innerWidth = 1440;
    const { view } = show();
    await settle();
    view.getByRole("complementary", { name: "Session details" });
    view.getByRole("button", { name: "Hide right panel" });
    fireEvent.click(view.getByRole("button", { name: "New session in Feresa" }));
    expect(view.queryByRole("complementary", { name: "Session details" })).toBeNull();
    expect(view.queryByRole("button", { name: /right panel/ })).toBeNull();
    fireEvent.keyDown(startPage(view)!, { key: "Escape" });
    const panel = view.getByRole("complementary", { name: "Session details" });
    expect(panel.closest(".motion-edge")?.getAttribute("data-motion")).toBe("open");
  });

  it("the_right_panel_goes_and_comes_back_at_once_with_the_github_page", async () => {
    window.innerWidth = 1440;
    const { view } = show();
    await settle();
    fireEvent.click(view.getByRole("button", { name: "GitHub" }));
    expect(view.queryByRole("complementary", { name: "Session details" })).toBeNull();
    fireEvent.click(view.getByRole("option", { name: /Typing lag under load/ }));
    await settle();
    const panel = view.getByRole("complementary", { name: "Session details" });
    expect(panel.closest(".motion-edge")?.getAttribute("data-motion")).toBe("open");
  });

  it("the_right_panel_still_eases_when_the_owner_hides_and_shows_it_on_a_chat", async () => {
    window.innerWidth = 1440;
    const { view } = show();
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Hide right panel" }));
    const edge = () => view.getByRole("complementary", { name: "Session details" }).closest(".motion-edge");
    expect(edge()?.getAttribute("data-motion")).toBe("closing");
    await waitForElementToBeRemoved(() => view.queryByRole("complementary", { name: "Session details" }));

    // Hidden by the owner, it stays hidden through the start page, and shows by easing in.
    await open(view, "Feresa");
    fireEvent.keyDown(startPage(view)!, { key: "Escape" });
    await settle();
    expect(view.queryByRole("complementary", { name: "Session details" })).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Show right panel" }));
    expect(edge()?.getAttribute("data-motion")).toBe("opening");
    await waitFor(() => expect(edge()?.getAttribute("data-motion")).toBe("open"));

    // A window narrowed past 1,180 px closes it the same way.
    window.innerWidth = 1000;
    window.dispatchEvent(new Event("resize"));
    expect(edge()?.getAttribute("data-motion")).toBe("closing");
    window.innerWidth = 1440;
    window.dispatchEvent(new Event("resize"));
    expect(edge()?.getAttribute("data-motion")).toBe("opening");
  });

  it("a_page_without_the_panel_opened_while_it_closes_ends_the_close_at_once", async () => {
    window.innerWidth = 1440;
    const { view } = show();
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Hide right panel" }));
    expect(view.getByRole("complementary", { name: "Session details" }).closest(".motion-edge")?.getAttribute("data-motion")).toBe(
      "closing",
    );
    fireEvent.click(view.getByRole("button", { name: "New session in Feresa" }));
    expect(view.queryByRole("complementary", { name: "Session details" })).toBeNull();
  });

  it("closing_the_last_tab_takes_the_panel_away_at_once", async () => {
    window.innerWidth = 1440;
    const { view } = show();
    await settle();
    fireEvent.click(view.getByRole("option", { name: /Typing lag under load/ }));
    await settle();
    view.getByRole("complementary", { name: "Session details" });
    press("KeyW");
    expect(view.queryByRole("complementary", { name: "Session details" })).toBeNull();
    view.getByRole("heading", { name: "No chat open" });
  });

  it("nothing_in_the_background_closes_the_start_page_or_what_is_typed_on_it", async () => {
    const { conn, view } = show();
    await settle();
    const page = await open(view, "Feresa");
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Half a thought" } });
    const stillThere = (what: string) => {
      const box = startPage(view) && within(startPage(view)!).queryByRole("textbox", { name: "Message" });
      expect((box as HTMLTextAreaElement | null)?.value, what).toBe("Half a thought");
    };
    const behind = () => view.getAllByRole("option").find((o) => o.getAttribute("aria-selected") === "true")?.textContent;
    const session = (id: string) => fixtures.sessions.find((s) => s.id === id)!;
    expect(behind()).toMatch(/Issue view for GitHub/);

    conn.emit("session.changed", { ...session("snooze"), status: "idle" });
    conn.emit("thread.alert", { thread_id: "snooze-claude", session_id: "snooze", kind: "finished", text: "Done" });
    await settle();
    stillThere("another session finished");
    expect(behind()).toMatch(/Issue view for GitHub/);

    conn.emit("session.changed", { ...session("issue-view"), archived: true });
    await settle();
    stillThere("the session behind was archived");
    expect(behind()).toMatch(/Typing lag under load/);

    conn.emit("session.changed", {
      ...session("toast"),
      id: "made-elsewhere",
      title: "Made elsewhere",
      pinned: true,
      pinned_position: -1,
    });
    await settle();
    stillThere("a new session landed at the top");
    expect(behind()).toMatch(/Typing lag under load/);

    conn.emit("session.removed", { session_id: "typing-lag" });
    await settle();
    stillThere("the session behind was deleted");
    expect(behind()).toMatch(/Made elsewhere/);

    // Leaving stays the owner's, onto the session picked behind the page.
    fireEvent.keyDown(within(startPage(view)!).getByRole("textbox", { name: "Message" }), { key: "Escape" });
    await settle();
    expect(startPage(view)).toBeNull();
    expect(behind()).toMatch(/Made elsewhere/);
  });

  it("adding_a_project_leaves_the_start_page_for_the_project_added", async () => {
    const { view } = show(fixtures, async () => "D:\\Repos\\Apps\\Sona");
    await settle();
    await open(view, "Feresa");
    fireEvent.click(view.getByRole("button", { name: "Add project folder" }));
    await settle();
    await settle();
    expect(startPage(view)).toBeNull();
    view.getByRole("heading", { name: "No sessions in Sona yet" });
  });

  it("the_start_page_keeps_shortcuts_and_toasts_off_the_hidden_tabs", async () => {
    const { conn, view, shown, toast } = show();
    await settle();
    const front = view.getByTestId("chat").textContent!;
    await open(view, "Feresa");
    press("KeyT");
    press("KeyW");
    press("Backquote");
    press("Tab", { key: "Tab" });
    await settle();
    expect(called(conn, "thread.create")).toHaveLength(0);
    expect(called(conn, "thread.close")).toHaveLength(0);
    expect(called(conn, "terminal.create")).toHaveLength(0);
    expect(startPage(view)).not.toBeNull();

    // The chat behind the page is not in front, so its alert still shows.
    const sessionId = fixtures.threads.find((t) => t.id === front)!.session_id;
    conn.emit("thread.alert", { thread_id: front, session_id: sessionId, kind: "finished", text: "Done" });
    await settle();
    expect(shown).toHaveLength(1);

    // Opening a toast's chat brings it out from behind the page.
    toast({ thread_id: front, action: "open" });
    await settle();
    expect(startPage(view)).toBeNull();
    expect(view.getByTestId("chat").textContent).toBe(front);
  });

  it("a_terminal_tab_offers_close_on_right_click", async () => {
    const { conn, view } = show();
    await settle();
    press("Backquote");
    await settle();
    const tab = view.getAllByRole("tab").find((t) => t.textContent?.includes("Terminal"))!;
    fireEvent.contextMenu(tab);
    fireEvent.click(view.getByRole("menuitem", { name: "Close" }));
    await settle();
    expect(called(conn, "terminal.close")).toHaveLength(1);
  });

  it("the_start_page_remembers_agent_and_worktree", async () => {
    const { view } = show();
    await settle();
    let page = await open(view, "Feresa");
    const worktree = () => page.getByRole("button", { name: "Worktree" });
    expect(worktree().getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(page.getByRole("button", { name: /^Model: / }));
    const agents = within(page.getByRole("group", { name: "Agent" }));
    expect(agents.getAllByRole("menuitemradio").map((item) => item.textContent)).toEqual(["Claude", "Codex"]);
    expect(agents.getByRole("menuitemradio", { name: "Codex" }).hasAttribute("disabled")).toBe(true);
    fireEvent.click(agents.getByRole("menuitemradio", { name: "Claude" }));
    expect(localStorage.getItem("feresa.newSession.agent")).toBe("claude");
    fireEvent.click(worktree());
    expect(worktree().getAttribute("aria-pressed")).toBe("true");
    expect(localStorage.getItem("feresa.newSession.worktree")).toBe("true");

    fireEvent.keyDown(page.getByRole("textbox", { name: "Message" }), { key: "Escape" });
    page = await open(view, "CanvasAlert");
    expect(worktree().getAttribute("aria-pressed")).toBe("true");
    expect(page.getByRole("button", { name: /^Model: / }).querySelector(".claude-mark")).not.toBeNull();
  });

  it("the_start_page_has_one_chip_for_the_agent_and_model_then_mode_and_worktree", async () => {
    const { view } = show();
    await settle();
    const page = await open(view, "Feresa");
    const bar = page.getByRole("button", { name: "Attach" }).parentElement!;
    expect([...bar.querySelectorAll(".composer-chip")].map((chip) => chip.getAttribute("aria-label"))).toEqual([
      expect.stringMatching(/^Model: /),
    ]);
    const how = [...bar.closest(".composer-dock")!.querySelectorAll<HTMLElement>(".composer-how button")].map(
      (chip) => chip.getAttribute("aria-label") ?? chip.textContent,
    );
    expect(how).toEqual([expect.stringMatching(/^Mode: /), "Worktree"]);
  });

  it("worktree_chip_is_hidden_for_non_git_projects", async () => {
    localStorage.setItem("feresa.newSession.worktree", "true");
    const seed = {
      ...fixtures,
      projects: fixtures.projects.map((p) => (p.id === "lockbox" ? { ...p, is_git: false } : p)),
    };
    const { conn, view } = show(seed);
    await settle();
    const page = await open(view, "Lockbox");
    expect(page.queryByRole("button", { name: "Worktree" })).toBeNull();
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: "Hello" } });
    fireEvent.keyDown(page.getByRole("textbox", { name: "Message" }), { key: "Enter" });
    await settle();
    expect(called(conn, "session.create").map((c) => c.params)).toEqual([{ project_id: "lockbox" }]);
  });
});

describe("deleting a worktree session", () => {
  const ask = async (view: ReturnType<typeof show>["view"], title: RegExp) => {
    fireEvent.contextMenu(view.getByRole("option", { name: title }));
    fireEvent.click(view.getByRole("menuitem", { name: "Delete session" }));
    await settle();
    return within(view.getByRole("dialog", { name: title }));
  };

  const extra = (name: string, more: Partial<MadeCheck> = {}): MadeCheck => ({
    path: `D:\\Repos\\Apps\\${name}`,
    kind: "worktree",
    uncommitted: 0,
    unbranched: 0,
    ...more,
  });

  it("deleting_a_worktree_session_shows_what_would_be_lost", async () => {
    const check = { path: "D:\\wt\\notify", branch: "notify", uncommitted: 3, unbranched: 0, unpushed: 2, merged: false, branch_kept: false };
    const { conn, view } = show({ ...fixtures, deleteChecks: { toast: check } });
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    expect(called(conn, "session.delete_check")).toHaveLength(1);
    dialog.getByText("3 files not committed");
    dialog.getByText("2 commits not pushed");
    fireEvent.click(dialog.getByRole("button", { name: "Delete anyway" }));
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)).toEqual([
      { session_id: "toast", delete_branch: true, agreed: "check-toast" },
    ]);
    expect(view.queryByRole("option", { name: /Windows toast when done/ })).toBeNull();

    // With nothing to lose the button says what it does and nothing is forced.
    const clean = await ask(view, /Worktree cleanup on delete/);
    expect(clean.queryByText(/not committed|not pushed/)).toBeNull();
    clean.getByRole("checkbox", { name: "Also delete branch issue-9" });
    fireEvent.click(clean.getByRole("button", { name: "Delete session" }));
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)[1]).toEqual({
      session_id: "worktree-cleanup",
      delete_branch: true,
    });
  });

  it("a_branch_that_was_the_owners_stays_and_has_no_tick_box", async () => {
    const check = { path: "D:\wt\notify", branch: "notify", uncommitted: 0, unbranched: 0, unpushed: 1, merged: false, branch_kept: true };
    const { view } = show({ ...fixtures, deleteChecks: { toast: check } });
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    await settle();
    expect(dialog.queryByRole("checkbox")).toBeNull();
    dialog.getByText("Branch notify stays: it was yours before this session.");
  });

  it("a_branch_that_is_gone_is_not_offered_and_its_tick_does_not_count", async () => {
    const check = { path: "D:\\wt\\notify", branch: "", uncommitted: 0, unbranched: 0, unpushed: 0, merged: true, branch_kept: false };
    const { conn, view } = show({ ...fixtures, deleteChecks: { toast: check } });
    const release = hold(conn, "session.delete_check");
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    dialog.getByRole("checkbox", { name: /Also delete branch/ });
    release();
    await settle();
    await settle();
    expect(dialog.queryByRole("checkbox")).toBeNull();
    expect(dialog.queryByText(/Branch .* stays/)).toBeNull();
    fireEvent.click(dialog.getByRole("button", { name: "Delete session" }));
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast" }]);
  });

  it("a_merge_feresa_waits_for_is_named_and_needs_delete_anyway", async () => {
    const check = { path: "D:\\wt\\notify", branch: "notify", uncommitted: 0, unbranched: 0, unpushed: 0, merged: true, branch_kept: false };
    const landings = [{ session_id: "toast", pull: 521, done: 0, total: 0 }];
    const { conn, view } = show({ ...fixtures, deleteChecks: { toast: check }, landings });
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    dialog.getByText("Pull request #521 is not merged yet, and Feresa will not merge it any more");
    fireEvent.click(dialog.getByRole("button", { name: "Delete anyway" }));
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)).toEqual([
      { session_id: "toast", delete_branch: true, agreed: "check-toast" },
    ]);
  });

  it("what_still_runs_after_the_merge_is_named_and_needs_delete_anyway", async () => {
    const { conn, view } = show(fixtures);
    const request = conn.request.bind(conn);
    conn.request = async (name, params) =>
      name === "session.delete_check" ? { id: "check-toast", after_merge: true } : request(name, params);
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    dialog.getByText(/What runs after a merge has not ended/);
    fireEvent.click(dialog.getByRole("button", { name: "Delete anyway" }));
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast", agreed: "check-toast" }]);
  });

  it("commits_found_nowhere_else_are_named_and_need_delete_anyway", async () => {
    const check = { path: "D:\\wt\\notify", branch: "notify", uncommitted: 0, unbranched: 1, unpushed: 0, merged: true, branch_kept: false };
    const { conn, view } = show({ ...fixtures, deleteChecks: { toast: check } });
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    dialog.getByText("1 commit found nowhere else");
    fireEvent.click(dialog.getByRole("button", { name: "Delete anyway" }));
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)).toEqual([
      { session_id: "toast", delete_branch: true, agreed: "check-toast" },
    ]);
  });

  it("a_worktree_git_cannot_read_can_still_be_deleted_and_keeps_its_branch", async () => {
    const { conn, view } = show(fixtures);
    const request = conn.request.bind(conn);
    conn.request = async (name, params) =>
      name === "session.delete_check" ? { unreadable: "Git could not read the worktree." } : request(name, params);
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    await settle();
    dialog.getByText("Git could not read the worktree.");
    expect(dialog.queryByRole("checkbox")).toBeNull();
    fireEvent.click(dialog.getByRole("button", { name: "Delete anyway" }));
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast", force: true }]);
    expect(view.queryByRole("option", { name: /Windows toast when done/ })).toBeNull();
  });

  it("a_check_that_did_not_get_through_is_asked_again_and_never_deletes_unseen", async () => {
    const check = { path: "D:\\wt\\notify", branch: "notify", uncommitted: 3, unbranched: 0, unpushed: 0, merged: true, branch_kept: false };
    const { conn, view } = show({ ...fixtures, deleteChecks: { toast: check } });
    const request = conn.request.bind(conn);
    let dropped = true;
    conn.request = async (name, params) => {
      if (name === "session.delete_check" && dropped) throw new NotConnected("the connection to the core dropped");
      return request(name, params);
    };
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    await settle();
    dialog.getByText(/core is not answering/);
    expect(dialog.queryByRole("button", { name: /^Delete/ })).toBeNull();
    dropped = false;
    fireEvent.click(dialog.getByRole("button", { name: "Check again" }));
    await settle();
    dialog.getByText("3 files not committed");
    dialog.getByRole("button", { name: "Delete anyway" });
  });

  it("a_branch_git_would_not_delete_is_told_once_the_session_is_gone", async () => {
    const { conn, view } = show(fixtures);
    const request = conn.request.bind(conn);
    conn.request = async (name, params) => {
      const answer = await request(name, params);
      return name === "session.delete" ? { ...answer, branch_stays: "Its branch stays." } : answer;
    };
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    fireEvent.click(dialog.getByRole("button", { name: "Delete session" }));
    await settle();
    expect(view.queryByRole("option", { name: /Windows toast when done/ })).toBeNull();
    view.getByText("Its branch stays.");
  });

  it("a_worktree_another_session_works_in_is_said_to_stay", async () => {
    const { conn, view } = show(fixtures);
    const request = conn.request.bind(conn);
    conn.request = async (name, params) =>
      name === "session.delete_check" ? { shared: true } : request(name, params);
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    await settle();
    dialog.getByText("Its chats are removed. Its worktree folder stays: another session works in it.");
    expect(dialog.queryByRole("checkbox")).toBeNull();
    dialog.getByRole("button", { name: "Delete session" });
  });

  it("delete_waits_for_the_check_and_the_size_and_cancel_does_not", async () => {
    const temp = extra("temp", { kind: "temp" });
    const made = { toast: [temp] };
    const { conn, view } = show({ ...fixtures, made, madeSizes: { toast: [{ path: temp.path, bytes: 671_088_640 }] } });
    const checked = hold(conn, "session.delete_check");
    const sized = hold(conn, "session.made_sizes");
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    const button = () => dialog.getByRole("button", { name: "Delete session" }) as HTMLButtonElement;
    const row = dialog.getByRole("listitem");
    expect(row.textContent).toBe("Temp files");
    within(row).getByRole("img", { name: "Counting the size" });
    expect(button().disabled).toBe(true);
    checked();
    await settle();
    await settle();
    within(row).getByRole("img", { name: "Counting the size" });
    expect(button().disabled).toBe(true);
    expect((dialog.getByRole("button", { name: "Cancel" }) as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(button());
    expect(called(conn, "session.delete")).toHaveLength(0);
    sized();
    await settle();
    await settle();
    expect(dialog.getByRole("listitem")).toBe(row);
    within(row).getByRole("img", { name: "640 MB" });
    fireEvent.click(button());
    expect(view.queryByRole("dialog")).toBeNull();
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast", delete_branch: true }]);
  });

  it("a_session_without_temp_files_says_none_and_waits_for_no_size", async () => {
    const { conn, view } = show(fixtures);
    hold(conn, "session.made_sizes");
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    await settle();
    expect(dialog.getByRole("listitem").textContent).toBe("Temp filesNone");
    expect((dialog.getByRole("button", { name: "Delete session" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it.each(["not counted in time", "not answered"])("a_size_%s_keeps_no_session_from_being_deleted", async (why) => {
    const temp = extra("temp", { kind: "temp" });
    const { conn, view } = show({ ...fixtures, made: { toast: [temp] }, madeSizes: { toast: [{ path: temp.path }] } });
    if (why === "not answered") fail(conn, "session.made_sizes", "The core is busy.");
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    await settle();
    expect(dialog.getByRole("listitem").textContent).toBe("Temp filesUnknown");
    fireEvent.click(dialog.getByRole("button", { name: "Delete session" }));
    await settle();
    expect(called(conn, "session.delete")).toHaveLength(1);
  });

  it("a_press_aimed_at_delete_session_does_not_land_on_delete_anyway", async () => {
    const check = { path: "D:\\wt\\notify", branch: "notify", uncommitted: 3, unbranched: 0, unpushed: 0, merged: true, branch_kept: false };
    const { conn, view } = show({ ...fixtures, deleteChecks: { toast: check } });
    const release = hold(conn, "session.delete_check");
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    await new Promise((resolve) => setTimeout(resolve, 350));
    release();
    await settle();
    await settle();
    const anyway = dialog.getByRole("button", { name: "Delete anyway" }) as HTMLButtonElement;
    fireEvent.click(anyway);
    expect(called(conn, "session.delete")).toHaveLength(0);
    await waitFor(() => expect(anyway.disabled).toBe(false));
    fireEvent.click(anyway);
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)).toEqual([
      { session_id: "toast", delete_branch: true, agreed: "check-toast" },
    ]);
  });

  it("unticking_the_branch_right_after_its_warning_leaves_the_button_working", async () => {
    const check = { path: "D:\\wt\\notify", branch: "notify", uncommitted: 0, unbranched: 0, unpushed: 1, merged: false, branch_kept: false };
    const { conn, view } = show({ ...fixtures, deleteChecks: { toast: check } });
    const release = hold(conn, "session.delete_check");
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    await new Promise((resolve) => setTimeout(resolve, 350));
    release();
    await settle();
    await settle();
    fireEvent.click(dialog.getByRole("checkbox"));
    fireEvent.click(dialog.getByRole("button", { name: "Delete session" }));
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast" }]);
  });

  it("the_dialog_and_the_session_go_on_the_click", async () => {
    const { conn, view } = show(fixtures);
    const release = hold(conn, "session.delete");
    await settle();
    fireEvent.click(view.getByRole("option", { name: /Windows toast when done/ }));
    const dialog = await ask(view, /Windows toast when done/);
    fireEvent.click(dialog.getByRole("button", { name: "Delete session" }));
    expect(view.queryByRole("dialog")).toBeNull();
    expect(view.queryByRole("option", { name: /Windows toast when done/ })).toBeNull();
    const next = view.getByRole("option", { selected: true }).textContent;

    release();
    await settle();
    expect(view.queryByRole("option", { name: /Windows toast when done/ })).toBeNull();
    expect(view.getByRole("option", { selected: true }).textContent).toBe(next);
    expect(view.queryByRole("alert")).toBeNull();
  });

  it("a_refused_delete_brings_the_session_back_with_the_reason_and_leaves_the_one_in_front", async () => {
    const { conn, view } = show(fixtures);
    await settle();
    fireEvent.click(view.getByRole("option", { name: /Windows toast when done/ }));
    const dialog = await ask(view, /Windows toast when done/);
    fail(conn, "session.delete", "This worktree has changes that are not committed.");
    const release = hold(conn, "session.delete");
    fireEvent.click(dialog.getByRole("button", { name: "Delete session" }));
    const next = view.getByRole("option", { selected: true }).textContent;
    release();
    await settle();
    view.getByRole("option", { name: /Windows toast when done/ });
    view.getByText(
      "“Windows toast when done” could not be deleted. This worktree has changes that are not committed.",
    );
    expect(view.getByRole("option", { selected: true }).textContent).toBe(next);
  });

  it("two_refused_deletes_are_both_told_until_dismissed", async () => {
    const { conn, view } = show(fixtures);
    await settle();
    fail(conn, "session.delete", "Git is busy.");
    for (const title of [/Windows toast when done/, /Worktree cleanup on delete/]) {
      const dialog = await ask(view, title);
      fireEvent.click(dialog.getByRole("button", { name: "Delete session" }));
      await settle();
    }
    fireEvent.contextMenu(view.getByRole("option", { name: /Windows toast when done/ }));
    fireEvent.click(view.getByRole("menuitem", { name: /^(Pin|Unpin)/ }));
    await settle();
    expect(view.getByRole("alert").textContent).toBe(
      "“Windows toast when done” could not be deleted. Git is busy.\n“Worktree cleanup on delete” could not be deleted. Git is busy.",
    );
    fireEvent.click(view.getByRole("button", { name: "Dismiss" }));
    expect(view.queryByRole("alert")).toBeNull();
  });

  it("the_tick_does_not_delete_a_branch_that_stays", async () => {
    const check = { path: "D:\\wt\\notify", branch: "notify", uncommitted: 0, unbranched: 0, unpushed: 1, merged: false, branch_kept: true };
    const { conn, view } = show({ ...fixtures, deleteChecks: { toast: check } });
    const release = hold(conn, "session.delete_check");
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    dialog.getByRole("checkbox", { name: /Also delete branch/ });
    release();
    await settle();
    await settle();
    dialog.getByText("Branch notify stays: it was yours before this session.");
    expect(dialog.queryByText("Branch notify not merged")).toBeNull();
    fireEvent.click(dialog.getByRole("button", { name: "Delete session" }));
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast" }]);
  });

  it("what_the_session_made_is_listed_and_its_sizes_come_later", async () => {
    const temp = extra("temp", { kind: "temp" });
    const made = { toast: [extra("feresa-core"), extra("feresa-old", { stays: "it is locked, or a program works in it" }), temp] };
    const madeSizes = {
      toast: [
        { path: extra("feresa-core").path, bytes: 9_771_050_598 },
        { path: extra("feresa-old").path, bytes: 1024 },
        { path: temp.path, bytes: 671_088_640 },
      ],
    };
    const { conn, view } = show({ ...fixtures, made, madeSizes });
    const release = hold(conn, "session.made_sizes");
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    await settle();
    const rows = () => dialog.getAllByRole("listitem").map((row) => row.textContent);
    expect(rows()).toEqual(["Temp files", "feresa-core", "feresa-old stays: it is locked, or a program works in it"]);
    expect(dialog.queryAllByRole("checkbox")).toHaveLength(1);
    release();
    await settle();
    await settle();
    expect(rows()).toEqual([
      "Temp files640 MB",
      "feresa-core9.1 GB",
      "feresa-old stays: it is locked, or a program works in it",
    ]);
    fireEvent.click(dialog.getByRole("button", { name: "Delete session" }));
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast", delete_branch: true }]);
  });

  it("unsaved_work_in_what_it_made_needs_delete_anyway_also_in_the_projects_folder", async () => {
    const made = { "lock-after-sleep": [extra("lockbox-try", { uncommitted: 2, unbranched: 1 })] };
    const { conn, view } = show({ ...fixtures, made });
    await settle();
    const dialog = await ask(view, /Lock again after sleep/);
    dialog.getByText(/The folder and its files stay/);
    dialog.getByText("2 files not committed, 1 commit found nowhere else");
    expect(dialog.queryByRole("checkbox")).toBeNull();
    fireEvent.click(dialog.getByRole("button", { name: "Delete anyway" }));
    await settle();
    expect(called(conn, "session.delete").map((c) => c.params)).toEqual([
      { session_id: "lock-after-sleep", agreed: "check-lock-after-sleep" },
    ]);
  });

  it("removing_a_project_names_the_unsaved_work_in_its_sessions_temp_files", async () => {
    const stays = extra("held", { stays: "it is locked, or a program works in it" });
    const projectTemps = { lockbox: [extra("scratch", { unbranched: 1 }), stays] };
    const session = fixtures.sessions.find((it) => it.project_id === "lockbox")!;
    const landings = [{ session_id: session.id, pull: 7, done: 0, total: 0 }];
    const { conn, view } = show({ ...fixtures, projectTemps, landings });
    await settle();
    fireEvent.click(view.getByRole("button", { name: "More for Lockbox" }));
    fireEvent.click(view.getByRole("menuitem", { name: "Remove project" }));
    await settle();
    const dialog = within(view.getByRole("dialog", { name: /Lockbox/ }));
    expect(dialog.getAllByRole("listitem").map((row) => row.textContent)).toEqual([
      "Pull request #7 is not merged yet, and Feresa will not merge it any more",
      "scratch1 commit found nowhere else",
      `${stays.path} stays: it is locked, or a program works in it`,
    ]);
    fireEvent.click(dialog.getByRole("button", { name: "Remove anyway" }));
    await settle();
    expect(called(conn, "project.remove").map((c) => c.params)).toEqual([{ project_id: "lockbox", agreed: "check-lockbox" }]);
    expect(view.queryByRole("dialog")).toBeNull();
  });

  it("folders_that_stay_are_told_once_the_session_is_gone", async () => {
    const { conn, view } = show(fixtures);
    const request = conn.request.bind(conn);
    conn.request = async (name, params) => {
      const answer = await request(name, params);
      return name === "session.delete" ? { ...answer, folders_stay: "Still there: x." } : answer;
    };
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    fireEvent.click(dialog.getByRole("button", { name: "Delete session" }));
    await settle();
    view.getByText("Still there: x.");
  });

  it("the_sidebars_bin_opens_the_same_dialog", async () => {
    const sessions = fixtures.sessions.map((s) => (s.id === "toast" ? { ...s, safe_to_remove: true } : s));
    const { conn, view } = show({ ...fixtures, sessions });
    await settle();
    fireEvent.click(view.getByRole("img", { name: "Safe to remove" }));
    await settle();
    within(view.getByRole("dialog", { name: /Windows toast when done/ })).getByRole("button", { name: "Delete session" });
    expect(called(conn, "session.delete")).toHaveLength(0);
  });

  it("the_branch_tick_box_starts_on", async () => {
    const check = { path: "D:\\wt\\notify", branch: "notify", uncommitted: 0, unbranched: 0, unpushed: 1, merged: true, branch_kept: false };
    const { view } = show({ ...fixtures, deleteChecks: { toast: check } });
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    const tick = dialog.getByRole("checkbox", { name: "Also delete branch notify" }) as HTMLInputElement;
    expect(tick.checked).toBe(true);
    dialog.getByText("1 commit not pushed");
    // Deleting the branch would lose the commit nobody else has.
    dialog.getByRole("button", { name: "Delete anyway" });
    fireEvent.click(tick);
    dialog.getByRole("button", { name: "Delete session" });
  });

  it("an_unmerged_branch_is_named_as_a_loss_when_it_would_be_deleted", async () => {
    const check = { path: "D:\\wt\\notify", branch: "notify", uncommitted: 0, unbranched: 0, unpushed: 0, merged: false, branch_kept: false };
    const { view } = show({ ...fixtures, deleteChecks: { toast: check } });
    await settle();
    const dialog = await ask(view, /Windows toast when done/);
    dialog.getByText("Branch notify not merged");
    fireEvent.click(dialog.getByRole("checkbox", { name: "Also delete branch notify" }));
    expect(dialog.queryByText("Branch notify not merged")).toBeNull();
  });
});

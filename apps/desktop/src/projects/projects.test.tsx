import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { App } from "../App";
import { settle, stubLayout } from "../chat/testing";
import { type Connection, ConnectionContext } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { withChats } from "../dev/chats";
import { createFakeDisk } from "../dev/fakeDisk";
import { fixtures } from "../dev/fixtures";
import { startDraftKey } from "../flows/StartPage";
import { reorder } from "../state/order";

beforeAll(stubLayout);
beforeEach(() => localStorage.clear());
afterEach(cleanup);

type Seed = Parameters<typeof createFakeConnection>[0];

const seeded = () => withChats(structuredClone(fixtures) as Seed);
/** The chats' place is there, with nothing in it. */
const emptied = (): Seed => {
  const seed = seeded();
  return { ...seed, sessions: seed.sessions.filter((s) => s.project_id !== "chats") };
};

async function show(seed: Seed) {
  const conn = createFakeConnection(seed);
  const view = render(() => (
    <ConnectionContext.Provider value={conn as Connection}>
      <App disk={createFakeDisk()} />
    </ConnectionContext.Provider>
  ));
  await settle();
  await settle();
  const sidebar = within(view.getByRole("navigation", { name: "Sessions" }));
  const sent = (method: string) => conn.calls.filter((call) => call.method === method).map((call) => call.params);
  const folders = () => sidebar.getAllByRole("heading").map((heading) => heading.textContent!.replace(/[\s\d]+$/, "").trim());
  const open = async (title: RegExp) => {
    fireEvent.click(sidebar.getByRole("option", { name: title }));
    await settle();
    await settle();
  };
  return { conn, view, sidebar, sent, folders, open };
}

/** The chat with the open card, and the card. */
async function showCard(change?: (conn: FakeConnection) => void) {
  const shown = await show(seeded());
  change?.(shown.conn);
  await shown.open(/A study timer for two/);
  const card = () => within(shown.view.getByRole("group", { name: "Make this a project" }));
  const name = () => card().getByRole("textbox", { name: "Name" }) as HTMLInputElement;
  const press = async (label: string) => {
    fireEvent.click(card().getByRole("button", { name: label }));
    await settle();
    await settle();
  };
  return { ...shown, card, name, press };
}

describe("the chats without a project", () => {
  it("stand among the projects while there are any, and nowhere once the last is gone", async () => {
    const { conn, folders, sidebar } = await show(seeded());
    expect(folders()).toEqual(["Pinned", "Feresa", "Chats", "CanvasAlert", "Lockbox"]);
    expect(sidebar.getByRole("option", { name: /Why photos zip badly/ }).textContent).toContain("No project");
    expect(sidebar.queryByRole("button", { name: "More for Chats" })).toBeNull();
    sidebar.getByRole("button", { name: "More for Feresa" });

    conn.emit("session.removed", { session_id: "chat-timer" });
    await settle();
    expect(folders()).toContain("Chats");
    conn.emit("session.removed", { session_id: "chat-zip" });
    await settle();
    expect(folders()).toEqual(["Pinned", "Feresa", "CanvasAlert", "Lockbox"]);
  });

  it("leave another session in front when the last one goes, not an empty page of their own", async () => {
    const seed = seeded();
    const { conn, view, open } = await show({ ...seed, sessions: seed.sessions.filter((s) => s.id !== "chat-timer") });
    await open(/Why photos zip badly/);
    conn.emit("session.removed", { session_id: "chat-zip" });
    await settle();
    expect(view.queryByText(/No sessions in Chats/)).toBeNull();
    expect(view.getAllByRole("option", { selected: true })).toHaveLength(1);
  });

  it("keep their place while the projects around it move", async () => {
    const { conn, sidebar, sent, folders } = await show(emptied());
    expect(folders()).toEqual(["Pinned", "Feresa", "CanvasAlert", "Lockbox"]);
    fireEvent.keyDown(sidebar.getByRole("button", { name: /^Lockbox/ }), { key: "ArrowUp", altKey: true });
    await settle();
    expect(folders()).toEqual(["Pinned", "Feresa", "Lockbox", "CanvasAlert"]);
    const [{ project_ids }] = sent("project.reorder") as [{ project_ids: string[] }];
    expect(project_ids).toEqual(["feresa", "lockbox", "canvasalert"]);
    expect(reorder(seeded().projects, project_ids).find((p) => p.id === "chats")!.position).toBe(0.5);

    await conn.request("session.create", { project_id: "chats" });
    await settle();
    expect(folders()).toEqual(["Pinned", "Feresa", "Chats", "Lockbox", "CanvasAlert"]);
  });

  it("start from the telescope, which makes their place the first time", async () => {
    const { conn, view, sidebar, sent, folders } = await show(structuredClone(fixtures) as Seed);
    const telescope = sidebar.getByRole("button", { name: "New chat" });
    expect(telescope.getAttribute("aria-current")).toBeNull();
    fireEvent.click(telescope);
    await settle();
    await settle();
    expect(sent("project.chats")).toHaveLength(1);
    const page = within(view.getByRole("region", { name: "New chat" }));
    page.getByRole("heading", { name: "New chat" });
    page.getByText("No project");
    expect(page.queryByRole("button", { name: /Worktree/ })).toBeNull();
    expect(telescope.getAttribute("aria-current")).toBe("page");
    expect(folders()).not.toContain("Chats");

    const box = page.getByRole("textbox") as HTMLTextAreaElement;
    expect(box.placeholder).toBe("Ask anything, or talk an idea through");
    fireEvent.input(box, { target: { value: "Why is the sky blue?" } });
    fireEvent.keyDown(box, { key: "Enter" });
    await settle();
    await settle();
    const chats = (await conn.request("project.list", {})).find((p) => p.chats)!;
    expect(sent("session.create")).toEqual([expect.objectContaining({ project_id: chats.id })]);
    expect(folders()).toContain("Chats");
  });

  it("have ctrl+n start another chat with one in front, and a session elsewhere", async () => {
    const { view, open } = await show(seeded());
    const ctrlN = () => fireEvent.keyDown(window, { code: "KeyN", key: "n", ctrlKey: true });
    await open(/Why photos zip badly/);
    ctrlN();
    await settle();
    view.getByRole("region", { name: "New chat" });
    await open(/Lock again after sleep/);
    ctrlN();
    await settle();
    view.getByRole("region", { name: "New session" });
  });

  it("are not among the projects on the GitHub page", async () => {
    const { view, sidebar, open } = await show(seeded());
    await open(/Why photos zip badly/);
    fireEvent.click(sidebar.getByRole("button", { name: "GitHub" }));
    await settle();
    fireEvent.click(view.getByRole("button", { name: /CanvasAlert/, expanded: false }));
    await settle();
    const names = view.getAllByRole("menuitemradio").map((item) => item.textContent);
    expect(names.some((name) => name?.includes("Lockbox"))).toBe(true);
    expect(names.some((name) => name?.includes("Chats"))).toBe(false);
  });

  it("are not what the GitHub page opens on, also with no repository anywhere", async () => {
    const seed = seeded();
    const projects = [...seed.projects].reverse().map((p) => ({ ...p, github: undefined }));
    expect(projects[0]!.chats).toBe(true);
    const { view, sidebar } = await show({ ...seed, projects });
    fireEvent.click(sidebar.getByRole("button", { name: "GitHub" }));
    await settle();
    view.getByRole("button", { name: /Lockbox/, expanded: false });
  });

  it("say what goes with one that is deleted", async () => {
    const { view, sidebar } = await show(seeded());
    fireEvent.contextMenu(sidebar.getByRole("option", { name: /A study timer for two/ }));
    expect(view.queryByRole("menuitem", { name: "Move to…" })).toBeNull();
    fireEvent.click(view.getByRole("menuitem", { name: "Delete session" }));
    await settle();
    await settle();
    const dialog = within(view.getByRole("dialog"));
    dialog.getByText("Its chats and its own folder are removed.");
    dialog.getByText("This chat's files");
    dialog.getByText("3 files kept nowhere else");
    dialog.getByRole("button", { name: "Delete anyway" });
  });
});

describe("a chat's project card", () => {
  it("makes the project as the owner set it, and opens its start page with the plan", async () => {
    const { view, card, name, press, sent, sidebar } = await showCard();
    expect(name().value).toBe("Tandem");
    card().getByText("plan.md");
    card().getByText("sketches");
    const git = card().getByRole("checkbox", { name: "Make it a git repository" }) as HTMLInputElement;
    expect(git.checked).toBe(false);
    fireEvent.input(name(), { target: { value: "Tandem Timer" } });
    fireEvent.click(git);
    await press("Create project");
    expect(sent("project.create")).toEqual([
      { proposal_id: "tandem", name: "Tandem Timer", parent: "D:\\Repos\\Apps", git: true },
    ]);
    const page = within(view.getByRole("region", { name: "New session" }));
    page.getByText("Tandem Timer");
    expect((page.getByRole("textbox") as HTMLTextAreaElement).value).toMatch(/^Build the first version of Tandem/);
    expect(sent("session.create")).toEqual([]);
    const row = sidebar.getByRole("option", { name: /A study timer for two/ });
    expect(row.textContent).toContain("Became Tandem Timer");
    within(row).getByRole("img", { name: "Safe to remove" });

    fireEvent.click(row);
    await settle();
    view.getByText("Created in D:\\Repos\\Apps\\Tandem Timer");
    expect(view.queryByRole("button", { name: "Make it a project" })).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Open" }));
    await settle();
    view.getByRole("region", { name: "New session" });
  });

  it("keeps the plan for the start page when the owner has gone elsewhere meanwhile", async () => {
    let release = () => {};
    const { view, card, open, conn } = await showCard((conn) => {
      const request = conn.request.bind(conn);
      conn.request = async (method, params) => {
        if (method === "project.create") await new Promise<void>((resolve) => (release = resolve));
        return request(method, params);
      };
    });
    fireEvent.click(card().getByRole("button", { name: "Create project" }));
    await settle();
    await open(/Lock again after sleep/);
    release();
    await settle();
    await settle();
    expect(view.queryByRole("region", { name: "New session" })).toBeNull();
    const made = (await conn.request("project.list", {})).find((p) => p.name === "Tandem")!;
    expect(localStorage.getItem(startDraftKey(made.id))).toMatch(/^Build the first version/);
  });

  it("says why it could not be made and keeps what was typed", async () => {
    const { card, name, press, view } = await showCard();
    fireEvent.input(name(), { target: { value: "Feresa" } });
    await press("Create project");
    expect(card().getByRole("alert").textContent).toBe("There is already a folder D:\\Repos\\Apps\\Feresa. Pick another name.");
    expect(name().value).toBe("Feresa");
    expect(view.queryByRole("region", { name: "New session" })).toBeNull();
    fireEvent.input(name(), { target: { value: " " } });
    expect((card().getByRole("button", { name: "Create project" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("goes quiet on Not yet", async () => {
    const { press, sent, view } = await showCard();
    await press("Not yet");
    expect(sent("project.dismiss")).toEqual([{ proposal_id: "tandem" }]);
    expect(view.queryByRole("group", { name: "Make this a project" })).toBeNull();
    view.getByText("Not yet. Ask Claude or press Make it a project when you are ready.");
  });

  it("reads the files again once Claude's turn ends", async () => {
    const { conn, sent } = await showCard();
    const reads = () => sent("project.proposal").length;
    const before = reads();
    conn.emit("thread.event", { thread_id: "chat-timer-1", seq: 1, event: { type: "status", status: "running" } });
    await settle();
    await settle();
    expect(reads()).toBe(before);
    conn.emit("thread.event", { thread_id: "chat-timer-1", seq: 2, event: { type: "status", status: "idle" } });
    await settle();
    await settle();
    expect(reads()).toBe(before + 1);
  });
});

describe("the button that makes a chat a project", () => {
  it("asks Claude in that chat, and only in a chat without a project", async () => {
    const { view, sent, open } = await show(seeded());
    await open(/Lock again after sleep/);
    expect(view.queryByRole("button", { name: "Make it a project" })).toBeNull();
    await open(/Why photos zip badly/);
    fireEvent.click(view.getByRole("button", { name: "Make it a project" }));
    await settle();
    expect(sent("thread.send")).toEqual([
      { thread_id: "chat-zip-1", text: "Make this a project.", images: [], mentions: [] },
    ]);
  });

  it("shows the card that is there already, and asks again once that is closed", async () => {
    const { view, sent, press } = await showCard();
    const button = view.getByRole("button", { name: "Make it a project" });
    fireEvent.click(button);
    await settle();
    expect(sent("thread.send")).toEqual([]);
    await press("Not yet");
    fireEvent.click(button);
    await settle();
    expect(sent("thread.send")).toHaveLength(1);
  });
});

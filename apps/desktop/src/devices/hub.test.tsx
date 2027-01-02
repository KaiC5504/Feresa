import { cleanup, fireEvent, screen, within } from "@solidjs/testing-library";
import { createRoot } from "solid-js";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { settle, stubLayout } from "../chat/testing";
import { NotConnected, RpcFailure } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { createFakeAfar, type FakeAfar } from "../dev/afar";
import { fixtures } from "../dev/fixtures";
import { withSkill } from "../dev/skill";
import type { Devices } from "../protocol/Devices";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { SessionDeleteParams } from "../protocol/SessionDeleteParams";
import type { WorktreeCheck } from "../protocol/WorktreeCheck";
import type { AppShell } from "../shell/host";
import { createHub } from "./hub";
import { called, card, LAPTOP, moveOf, open, type Seed } from "./testing";

// It needs a canvas, which jsdom lacks, and its code can arrive while a test still runs.
vi.mock("../terminal/TerminalView", () => ({ TerminalView: () => null }));

const KEPT = `feresa.afar.${LAPTOP}`;
const ICONS = `feresa.afarIcons.${LAPTOP}`;
const TITLE = "Offline notes on the train";

const devices = (online: boolean, paired = true): Devices => ({
  id: "0a1b".repeat(16),
  name: "PC",
  kind: "desktop",
  linked: true,
  addresses: [],
  devices: paired ? [{ id: LAPTOP, name: "Laptop", kind: "laptop", online }] : [],
});

const rows = () => screen.getAllByRole("option");
const row = (title: string) => rows().find((it) => it.textContent?.includes(title));
const inPart = (name: string) =>
  within(screen.getByRole("listbox", { name: new RegExp(`^${name}`) }))
    .getAllByRole("option")
    .map((it) => it.querySelector(".sidebar-row-title")?.textContent);

async function withLaptop(laptop: FakeAfar = createFakeAfar(), online = true, { shell, ...seed }: Partial<Seed> & { shell?: Partial<AppShell> } = {}) {
  const opened = await open({ devices: devices(online), ...seed }, "toast", shell, undefined, () => laptop);
  await settle();
  return { ...opened, laptop };
}

async function turn(conn: FakeConnection, online: boolean) {
  conn.emit("devices.changed", devices(online));
  await settle();
  await settle();
}

beforeAll(stubLayout);
beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("the sessions of another device", () => {
  it("stand in the device's own part, each with its project, and only this PC's projects are folders", async () => {
    await withLaptop();
    expect(inPart("Laptop")).toEqual([TITLE, "Tidy the settings page", "Pack list"]);
    expect(inPart("Feresa")).not.toContain(TITLE);
    expect(row(TITLE)?.querySelector(".sidebar-row-place")?.textContent).toMatch(/^Feresa offline-notes/);
    expect(row("Pack list")?.querySelector(".sidebar-row-place")?.textContent).toMatch(/^Trip notes main/);
    expect(screen.queryByRole("button", { name: /^Trip notes/ })).toBeNull();
    expect([...document.querySelectorAll(".sidebar-project .sidebar-section-name")].at(-1)?.textContent).toBe("Laptop");
  });

  it("with no project stand there as chats, and a new one starts only here", async () => {
    const laptop = createFakeAfar();
    const chats = await laptop.request("project.chats", {});
    await laptop.request("session.create", { project_id: chats.id, title: "Names for a boat" });
    const { conn, view } = await withLaptop(laptop);
    expect(inPart("Laptop")).toContain("Names for a boat");
    expect(row("Names for a boat")?.querySelector(".sidebar-row-place")?.textContent?.trim()).toBe("Chats");
    expect(screen.queryByRole("button", { name: /^Chats/ })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "New session on Laptop" }));
    expect(screen.getAllByRole("menuitem").map((it) => it.textContent)).toEqual(["New session in Feresa", "New session in Trip notes"]);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });

    fireEvent.click(row("Names for a boat")!);
    await settle();
    fireEvent.keyDown(window, { code: "KeyN", key: "n", ctrlKey: true });
    await settle();
    await settle();
    expect(called(conn, "project.chats")).toHaveLength(1);
    const page = within(view.getByRole("region", { name: "New chat" }));
    expect(page.queryByRole("button", { name: /^Device/ })).toBeNull();
    // Both devices' chats are one place now, and the laptop's still stand in its own part.
    expect(inPart("Laptop")).toContain("Names for a boat");
    expect(screen.queryByRole("button", { name: /^Chats/ })).toBeNull();
  });

  it("fold away together, also after a restart", async () => {
    await withLaptop();
    const heading = () => screen.getByRole("button", { name: /^Laptop/ });
    expect(heading().getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(heading());
    await settle();
    expect(heading().getAttribute("aria-expanded")).toBe("false");
    cleanup();
    await withLaptop();
    expect(heading().getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(heading());
    await settle();
    expect(heading().getAttribute("aria-expanded")).toBe("true");
  });

  it("start no new one there while it is off", async () => {
    const { conn } = await withLaptop();
    expect(screen.getByRole("button", { name: "New session on Laptop" })).toBeDefined();
    await turn(conn, false);
    expect(screen.queryByRole("button", { name: "New session on Laptop" })).toBeNull();
  });

  it("are chatted with on their own device", async () => {
    const { conn, laptop, view } = await withLaptop();
    fireEvent.click(row("Tidy the settings page")!);
    await vi.waitFor(() => expect(view.container.textContent).toContain("here on the laptop"));
    const box = screen.getByRole("textbox", { name: "Message" });
    fireEvent.input(box, { target: { value: "Go on" } });
    fireEvent.keyDown(box, { key: "Enter" });
    await settle();
    expect(called(laptop, "thread.send").at(-1)?.params).toMatchObject({ thread_id: "laptop-tidy-chat", text: "Go on" });
    expect(called(conn, "thread.send")).toEqual([]);
    expect(called(conn, "thread.open").map((c) => c.params)).not.toContainEqual(
      expect.objectContaining({ thread_id: "laptop-tidy-chat" }),
    );
    expect(view.container.querySelector(".composer-where")?.textContent).toContain("Laptop");
  });

  it("have their skills approved there, not with what is set up here", async () => {
    const chat = "laptop-tidy-chat";
    const { snapshots, skills } = withSkill(fixtures, "pin");
    const snapshot = await createFakeAfar().request("thread.open", { thread_id: chat });
    const items = [snapshots["toast-claude"]!.items.at(-1)!];
    const laptop = createFakeAfar({
      skills: skills!.map((skill) => ({ ...skill, thread_id: chat })),
      snapshots: { [chat]: { ...snapshot, items, total_items: items.length } },
    });
    const { conn } = await withLaptop(laptop, true, { skillLock: "unset" });
    fireEvent.click(row("Tidy the settings page")!);
    const skill = within(await screen.findByRole("group", { name: "Skill: pdf-tables" }));
    await vi.waitFor(() => skill.getByText("Only the window on that device can do this."));
    skill.getByRole("button", { name: "Reject" });
    expect(skill.queryByRole("button", { name: /approv/i })).toBeNull();
    expect(called(conn, "skill.lock")).toEqual([]);
  });

  it("leave the rings of the right panel to the device the window is on", async () => {
    vi.stubGlobal("innerWidth", 1440);
    const { load } = fixtures;
    const laptop = createFakeAfar({ load: { ...load, cpu: 77, threads: 8, drives: [{ letter: "D", free: 5e9, total: 9e9, low: true }] } });
    const { conn } = await withLaptop(laptop);
    const readout = () => screen.getByRole("group", { name: "PC load" });
    const values = () => [...readout().querySelectorAll(".load-value")].map((it) => it.textContent);
    const drives = () => [...screen.getByRole("tooltip", { hidden: true }).children].slice(2).map((it) => it.firstChild!.textContent);
    const show = async (title: string) => {
      fireEvent.click(row(title)!);
      await vi.waitFor(() => expect(document.querySelector(".composer-where")?.textContent).toContain("Laptop"));
    };
    expect(values()).toEqual(["14%", "41%", "535 GB"]);
    expect(drives()).toEqual(["D: (this session)", "C: (temporary files)"]);

    await show(TITLE);
    expect(values()).toEqual(["14%", "41%", "535 GB"]);
    expect(drives()).toEqual(["D: (this project)", "C: (temporary files)"]);
    conn.emit("load.changed", { ...load, cpu: 21 });
    laptop.emit("load.changed", { ...load, cpu: 78 });
    await settle();
    expect(values()[0]).toBe("21%");

    // Of a project only the laptop has, no folder is here.
    await show("Pack list");
    await vi.waitFor(() => expect(drives()).toEqual(["C: (temporary files)"]));
    expect(values()).toEqual(["21%", "41%", "277 GB"]);
    expect(called(laptop, "load.watch")).toEqual([]);
  });

  it("stay greyed while it is off, and the chat can still be read", async () => {
    const { conn, view } = await withLaptop();
    fireEvent.click(row(TITLE)!);
    await vi.waitFor(() => expect(view.container.textContent).toContain("here on the laptop"));
    await turn(conn, false);
    expect(row(TITLE)?.textContent).toContain("Laptop is off");
    expect(row(TITLE)?.className).toContain("sidebar-row-moved");
    expect(inPart("Laptop")).toContain(TITLE);
    expect(view.container.textContent).toContain("here on the laptop");
    expect(view.container.querySelector(".moved-bar")?.textContent).toContain("Laptop is off");

    // Another chat in between: this one is opened again from what the window kept.
    fireEvent.click(rows().find((it) => !it.textContent?.includes("Laptop is off"))!);
    await settle();
    fireEvent.click(row(TITLE)!);
    await vi.waitFor(() => expect(view.container.textContent).toContain("here on the laptop"));

    await turn(conn, true);
    expect(row(TITLE)?.textContent).not.toContain("Laptop is off");
    expect(view.container.querySelector(".moved-bar")).toBeNull();
  });

  it("are still listed after a restart while it is off, until it is unpaired", async () => {
    const { projects, sessions } = await lists();
    localStorage.setItem(KEPT, JSON.stringify({ projects, sessions }));
    const dial = vi.fn();
    const { conn } = await open({ devices: devices(false) }, "toast", undefined, undefined, dial);
    await settle();
    expect(row(TITLE)?.textContent).toContain("Laptop is off");
    expect(dial).not.toHaveBeenCalled();
    conn.emit("devices.changed", devices(false, false));
    await settle();
    expect(row(TITLE)).toBeUndefined();
    expect(localStorage.getItem(KEPT)).toBeNull();
  });

  it("lend their project's icon to one without an icon here, also after a restart while it is off", async () => {
    const icon = "data:image/png;base64,AAAA";
    const laptop = createFakeAfar();
    const local = createFakeConnection({ ...fixtures, devices: devices(true) });
    const { request } = laptop;
    laptop.request = (async (method, params) => {
      const reply = await request(method, params);
      return method === "project.list" ? (reply as Project[]).map((p) => (p.name === "Feresa" ? { ...p, icon } : p)) : reply;
    }) as typeof request;
    const iconHere = async (conn: FakeConnection, dial: () => FakeAfar) => {
      const { hub, dispose } = createRoot((dispose) => ({ hub: createHub(conn, dial), dispose }));
      await hub.conn.request("project.list", {});
      await settle();
      const found = (await hub.conn.request("project.list", {})).find((p) => p.id === "feresa")?.icon;
      return { found, dispose };
    };
    const first = await iconHere(local, () => laptop);
    expect(first.found).toBe(icon);
    await vi.waitFor(() => expect(localStorage.getItem(ICONS)).toContain(icon), 3_000);
    // The lists are written at every change of a session, so they go without the pictures.
    expect(localStorage.getItem(KEPT)).not.toContain(icon);
    first.dispose();

    const off = createFakeConnection({ ...fixtures, devices: devices(false) });
    const second = await iconHere(off, () => laptop);
    expect(second.found).toBe(icon);
    off.emit("devices.changed", devices(false, false));
    await settle();
    expect(localStorage.getItem(ICONS)).toBeNull();
    second.dispose();
  });

  it("say when Feresa there is too old to run a file", async () => {
    vi.stubGlobal("innerWidth", 1440);
    const laptop = createFakeAfar({ files: ["build.cmd"] });
    const { request } = laptop;
    let knowsRun = false;
    laptop.request = ((method: string, params: { run?: string }) => {
      const { run, ...known } = params;
      return request(method as never, (knowsRun || run === undefined ? params : known) as never);
    }) as typeof request;
    const { conn, view } = await withLaptop(laptop);
    fireEvent.click(row(TITLE)!);
    await settle();
    const tabs = () => screen.getAllByRole("tab").map((tab) => tab.textContent);
    const before = tabs();
    if (view.queryByRole("tree") === null) fireEvent.click(screen.getAllByRole("button", { name: "Files" }).at(-1)!);
    fireEvent.click(await screen.findByRole("button", { name: "Run build.cmd" }));
    await screen.findByText("Could not run build.cmd. Update Feresa on Laptop first.");
    expect(called(laptop, "terminal.close")).toHaveLength(1);
    expect(tabs()).toEqual(before);

    knowsRun = true;
    fireEvent.click(screen.getByRole("button", { name: "Run build.cmd" }));
    await vi.waitFor(() => expect(tabs()).toEqual([...before, "build.cmd"]));
    expect(called(conn, "terminal.create")).toEqual([]);
  });

  it("say when Feresa there has to be updated", async () => {
    const laptop = createFakeAfar();
    laptop.setState("closed");
    const { sessions, projects } = await lists();
    localStorage.setItem(KEPT, JSON.stringify({ projects, sessions }));
    await withLaptop(Object.assign(laptop, { refused: () => true }));
    expect(row(TITLE)?.textContent).toContain("Update Feresa on Laptop");
  });

  it("take the place of what is left here of a session that moved there", async () => {
    const [first, ...rest] = fixtures.sessions;
    const gone: Session = { ...first!, pinned: false, place: { type: "moved", device_id: LAPTOP, device: "Laptop" } };
    const { projects } = await lists();
    const there: Session = { ...gone, project_id: projects[0]!.id, title: "Now on the laptop", place: undefined };
    const laptop = createFakeAfar({ sessions: [there] });
    const { conn } = await withLaptop(laptop, true, { sessions: [gone, ...rest] });
    expect(rows().filter((it) => it.textContent?.includes("Now on the laptop"))).toHaveLength(1);
    expect(row(`Moved to Laptop`)).toBeUndefined();
    await turn(conn, false);
    expect(row("Now on the laptop")).toBeUndefined();
    expect(row(gone.title)?.textContent).toContain("Moved to Laptop");
    expect(inPart("Laptop")).toEqual([gone.title]);
  });

  /** The session "toast", which moved to the laptop and left its files here. */
  async function withMoved(here: Partial<Seed> = {}, afar: Partial<Seed> = {}) {
    const gone: Session = { ...fixtures.sessions.find((it) => it.id === "toast")!, pinned: false, place: { type: "moved", device_id: LAPTOP, device: "Laptop" } };
    const { projects } = await lists();
    const there: Session = { ...gone, project_id: projects[0]!.id, title: "Now on the laptop", place: undefined };
    const sessions = [gone, ...fixtures.sessions.filter((it) => it.id !== "toast")];
    return withLaptop(createFakeAfar({ sessions: [there], ...afar }), true, { ...here, sessions, moves: [moveOf({ type: "done" })] });
  }

  it("say that this PC can be shut down once a session has moved, until the owner goes on in it", async () => {
    const { laptop } = await withMoved();
    fireEvent.click(row("Now on the laptop")!);
    await vi.waitFor(() => expect(card()?.textContent).toMatch(/Running on Laptop/));
    const box = screen.getByRole("textbox", { name: "Message" });
    fireEvent.input(box, { target: { value: "Go on" } });
    fireEvent.keyDown(box, { key: "Enter" });
    await vi.waitFor(() => expect(called(laptop, "thread.send")).toHaveLength(1));
    await vi.waitFor(() => expect(card()).toBeNull());
  });

  it("are deleted with what is left of them here, and the dialog says so", async () => {
    const { conn, laptop } = await withMoved();
    const dialog = await askToDelete("Now on the laptop");
    expect(dialog.textContent).toContain("on Laptop?");
    expect(dialog.textContent).toContain("What is left of it on this device goes too.");
    fireEvent.click(await vi.waitFor(() => enabled(within(dialog).getByRole("button", { name: /^Delete/ }))));
    await vi.waitFor(() => expect(called(conn, "session.delete")).toHaveLength(1));
    expect(called(laptop, "session.delete")).toHaveLength(1);
    await vi.waitFor(() => expect(row("Now on the laptop")).toBeUndefined());
  });

  const MIKA = "C:\\Temp\\feresa-sessions\\f82c\\.tmpW\\mika";
  const unsaved = (path: string, uncommitted: number) => ({
    toast: [
      { path, kind: "worktree" as const, uncommitted, unbranched: 0 },
      { path: path.slice(0, path.indexOf("\\.tmp")), kind: "temp" as const, uncommitted: 0, unbranched: 0 },
    ],
  });

  it("show what deleting them would lose on each device, and one press agrees to both", async () => {
    const { conn, laptop } = await withMoved({ made: unsaved(MIKA, 2) }, { made: unsaved("C:\\Temp\\feresa-sessions\\51aa\\.tmpX\\there", 1) });
    const dialog = await askToDelete("Now on the laptop");
    const button = await vi.waitFor(() => enabled(within(dialog).getByRole("button", { name: "Delete anyway" })));
    const under = (label: string) => within(dialog).getByText(label).nextElementSibling!.textContent;
    expect(under("Lost on this device, saved nowhere else:")).toBe("mika, a repository in its temp files2 files not committed");
    expect(under("Also removed on Laptop, as the session made them:")).toContain("1 file not committed");
    expect(under("Also removed on Laptop, as the session made them:")).not.toContain("mika");
    fireEvent.click(button);
    await vi.waitFor(() => expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast", delete_branch: true, agreed: "check-toast" }]));
    expect(called(laptop, "session.delete")[0]!.params).toMatchObject({ session_id: "toast", agreed: "check-toast" });
  });

  it("are not asked to be deleted anyway when there is nothing to lose here", async () => {
    const { conn } = await withMoved({ made: unsaved(MIKA, 0) });
    const dialog = await askToDelete("Now on the laptop");
    fireEvent.click(await vi.waitFor(() => enabled(within(dialog).getByRole("button", { name: "Delete session" }))));
    await vi.waitFor(() => expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast", delete_branch: true }]));
  });

  const branchOf = (more: Partial<WorktreeCheck>): Partial<Seed> => ({
    deleteChecks: { toast: { path: "C:\\w\\toast", branch: "toast-here", uncommitted: 0, unbranched: 0, unpushed: 0, merged: true, branch_kept: false, ...more } },
  });
  const tickIn = (dialog: HTMLElement) => within(dialog).getByRole<HTMLInputElement>("checkbox");
  const pressed = async (dialog: HTMLElement, name: string | RegExp) =>
    fireEvent.click(await vi.waitFor(() => enabled(within(dialog).getByRole("button", { name }))));

  it("take their branch on both devices along, or on neither", async () => {
    const { conn, laptop } = await withMoved(branchOf({ branch: "toast" }), branchOf({ branch: "toast" }));
    const dialog = await askToDelete("Now on the laptop");
    await vi.waitFor(() => within(dialog).getByLabelText("Also delete branch toast, on this device too"));
    fireEvent.click(tickIn(dialog));
    await pressed(dialog, "Delete session");
    await vi.waitFor(() => expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast" }]));
    expect((called(laptop, "session.delete")[0]!.params as SessionDeleteParams).delete_branch).toBeUndefined();
  });

  it("name the commits only the branch here has, while it is ticked", async () => {
    const { conn } = await withMoved(branchOf({ unpushed: 2, merged: false }), branchOf({ branch: "toast" }));
    const dialog = await askToDelete("Now on the laptop");
    await vi.waitFor(() => within(dialog).getByLabelText("Also delete branch toast, and toast-here on this device"));
    const label = "Lost on this device, saved nowhere else:";
    expect(within(dialog).getByText(label).nextElementSibling!.textContent).toBe("Branch toast-here2 commits found nowhere else");
    fireEvent.click(tickIn(dialog));
    expect(within(dialog).queryByText(label)).toBeNull();
    within(dialog).getByRole("button", { name: "Delete session" });
    fireEvent.click(tickIn(dialog));
    await pressed(dialog, "Delete anyway");
    await vi.waitFor(() => expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast", delete_branch: true, agreed: "check-toast" }]));
  });

  it("say that a branch here which was the owner's stays", async () => {
    const { conn, laptop } = await withMoved(branchOf({ branch_kept: true, unpushed: 2, merged: false }), branchOf({ branch: "toast" }));
    const dialog = await askToDelete("Now on the laptop");
    await vi.waitFor(() => within(dialog).getByText("Branch toast-here stays on this device: it was yours before this session."));
    within(dialog).getByLabelText("Also delete branch toast");
    await pressed(dialog, "Delete session");
    await vi.waitFor(() => expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast" }]));
    expect(called(laptop, "session.delete")[0]!.params).toMatchObject({ delete_branch: true });
  });

  it("name a branch here that is pushed and not merged, apart from what is saved nowhere else", async () => {
    await withMoved(branchOf({ merged: false }), branchOf({ branch: "toast" }));
    const dialog = await askToDelete("Now on the laptop");
    await vi.waitFor(() => within(dialog).getByText("Branch toast-here on this device not merged"));
    expect(within(dialog).queryByText("Lost on this device, saved nowhere else:")).toBeNull();
    within(dialog).getByRole("button", { name: "Delete anyway" });
  });

  it.each([
    [{ shared: true }, "Branch notify and its worktree folder stay on this device: another session works there."],
    [{ unreadable: "Git is broken." }, "Branch notify stays on this device: Git could not read its worktree."],
  ])("say why the branch here stays: %o", async (check, words) => {
    const { conn } = await withMoved({}, branchOf({ branch: "toast" }));
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => (method === "session.delete_check" ? (check as never) : request(method, params));
    const dialog = await askToDelete("Now on the laptop");
    await vi.waitFor(() => within(dialog).getByText(words));
    within(dialog).getByLabelText("Also delete branch toast");
    await pressed(dialog, /^Delete/);
    await vi.waitFor(() => expect(called(conn, "session.delete")).toHaveLength(1));
    expect((called(conn, "session.delete")[0]!.params as SessionDeleteParams).delete_branch).toBeUndefined();
  });

  it("name the commits that turned up on the branch here after the check", async () => {
    const seed = branchOf({});
    const { conn, view } = await withMoved(seed);
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method !== "session.delete") return request(method, params);
      Object.assign(seed.deleteChecks!.toast!, { unpushed: 1, merged: false });
      throw new RpcFailure("conflict", "The branch toast-here is not merged.");
    };
    await pressed(await askToDelete("Now on the laptop"), "Delete session");
    const told = await vi.waitFor(() => view.getByText(/is deleted on Laptop/));
    expect(told.textContent).toContain("\nBranch toast-here: 1 commit found nowhere else\n");
  });

  it("offer the branch here alone when the one on the laptop was the owner's", async () => {
    const { conn, laptop } = await withMoved(branchOf({}), branchOf({ branch: "toast", branch_kept: true }));
    const dialog = await askToDelete("Now on the laptop");
    await vi.waitFor(() => within(dialog).getByLabelText("Also delete branch toast-here on this device"));
    expect(dialog.textContent).toContain("Branch toast stays on Laptop: it was yours before this session.");
    await pressed(dialog, "Delete session");
    await vi.waitFor(() => expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast", delete_branch: true }]));
    expect((called(laptop, "session.delete")[0]!.params as SessionDeleteParams).delete_branch).toBeUndefined();
  });

  it("cannot be deleted while what is left here could not be checked", async () => {
    const { conn, laptop } = await withMoved();
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "session.delete_check") throw new RpcFailure("internal", "The disk is busy.");
      return request(method, params);
    };
    const dialog = await askToDelete("Now on the laptop");
    await vi.waitFor(() => within(dialog).getByRole("button", { name: "Check again" }));
    expect(dialog.textContent).toContain("On this device: The disk is busy.");
    expect(within(dialog).queryByRole("button", { name: /^Delete/ })).toBeNull();
    expect(called(laptop, "session.delete")).toEqual([]);
  });

  it("keep what is here when the laptop goes away before the press", async () => {
    const { conn, laptop, view } = await withMoved();
    const dialog = await askToDelete("Now on the laptop");
    const button = await vi.waitFor(() => enabled(within(dialog).getByRole("button", { name: "Delete session" })));
    await turn(conn, false);
    fireEvent.click(button);
    await vi.waitFor(() => expect(view.container.textContent).toContain("changed since Feresa checked"));
    expect([...called(conn, "session.delete"), ...called(laptop, "session.delete")]).toEqual([]);
  });

  it("are not deleted there by what was agreed to for what is left here", async () => {
    const { conn, laptop, view } = await withMoved();
    await turn(conn, false);
    const dialog = await askToDelete("Windows toast when done");
    const button = await vi.waitFor(() => enabled(within(dialog).getByRole("button", { name: "Delete session" })));
    await turn(conn, true);
    fireEvent.click(button);
    await vi.waitFor(() => expect(view.container.textContent).toContain("changed since Feresa checked"));
    expect([...called(conn, "session.delete"), ...called(laptop, "session.delete")]).toEqual([]);
  });

  it("lose what git cannot read here, and only here, once the owner agrees", async () => {
    const { conn, laptop } = await withMoved();
    const request = conn.request.bind(conn);
    conn.request = async (method, params) =>
      method === "session.delete_check" ? ({ unreadable: "Git could not read the worktree." } as never) : request(method, params);
    const dialog = await askToDelete("Now on the laptop");
    const button = await vi.waitFor(() => enabled(within(dialog).getByRole("button", { name: "Delete anyway" })));
    expect(dialog.textContent).toContain("On this device: Git could not read the worktree.");
    fireEvent.click(button);
    await vi.waitFor(() => expect(called(conn, "session.delete").map((c) => c.params)).toEqual([{ session_id: "toast", force: true }]));
    expect((called(laptop, "session.delete")[0]!.params as { force?: boolean }).force).toBeUndefined();
  });

  it("say why what is here could not go when that is not its work", async () => {
    const { conn, view } = await withMoved({ made: unsaved(MIKA, 2) });
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "session.delete") throw new RpcFailure("unavailable", "The folder could not be deleted.");
      return request(method, params);
    };
    const dialog = await askToDelete("Now on the laptop");
    fireEvent.click(await vi.waitFor(() => enabled(within(dialog).getByRole("button", { name: "Delete anyway" }))));
    const told = await vi.waitFor(() => view.getByText(/is deleted on Laptop/));
    expect(told.textContent).toContain("still here: The folder could not be deleted.");
    expect(told.textContent).not.toContain("mika");
  });

  it("say in plain words what work that turned up after the check keeps here", async () => {
    const made: NonNullable<Seed["made"]> = {};
    const { conn, view } = await withMoved({ made });
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      // Git takes a while to look again, as it does in the core.
      if (method === "session.delete_check" && made.toast !== undefined) await new Promise((done) => setTimeout(done, 20));
      if (method !== "session.delete") return request(method, params);
      Object.assign(made, unsaved(MIKA, 2));
      throw new RpcFailure("conflict", `${MIKA} has work that is not saved.`);
    };
    const dialog = await askToDelete("Now on the laptop");
    fireEvent.click(await vi.waitFor(() => enabled(within(dialog).getByRole("button", { name: "Delete session" }))));
    const told = await vi.waitFor(() => view.getByText(/is deleted on Laptop/));
    expect(told.textContent!.split("\n")).toEqual([
      "“Windows toast when done” is deleted on Laptop. What was left of it on this device is still here, as some of that is saved nowhere else:",
      `mika, a repository in its temp files: 2 files not committed (${MIKA})`,
      "To delete that too, delete the session again where the list says “Moved to Laptop”.",
    ]);
    await vi.waitFor(() => expect(rows().some((it) => it.textContent?.includes("Moved to Laptop"))).toBe(true));
  });

  it("leave their row when what is here of a deleted one has to stay", async () => {
    const { conn, view } = await withMoved();
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "session.delete") throw new RpcFailure("conflict", "2 files are not committed.");
      return request(method, params);
    };
    const dialog = await askToDelete("Now on the laptop");
    fireEvent.click(await vi.waitFor(() => enabled(within(dialog).getByRole("button", { name: /^Delete/ }))));
    await vi.waitFor(() => expect(view.container.textContent).toContain("2 files are not committed."));
    await vi.waitFor(() => expect(rows().some((it) => it.textContent?.includes("Moved to Laptop"))).toBe(true));
  });

  it("tell of their move to this device until it ends there", async () => {
    const { laptop, view } = await withLaptop();
    fireEvent.click(row("Tidy the settings page")!);
    await vi.waitFor(() => expect(view.container.textContent).toContain("here on the laptop"));
    const move = { session_id: "laptop-tidy", device_id: devices(true).id!, device: "PC" };
    laptop.emit("move.changed", moveOf({ type: "sending", sent: 0, total: 0 }, move));
    await vi.waitFor(() => expect(card()?.textContent).toContain("Leave Laptop on"));
    laptop.emit("move.changed", moveOf({ type: "cancelled" }, move));
    await vi.waitFor(() => expect(card()?.textContent).toContain("The session stays on Laptop"));
  });

  it("forget a move that ended while the laptop was away", async () => {
    const { conn, laptop, view } = await withLaptop();
    fireEvent.click(row("Tidy the settings page")!);
    await vi.waitFor(() => expect(view.container.textContent).toContain("here on the laptop"));
    laptop.emit("move.changed", moveOf({ type: "waiting" }, { session_id: "laptop-tidy", device_id: devices(true).id!, device: "PC" }));
    await vi.waitFor(() => expect(card()).not.toBeNull());
    await turn(conn, false);
    await turn(conn, true);
    await vi.waitFor(() => expect(card()).toBeNull());
  });

  it("are never sent a message twice when the connection drops under way", async () => {
    const { laptop, view } = await withLaptop();
    fireEvent.click(row("Tidy the settings page")!);
    await vi.waitFor(() => expect(view.container.textContent).toContain("here on the laptop"));
    const request = laptop.request.bind(laptop);
    let sent = 0;
    laptop.request = async (method, params) => {
      if (method !== "thread.send") return request(method, params);
      sent += 1;
      laptop.setState("closed");
      setTimeout(() => laptop.setState("open"));
      throw new NotConnected("the connection to the core dropped");
    };
    const box = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message" });
    fireEvent.input(box, { target: { value: "Only once" } });
    fireEvent.keyDown(box, { key: "Enter" });
    await vi.waitFor(() => expect(view.container.textContent).toContain("Laptop went away before it answered"));
    await settle();
    expect(sent).toBe(1);
  });

  it("notify with the device's name, and a click opens the session", async () => {
    const notify = vi.fn(async () => {});
    let toast!: Parameters<AppShell["onToast"]>[0];
    const shell: Partial<AppShell> = { notify, onToast: (handler) => ((toast = handler), () => {}), onQuit: () => () => {} };
    const { laptop } = await withLaptop(undefined, true, { shell });
    laptop.emit("thread.alert", { thread_id: "laptop-tidy-chat", session_id: "laptop-tidy", kind: "finished", text: "Done" });
    await settle();
    expect(notify).toHaveBeenCalledWith(expect.objectContaining({ title: "Tidy the settings page · Laptop", body: "Done" }));
    toast({ thread_id: "laptop-tidy-chat", action: "open" });
    await settle();
    expect(row("Tidy the settings page")?.getAttribute("aria-selected")).toBe("true");
  });
});

describe("an issue Claude writes", () => {
  it.each(["this PC", "the laptop"])("is heard as it is written on %s", async (where) => {
    const conn = createFakeConnection({ ...fixtures, devices: devices(true) });
    const laptop = createFakeAfar();
    await createRoot(async (dispose) => {
      const hub = createHub(conn, () => laptop);
      await turn(conn, true);
      const heard = vi.fn();
      hub.conn.on("github.issue_so_far", heard);
      const soFar = { run: "a", title: "The list jumps", body: "" };
      (where === "this PC" ? conn : laptop).emit("github.issue_so_far", soFar);
      await settle();
      expect(heard.mock.calls).toEqual([[soFar]]);
      dispose();
    });
  });
});

async function askToDelete(title: string) {
  fireEvent.contextMenu(row(title)!, { clientX: 5, clientY: 5 });
  fireEvent.click(await vi.waitFor(() => screen.getByRole("menuitem", { name: /^Delete/ })));
  return vi.waitFor(() => screen.getByRole("dialog"));
}

function enabled(button: HTMLElement) {
  expect((button as HTMLButtonElement).disabled).toBe(false);
  return button;
}

/** What a laptop has, for a window that has not reached it yet. */
async function lists() {
  const laptop = createFakeAfar();
  return { projects: await laptop.request("project.list", {}), sessions: await laptop.request("session.list", {}) };
}

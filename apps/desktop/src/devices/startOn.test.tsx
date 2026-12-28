import { cleanup, fireEvent, screen, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { stubLayout } from "../chat/testing";
import { createFakeAfar, type FakeAfar } from "../dev/afar";
import type { Devices } from "../protocol/Devices";
import type { OwnWork } from "../protocol/OwnWork";
import type { Session } from "../protocol/Session";
import { type Look, sourcesFor } from "./startOn";
import { called, LAPTOP, open, type Seed } from "./testing";

const work = (commits = 0, files = 0, has_remote = true): OwnWork => ({ has_remote, commits, files });
const both = (here: OwnWork, there: OwnWork): Look => ({ git: true, here, there, absent: false });

describe("what a session on another device can start from", () => {
  const start = { device: "Laptop", worktree: true, linked: false };
  const labels = (look: Look, how = start) => sourcesFor(look, how).map((it) => it.label);

  it("is GitHub's newest alone while neither copy has work of its own", () => {
    expect(labels(both(work(), work()))).toEqual(["GitHub’s newest"]);
    // Uncommitted files on the laptop stay in its folder, so they are no copy to pick.
    expect(labels(both(work(), work(0, 4)))).toEqual(["GitHub’s newest"]);
  });

  it("names each copy that has some, GitHub's first", () => {
    expect(labels(both(work(2, 3), work(1)))).toEqual([
      "GitHub’s newest",
      "This PC: 2 commits, 3 changed files",
      "Laptop: 1 commit",
    ]);
  });

  it("is the laptop's folder without a worktree", () => {
    const folder = { ...start, worktree: false };
    expect(labels(both(work(), work(0, 4)), folder)).toEqual(["Laptop’s folder"]);
    expect(labels(both(work(0, 1), work()), folder)).toEqual(["Laptop’s folder", "This PC: 1 changed file"]);
  });

  it("is a copy where there is no GitHub", () => {
    expect(labels(both(work(0, 0, false), work(0, 0, false)))).toEqual(["Laptop’s copy", "This PC’s copy"]);
    expect(labels({ git: true, here: work(0, 0, false), absent: true })).toEqual(["This PC’s copy"]);
    expect(labels({ git: false, absent: true })).toEqual(["This PC’s copy"]);
  });

  it("is no question for an issue", () => {
    expect(labels(both(work(2), work(1)), { ...start, linked: true })).toEqual(["GitHub’s newest"]);
  });
});

const paired: Devices = {
  id: "0a1b".repeat(16),
  name: "PC",
  kind: "desktop",
  linked: true,
  addresses: [],
  devices: [
    { id: LAPTOP, name: "Laptop", kind: "laptop", online: true },
    { id: "a91e".repeat(16), name: "Mac mini", kind: "desktop", online: false },
  ],
};

async function startPage(seed: Partial<Seed> = {}, laptop: FakeAfar = createFakeAfar(), project = "Feresa") {
  const opened = await open({ devices: paired, ...seed }, "toast", undefined, undefined, () => laptop);
  await vi.waitFor(() => screen.getByRole("listbox", { name: /^Laptop/ }));
  const here = screen.queryByRole("button", { name: `New session in ${project}` });
  if (here !== null) fireEvent.click(here);
  else await pickThere(project);
  await vi.waitFor(() => screen.getByRole("region", { name: "New session" }));
  return { ...opened, laptop };
}

/** Starts a session in one of the laptop's projects, from its part of the sidebar. */
async function pickThere(project: string) {
  fireEvent.click(screen.getByRole("button", { name: "New session on Laptop" }));
  fireEvent.click(await vi.waitFor(() => screen.getByRole("menuitem", { name: `New session in ${project}` })));
}

const chip = (name: string) => screen.queryByRole("button", { name: new RegExp(`^${name}: `) });
async function pick(name: string, choice: string) {
  fireEvent.click(chip(name)!);
  fireEvent.click(await vi.waitFor(() => screen.getByRole("menuitemradio", { name: choice })));
}
function send(text: string) {
  const box = screen.getByRole("textbox", { name: "Message" });
  fireEvent.input(box, { target: { value: text } });
  fireEvent.keyDown(box, { key: "Enter" });
}

describe("a new session", () => {
  beforeAll(stubLayout);
  beforeEach(() => {
    localStorage.clear();
    localStorage.setItem("feresa.newSession.worktree", "true");
  });
  afterEach(cleanup);

  it("starts on this device until another is picked, and only on one that is on", async () => {
    const { conn, laptop, view } = await startPage();
    expect(chip("Device")?.textContent).toContain("This PC");
    expect(view.container.querySelector(".composer-where")?.textContent).not.toContain("Feresa");
    fireEvent.click(chip("Device")!);
    expect(screen.getByRole<HTMLButtonElement>("menuitemradio", { name: "Mac mini is off" }).disabled).toBe(true);
    fireEvent.click(chip("Device")!);
    send("Do it here");
    await vi.waitFor(() => expect(called(conn, "thread.send")).toHaveLength(1));
    expect(called(laptop, "session.create")).toEqual([]);
  });

  it("starts on the laptop, with no question while both copies are as GitHub has them", async () => {
    const { conn, laptop } = await startPage();
    await pick("Device", "Laptop");
    await vi.waitFor(() => expect(called(laptop, "project.own_work")).toHaveLength(1));
    expect(chip("Starts from")).toBeNull();
    await vi.waitFor(() => {
      if (called(laptop, "session.create").length === 0) send("Do it there");
      expect(called(laptop, "session.create")).toHaveLength(1);
    });
    expect(called(laptop, "session.create")[0]?.params).toMatchObject({ project_id: "laptop-feresa", worktree: true });
    await vi.waitFor(() => expect(called(laptop, "thread.send")).toHaveLength(1));
    expect(called(laptop, "thread.send")[0]?.params).toMatchObject({ text: "Do it there" });
    expect(called(conn, "session.create")).toEqual([]);
    expect(called(conn, "thread.create")).toEqual([]);
  });

  it("starts from the laptop's own commits when that copy is picked", async () => {
    const { laptop } = await startPage({}, createFakeAfar({ ownWork: { "laptop-feresa": work(1) } }));
    await pick("Device", "Laptop");
    await vi.waitFor(() => expect(chip("Starts from")?.textContent).toContain("GitHub’s newest"));
    await pick("Starts from", "Laptop: 1 commit");
    send("Go on from yours");
    await vi.waitFor(() => expect(called(laptop, "thread.send")).toHaveLength(1));
    expect(called(laptop, "session.create_from_own")[0]?.params).toEqual({ project_id: "laptop-feresa" });
  });

  it("keeps the pick while the laptop's sessions change", async () => {
    const { laptop } = await startPage({ ownWork: { feresa: work(1) } });
    await pick("Device", "Laptop");
    await vi.waitFor(() => expect(chip("Starts from")).not.toBeNull());
    await pick("Starts from", "This PC: 1 commit");
    const asked = called(laptop, "project.own_work").length;
    const [some] = (await laptop.request("session.list", {})) as [Session];
    laptop.emit("session.changed", { ...some, title: "Another title" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(chip("Starts from")?.textContent).toContain("This PC: 1 commit");
    expect(called(laptop, "project.own_work")).toHaveLength(asked);
  });

  it("keeps the pick and the folder through a short absence of the laptop", async () => {
    const { conn } = await startPage({ ownWork: { feresa: work(1) } });
    await pick("Device", "Laptop");
    await vi.waitFor(() => expect(chip("Starts from")).not.toBeNull());
    await pick("Starts from", "This PC: 1 commit");
    const online = (on: boolean) => ({ ...paired, devices: paired.devices.map((it) => (it.id === LAPTOP ? { ...it, online: on } : it)) });
    conn.emit("devices.changed", online(false));
    await vi.waitFor(() => expect(chip("Starts from")).toBeNull());
    conn.emit("devices.changed", online(true));
    await vi.waitFor(() => expect(chip("Starts from")?.textContent).toContain("This PC: 1 commit"));
  });

  it("gives the message back when Feresa closes before the laptop has it", async () => {
    const { conn, view } = await startPage({ ownWork: { feresa: work(1) } });
    await pick("Device", "Laptop");
    await vi.waitFor(() => expect(chip("Starts from")).not.toBeNull());
    await pick("Starts from", "This PC: 1 commit");
    send("Do not lose me");
    await vi.waitFor(() => expect(called(conn, "session.move")).toHaveLength(1));
    view.unmount();
    await startPage();
    await vi.waitFor(() => expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message" }).value).toBe("Do not lose me"));
    expect(localStorage.getItem("feresa.unsent")).toBe("{}");
  });

  it("gives the message back when the laptop goes off with the session", async () => {
    const { conn } = await startPage({ ownWork: { feresa: work(1) } });
    await pick("Device", "Laptop");
    await vi.waitFor(() => expect(chip("Starts from")).not.toBeNull());
    await pick("Starts from", "This PC: 1 commit");
    send("Still mine");
    await vi.waitFor(() => expect(called(conn, "session.move")).toHaveLength(1));
    const { session_id } = called(conn, "session.move")[0]!.params as { session_id: string };
    const [made] = (await conn.request("session.list", {})).filter((s) => s.id === session_id) as [Session];
    conn.emit("devices.changed", { ...paired, devices: paired.devices.map((it) => ({ ...it, online: false })) });
    conn.emit("session.changed", { ...made, place: { type: "moved", device_id: LAPTOP, device: "Laptop" } });
    await vi.waitFor(() => expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message" }).value).toBe("Still mine"));
  });

  it("takes this device's copy along by moving there before its first message", async () => {
    const { conn, laptop } = await startPage({ ownWork: { feresa: work(2, 3) } });
    await pick("Device", "Laptop");
    await vi.waitFor(() => expect(chip("Starts from")).not.toBeNull());
    await pick("Starts from", "This PC: 2 commits, 3 changed files");
    send("Take mine");
    await vi.waitFor(() => expect(called(conn, "session.move")).toHaveLength(1));
    expect(called(conn, "session.create")[0]?.params).toMatchObject({ project_id: "feresa", worktree: false });
    const { session_id } = called(conn, "session.move")[0]!.params as { session_id: string };
    expect(called(laptop, "thread.create")).toEqual([]);

    const [made] = (await conn.request("session.list", {})).filter((s) => s.id === session_id) as [Session];
    laptop.emit("session.changed", { ...made, project_id: "laptop-feresa", place: undefined });
    conn.emit("session.changed", { ...made, place: { type: "moved", device_id: LAPTOP, device: "Laptop" } });
    await vi.waitFor(() => expect(called(laptop, "thread.create")).toHaveLength(1));
    expect(called(laptop, "thread.create")[0]?.params).toMatchObject({ session_id });
    expect(called(conn, "thread.create")).toEqual([]);
    // What is left of it here goes, and the laptop's stays.
    await vi.waitFor(() => expect(called(conn, "session.delete")[0]?.params).toEqual({ session_id, delete_branch: true }));
    expect(called(laptop, "session.delete")).toEqual([]);
  });

  it("sends a missing project only after the owner agreed, to the folder shown", async () => {
    const missing = { missing_project: { bytes: 120_000_000, folder: "C:\\Work\\Lockbox" } };
    const { conn, view } = await startPage({ projectChecks: { lockbox: missing } }, undefined, "Lockbox");
    await pick("Device", "Laptop");
    const card = await vi.waitFor(() => view.container.querySelector<HTMLElement>(".start-send") ?? Promise.reject(new Error("no card")));
    expect(card.textContent).toContain("Lockbox is not on Laptop yet");
    expect(card.textContent).toContain("120 MB");
    send("Not yet");
    expect(called(conn, "session.create")).toEqual([]);
    const folder = within(card).getByRole("textbox");
    fireEvent.input(folder, { target: { value: "D:\\Lockbox" } });
    fireEvent.click(within(card).getByRole("button", { name: "Send it along" }));
    send("Now");
    await vi.waitFor(() => expect(called(conn, "session.move")).toHaveLength(1));
    expect(called(conn, "session.move")[0]?.params).toMatchObject({ device_id: LAPTOP, project_folder: "D:\\Lockbox" });
  });

  it("gives the message back on the same device when it cannot get there", async () => {
    const { conn } = await startPage({ ownWork: { feresa: work(1) } });
    await pick("Device", "Laptop");
    await vi.waitFor(() => expect(chip("Starts from")).not.toBeNull());
    await pick("Starts from", "This PC: 1 commit");
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "session.move") throw new Error("Laptop has too little room.");
      return request(method, params);
    };
    send("Take mine");
    await vi.waitFor(() => screen.getByRole("region", { name: "New session" }));
    await vi.waitFor(() => expect(chip("Device")?.textContent).toContain("Laptop"));
    expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message" }).value).toBe("Take mine");
    expect(document.body.textContent).toContain("Laptop has too little room.");
    expect(called(conn, "session.delete")).toHaveLength(1);
  });

  it("starts on the laptop from its part of the sidebar, also in a project both have", async () => {
    await startPage();
    expect(chip("Device")?.textContent).toContain("This PC");
    await pickThere("Feresa");
    await vi.waitFor(() => expect(chip("Device")?.textContent).toContain("Laptop"));
    await pick("Device", "This PC");
    await vi.waitFor(() => expect(chip("Device")?.textContent).toContain("This PC"));
    await pickThere("Feresa");
    await vi.waitFor(() => expect(chip("Device")?.textContent).toContain("Laptop"));
  });

  it.each(["Feresa", "Trip notes"])("shows in the laptop's part while it is made there, in %s", async (project) => {
    const { laptop } = await startPage();
    await pickThere(project);
    await vi.waitFor(() => expect(chip("Device")?.textContent).toContain("Laptop"));
    const request = laptop.request.bind(laptop);
    laptop.request = (method, params) => (method === "session.create" ? new Promise(() => {}) : request(method, params));
    await vi.waitFor(() => {
      send("Add socks");
      const part = screen.getByRole("listbox", { name: /^Laptop/ });
      expect(part.textContent).toContain("Add socks");
    });
  });

  it("starts where the project is, when that is only the laptop", async () => {
    const { laptop } = await startPage({}, undefined, "Trip notes");
    expect(chip("Device")?.textContent).toContain("Laptop");
    await vi.waitFor(() => {
      if (called(laptop, "session.create").length === 0) send("Add socks");
      expect(called(laptop, "session.create")).toHaveLength(1);
    });
    expect(called(laptop, "session.create")[0]?.params).toMatchObject({ project_id: "laptop-notes" });
  });
});

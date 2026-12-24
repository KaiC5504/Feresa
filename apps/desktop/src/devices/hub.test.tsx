import { cleanup, fireEvent, screen, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { settle, stubLayout } from "../chat/testing";
import type { FakeConnection } from "../client/fake";
import { createFakeAfar, type FakeAfar } from "../dev/afar";
import { fixtures } from "../dev/fixtures";
import type { Devices } from "../protocol/Devices";
import type { Session } from "../protocol/Session";
import type { AppShell } from "../shell/host";
import { called, LAPTOP, open } from "./testing";

const KEPT = `feresa.afar.${LAPTOP}`;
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
const inProject = (name: string) =>
  within(screen.getByRole("listbox", { name: new RegExp(`^${name}`) }))
    .getAllByRole("option")
    .map((it) => it.querySelector(".sidebar-row-title")?.textContent);

async function withLaptop(laptop: FakeAfar = createFakeAfar(), online = true, extra: { shell?: Partial<AppShell>; sessions?: Session[] } = {}) {
  const seed = { devices: devices(online), ...(extra.sessions ? { sessions: extra.sessions } : {}) };
  const opened = await open(seed, "toast", extra.shell, undefined, () => laptop);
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
afterEach(cleanup);

describe("the sessions of another device", () => {
  it("are in the same project, each with the device it runs on", async () => {
    await withLaptop();
    expect(inProject("Feresa")).toContain(TITLE);
    expect(row(TITLE)?.textContent).toContain("Laptop");
    expect(row(TITLE)?.textContent).toContain("offline-notes");
    expect(row("Pack list")?.textContent).toContain("Laptop");
    expect(inProject("Trip notes")).toEqual(["Pack list"]);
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

  it("stay greyed while it is off, and the chat can still be read", async () => {
    const { conn, view } = await withLaptop();
    fireEvent.click(row(TITLE)!);
    await vi.waitFor(() => expect(view.container.textContent).toContain("here on the laptop"));
    expect(inProject("Feresa").at(-1)).not.toBe(TITLE);
    await turn(conn, false);
    expect(row(TITLE)?.textContent).toContain("Laptop is off");
    expect(row(TITLE)?.className).toContain("sidebar-row-moved");
    expect(inProject("Feresa").slice(-2)).toContain(TITLE);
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

/** What a laptop has, for a window that has not reached it yet. */
async function lists() {
  const laptop = createFakeAfar();
  return { projects: await laptop.request("project.list", {}), sessions: await laptop.request("session.list", {}) };
}

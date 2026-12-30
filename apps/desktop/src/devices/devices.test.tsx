import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { settle, stubLayout } from "../chat/testing";
import { chatDraftKey } from "../chat/drafts";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import { createFakeDisk } from "../dev/fakeDisk";
import { pickRequest } from "../picker/request";
import type { DeviceUpdateState } from "../protocol/DeviceUpdateState";
import type { Move } from "../protocol/Move";
import type { MovePhase } from "../protocol/MovePhase";
import type { PairedPhone } from "../protocol/PairedPhone";
import type { SessionPlace } from "../protocol/SessionPlace";
import { box, called, card, CHAT, LAPTOP, menuOf, moved, moveOf, open, openDevice, placed, resting, row, sessionAt, SHUT_DOWN, tiles } from "./testing";

// The panel's cards have their own tests and take no part here.
beforeAll(stubLayout);
beforeEach(() => {
  localStorage.clear();
  localStorage.setItem("feresa.panel", "hidden");
});
afterEach(() => {
  vi.useRealTimers();
  cleanup();
});

describe("devices", () => {
  it("each_device_says_its_version_and_how_its_update_goes", async () => {
    const at = (hours: number, minutes: number) => new Date().setHours(hours, minutes, 0, 0);
    const [old, next] = [at(0, 10), at(0, 42)];
    const laptop = { id: LAPTOP, name: "Laptop", kind: "laptop" as const, online: true, built_ms: old };
    const list = (more: object = {}) => ({
      name: "PC",
      kind: "desktop" as const,
      linked: true,
      built_ms: next,
      addresses: [],
      devices: [{ ...laptop, ...more }],
    });
    const { conn, view } = await open({ devices: list() });
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    expect(tiles()).toEqual(["PCThis device", "LaptopOn", "iPhoneSet up"]);
    const version = () => document.querySelector(".device-version")!.textContent;
    await openDevice("PC");
    expect(version()).toBe("Version today, 00:42");
    fireEvent.click(view.getByRole("button", { name: "Close" }));
    await openDevice("Laptop");
    expect(version()).toBe("Version today, 00:10");

    const told = async (state: DeviceUpdateState, online = true) => {
      conn.emit("devices.changed", list({ online, update: { built_ms: next, state } }));
      await settle();
      return document.querySelector(".device-update")!.textContent;
    };
    const idle = { agents: 0, moves: 0, commands: 0, files: 0, screens: 0, arriving: false };
    expect(await told({ type: "off" }, false)).toBe("Gets the version of today, 00:42 once it is on.");
    expect(await told({ type: "sending", sent: 118_000_000, total: 236_000_000 })).toBe(
      "Getting the version of today, 00:42, 118 of 236 MB",
    );
    expect(document.querySelector<HTMLElement>(".device-update-bar i")!.style.width).toBe("50%");
    expect(tiles()[1]).toBe("LaptopUpdating");
    expect(document.querySelector<HTMLElement>(".device-progress i")!.style.width).toBe("50%");
    const there = "The version of today, 00:42 is there and goes in once";
    expect(await told({ type: "waiting", work: idle })).toBe(`${there} it is idle.`);
    expect(await told({ type: "waiting", work: { ...idle, agents: 1 } })).toBe(`${there} 1 agent is done.`);
    expect(await told({ type: "waiting", work: { ...idle, agents: 2, commands: 1 } })).toBe(
      `${there} 2 agents and 1 command are done.`,
    );
    expect(await told({ type: "waiting", work: { ...idle, screens: 1 } })).toBe(`${there} 1 shown screen is done.`);
    expect(await told({ type: "failed", why: "It stopped answering." })).toBe(
      "The version of today, 00:42 could not be sent. It stopped answering.",
    );
    expect(tiles()[1]).toBe("LaptopUpdate not sent");
  });

  it("a_mac_mini_has_a_drawing_of_its_own", async () => {
    const { view } = await open();
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    const drawings = [...document.querySelectorAll<SVGElement>(".device-tile .device-drawing")].map((it) => it.dataset.drawing);
    expect(drawings).toEqual(["desktop", "laptop", "mac_mini", "phone"]);
  });

  it("a_device_that_is_off_says_since_when_behind_its_tile", async () => {
    const { view } = await open();
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    expect(tiles()[2]).toBe("Mac miniOff");
    await openDevice("Mac mini");
    const dialog = within(view.getByRole("dialog", { name: "Mac mini" }));
    dialog.getByText(/^Off · last seen yesterday, /);
    dialog.getByText("Files can go once it is on.");
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(view.queryByRole("dialog")).toBeNull();
    view.getByRole("region", { name: "Devices" });
  });

  it("the_folder_other_devices_commands_run_in_is_picked_here", async () => {
    const { conn, view } = await open({}, undefined, undefined, undefined, undefined, createFakeDisk());
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    await openDevice("PC");
    const says = () => document.querySelector(".device-runs")!.textContent;
    expect(says()).toMatch(/^C:\\.*\\runs$/);
    fireEvent.click(view.getByRole("button", { name: "Change the folder for other devices' commands" }));
    expect(pickRequest()).toMatchObject({ kind: "folder", one: { action: "Use this folder" } });
    pickRequest()!.answer(["D:\\Repos"]);
    await settle();
    expect(called(conn, "device.set_runs_folder").at(-1)?.params).toEqual({ folder: "D:\\Repos" });
    expect(says()).toBe("D:\\Repos\\feresa-runs");
  });

  it("the_card_follows_the_phases", async () => {
    const { conn } = await open({ sessions: resting() });
    expect(card()).toBeNull();
    const at = async (phase: MovePhase, extra: Partial<Move> = {}) => {
      conn.emit("move.changed", moveOf(phase, extra));
      await settle();
      const track = card()!.querySelector<HTMLElement>(".path")!;
      return `${track.style.getPropertyValue("--p")} ${card()!.querySelector(".path-words")!.textContent}`;
    };
    expect(await at({ type: "waiting" })).toBe("0 Moves once the running work is doneSend a message to cancel");
    expect(await at({ type: "closing" })).toBe("0 Closing the chatsLeave this PC on");
    expect(await at({ type: "sending", sent: 84_000_000, total: 120_000_000 })).toBe(
      "0.7 Sending the work84 of 120 MB. Leave this PC on",
    );
    expect(await at({ type: "failed", why: "Laptop went off." })).toBe(
      "0.7 Could not move to LaptopLaptop went off. The session stays here and you can go on.Try again",
    );
    expect(await at({ type: "starting" })).toBe("1 Starting on LaptopLeave this PC on");
    expect(await at({ type: "handing_over" })).toBe("1 Starting on LaptopLeave this PC on");
    expect(await at({ type: "cancelled" })).toBe(
      "1 Move to Laptop cancelledThe session stays here and you can go on.",
    );
    conn.emit("session.changed", sessionAt(moved));
    expect(await at({ type: "done" }, { left_out: ["key.p8", "clip.mp4"] })).toBe(
      "1 Running on Laptop. You can shut this PC down.Not sent: key.p8, clip.mp4",
    );
  });

  it("the_card_says_what_else_the_owner_should_know", async () => {
    const notes = ["Left on Laptop, as it was changed there meanwhile: .env.", "Kept on Laptop: C:\\kept\\.env."];
    const { conn } = await open({ moves: [moveOf({ type: "failed", why: "Laptop went off." })] });
    conn.emit("move.changed", moveOf({ type: "failed", why: "Laptop went off." }, { notes }));
    await settle();
    const lines = [...card()!.querySelectorAll(".path-words p")].map((line) => line.textContent);
    expect(lines).toEqual(["Laptop went off. The session stays here and you can go on.", ...notes]);
  });

  it("shows the card in the chat that asked while it is open", async () => {
    const { conn, view } = await open({}, "issue-view");
    const chat = (id: string) => fireEvent.click(view.getByRole("tab", { name: id }));
    const asked = { session_id: "issue-view", thread_id: "issue-view-codex" };
    conn.emit("move.changed", moveOf({ type: "closing" }, asked));
    await settle();
    expect(card()).toBeNull();
    chat("Codex");
    await vi.waitFor(() => expect(card()).not.toBeNull());
    fireEvent.click(view.getByRole("button", { name: "Close Codex" }));
    await vi.waitFor(() => expect(view.queryByRole("tab", { name: "Codex" })).toBeNull());
    await vi.waitFor(() => expect(card()).not.toBeNull());
  });

  it("done_is_the_only_phase_that_says_shut_down", async () => {
    const { conn } = await open({ sessions: resting() });
    const phases: MovePhase[] = [
      { type: "waiting" },
      { type: "closing" },
      { type: "sending", sent: 120, total: 120 },
      { type: "starting" },
      { type: "handing_over" },
      { type: "failed", why: "Laptop went off." },
      { type: "cancelled" },
    ];
    for (const phase of phases) {
      conn.emit("move.changed", moveOf(phase));
      await settle();
      expect(card()).not.toBeNull();
      expect(document.body.textContent).not.toMatch(SHUT_DOWN);
    }
    conn.emit("session.changed", sessionAt(moved));
    conn.emit("move.changed", moveOf({ type: "done" }));
    await settle();
    expect(document.body.textContent).toMatch(SHUT_DOWN);
  });

  it("never tells the receiving device it can be shut down", async () => {
    const { conn } = await open();
    conn.emit("move.changed", moveOf({ type: "done" }, { arriving: { title: "Windows toast when done", project: "Feresa" } }));
    await settle();
    expect(card()).toBeNull();
    expect(document.body.textContent).not.toMatch(SHUT_DOWN);
  });

  it("puts an ended move away once the owner writes on, and tries a failed one again", async () => {
    const { conn, view } = await open({ moves: [moveOf({ type: "failed", why: "Laptop went off." })] });
    fireEvent.click(view.getByRole("button", { name: "Try again" }));
    await settle();
    expect(called(conn, "session.move").at(-1)?.params).toEqual({ session_id: "toast", device_id: LAPTOP });
    expect(view.queryByRole("dialog")).toBeNull();

    box()!.value = "wait, one more thing";
    fireEvent.input(box()!);
    fireEvent.keyDown(box()!, { key: "Enter" });
    await settle();
    // The message is what cancelled it, so the card stays to say so until the next one.
    expect(card()!.textContent).toContain("Move to Laptop cancelled");
    box()!.value = "and another";
    fireEvent.input(box()!);
    fireEvent.keyDown(box()!, { key: "Enter" });
    await settle();
    expect(card()).toBeNull();
  });

  it("asks again when trying again has something to ask", async () => {
    const { conn, view } = await open({
      moves: [moveOf({ type: "failed", why: "Laptop went off." })],
      moveChecks: {
        toast: { running: [{ kind: "chat", name: "Tests", can_wait: true, can_stop: true }], shares_folder: [] },
      },
    });
    fireEvent.click(view.getByRole("button", { name: "Try again" }));
    await settle();
    const dialog = within(view.getByRole("dialog"));
    expect(dialog.getByRole("button", { name: /Laptop/ }).getAttribute("aria-pressed")).toBe("true");
    dialog.getByText("Chat “Tests” is mid-answer");
    expect(called(conn, "session.move")).toHaveLength(0);
  });

  it("a_moved_session_has_no_message_box", async () => {
    const at = new Date();
    at.setHours(18, 42, 0, 0);
    const { conn, view } = await open({
      sessions: placed(moved),
      moves: [moveOf({ type: "done" }, { updated_ms: at.getTime() })],
    });
    expect(box()).toBeNull();
    expect(document.querySelector(".moved-bar")!.textContent).toBe("Moved to Laptoptoday, 18:42Use here again");
    expect(row(view, /Windows toast when done/).textContent).toContain("Moved to Laptop");
    // Its tabs show the laptop, and there is no closed chat for the + to offer.
    expect(view.queryByRole("button", { name: "New tab" })).toBeNull();
    fireEvent.keyDown(window, { code: "KeyT", key: "t", ctrlKey: true });
    await settle();
    expect(called(conn, "thread.create")).toHaveLength(0);
  });

  it("shows a moved session's place, not the turn that waits in it", async () => {
    const snapshot = fixtures.snapshots[CHAT]!;
    const thread = { ...snapshot.thread, status: "running" as const };
    const seed = {
      sessions: placed(moved).map((s) => ({ ...s, status: s.id === "toast" ? ("running" as const) : ("idle" as const) })),
      threads: fixtures.threads.map((t) => (t.id === CHAT ? thread : t)),
      snapshots: { ...fixtures.snapshots, [CHAT]: { ...snapshot, thread } },
    };
    const { conn, view } = await open(seed);
    const toast = row(view, /Windows toast when done/);
    expect(toast.textContent).toContain("Moved to Laptop");
    expect(within(toast).queryByLabelText("Running")).toBeNull();
    expect(document.querySelector('[data-row-id="live:waiting"]')).toBeNull();
    // Folded away, its project does not say that something runs in it either.
    fireEvent.click(view.getByRole("button", { name: /^Feresa/ }));
    await settle();
    const folder = view.getByRole("button", { name: /^Feresa/ });
    expect(folder.getAttribute("aria-expanded")).toBe("false");
    expect(within(folder).queryByLabelText("A session is running")).toBeNull();
    conn.emit("session.changed", { ...sessionAt(undefined), status: "running" });
    await settle();
    within(folder).getByLabelText("A session is running");
  });

  it("quits without a question while the only turn waits in a moved session", async () => {
    const quitWith = async (place: SessionPlace | undefined) => {
      const conn = createFakeConnection({
        ...fixtures,
        sessions: placed(place).map((s) => ({ ...s, status: s.id === "toast" ? ("running" as const) : ("idle" as const) })),
      });
      let quit = () => {};
      const shell = {
        notify: async () => {},
        onToast: () => () => {},
        onQuit: (ask: () => void) => {
          quit = ask;
          return () => {};
        },
        exit: async () => {},
      };
      const view = render(() => (
        <ConnectionContext.Provider value={conn}>
          <App shell={shell as never} />
        </ConnectionContext.Provider>
      ));
      await settle();
      quit();
      await settle();
      const asked = view.queryByText(/1 agent is still working/) !== null;
      cleanup();
      return { asked, stopped: called(conn, "core.shutdown").length };
    };
    expect(await quitWith(moved)).toEqual({ asked: false, stopped: 1 });
    expect(await quitWith(undefined)).toEqual({ asked: true, stopped: 0 });
  });

  it("leaves the time out when the move is not known", async () => {
    await open({ sessions: placed(moved) });
    expect(document.querySelector(".moved-words")!.textContent).toBe("Moved to Laptop");
  });

  it("closes the message box while the session moves", async () => {
    const { conn, view } = await open();
    conn.emit("session.changed", sessionAt({ type: "moving", device: "Laptop" }));
    await settle();
    expect(box()!.disabled).toBe(true);
    expect(box()!.placeholder).toBe("Moving to Laptop");
    expect(row(view, /Windows toast when done/).textContent).toContain("Moving to Laptop");
  });

  it("use_here_again_asks_first", async () => {
    const { conn, view } = await open({ sessions: placed(moved) });
    fireEvent.click(view.getByRole("button", { name: "Use here again" }));
    await settle();
    const dialog = within(view.getByRole("dialog", { name: "Use this session here again?" }));
    dialog.getByText(/Laptop has it now, maybe with newer work/);
    expect(called(conn, "session.take")).toHaveLength(0);
    fireEvent.click(dialog.getByRole("button", { name: "Cancel" }));
    expect(called(conn, "session.take")).toHaveLength(0);

    fireEvent.click(view.getByRole("button", { name: "Use here again" }));
    await settle();
    fireEvent.click(within(view.getByRole("dialog")).getByRole("button", { name: "Use here again" }));
    await settle();
    await settle();
    expect(called(conn, "session.take").map((c) => c.params)).toEqual([{ session_id: "toast" }]);
    expect(view.queryByRole("dialog")).toBeNull();
    expect(box()!.disabled).toBe(false);
  });

  it("an_arriving_session_is_not_selected", async () => {
    const arriving: SessionPlace = { type: "arriving", device_id: LAPTOP, device: "Laptop" };
    // The first in the sidebar is on its way here, and nothing was in front before.
    const first = fixtures.sessions[0]!.id;
    const { conn, view } = await open({ sessions: placed(arriving, first) }, "gone");
    expect(row(view, /Issue view for GitHub/).getAttribute("aria-selected")).toBe("false");
    expect(view.getAllByRole("option", { selected: true })).toHaveLength(1);

    const before = view.getByRole("option", { selected: true }).textContent;
    conn.emit("move.changed", {
      ...moveOf({ type: "sending", sent: 1, total: 2 }),
      session_id: "from-afar",
      arriving: { title: "Smoother file picker", project: "Feresa", project_id: "feresa" },
    });
    await settle();
    row(view, /Smoother file picker/);
    expect(view.getByRole("option", { selected: true }).textContent).toBe(before);
  });

  it("shows a first arrival in its project, or under the project's name", async () => {
    const { conn, view } = await open();
    const coming = (phase: MovePhase, project_id?: string): Move =>
      moveOf(phase, {
        session_id: "from-afar",
        device: "Laptop",
        arriving: { title: "Smoother file picker", project: "Sona", ...(project_id === undefined ? {} : { project_id }) },
      });
    conn.emit("move.changed", coming({ type: "sending", sent: 84_000_000, total: 120_000_000 }));
    await settle();
    view.getByRole("heading", { name: /^Sona/ });
    expect(view.queryByRole("button", { name: "New session in Sona" })).toBeNull();
    const arrival = row(view, /Smoother file picker/);
    expect(arrival.textContent).toContain("Arriving from Laptop");
    // It has no menu, and opening it asks the core for nothing it does not have.
    fireEvent.contextMenu(arrival);
    expect(view.queryByRole("menu")).toBeNull();
    fireEvent.click(arrival);
    await settle();
    expect(document.querySelector(".arriving")!.textContent).toContain("Receiving the work84 of 120 MB");
    expect(called(conn, "thread.list").some((c) => (c.params as { session_id: string }).session_id === "from-afar")).toBe(false);
    expect(card()).toBeNull();
    expect(box()).toBeNull();
    expect(view.queryByRole("tab")).toBeNull();

    conn.emit("move.changed", coming({ type: "sending", sent: 1, total: 2 }, "lockbox"));
    await settle();
    expect(view.queryByRole("heading", { name: /^Sona/ })).toBeNull();
    const lockbox = view.getByRole("heading", { name: /^Lockbox/ }).closest<HTMLElement>("section")!;
    within(lockbox).getByRole("option", { name: /Smoother file picker/ });

    conn.emit("move.changed", coming({ type: "cancelled" }));
    await settle();
    expect(view.queryByRole("option", { name: /Smoother file picker/ })).toBeNull();
  });

  it("keeps the one row of a session that comes back, and reads its chats once it is here", async () => {
    const back: SessionPlace = { type: "arriving", device_id: LAPTOP, device: "Laptop" };
    const { conn, view } = await open({
      sessions: placed(back),
      moves: [
        moveOf({ type: "handing_over" }, { arriving: { title: "Windows toast when done", project: "Feresa", project_id: "feresa" } }),
      ],
    });
    expect(view.getAllByRole("option", { name: /Windows toast when done/ })).toHaveLength(1);
    fireEvent.click(row(view, /Windows toast when done/));
    await settle();
    expect(document.querySelector(".arriving")!.textContent).toContain("Waiting for Laptop to let go");
    expect(document.querySelector(".move-foot")!.textContent).toBe("It starts by itself.");
    const lists = () => called(conn, "thread.list").filter((c) => (c.params as { session_id: string }).session_id === "toast");
    expect(lists()).toHaveLength(0);
    conn.emit("session.changed", sessionAt(undefined));
    await settle();
    await settle();
    expect(lists()).toHaveLength(1);
    expect(document.querySelector(".arriving")).toBeNull();
    expect(box()).not.toBeNull();
  });

  it("carries on without a device that went off too early only behind two questions", async () => {
    const mini = "a91e".repeat(16);
    const { conn, view } = await open({
      sessions: placed({ type: "arriving", device_id: mini, device: "Mac mini" }),
    });
    fireEvent.click(row(view, /Windows toast when done/));
    await settle();
    view.getByText("Mac mini is off. This starts by itself once Mac mini is back on.");
    expect(view.queryByRole("button", { name: "Carry on here" })).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Mac mini not coming back?" }));
    fireEvent.click(view.getByRole("button", { name: "Carry on here" }));
    await settle();
    const dialog = within(view.getByRole("dialog", { name: "Carry on here without Mac mini?" }));
    dialog.getByText(/may still have this session, with newer work/);
    expect(called(conn, "session.take")).toHaveLength(0);
    fireEvent.click(dialog.getByRole("button", { name: "Carry on here" }));
    await settle();
    expect(called(conn, "session.take").map((c) => c.params)).toEqual([{ session_id: "toast" }]);
  });

  it("the_dialog_asks_wait_or_stop_and_the_folder", async () => {
    const minute = 60_000;
    const { conn, view } = await open({
      moveChecks: {
        toast: {
          running: [
            { kind: "background_agent", name: "Look", can_wait: true, can_stop: true, started_ms: Date.now() - 4 * minute },
            { kind: "background_agent", name: "Read", can_wait: true, can_stop: true, started_ms: Date.now() - 2 * minute },
            { kind: "chat", name: "Tests", can_wait: true, can_stop: true, started_ms: Date.now() - minute },
            { kind: "terminal", name: "Terminal 1", can_wait: false, can_stop: true },
          ],
          missing_project: { bytes: 214_000_000, folder: "D:\\Repos\\Apps\\Feresa" },
          shares_folder: [],
        },
      },
    });
    const menu = await menuOf(view, /Windows toast when done/);
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Move to…" }));
    await settle();
    const dialog = within(view.getByRole("dialog", { name: "Move “Windows toast when done”" }));
    const go = () => dialog.getByRole<HTMLButtonElement>("button", { name: "Move" });
    expect(go().disabled).toBe(true);
    expect(dialog.queryByText("Still running in this session")).toBeNull();

    fireEvent.click(dialog.getByRole("button", { name: /^Laptop/ }));
    await settle();
    expect(dialog.getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "2 background agents4m",
      "Chat “Tests” is mid-answer1m",
      "A program in Terminal 1never ends by itself",
    ]);
    const wait = dialog.getByRole<HTMLButtonElement>("button", { name: /^Wait/ });
    expect(wait.disabled).toBe(true);
    expect(wait.textContent).toContain("The program in Terminal 1 never ends by itself.");
    expect(go().disabled).toBe(true);
    fireEvent.click(dialog.getByRole("button", { name: /^Stop them/ }));
    expect(go().disabled).toBe(false);

    const folder = dialog.getByLabelText<HTMLInputElement>("Feresa is not on Laptop yet. Where should it go?");
    expect(folder.value).toBe("D:\\Repos\\Apps\\Feresa");
    dialog.getByText("214 MB, sent from this PC over your Wi-Fi.");
    folder.value = "";
    fireEvent.input(folder);
    expect(go().disabled).toBe(true);
    folder.value = "E:\\Work\\Feresa";
    fireEvent.input(folder);
    fireEvent.click(go());
    await settle();
    expect(called(conn, "session.move").map((c) => c.params)).toEqual([
      { session_id: "toast", device_id: LAPTOP, running: "stop", project_folder: "E:\\Work\\Feresa" },
    ]);
    expect(view.queryByRole("dialog")).toBeNull();
    expect(card()!.textContent).toContain("Laptop");
  });

  it("stops a question and waits for another session's turn", async () => {
    const { conn, view } = await open({
      moveChecks: {
        toast: {
          running: [
            { kind: "question", name: "Plan", can_wait: false, can_stop: true },
            { kind: "other_session", name: "Release notes", can_wait: true, can_stop: false },
          ],
          shares_folder: ["Release notes"],
        },
      },
    });
    const menu = await menuOf(view, /Windows toast when done/);
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Move to…" }));
    await settle();
    const dialog = within(view.getByRole("dialog"));
    fireEvent.click(dialog.getByRole("button", { name: /^Laptop/ }));
    await settle();
    expect(dialog.getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "Chat “Plan” waits for your answer",
      "“Release notes” is mid-answer in the same foldercan only be waited for",
    ]);
    const wait = dialog.getByRole<HTMLButtonElement>("button", { name: /^Wait/ });
    expect(wait.disabled).toBe(true);
    expect(wait.textContent).toContain("Chat “Plan” needs your answer first.");
    const stop = dialog.getByRole("button", { name: /^Stop them/ });
    expect(stop.textContent).toContain("Stops the rest and moves once “Release notes” is done.");
    dialog.getByText(/“Release notes” works in the same folder/);
    fireEvent.click(stop);
    fireEvent.click(dialog.getByRole("button", { name: "Move" }));
    await settle();
    expect(called(conn, "session.move").at(-1)?.params).toEqual({
      session_id: "toast",
      device_id: LAPTOP,
      running: "stop",
    });
    expect(card()!.textContent).toContain("Moves once the running work is done");
    // Until it starts, the same menu takes it back.
    const again = await menuOf(view, /Windows toast when done/);
    expect(within(again).queryByRole("menuitem", { name: "Move to…" })).toBeNull();
    fireEvent.click(within(again).getByRole("menuitem", { name: "Cancel the move" }));
    await settle();
    expect(card()!.textContent).toContain("Move to Laptop cancelled");
  });

  it("an_offline_device_cannot_be_picked", async () => {
    const { conn, view } = await open();
    const menu = await menuOf(view, /Windows toast when done/);
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Move to…" }));
    await settle();
    const mini = within(view.getByRole("dialog")).getByRole<HTMLButtonElement>("button", { name: /^Mac mini/ });
    expect(mini.disabled).toBe(true);
    expect(mini.textContent).toContain("Off");
    fireEvent.click(mini);
    await settle();
    expect(called(conn, "session.move_check")).toHaveLength(0);
  });

  it("offers no move with nothing paired", async () => {
    const { view } = await open({
      devices: { name: "PC", kind: "desktop", linked: false, addresses: [], devices: [] },
    });
    const menu = await menuOf(view, /Windows toast when done/);
    expect(within(menu).queryByRole("menuitem", { name: "Move to…" })).toBeNull();
  });

  it("opens Devices from the icon at the foot, which names no device", async () => {
    const { view } = await open();
    const icon = view.getByRole("button", { name: "Devices" });
    expect(icon.title).toBe("Devices");
    expect(icon.textContent).toBe("");
    fireEvent.click(icon);
    await settle();
    expect(icon.getAttribute("aria-current")).toBe("page");
    const page = view.getByRole("region", { name: "Devices" });
    expect(tiles()).toEqual(["PCThis device", "LaptopOn", "Mac miniOff", "iPhoneSet up"]);
    expect(view.queryByRole("option", { selected: true })).toBeNull();
    expect(view.queryByRole("tab")).toBeNull();
    fireEvent.keyDown(page, { key: "Escape" });
    await settle();
    expect(view.queryByRole("region", { name: "Devices" })).toBeNull();
    expect(box()).not.toBeNull();
    fireEvent.click(icon);
    await settle();
    fireEvent.click(row(view, /Resume a killed agent/));
    await settle();
    expect(view.queryByRole("region", { name: "Devices" })).toBeNull();
  });

  it("the_digits_need_a_yes_on_this_side", async () => {
    const { conn, view } = await open({
      devices: { name: "PC", kind: "desktop", linked: false, addresses: [], devices: [] },
    });
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    view.getByText("Until then, nothing is open on your network");
    fireEvent.click(view.getByRole("button", { name: "Pair a device" }));
    await settle();
    view.getByText("Wants to pair");
    fireEvent.click(view.getByRole("button", { name: "Pair" }));
    await settle();
    view.getByRole("heading", { name: "Does Desk show the same code?" });
    view.getByRole("img", { name: "0 4 8 2 1 3" });
    expect(called(conn, "device.pair_confirm")).toHaveLength(0);
    fireEvent.click(view.getByRole("button", { name: "Different" }));
    await settle();
    expect(called(conn, "device.pair_confirm").at(-1)?.params).toEqual({ same: false });
    // Nothing was paired, and it says why.
    expect(view.getByRole("alert").textContent).not.toBe("");
    fireEvent.click(view.getByRole("button", { name: "Pair a device" }));
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Pair" }));
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Same code" }));
    await settle();
    expect(called(conn, "device.pair_confirm").at(-1)?.params).toEqual({ same: true });
    expect(view.getByRole<HTMLButtonElement>("button", { name: "Waiting for Desk…" }).disabled).toBe(true);
    await vi.waitFor(() => expect(tiles()).toContain("DeskOn"), { timeout: 3000 });
    await openDevice("Desk");
    view.getByRole("button", { name: "Unpair Desk" });
  });

  it("helps when nobody shows up, and takes a typed address", async () => {
    const list = { name: "PC", kind: "desktop" as const, linked: true, addresses: ["192.168.1.20:51820"], devices: [] };
    const { conn, view } = await open({ devices: list });
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    conn.emit("devices.changed", { ...list, pairing: { until_ms: Date.now() + 102_000, found: [] } });
    await settle();
    view.getByText("Looking for the other device, 1:42 left");
    // The two minutes ran out with nobody found.
    conn.emit("devices.changed", list);
    await settle();
    view.getByRole("heading", { name: "The other device is not showing up" });
    const address = view.getByLabelText<HTMLInputElement>(/This one is 192\.168\.1\.20:51820/);
    address.value = "192.168.1.24:51820";
    fireEvent.input(address);
    fireEvent.click(view.getByRole("button", { name: "Connect" }));
    await settle();
    await settle();
    expect(called(conn, "device.pair_address").at(-1)?.params).toEqual({ address: "192.168.1.24:51820" });
    view.getByRole("heading", { name: "Does Desk show the same code?" });
  });

  it("does not show the help for a pairing the owner cancelled", async () => {
    const { view } = await open();
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Pair a device" }));
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Cancel" }));
    await settle();
    expect(tiles()).toHaveLength(4);
  });

  it("renames in place and asks before unpairing", async () => {
    const { conn, view } = await open();
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    await openDevice("Laptop");
    fireEvent.click(view.getByRole("button", { name: "Rename Laptop" }));
    const field = view.getByLabelText<HTMLInputElement>("Name");
    field.value = "Travel";
    fireEvent.input(field);
    fireEvent.keyDown(field, { key: "Enter" });
    await settle();
    await settle();
    expect(called(conn, "device.rename").at(-1)?.params).toEqual({ device_id: LAPTOP, name: "Travel" });
    fireEvent.click(view.getByRole("button", { name: "Unpair Travel" }));
    await settle();
    expect(view.getAllByRole("dialog")).toHaveLength(1);
    expect(called(conn, "device.unpair")).toHaveLength(0);
    fireEvent.click(within(view.getByRole("dialog", { name: "Unpair Travel?" })).getByRole("button", { name: "Unpair" }));
    await settle();
    expect(called(conn, "device.unpair").at(-1)?.params).toEqual({ device_id: LAPTOP });
    expect(view.queryByRole("dialog")).toBeNull();
    expect(tiles()).toEqual(["PCThis device", "Mac miniOff", "iPhoneSet up"]);
  });

  it("escape_still_closes_a_box_whose_pressed_button_went_away", async () => {
    const files = { count: 3, to: "Feresa", state: { type: "sending" as const, sent: 1, total: 2 } };
    const list = (more: object = {}) => ({
      name: "PC",
      kind: "desktop" as const,
      linked: true,
      addresses: [],
      devices: [{ id: LAPTOP, name: "Laptop", kind: "laptop" as const, online: true, ...more }],
    });
    const { conn, view } = await open({ devices: list({ files }) });
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    await openDevice("Laptop");
    view.getByRole("button", { name: "Cancel" }).focus();
    conn.emit("devices.changed", list({ files: { ...files, state: { type: "stopped" } } }));
    await settle();
    expect(document.activeElement).toBe(document.body);
    fireEvent.keyDown(document.body, { key: "Escape" });
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    view.getByRole("region", { name: "Devices" });
  });

  it("the_box_comes_back_when_the_owner_does_not_unpair", async () => {
    const { conn, view } = await open();
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    await openDevice("Laptop");
    fireEvent.click(view.getByRole("button", { name: "Unpair Laptop" }));
    await settle();
    fireEvent.click(within(view.getByRole("dialog", { name: "Unpair Laptop?" })).getByRole("button", { name: "Cancel" }));
    await settle();
    view.getByRole("dialog", { name: "Laptop" });
    expect(called(conn, "device.unpair")).toHaveLength(0);
  });

  it("one_of_two_iphones_with_the_same_name_is_removed_from_its_own_box", async () => {
    const now: PairedPhone = { id: "new", name: "iPhone", paired_ms: Date.now() - 60_000, last_seen_ms: Date.now(), link: "same_network" };
    const before: PairedPhone = { id: "old", name: "iPhone", paired_ms: Date.now() - 3.5 * 24 * 60 * 60_000, link: "away" };
    const { conn, view } = await open({ phone: { phones: [now, before] } });
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    const old = [...document.querySelectorAll<HTMLElement>(".device-tile")].find((tile) => tile.textContent === "iPhoneOff")!;
    fireEvent.click(old);
    await settle();
    within(view.getByRole("dialog", { name: "iPhone" })).getByText(/^Off · paired .*, not seen since$/);

    fireEvent.click(view.getByRole("button", { name: "Remove iPhone" }));
    await settle();
    const asked = within(view.getByRole("dialog", { name: "Remove “iPhone”?" }));
    asked.getByText(/^Paired .*, \d\d:\d\d\. Not seen since\.$/);
    conn.emit("phone.changed", { phones: [now, { ...before, last_seen_ms: Date.now(), link: "same_network" }] });
    await settle();
    asked.getByText(/^Paired .*, \d\d:\d\d\. Connected now, same network\.$/);
    conn.emit("phone.changed", { phones: [now, before] });
    await settle();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await settle();
    view.getByRole("dialog", { name: "iPhone" });
    expect(called(conn, "phone.remove")).toHaveLength(0);

    fireEvent.click(view.getByRole("button", { name: "Remove iPhone" }));
    await settle();
    fireEvent.click(within(view.getByRole("dialog")).getByRole("button", { name: "Remove" }));
    await settle();
    expect(called(conn, "phone.remove").map((call) => call.params)).toEqual([{ phone_id: "old" }]);
    expect(view.queryByRole("dialog")).toBeNull();
    expect(tiles().filter((tile) => tile?.startsWith("iPhone"))).toEqual(["iPhoneOn"]);
  });

  it("the_box_of_a_device_that_is_gone_closes_and_stays_closed", async () => {
    const laptop = { id: LAPTOP, name: "Laptop", kind: "laptop" as const, online: true };
    const list = (...devices: (typeof laptop)[]) => ({ name: "PC", kind: "desktop" as const, linked: true, addresses: [], devices });
    const { conn, view } = await open({ devices: list(laptop) });
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    await openDevice("Laptop");
    conn.emit("devices.changed", list());
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    conn.emit("devices.changed", list(laptop));
    await settle();
    expect(tiles()).toContain("LaptopOn");
    expect(view.queryByRole("dialog")).toBeNull();
  });

  it("a_draft_survives_the_lock", async () => {
    const { conn } = await open();
    box()!.value = "and then the tests";
    fireEvent.input(box()!);
    conn.emit("session.changed", sessionAt({ type: "moving", device: "Laptop" }));
    await settle();
    expect(box()!.value).toBe("and then the tests");
    fireEvent.keyDown(box()!, { key: "Enter" });
    expect(called(conn, "thread.send")).toHaveLength(0);
    conn.emit("session.changed", sessionAt(moved));
    await settle();
    expect(box()).toBeNull();
    expect(localStorage.getItem(chatDraftKey(CHAT))).toBe("and then the tests");
    conn.emit("session.changed", sessionAt(undefined));
    await settle();
    expect(box()!.value).toBe("and then the tests");
  });
});

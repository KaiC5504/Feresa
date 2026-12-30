import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { settle, stubLayout } from "../chat/testing";
import type { FakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { Device } from "../protocol/Device";
import type { IssueDraft } from "../protocol/IssueDraft";
import type { ItemBody } from "../protocol/ItemBody";
import type { MovePhase } from "../protocol/MovePhase";
import type { Session } from "../protocol/Session";
import type { SessionPlace } from "../protocol/SessionPlace";
import type { UpdateReady, UpdateShell } from "../shell/host";
import { takeHandover } from "../state/update";
import { box, called, card, CHAT, LAPTOP, menuOf, moved, moveOf, open, openDevice, placed, resting, row, type Seed, sessionAt, tiles } from "./testing";

beforeAll(stubLayout);
beforeEach(() => {
  localStorage.clear();
  localStorage.setItem("feresa.panel", "hidden");
});
afterEach(() => {
  vi.useRealTimers();
  cleanup();
});

const HANDING: MovePhase = { type: "handing_over" };
const laptop = (online: boolean): Device => ({ id: LAPTOP, name: "Laptop", kind: "laptop", online });
/** A first arrival: no session row here yet. */
const COMING = { id: "m3", session_id: "afar", arriving: { title: "From afar", project: "Sona" } };
const LEFT_OVER: SessionPlace = { type: "arriving", device_id: LAPTOP, device: "Laptop" };
const ARRIVAL_STOPS = "The move of “From afar” from Laptop stops, and the session stays on Laptop.";
const ARRIVAL_GOES_ON =
  "“From afar” is arriving from Laptop and may already belong to this PC. It finishes arriving once Feresa runs here again.";
const paired = (online = true) => ({ name: "PC", kind: "desktop" as const, linked: true, addresses: [], devices: [laptop(online)] });

/** Makes the fake refuse `method` until the returned function is called. */
function refuse(conn: FakeConnection, method: string, why: string) {
  const request = conn.request.bind(conn);
  conn.request = async (name, params) => {
    if (name === method) throw new Error(why);
    return request(name, params);
  };
  return () => (conn.request = request);
}

/** Makes the fake hold its answers to `method` until the returned function is called. */
function hold(conn: FakeConnection, method: string) {
  const request = conn.request.bind(conn);
  const waiting: (() => void)[] = [];
  conn.request = async (name, params) => {
    if (name === method) await new Promise<void>((resolve) => waiting.push(resolve));
    return request(name, params);
  };
  return () => waiting.splice(0).forEach((resolve) => resolve());
}

function quitShell() {
  let ask = () => {};
  const shell = {
    notify: async () => {},
    onToast: () => () => {},
    onQuit: (handler: () => void) => {
      ask = handler;
      return () => {};
    },
    exit: async () => {},
  };
  return { shell, quit: () => ask() };
}

describe("a session on its way off", () => {
  it("counts as moving until its move is over, though the core already says moved", async () => {
    const { conn, view } = await open({
      devices: paired(),
      sessions: resting([], placed(moved)),
      moves: [moveOf(HANDING)],
    });
    expect(row(view, /Windows toast when done/).textContent).toContain("Moving to Laptop");
    expect(document.querySelector(".moved-bar")).toBeNull();
    expect(box()!.placeholder).toBe("Moving to Laptop");
    expect(view.getByRole("tab", { name: /Claude/ }).querySelector(".icon")).toBeNull();
    expect(card()!.textContent).toContain("Starting on Laptop");
    expect(view.queryByRole("button", { name: "Use here again" })).toBeNull();
    conn.emit("move.changed", moveOf({ type: "done" }));
    await settle();
    expect(row(view, /Windows toast when done/).textContent).toContain("Moved to Laptop");
    view.getByRole("button", { name: "Use here again" });
  });

  it("leaves the message box open while the move only waits", async () => {
    const { view } = await open({ moves: [moveOf({ type: "waiting" })] });
    expect(box()!.disabled).toBe(false);
    expect(row(view, /Windows toast when done/).textContent).not.toContain("Moving");
  });

  it("offers the session back when the other device went off during the hand-over", async () => {
    const { conn, view } = await open({ devices: paired(), sessions: placed(moved), moves: [moveOf(HANDING)] });
    conn.emit("devices.changed", paired(false));
    await settle();
    expect(card()!.textContent).toContain("Laptop is off. It starts there once Laptop is back on. Leave this PC on");
    fireEvent.click(view.getByRole("button", { name: "Use here again" }));
    await settle();
    const dialog = within(view.getByRole("dialog", { name: "Use this session here again?" }));
    dialog.getByText(/Laptop may already have it/);
    expect(called(conn, "session.take")).toHaveLength(0);
    fireEvent.click(dialog.getByRole("button", { name: "Use here again" }));
    await settle();
    expect(called(conn, "session.take").map((c) => c.params)).toEqual([{ session_id: "toast" }]);
    expect(box()!.disabled).toBe(false);
    expect(view.queryByRole("dialog")).toBeNull();
  });

  it("quit says what becomes of a move", async () => {
    const { shell, quit } = quitShell();
    const { conn, view } = await open({ sessions: resting() }, "toast", shell);
    const asked = async (phase: MovePhase) => {
      conn.emit("move.changed", moveOf(phase));
      await settle();
      quit();
      await settle();
      const dialog = view.getByRole("dialog", { name: "Quit Feresa?" });
      const text = dialog.querySelector(".dialog-body")!.textContent;
      fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
      await settle();
      return text;
    };
    const calledOff = "The move of “Windows toast when done” to Laptop is called off, and the session stays here.";
    expect(await asked({ type: "waiting" })).toBe(calledOff);
    expect(await asked({ type: "sending", sent: 1, total: 2 })).toBe(calledOff);
    expect(await asked(HANDING)).toBe(
      "Laptop is taking over “Windows toast when done” and cannot start it until Feresa runs on this PC again.",
    );
    expect(called(conn, "core.shutdown")).toHaveLength(0);
    conn.emit("move.changed", moveOf({ type: "cancelled" }));
    await settle();
    quit();
    await settle();
    expect(called(conn, "core.shutdown")).toHaveLength(1);
  });

  it("quit counts the agents beside the move, not the moving session's own", async () => {
    const { shell, quit } = quitShell();
    const sessions = resting(["toast", "issue-view"], placed({ type: "moving", device: "Laptop" }));
    const { view } = await open({ sessions, moves: [moveOf({ type: "closing" })] }, "toast", shell);
    quit();
    await settle();
    const dialog = within(view.getByRole("dialog", { name: "Quit Feresa?" }));
    dialog.getByText(/^1 agent is still working/);
    dialog.getByText(/^The move of “Windows toast when done” to Laptop is called off/);
  });

  it("quit asks while a session arrives, and says what becomes of it", async () => {
    const { shell, quit } = quitShell();
    const { conn, view } = await open({ sessions: resting() }, "toast", shell);
    const asked = async (phase: MovePhase) => {
      conn.emit("move.changed", moveOf(phase, COMING));
      await settle();
      quit();
      await settle();
      const dialog = view.getByRole("dialog", { name: "Quit Feresa?" });
      const text = dialog.querySelector(".dialog-body")!.textContent;
      fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
      await settle();
      return text;
    };
    expect(await asked({ type: "sending", sent: 1, total: 2 })).toBe(ARRIVAL_STOPS);
    expect(await asked({ type: "starting" })).toBe(ARRIVAL_STOPS);
    expect(await asked(HANDING)).toBe(ARRIVAL_GOES_ON);
    expect(called(conn, "core.shutdown")).toHaveLength(0);
  });

  it("quit does not ask about an arriving session whose move is gone", async () => {
    const { shell, quit } = quitShell();
    const { conn, view } = await open({ sessions: resting([], placed(LEFT_OVER)) }, "issue-view", shell);
    quit();
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(called(conn, "core.shutdown")).toHaveLength(1);
  });

  it("quit and the finished card count a moving session whose move is not listed yet", async () => {
    const { shell, quit } = quitShell();
    const sessions = resting([], placed(moved)).map((s) =>
      s.id === "snooze" ? { ...s, place: { type: "moving" as const, device: "Mac mini" } } : s,
    );
    const { view } = await open({ sessions, moves: [moveOf({ type: "done" })] }, "toast", shell);
    expect(card()!.textContent).toContain("Running on Laptop. 1 other session is still working on this PC.");
    quit();
    await settle();
    within(view.getByRole("dialog", { name: "Quit Feresa?" })).getByText(
      "The move of “Snooze from the notification” to Mac mini is called off, and the session stays here.",
    );
  });

  it("says a device that is not paired any more is that, not off", async () => {
    const { conn, view } = await open({ devices: paired(), sessions: placed(moved), moves: [moveOf(HANDING)] });
    conn.emit("devices.changed", { ...paired(), devices: [] });
    await settle();
    expect(card()!.textContent).toContain("Laptop is not paired with this device any more, so it cannot be told to start.");
    expect(card()!.textContent).not.toContain("is off");
    fireEvent.click(view.getByRole("button", { name: "Use here again" }));
    await settle();
    within(view.getByRole("dialog")).getByText("Laptop may already have it, but has not said so.");
  });

  it("says this PC can be shut down only once nothing else works on it", async () => {
    const { conn } = await open({
      devices: paired(),
      sessions: resting(["issue-view", "snooze"], placed(moved)),
      moves: [moveOf({ type: "done" })],
    });
    const title = () => card()!.querySelector("b")!.textContent;
    const now = async (id: string, status: Session["status"]) => {
      conn.emit("session.changed", { ...sessionAt(undefined, id), status });
      await settle();
      return title();
    };
    expect(title()).toBe("Running on Laptop. 2 other sessions are still working on this PC.");
    expect(await now("snooze", "idle")).toBe("Running on Laptop. 1 other session is still working on this PC.");
    expect(await now("issue-view", "idle")).toBe("Running on Laptop. You can shut this PC down.");
    // Another move holds it too, whichever way it goes.
    const other = { id: "m2", session_id: "snooze" };
    conn.emit("move.changed", moveOf({ type: "waiting" }, other));
    await settle();
    expect(title()).toBe("Running on Laptop. 1 other session is still working on this PC.");
    conn.emit("move.changed", moveOf({ type: "cancelled" }, other));
    const coming = { id: "m3", session_id: "afar", arriving: { title: "From afar", project: "Sona" } };
    conn.emit("move.changed", moveOf({ type: "sending", sent: 1, total: 2 }, coming));
    await settle();
    expect(title()).toBe("Running on Laptop. 1 other session is still working on this PC.");
    conn.emit("move.changed", moveOf({ type: "done" }, coming));
    await settle();
    expect(title()).toBe("Running on Laptop. You can shut this PC down.");
  });

  it("eases the card to its new height as the phase changes", async () => {
    const eased: string[] = [];
    const tall = (el: Element) => (el.textContent!.includes("Leave this PC on") ? 120 : 99);
    const heights = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
      return this.matches(".path-card") ? tall(this) : 0;
    });
    HTMLElement.prototype.animate = function (this: HTMLElement, frames: Keyframe[]) {
      if (this.matches(".path-card")) eased.push(frames.map((f) => f.height).join(" "));
      return { cancel() {}, playState: "finished" } as unknown as Animation;
    } as never;
    try {
      const { conn } = await open({ sessions: resting(), moves: [moveOf({ type: "waiting" })] });
      const on = async (phase: MovePhase) => {
        conn.emit("move.changed", moveOf(phase));
        await settle();
      };
      await on({ type: "closing" });
      await on({ type: "sending", sent: 1, total: 2 });
      await on({ type: "starting" });
      conn.emit("session.changed", { ...sessionAt(moved), status: "idle" });
      await on(HANDING);
      eased.length = 0;
      await on({ type: "done" });
      expect(eased).toEqual(["120px 99px"]);
    } finally {
      heights.mockRestore();
      delete (HTMLElement.prototype as Partial<HTMLElement>).animate;
    }
  });

  it("draws this device as what it is", async () => {
    const { conn } = await open({ devices: { ...paired(), kind: "laptop" }, moves: [moveOf({ type: "waiting" })] });
    const icon = () => document.querySelector(".path-end .icon")!.innerHTML;
    const asLaptop = icon();
    conn.emit("devices.changed", paired());
    await settle();
    expect(icon()).not.toBe(asLaptop);
  });
});

describe("trying a failed move again", () => {
  const failed = moveOf({ type: "failed", why: "Laptop went off." });
  const again = (view: Awaited<ReturnType<typeof open>>["view"]) =>
    view.getByRole<HTMLButtonElement>("button", { name: /^Try(ing)? again/ });

  it("is busy until it knows, and says why it was refused", async () => {
    const { conn, view } = await open({ moves: [failed] });
    const release = hold(conn, "session.move_check");
    fireEvent.click(again(view));
    expect(again(view).disabled).toBe(true);
    release();
    await settle();
    await settle();
    expect(called(conn, "session.move")).toHaveLength(1);
    cleanup();

    const second = await open({ moves: [failed] });
    const allow = refuse(second.conn, "session.move", "Laptop runs an older Feresa.");
    fireEvent.click(again(second.view));
    await settle();
    expect(within(card() as HTMLElement).getByRole("alert").textContent).toBe("Laptop runs an older Feresa.");
    expect(second.view.queryByRole("dialog")).toBeNull();
    expect(again(second.view).disabled).toBe(false);
    allow();
    fireEvent.click(again(second.view));
    await settle();
    expect(card()!.querySelector('[role="alert"]')).toBeNull();
    expect(card()!.textContent).toContain("Send a message to cancel");
  });

  it("says what stands in the way without opening the dialog", async () => {
    const { view } = await open({ devices: paired(false), moves: [failed] });
    fireEvent.click(again(view));
    await settle();
    expect(within(card() as HTMLElement).getByRole("alert").textContent).toBe("Laptop is off.");
    expect(view.queryByRole("dialog")).toBeNull();
  });

  it("opens nothing over a move that has started meanwhile", async () => {
    const { conn, view } = await open({
      moves: [failed],
      moveChecks: {
        toast: { running: [{ kind: "terminal", name: "Terminal 1", can_wait: false, can_stop: true }], shares_folder: [] },
      },
    });
    const release = hold(conn, "session.move_check");
    fireEvent.click(again(view));
    conn.emit("move.changed", moveOf({ type: "waiting" }, { id: "m2" }));
    await settle();
    release();
    await settle();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(called(conn, "session.move")).toHaveLength(0);
  });
});

describe("the move dialog", () => {
  async function dialogOn(seed: Partial<Seed> = {}) {
    const { conn, view } = await open(seed);
    const show = async () => {
      fireEvent.click(within(await menuOf(view, /Windows toast when done/)).getByRole("menuitem", { name: "Move to…" }));
      await settle();
      return within(view.getByRole("dialog"));
    };
    return { conn, view, show };
  }

  it("asks the same device again after a check that failed", async () => {
    const { conn, show } = await dialogOn();
    const allow = refuse(conn, "session.move_check", "Laptop did not answer.");
    const dialog = await show();
    fireEvent.click(dialog.getByRole("button", { name: /^Laptop/ }));
    await settle();
    expect(dialog.getByRole("alert").textContent).toBe("Laptop did not answer.");
    allow();
    dialog.getByRole("button", { name: "Try again" }).focus();
    fireEvent.click(dialog.getByRole("button", { name: "Try again" }));
    await settle();
    expect(dialog.queryByRole("alert")).toBeNull();
    expect(document.activeElement).toBe(dialog.getByRole("button", { name: /^Laptop/ }));
    expect(dialog.getByRole<HTMLButtonElement>("button", { name: "Move" }).disabled).toBe(false);
  });

  it("keeps the focus on a device while the devices are told again", async () => {
    const { conn, show } = await dialogOn({ devices: paired() });
    const dialog = await show();
    const option = dialog.getByRole("button", { name: /^Laptop/ });
    option.focus();
    conn.emit("devices.changed", paired());
    await settle();
    expect(document.activeElement).toBe(option);
  });

  it("is set apart from the rest of the menu by a line", async () => {
    const { view } = await dialogOn();
    const menu = await menuOf(view, /Windows toast when done/);
    expect([...menu.children].map((e) => (e.getAttribute("role") === "separator" ? "—" : e.textContent))).toEqual([
      "Move to…",
      "—",
      "Rename",
      "Pin",
      "Delete session",
    ]);
  });
});

describe("the Devices page", () => {
  async function page(seed: Partial<Seed> = {}) {
    const { conn, view } = await open(seed);
    fireEvent.click(view.getByRole("button", { name: "Devices" }));
    await settle();
    const press = async (name: string) => {
      const button = view.getByRole("button", { name });
      button.focus();
      fireEvent.click(button);
      await settle();
      await settle();
    };
    return { conn, view, press };
  }

  it("ends on the list after pairing by a typed address with nobody found", async () => {
    const list = { ...paired(), devices: [] };
    const { conn, view } = await page({ devices: list });
    const pairing = { until_ms: Date.now() + 60_000, found: [] };
    const tell = async (devices: typeof list & { pairing?: object }) => {
      conn.emit("devices.changed", devices as never);
      await settle();
    };
    await tell({ ...list, pairing });
    fireEvent.click(view.getByRole("button", { name: "Not showing up?" }));
    await settle();
    const confirm = { device: { id: LAPTOP, name: "Laptop" }, digits: "048213", confirmed_here: false };
    await tell({ ...list, pairing: { ...pairing, confirm } });
    await tell({ ...list, pairing: { ...pairing, confirm: { ...confirm, confirmed_here: true } } });
    await tell(paired() as never);
    expect(view.queryByRole("heading", { name: "The other device is not showing up" })).toBeNull();
    expect(tiles()).toContain("LaptopOn");
    await openDevice("Laptop");
    view.getByRole("button", { name: "Unpair Laptop" });
  });

  it("keeps the keyboard through every step, so Escape still leaves", async () => {
    const { view, press } = await page();
    await press("Pair a device");
    expect(document.activeElement).toBe(view.getByRole("heading", { name: "Devices" }));
    await press("Pair");
    const question = view.getByRole("heading", { name: "Does Desk show the same code?" });
    expect(document.activeElement).toBe(question);
    await press("Same code");
    expect(document.activeElement).toBe(question);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await settle();
    expect(view.queryByRole("region", { name: "Devices" })).toBeNull();
  });

  it("keeps the keyboard once the device it was on is unpaired", async () => {
    const { view, press } = await page({ devices: paired() });
    await openDevice("Laptop");
    await press("Unpair Laptop");
    fireEvent.click(within(view.getByRole("dialog")).getByRole("button", { name: "Unpair" }));
    await settle();
    await settle();
    expect(document.activeElement).toBe(view.getByRole("heading", { name: "Devices" }));
  });

  it("takes no focus that is elsewhere", async () => {
    const { conn, view } = await page({ devices: paired() });
    const other = view.getByRole("button", { name: "GitHub" });
    other.focus();
    conn.emit("devices.changed", { ...paired(), pairing: { until_ms: Date.now() + 60_000, found: [] } });
    await settle();
    expect(document.activeElement).toBe(other);
  });

  it("keeps the focus on a found device while more are found", async () => {
    const { conn, view } = await page();
    const found = (...names: string[]) => ({
      ...paired(),
      pairing: { until_ms: Date.now() + 60_000, found: names.map((name) => ({ id: name, name })) },
    });
    conn.emit("devices.changed", found("Desk"));
    await settle();
    const pair = view.getByRole("button", { name: "Pair" });
    pair.focus();
    conn.emit("devices.changed", found("Desk", "Attic"));
    await settle();
    expect(document.activeElement).toBe(pair);
    expect(view.getAllByRole("button", { name: "Pair" })).toHaveLength(2);
  });
});

describe("a chat whose session is not here", () => {
  const bodies: Record<string, ItemBody> = {
    approval: { type: "approval", kind: "command", title: "Run npm test?", can_allow_for_session: true, state: "pending" },
    question: {
      type: "question",
      state: "pending",
      prompts: [{ header: "Way", question: "Which way?", multi_select: false, options: [{ label: "Left" }, { label: "Right" }] }],
    },
    plan: { type: "plan_proposal", markdown: "Do it in two steps.", state: "pending" },
    queued: { type: "user_message", text: "And then this", images: [], mentions: [], queued: true },
  } as never;
  const withItem = (body: ItemBody, seed: Partial<Seed>): Partial<Seed> => {
    const snapshot = fixtures.snapshots[CHAT]!;
    const items = [...snapshot.items, { id: "last", at_ms: Date.now(), body }];
    return { ...seed, snapshots: { ...fixtures.snapshots, [CHAT]: { ...snapshot, items } } };
  };
  // A question is asked in the message box's place while it can be answered.
  const item = () =>
    within(document.querySelector<HTMLElement>('[data-item-id="last"], [data-queued-id="last"], .question-card')!);
  const live = () => item().queryAllByRole<HTMLButtonElement>("button").filter((b) => !b.matches(":disabled"));

  it("offers nothing on a draft issue, and does again once the session is back", async () => {
    const draft: IssueDraft = {
      id: "d1",
      project_id: "feresa",
      thread_id: CHAT,
      title: "Toast twice",
      body: "",
      labels: [],
      assignees: [],
      state: "draft",
      created_ms: 1,
      updated_ms: 1,
    };
    const body: ItemBody = { type: "issue_draft", draft_id: "d1", title: draft.title, status: "done" };
    const { conn } = await open({ ...withItem(body, {}), drafts: [draft] });
    fireEvent.click(item().getByRole("button", { name: "Show draft" }));
    const names = () => live().map((b) => b.getAttribute("aria-label") ?? b.textContent);
    expect(names()).toEqual(["Post", "Hide draft", "Discard", "Edit", "Post"]);
    fireEvent.click(item().getByRole("button", { name: "Edit" }));
    conn.emit("session.changed", sessionAt({ type: "moving", device: "Laptop" }));
    await settle();
    expect(names()).toEqual(["Hide draft"]);
    item().getByText("Not posted");
    conn.emit("session.changed", sessionAt(undefined));
    await settle();
    expect(names()).toContain("Save");
  });

  it("has no live answers to an approval, a question, a plan or a queued message", async () => {
    for (const [kind, body] of Object.entries(bodies)) {
      await open(withItem(body, {}));
      expect(live().length, `${kind} here`).toBeGreaterThan(0);
      cleanup();
      await open(withItem(body, { sessions: placed(moved) }));
      expect(live(), `${kind} moved`).toEqual([]);
      expect(item().queryByRole("textbox"), kind).toBeNull();
      if (kind !== "queued") item().getByText("Not answered");
      cleanup();
    }
  });

  it("says why the box is closed over a draft in it", async () => {
    const { conn } = await open();
    const reason = () => document.querySelector(".composer-locked")?.textContent;
    box()!.value = "and then the tests";
    fireEvent.input(box()!);
    conn.emit("session.changed", sessionAt({ type: "moving", device: "Laptop" }));
    await settle();
    expect(reason()).toBe("Moving to Laptop");
    conn.emit("session.changed", sessionAt(undefined));
    await settle();
    expect(reason()).toBeUndefined();
  });

  it("says an arriving session waits for a sender that is off, whatever step it is on", async () => {
    const coming = { arriving: { title: "From afar", project: "Feresa", project_id: "feresa" }, session_id: "afar" };
    const { conn, view } = await open({ devices: paired(), moves: [moveOf({ type: "sending", sent: 1, total: 2 }, coming)] });
    fireEvent.click(row(view, /From afar/));
    await settle();
    const foot = () => document.querySelector(".move-foot")!.textContent;
    expect(foot()).toBe("It starts by itself.");
    conn.emit("devices.changed", paired(false));
    await settle();
    expect(foot()).toBe("Laptop is off. This starts by itself once Laptop is back on.");
  });
});

const WITH_CORE = { app_version: "0.2.0", built_ms: 1, with_core: true, seamless: false, helper_changed: false };
const SEAMLESS = { ...WITH_CORE, seamless: true };
const WINDOW_ONLY = { ...WITH_CORE, with_core: false };

function updateShell(ready: UpdateReady) {
  let ask = () => {};
  const steps: string[] = [];
  const updates = {
    updateStatus: async () => ready,
    onUpdateReady: () => () => {},
    onUpdateAsked: (handler: () => void) => {
      ask = handler;
      return () => {};
    },
    updateSettled: async () => {},
    pageReady: async () => {},
    swapUpdate: async ({ seamless }: UpdateReady) => {
      steps.push("swap");
      return seamless;
    },
    undoUpdate: async () => void steps.push("undo"),
    relaunch: async () => {},
  } as unknown as UpdateShell;
  /** Runs `during` once, while the programs are swapped. */
  const onSwap = (during: () => void) => {
    const swap = updates.swapUpdate;
    updates.swapUpdate = async (offered) => {
      updates.swapUpdate = swap;
      const seamless = await swap(offered);
      during();
      return seamless;
    };
  };
  return { updates, steps, ask: () => ask(), onSwap };
}

describe("an update beside a move", () => {
  async function start(seed: Partial<Seed>, ready: UpdateReady = WITH_CORE) {
    vi.useFakeTimers();
    const { updates, steps, ask, onSwap } = updateShell(ready);
    const opened = open({ terminals: [], ...seed }, "toast", undefined, updates);
    await vi.advanceTimersByTimeAsync(100);
    const { conn, view } = await opened;
    const question = async () => {
      // An event just emitted arrives first, as it would before a click.
      await vi.advanceTimersByTimeAsync(0);
      ask();
      await vi.advanceTimersByTimeAsync(0);
      return within(view.getByRole("dialog", { name: "Update and restart Feresa?" }));
    };
    const waitForQuiet = (dialog: Awaited<ReturnType<typeof question>>) =>
      fireEvent.click(dialog.getByRole("button", { name: "Update when nothing is running" }));
    return { conn, view, steps, ask, onSwap, question, waitForQuiet };
  }

  it("waits for the move, and says what a restart does to it", async () => {
    const { conn, steps, question, waitForQuiet } = await start({
      sessions: resting([], placed(moved)),
      moves: [moveOf(HANDING)],
    });
    const dialog = await question();
    dialog.getByText(/^Running now: 1 session moving\./);
    waitForQuiet(dialog);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual([]);
    conn.emit("move.changed", moveOf({ type: "sending", sent: 1, total: 2 }));
    (await question()).getByText(/^The move of “Windows toast when done” to Laptop is called off/);
    conn.emit("move.changed", moveOf({ type: "done" }));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["swap"]);
  });

  it("waits for a session arriving here, and says what a restart does to it", async () => {
    const { conn, steps, question, waitForQuiet } = await start({
      sessions: resting(),
      moves: [moveOf({ type: "sending", sent: 1, total: 2 }, COMING)],
    });
    const dialog = await question();
    dialog.getByText(/^Running now: 1 session moving\./);
    dialog.getByText(ARRIVAL_STOPS);
    waitForQuiet(dialog);
    conn.emit("move.changed", moveOf(HANDING, COMING));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual([]);
    (await question()).getByText(ARRIVAL_GOES_ON);
    conn.emit("move.changed", moveOf({ type: "done" }, COMING));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["swap"]);
  });

  const SENDING: MovePhase = { type: "sending", sent: 1, total: 2 };
  const EARLY: MovePhase[] = [{ type: "waiting" }, { type: "closing" }, SENDING, { type: "starting" }];
  for (const [way, extra, sentence] of [
    ["leaving", {}, /^The move of “Windows toast when done” to Laptop is called off/],
    ["arriving", COMING, ARRIVAL_STOPS],
  ] as const) {
    it(`asks before a handed-over update breaks the move of a session that is ${way}`, async () => {
      const { conn, steps, question, waitForQuiet } = await start({ sessions: resting() }, SEAMLESS);
      for (const phase of EARLY) {
        conn.emit("move.changed", moveOf(phase, extra));
        const dialog = await question();
        dialog.getByText(sentence);
        dialog.getByText("Agents and terminals keep running.");
        dialog.getByRole("button", { name: "Update and restart" });
        expect(steps).toEqual([]);
      }
      waitForQuiet(await question());
      await vi.advanceTimersByTimeAsync(10_000);
      expect(steps).toEqual([]);
      conn.emit("move.changed", moveOf({ type: "failed", why: "Laptop went off." }, extra));
      await vi.advanceTimersByTimeAsync(10_000);
      expect(steps).toEqual(["swap"]);
      expect(takeHandover()?.nothingStopped).toBe(true);
    });

    it(`holds a handed-over update no longer than to the hand-over of a session that is ${way}`, async () => {
      const working = resting(["issue-view"]);
      const { conn, steps, question, waitForQuiet } = await start({ sessions: working, moves: [moveOf(SENDING, extra)] }, SEAMLESS);
      waitForQuiet(await question());
      await vi.advanceTimersByTimeAsync(10_000);
      expect(steps).toEqual([]);
      conn.emit("move.changed", moveOf(HANDING, extra));
      await vi.advanceTimersByTimeAsync(10_000);
      expect(steps).toEqual(["swap"]);
    });
  }

  it("a handed-over update pressed during the hand-over goes in unasked", async () => {
    const { view, steps, ask } = await start({ sessions: placed(moved), moves: [moveOf(HANDING)] }, SEAMLESS);
    ask();
    await vi.advanceTimersByTimeAsync(0);
    expect(view.queryByRole("dialog")).toBeNull();
    expect(steps).toEqual(["swap"]);
    expect(takeHandover()?.nothingStopped).toBe(true);
  });

  it("a move that starts during the swap puts a waiting handed-over update off", async () => {
    const { conn, steps, onSwap, question, waitForQuiet } = await start(
      { sessions: resting(["issue-view"]), moves: [moveOf(SENDING)] },
      SEAMLESS,
    );
    waitForQuiet(await question());
    onSwap(() => conn.emit("move.changed", moveOf(SENDING, COMING)));
    conn.emit("move.changed", moveOf({ type: "done" }));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["swap", "undo"]);
    expect(called(conn, "core.handover")).toHaveLength(0);
    conn.emit("move.changed", moveOf(HANDING, COMING));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["swap", "undo", "swap"]);
    expect(takeHandover()?.nothingStopped).toBe(true);
  });

  it("a move that starts during the swap of a pressed update is asked about", async () => {
    const { conn, view, steps, ask, onSwap } = await start({ sessions: resting() }, SEAMLESS);
    onSwap(() => conn.emit("move.changed", moveOf(SENDING)));
    ask();
    await vi.advanceTimersByTimeAsync(0);
    expect(steps).toEqual(["swap", "undo"]);
    expect(called(conn, "core.handover")).toHaveLength(0);
    const dialog = within(view.getByRole("dialog", { name: "Update and restart Feresa?" }));
    dialog.getByText(/^The move of “Windows toast when done” to Laptop is called off/);
    fireEvent.click(dialog.getByRole("button", { name: "Update and restart" }));
    await vi.advanceTimersByTimeAsync(0);
    expect(steps).toEqual(["swap", "undo", "swap"]);
    expect(called(conn, "core.handover")).toHaveLength(1);
  });

  it("does not say nothing was stopped after breaking a move", async () => {
    const { conn, steps, question } = await start({ sessions: resting(), moves: [moveOf(SENDING)] }, SEAMLESS);
    fireEvent.click((await question()).getByRole("button", { name: "Update and restart" }));
    await vi.advanceTimersByTimeAsync(0);
    expect(steps).toEqual(["swap"]);
    expect(called(conn, "core.handover")).toHaveLength(1);
    expect(takeHandover()?.nothingStopped).toBe(false);
  });

  it("a window-only update goes in beside a move, by itself or when pressed", async () => {
    const byItself = await start({ sessions: resting(), moves: [moveOf(SENDING)] }, WINDOW_ONLY);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(byItself.steps).toEqual(["swap"]);
    cleanup();
    vi.useRealTimers();
    const pressed = await start({ sessions: resting(), moves: [moveOf(SENDING)] }, WINDOW_ONLY);
    pressed.ask();
    await vi.advanceTimersByTimeAsync(0);
    expect(pressed.view.queryByRole("dialog")).toBeNull();
    expect(pressed.steps).toEqual(["swap"]);
    expect(takeHandover()?.nothingStopped).toBe(true);
  });

  it("counts a moving session whose move is not listed yet", async () => {
    for (const ready of [WITH_CORE, SEAMLESS]) {
      const { conn, steps, question, waitForQuiet } = await start(
        { sessions: resting([], placed({ type: "moving", device: "Laptop" })) },
        ready,
      );
      const dialog = await question();
      dialog.getByText(/^The move of “Windows toast when done” to Laptop is called off/);
      waitForQuiet(dialog);
      await vi.advanceTimersByTimeAsync(10_000);
      expect(steps).toEqual([]);
      conn.emit("session.changed", sessionAt(undefined));
      await vi.advanceTimersByTimeAsync(10_000);
      expect(steps).toEqual(["swap"]);
      cleanup();
      vi.useRealTimers();
    }
  });

  it("does not wait for an arriving session whose move is gone", async () => {
    const { conn, steps, question, waitForQuiet } = await start({
      sessions: resting(["toast"]).map((s) => (s.id === "snooze" ? { ...s, place: LEFT_OVER } : s)),
    });
    const dialog = await question();
    dialog.getByText(/^Running now: 1 agent working\./);
    waitForQuiet(dialog);
    await vi.advanceTimersByTimeAsync(3_000);
    expect(steps).toEqual([]);
    conn.emit("session.changed", { ...sessionAt(undefined), status: "idle" });
    await vi.advanceTimersByTimeAsync(10_000);
    expect(steps).toEqual(["swap"]);
  });
});

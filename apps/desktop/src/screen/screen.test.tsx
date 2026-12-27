import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { createFakeBrowser } from "../browser/fake";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { PageAnswer } from "../protocol/PageAnswer";
import type { ScreenAsk } from "../protocol/ScreenAsk";
import type { ScreenTask } from "../protocol/ScreenTask";
import type { ScreenTold } from "../protocol/ScreenTold";
import type { ScreenShell } from "./shell";

vi.mock("../chat/ChatView", () => ({ ChatView: () => document.createElement("section") }));
vi.mock("./sound", () => ({ createSound: () => ({ take() {}, rest() {}, close() {} }) }));
vi.mock("./measure", async (original) => ({
  ...(await original<typeof import("./measure")>()),
  measureScreen: async () => ({ width: 2560, height: 1440, hz: 155 }),
}));
vi.mock("./video", () => ({
  createVideo(on: { drawn(): void; shown(seq: number): void; lost(): void }) {
    let changes = 0;
    return {
      canvas: Object.assign(document.createElement("canvas"), { width: 2560, height: 1440 }),
      take(isKey: boolean, seq: number) {
        if (!isKey) return on.lost();
        changes++;
        on.shown(seq);
        on.drawn();
      },
      reset() {},
      picture: (most: number) => `data:image/jpeg;base64,${most}`,
      whole: async () => new Uint8Array(3),
      changes: () => changes,
      stillFor: () => (changes === 0 ? undefined : 10_000),
      close() {},
    };
  },
}));

const SESSION = "issue-view";
const THREAD = "issue-view-claude";
const LAPTOP = "5f0c".repeat(16);
const MINI = "a91e".repeat(16);

class Socket extends EventTarget {
  readyState: number = WebSocket.OPEN;
  readonly asks: ScreenAsk[] = [];
  /** What it answers to an input. */
  onAsk: (ask: ScreenAsk) => void = () => {};
  constructor(readonly path: string) {
    super();
  }
  send(text: string) {
    const ask = JSON.parse(text) as ScreenAsk;
    this.asks.push(ask);
    this.onAsk(ask);
  }
  tell(told: ScreenTold) {
    this.dispatchEvent(new MessageEvent("message", { data: JSON.stringify(told) }));
  }
  picture(seq: number, isKey = true) {
    const data = new ArrayBuffer(8);
    const head = new DataView(data);
    head.setUint8(0, 1);
    head.setUint8(1, isKey ? 1 : 0);
    head.setUint32(2, seq, true);
    this.dispatchEvent(new MessageEvent("message", { data }));
  }
  close(code = 1005, reason = "") {
    if (this.readyState === WebSocket.CLOSED) return;
    this.readyState = WebSocket.CLOSED;
    this.dispatchEvent(new CloseEvent("close", { code, reason }));
  }
  /** What was done with the mouse and the keys, by the owner and by Claude. */
  inputs = () => this.asks.map((one) => (one.ask === "from_claude" ? one.input : one)).filter(({ ask }) => !["start", "watch", "shown", "key_frame", "own_screen"].includes(ask));
}

async function show({ tabs = {}, only = false, guarded = false as boolean | "not said" } = {}) {
  localStorage.setItem("feresa.session", SESSION);
  localStorage.setItem("feresa.tabs", JSON.stringify({ [SESSION]: { front: `chat:${THREAD}`, closed: [], diffs: [], pages: [], ...tabs } }));
  const laptop = { id: LAPTOP, name: "Laptop", kind: "laptop" as const, online: true };
  const devices = { name: "PC", kind: "desktop" as const, linked: true, addresses: [], devices: [laptop, ...(only ? [] : [{ id: MINI, name: "Mini", kind: "desktop" as const, online: true }])] };
  const conn = createFakeConnection({ ...structuredClone(fixtures), devices: { id: "c0de".repeat(16), ...devices } as never });
  const asked = vi.spyOn(conn, "request");
  const sockets: Socket[] = [];
  let see: (seen: boolean) => void = () => {};
  /** Closes the next connections at once with this. */
  const meets: { closes?: [number, string] } = {};
  const shell = {
    connect: vi.fn(async (path: string) => {
      const socket = new Socket(path);
      sockets.push(socket);
      const { closes } = meets;
      socket.onAsk = (ask) => {
        if (ask.ask === "watch" && ask.on) socket.picture(1);
        if (ask.ask !== "start") return;
        socket.tell({ told: "ready", width: 2560, height: 1440, hz: 155, own_screen: ask.own_screen });
        if (guarded !== "not said") socket.tell({ told: "guarded", on: guarded });
      };
      if (closes !== undefined) {
        socket.onAsk = () => {};
        queueMicrotask(() => queueMicrotask(() => socket.close(...closes)));
      }
      return socket as unknown as WebSocket;
    }),
    save: vi.fn(async () => "Laptop.png"),
    copied: async () => undefined,
    onSeen(handler: typeof see) {
      see = handler;
      handler(true);
      return () => {};
    },
  } satisfies ScreenShell;
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App browser={createFakeBrowser()} screens={shell} />
    </ConnectionContext.Provider>
  ));
  await view.findByRole("tablist");
  await new Promise((done) => setTimeout(done, 0));
  let id = 0;
  const answers = () =>
    new Map(asked.mock.calls.flatMap(([method, params]) => {
      if (method !== "browser.answer") return [];
      const { id, answer } = params as { id: number; answer: PageAnswer };
      return [[id, answer] as const];
    }));
  return {
    ...view,
    shell,
    sockets,
    meets,
    see: (seen: boolean) => see(seen),
    last: () => sockets.at(-1)!,
    ask(task: ScreenTask) {
      const mine = ++id;
      conn.emit("screen.asked", { id: mine, thread_id: THREAD, session_id: SESSION, task });
      return waitFor(() => answers().get(mine) ?? Promise.reject(new Error("no answer")), { timeout: 5_000 });
    },
    async ends() {
      const thread = (await conn.request("thread.list", { session_id: SESSION })).find(({ id }) => id === THREAD)!;
      conn.emit("thread.changed", { ...thread, status: "idle" });
    },
    tab: () => view.queryAllByRole("tab").find((tab) => /^(Laptop|Mini|Screen)/.test(tab.textContent ?? "")),
    front: () => view.getAllByRole("tab").find((tab) => tab.getAttribute("aria-selected") === "true")?.textContent,
    stage: () => view.findByRole("application", { name: "Laptop, its screen" }),
    preview: () => view.queryByRole("region", { name: "Claude's screen" }),
  };
}

const inFront = { tabs: { screen: LAPTOP, front: `screen:${SESSION}` } };

beforeEach(() => {
  localStorage.clear();
  window.innerWidth = 1440;
  Object.assign(HTMLElement.prototype, { setPointerCapture() {} });
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(1280);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(720);
  vi.stubGlobal("ResizeObserver", class {
    constructor(private readonly told: () => void) {}
    observe() { this.told(); }
    unobserve() {}
    disconnect() {}
  });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("the Screen tab", () => {
  it("every_paired_computer_is_in_the_plus_menu", async () => {
    const one = await show({ only: true });
    fireEvent.click(one.getByRole("button", { name: "New tab" }));
    fireEvent.click(one.getByRole("menuitem", { name: "Devices" }));
    fireEvent.click(one.getByRole("menuitem", { name: "Laptop" }));
    expect(one.front()).toBe("Laptop");
    await one.stage();
    cleanup();
    localStorage.clear();
    const two = await show();
    fireEvent.click(two.getByRole("button", { name: "New tab" }));
    fireEvent.click(two.getByRole("menuitem", { name: "Devices" }));
    fireEvent.click(await two.findByRole("menuitem", { name: "Mini" }));
    expect(two.front()).toBe("Mini");
  });

  it("asks_for_this_screens_size_and_rate_and_watches_only_while_it_is_seen", async () => {
    const app = await show(inFront);
    await waitFor(() => expect(app.sockets).toHaveLength(1));
    const { path, asks } = app.last();
    expect(path).toBe(`/screen/${LAPTOP}`);
    await waitFor(() => expect(asks).toContainEqual({ ask: "shown", seq: 1 }));
    expect(asks.slice(0, 2)).toEqual([{ ask: "start", width: 2560, height: 1440, hz: 155, own_screen: false, from: "PC" }, { ask: "watch", on: true }]);
    app.see(false);
    expect(asks.at(-1)).toEqual({ ask: "watch", on: false });
    app.see(true);
    expect(asks.findLast(({ ask }) => ask === "watch")).toEqual({ ask: "watch", on: true });
    fireEvent.click(app.getAllByRole("tab")[0]!);
    expect(asks.findLast(({ ask }) => ask === "watch")).toEqual({ ask: "watch", on: false });
    expect(app.last().readyState).toBe(WebSocket.OPEN);
    fireEvent.click(app.getByRole("button", { name: "Close Laptop" }));
    await waitFor(() => expect(app.last().readyState).toBe(WebSocket.CLOSED));
  });

  it("comes_back_by_itself_after_a_drop", async () => {
    const app = await show(inFront);
    await waitFor(() => expect(app.queryByText("Connecting to Laptop")).toBeNull());
    app.last().close(1006);
    expect(app.getByText("Connecting to Laptop")).toBeTruthy();
    await waitFor(() => expect(app.sockets).toHaveLength(2), { timeout: 3_000 });
    await waitFor(() => expect(app.queryByText("Connecting to Laptop")).toBeNull());
  });

  it("says_why_it_is_away_and_goes_on_trying_quietly", async () => {
    const app = await show({ tabs: { screen: LAPTOP } });
    app.meets.closes = [4000, "It did not answer."];
    fireEvent.click(app.tab()!);
    expect(await app.findByText("It did not answer.")).toBeTruthy();
    expect(app.sockets).toHaveLength(1);
    await waitFor(() => expect(app.sockets).toHaveLength(2), { timeout: 3_000 });
    expect(app.queryByText("Connecting to Laptop")).toBeNull();
    app.meets.closes = undefined;
    await waitFor(() => expect(app.queryByText("It did not answer.")).toBeNull(), { timeout: 4_000 });
  });

  it("says_why_it_ended_and_begins_again_only_when_asked", async () => {
    const app = await show(inFront);
    await waitFor(() => expect(app.sockets).toHaveLength(1));
    app.last().tell({ told: "ended", why: "Somebody ended it on Laptop." });
    app.last().close(1000);
    expect(await app.findByText("Somebody ended it on Laptop.")).toBeTruthy();
    await new Promise((done) => setTimeout(done, 700));
    expect(app.sockets).toHaveLength(1);
    fireEvent.click(app.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(app.sockets).toHaveLength(2));
  });

  it("is_set_up_with_a_button_once", async () => {
    const app = await show({ tabs: { screen: LAPTOP } });
    app.meets.closes = [4002, ""];
    fireEvent.click(app.tab()!);
    const button = await app.findByRole("button", { name: "Set up on Laptop" });
    app.meets.closes = [4000, "Nobody said yes to Windows."];
    fireEvent.click(button);
    expect(await app.findByText(/Say yes to Windows there/)).toBeTruthy();
    await waitFor(() => expect(app.last().path).toBe(`/screen/${LAPTOP}/setup`));
    await app.findByText("Nobody said yes to Windows.");
    app.meets.closes = undefined;
    fireEvent.click(await app.findByRole("button", { name: "Set up on Laptop" }));
    await waitFor(() => expect(app.sockets).toHaveLength(3));
    app.last().close(4003);
    await waitFor(() => expect(app.last().path).toBe(`/screen/${LAPTOP}`));
    await waitFor(() => expect(app.queryByText(/Say yes to Windows/)).toBeNull());
  });

  it("the_mouse_and_the_keys_go_there_and_nothing_stays_held", async () => {
    const app = await show(inFront);
    const stage = await app.stage();
    await waitFor(() => expect(app.queryByText("Connecting to Laptop")).toBeNull());
    fireEvent.mouseMove(stage, { clientX: 640, clientY: 180 });
    fireEvent.mouseDown(stage, { clientX: 640, clientY: 180, button: 2 });
    fireEvent.wheel(stage, { deltaY: 100 });
    fireEvent.keyDown(stage, { code: "ControlLeft", ctrlKey: true });
    fireEvent.keyDown(stage, { code: "KeyC", ctrlKey: true });
    fireEvent.keyDown(stage, { code: "KeyT", ctrlKey: true });
    fireEvent.blur(stage);
    expect(app.last().inputs()).toEqual([
      { ask: "move", x: 0.5, y: 0.25 },
      { ask: "move", x: 0.5, y: 0.25 },
      { ask: "button", button: "right", down: true },
      { ask: "wheel", x: 0, y: -120 },
      { ask: "key", code: "ControlLeft", down: true },
      { ask: "key", code: "KeyC", down: true },
      { ask: "let_go" },
    ]);
  });

  it("the_buttons_come_up_at_the_bottom_edge_and_do_what_they_say", async () => {
    const app = await show(inFront);
    const stage = await app.stage();
    await waitFor(() => expect(app.queryByText("Connecting to Laptop")).toBeNull());
    const pill = app.getByRole("toolbar", { name: "Laptop’s screen" });
    const press = (name: string) => fireEvent.click(within(pill).getByRole("button", { name }));
    await waitFor(() => expect(pill.classList).not.toContain("is-up"), { timeout: 4_000 });
    vi.spyOn(stage.parentElement!, "getBoundingClientRect").mockReturnValue({ bottom: 720 } as DOMRect);
    fireEvent.pointerMove(stage, { clientY: 600 });
    expect(pill.classList).not.toContain("is-up");
    fireEvent.pointerMove(stage, { clientY: 715 });
    expect(pill.classList).toContain("is-up");
    press("Turn Laptop’s own screen on");
    expect(app.last().asks.at(-1)).toEqual({ ask: "own_screen", on: true });
    expect(JSON.parse(localStorage.getItem("feresa.screens")!)).toEqual({ [LAPTOP]: { ownScreen: true } });
    press("Save a picture");
    expect(await app.findByText("Saved in Downloads: Laptop.png")).toBeTruthy();
    press("Send picture to chat");
    expect(await app.findByText("Picture of the screen")).toBeTruthy();
    press("Disconnect");
    expect(app.tab()).toBeUndefined();
    await waitFor(() => expect(app.last().readyState).toBe(WebSocket.CLOSED));
  });

  it("nothing_connects_before_a_remembered_tab_is_looked_at", async () => {
    const app = await show({ tabs: { screen: LAPTOP } });
    await new Promise((done) => setTimeout(done, 50));
    expect(app.tab()!.textContent).toBe("Laptop");
    expect(app.shell.connect).not.toHaveBeenCalled();
  });
});

describe("Claude's use of a screen", () => {
  it("opens_behind_the_chat_and_its_unseen_tab_goes_with_the_turn", async () => {
    const app = await show({ only: true });
    const front = app.front();
    expect(await app.ask({ tool: "open" })).toEqual({ text: "Laptop's screen is open.", image: { media_type: "image/jpeg", data_base64: "1600" } });
    expect(app.front()).toBe(front);
    expect(app.tab()!.querySelector(".claude-mark")).not.toBeNull();
    expect(within(app.preview()!).getByText("Laptop")).toBeTruthy();
    await app.ends();
    await waitFor(() => expect(app.tab()).toBeUndefined());
    expect(app.last().readyState).toBe(WebSocket.CLOSED);
  });

  it("is_asked_which_of_several", async () => {
    const app = await show();
    expect(await app.ask({ tool: "open" })).toEqual({ failed: true, text: "Say which computer: Laptop, Mini." });
    expect(await app.ask({ tool: "look" })).toEqual({ failed: true, text: expect.stringContaining("screen_open") });
    expect((await app.ask({ tool: "open", device: "laptop" })).failed).toBeUndefined();
  });

  it("a_click_lands_where_the_picture_shows_it", async () => {
    const app = await show({ only: true });
    await app.ask({ tool: "open" });
    // The picture is 1600 by 900.
    expect((await app.ask({ tool: "act", action: "click", at: "400,450" })).text).toContain("Clicked 400,450.");
    expect(app.last().inputs()).toEqual([
      { ask: "move", x: 0.25, y: 0.5 },
      { ask: "button", button: "left", down: true },
      { ask: "button", button: "left", down: false },
    ]);
    expect(await app.ask({ tool: "act", action: "click", at: "1700,2" })).toEqual({ failed: true, text: expect.stringContaining("1600 by 900") });
    expect(app.last().inputs()).toHaveLength(3);
  });

  it("types_presses_and_scrolls", async () => {
    const app = await show({ only: true });
    await app.ask({ tool: "open" });
    await app.ask({ tool: "act", action: "type", text: "番剧 ".repeat(20) });
    await app.ask({ tool: "act", action: "press", text: "ctrl+c" });
    await app.ask({ tool: "act", action: "scroll", at: "0,0", text: "down 2" });
    const inputs = app.last().inputs();
    expect(inputs.splice(0, 2).map((one) => (one.ask === "type" ? one.text : "")).join("")).toBe("番剧 ".repeat(20));
    expect(inputs).toEqual([
      { ask: "key", code: "ControlLeft", down: true },
      { ask: "key", code: "KeyC", down: true },
      { ask: "key", code: "KeyC", down: false },
      { ask: "key", code: "ControlLeft", down: false },
      { ask: "move", x: 0, y: 0 },
      { ask: "wheel", x: 0, y: -120 },
      { ask: "wheel", x: 0, y: -120 },
    ]);
    // The laptop itself refuses those while an admin prompt is there.
    const unmarked = app.last().asks.filter(({ ask }) => ["type", "key", "move", "wheel", "button"].includes(ask));
    expect(unmarked).toEqual([]);
  });

  it.each([true, "not said"] as const)("nothing_is_done_while_the_lock_screen_or_an_admin_prompt_is_in_view_%s", async (guarded) => {
    const app = await show({ only: true, guarded });
    await app.ask({ tool: "open" });
    for (const task of [{ action: "click", at: "5,5" }, { action: "type", text: "secret" }, { action: "press", text: "enter" }] as const) {
      expect(await app.ask({ tool: "act", ...task })).toEqual({ failed: true, text: expect.stringMatching(/only the owner may deal with\. Nothing was done\./) });
    }
    expect(app.last().inputs()).toEqual([]);
    app.last().tell({ told: "guarded", on: false });
    expect((await app.ask({ tool: "act", action: "press", text: "enter" })).failed).toBeUndefined();
  });

  it("a_picture_that_was_lost_is_always_asked_for_in_the_end", async () => {
    const app = await show({ only: true });
    await app.ask({ tool: "open" });
    const socket = app.last();
    const asked = () => socket.asks.filter(({ ask }) => ask === "key_frame").length;
    socket.picture(2, false);
    await vi.waitFor(() => expect(asked()).toBeGreaterThan(0));
    const before = asked();
    socket.picture(3, false);
    await vi.waitFor(() => expect(asked()).toBe(before + 1), { timeout: 3000 });
  });

  it("a_prompt_that_comes_during_a_drag_stops_it_there", async () => {
    const app = await show({ only: true });
    await app.ask({ tool: "open" });
    const socket = app.last();
    socket.onAsk = (ask) => ask.ask === "from_claude" && ask.input.ask === "move" && ask.input.x > 0.25 && socket.tell({ told: "guarded", on: true });
    const answer = await app.ask({ tool: "act", action: "drag", at: "0,0", to: "800,0" });
    expect(answer).toEqual({ failed: true, text: expect.stringContaining("stopped part way") });
    const moves = socket.inputs().filter(({ ask }) => ask === "move");
    expect(moves.at(-1)).toEqual({ ask: "move", x: 0.275, y: 0 });
    expect(socket.inputs().at(-1)).toEqual({ ask: "let_go" });
  });

  it("one_the_owner_took_over_is_refused_until_it_is_given_back", async () => {
    const app = await show({ only: true });
    await app.ask({ tool: "open" });
    fireEvent.click(within(app.preview()!).getByRole("button", { name: "Open the screen" }));
    let now = 1e6;
    vi.spyOn(performance, "now").mockImplementation(() => (now += 1000));
    const card = () => within(app.getByRole("group", { name: "Claude on this screen" }));
    fireEvent.click(card().getByRole("button", { name: "Take over" }));
    const before = app.last().inputs().length;
    expect(await app.ask({ tool: "act", action: "click", at: "1,1" })).toMatchObject({ failed: true, text: expect.stringContaining("took the screen over") });
    expect(app.last().inputs()).toHaveLength(before);
    const buttons = app.container.querySelector(".screen-pill")!;
    await vi.waitFor(() => expect(buttons.classList).not.toContain("is-up"), { timeout: 5000 });
    const shorten = card().getByRole("button", { name: "Shorten" });
    expect(fireEvent.mouseDown(shorten)).toBe(false);
    fireEvent.click(shorten);
    expect(buttons.classList).toContain("is-up");
    expect(app.queryByRole("group", { name: "Claude on this screen" })).toBeNull();
    const logo = app.getByRole("button", { name: "Show Claude's card" });
    expect(logo.closest("[role=toolbar]")).not.toBeNull();
    fireEvent.click(logo);
    fireEvent.click(card().getByRole("button", { name: "Give back" }));
    vi.mocked(performance.now).mockRestore();
    expect((await app.ask({ tool: "look" })).failed).toBeUndefined();
  });

  it("one_that_is_not_set_up_is_left_open_for_the_owner", async () => {
    const app = await show({ only: true });
    app.meets.closes = [4002, ""];
    expect(await app.ask({ tool: "open" })).toEqual({ failed: true, text: expect.stringContaining("not set up") });
    await app.ends();
    await new Promise((done) => setTimeout(done, 20));
    expect(app.tab()).toBeTruthy();
  });
});

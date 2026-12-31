import { cleanup, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PartReader } from "../../electron/simulator/parts";
import type { Browsing } from "../browser/browsing";
import type { AppState } from "../state/app";
import { isFeresas, keyOf, usageOf } from "./keys";
import type { Simulator, SimulatorOrder, SimulatorShell, SimulatorState } from "./shell";
import { createSimulators } from "./simulators";
import { SimulatorTab } from "./SimulatorTab";
import { createFinger, placeOn } from "./touch";

const message = (kind: string, body: string) => {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(body.length + 1);
  return Buffer.concat([length, Buffer.from(kind + body)]);
};

describe("what a simulator's connection says", () => {
  const read = (chunks: Buffer[]) => {
    const heard: string[] = [];
    const reader = new PartReader({
      step: (step) => heard.push(step),
      begin: () => heard.push("begun"),
      part: ({ kind, data }) => heard.push(`${kind} ${Buffer.from(data).toString()}`),
    });
    for (const chunk of chunks) reader.push(chunk);
    return { heard, words: reader.words };
  };
  const whole = Buffer.concat([Buffer.from("step: starting\nhm\n\0feresa\n"), message("s", "{}"), message("k", "step: 1\n"), message("d", "b")]);
  const heard = ["starting", "begun", "size {}", "key step: 1\n", "delta b"];

  it("is_the_same_however_it_is_cut", () => {
    expect(read([whole])).toEqual({ heard, words: "hm\n" });
    expect(read([...whole].map((byte) => Buffer.from([byte])))).toEqual({ heard, words: "hm\n" });
  });

  it("keeps_the_words_of_a_refusal", () => {
    const refused = read([Buffer.from("the Mac is on battery at 12%: not building\n")]);
    expect(refused).toEqual({ heard: [], words: "the Mac is on battery at 12%: not building\n" });
  });
});

describe("the owner's mouse and keys", () => {
  it("a_place_on_a_turned_phone_is_the_upright_screens", () => {
    const box = { left: 100, top: 50, width: 200, height: 100 };
    expect(placeOn(box, false, 150, 75)).toEqual({ x: 0.25, y: 0.25 });
    // Turned to the left, the top of the phone is at the left and its left side is at the bottom.
    expect(placeOn(box, true, 100, 150)).toEqual({ x: 0, y: 0 });
    expect(placeOn(box, true, 300, 150)).toEqual({ x: 0, y: 1 });
    expect(placeOn(box, true, 100, 50)).toEqual({ x: 1, y: 0 });
  });

  it("a_turn_of_the_wheel_is_one_swipe_that_is_lifted", () => {
    vi.useFakeTimers();
    const sent: SimulatorOrder[] = [];
    const finger = createFinger((order) => sent.push(order));
    for (let i = 0; i < 3; i++) finger.wheel({ x: 0.5, y: 0.5 }, { x: 0, y: -0.1 });
    expect(sent.map((order) => order.do === "touch" && order.phase)).toEqual(["down", "move", "move", "move"]);
    vi.advanceTimersByTime(200);
    expect(sent.at(-1)).toMatchObject({ phase: "up" });
    expect(sent).toHaveLength(5);
    vi.useRealTimers();
  });

  it("a_drag_from_the_bottom_as_it_is_seen_goes_home", () => {
    const edges = (at: { x: number; y: number }, turned: boolean) => {
      const sent: SimulatorOrder[] = [];
      createFinger((order) => sent.push(order)).down(at, turned);
      return sent.map((order) => order.do === "touch" && order.edge);
    };
    expect([edges({ x: 0.5, y: 0.99 }, false), edges({ x: 0.01, y: 0.5 }, false)]).toEqual([[3], [0]]);
    expect([edges({ x: 0.5, y: 0.99 }, true), edges({ x: 0.01, y: 0.5 }, true)]).toEqual([[0], [2]]);
  });

  it("keys_are_named_by_their_place", () => {
    expect([usageOf("KeyA"), usageOf("KeyZ"), usageOf("Digit1"), usageOf("Digit0"), usageOf("F12"), usageOf("Enter")]).toEqual([
      0x04, 0x1d, 0x1e, 0x27, 0x45, 0x28,
    ]);
    expect([keyOf("a"), keyOf("A"), keyOf("@"), keyOf("/"), keyOf("|"), keyOf(" ")]).toEqual([
      { usage: 0x04, shift: false }, { usage: 0x04, shift: true }, { usage: 0x1f, shift: true },
      { usage: 0x38, shift: false }, { usage: 0x31, shift: true }, { usage: 0x2c, shift: false },
    ]);
    expect([keyOf("你"), keyOf("é"), keyOf("€")]).toEqual([undefined, undefined, undefined]);
    expect(usageOf("LaunchMail")).toBeUndefined();
    expect(isFeresas({ ctrlKey: true, altKey: false, code: "KeyT" })).toBe(true);
    expect(isFeresas({ ctrlKey: true, altKey: false, code: "KeyC" })).toBe(false);
  });
});

const mac: Simulator[] = [
  { udid: "A", name: "iPhone 18 Pro", system: "iOS 27.2", pad: false, on: false },
  { udid: "B", name: "Feresa iPhone", system: "iOS 27.2", pad: false, on: false },
];

function createFake() {
  let tell: (state: SimulatorState) => void = () => {};
  const shell = {
    list: vi.fn(async () => mac),
    show: vi.fn(async () => {}),
    rest: vi.fn(async () => {}),
    finish: vi.fn(async () => {}),
    leave: vi.fn(async () => {}),
    shut: vi.fn(async () => {}),
    order: vi.fn(async () => {}),
    watch: vi.fn(async () => {}),
    copy: vi.fn(async () => {}),
    onUsed: () => () => {},
    save: vi.fn(async () => "a.png"),
    onState(handler: typeof tell) {
      tell = handler;
      return () => {};
    },
    onClosed: () => () => {},
    onPart: () => () => {},
  } satisfies SimulatorShell;
  return { shell, tell: (state: SimulatorState) => tell(state) };
}

describe("the Simulator tab", () => {
  beforeEach(() => localStorage.clear());
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  function open(before: (shell: ReturnType<typeof createFake>["shell"]) => void = () => {}) {
    const fake = createFake();
    before(fake.shell);
    const [open, setOpen] = createSignal(["s1", "s2"]);
    const state = { hasSimulator: (id: string) => open().includes(id), lists: () => ({ state: "ready" }) } as unknown as AppState;
    let simulators!: ReturnType<typeof createSimulators>;
    const browsing = { sending: { thing: () => undefined }, claudeCard: { short: () => false } } as unknown as Browsing;
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({} as never);
    vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
    const view = render(() => {
      simulators = createSimulators(fake.shell, state);
      return <SimulatorTab sessionId="s1" project="Feresa" simulators={simulators} browsing={browsing} attempt={async (_, act) => act()} />;
    });
    return { ...fake, ...view, simulators, setOpen };
  }

  it("the_projects_own_is_a_card_and_a_pick_starts_it", async () => {
    const { shell } = open();
    const card = await screen.findByRole("button", { name: /Feresa iPhone/ });
    expect(card.closest("section")!.getAttribute("aria-label")).toBe("Your simulators");
    expect(screen.getByRole("button", { name: /iPhone 18 Pro/ }).closest("section")!.getAttribute("aria-label")).toBe("On the Mac");
    expect(shell.show).not.toHaveBeenCalled();
    card.click();
    await waitFor(() => expect(shell.show).toHaveBeenCalledWith("B", false));
  });

  it("says_why_it_ended_and_offers_the_simulators_again", async () => {
    const { tell, shell, simulators } = open();
    (await screen.findByRole("button", { name: /Feresa iPhone/ })).click();
    tell({ udid: "B", state: "off", why: "The Mac went out of reach." });
    expect((await screen.findByRole("status")).textContent).toBe("Feresa iPhone is off. The Mac went out of reach.");
    await screen.findByRole("button", { name: /iPhone 18 Pro/ });
    shell.show.mockClear();
    screen.getByRole("button", { name: "Start again" }).click();
    await waitFor(() => expect(shell.show).toHaveBeenCalledWith("B", false));
    expect(simulators.isPicked("B")).toBe(true);
  });

  it("closing_the_last_tab_that_shows_one_leaves_it", async () => {
    const { shell, simulators, setOpen } = open();
    (await screen.findByRole("button", { name: /Feresa iPhone/ })).click();
    simulators.choose("s2", mac[1]!);
    setOpen(["s2"]);
    expect(shell.leave).not.toHaveBeenCalled();
    setOpen([]);
    await waitFor(() => expect(shell.leave).toHaveBeenCalledWith("B"));
    expect(simulators.holding()).toEqual([]);
  });

  it("stays_turned_while_it_runs_and_starts_upright", async () => {
    const { tell, simulators } = open();
    (await screen.findByRole("button", { name: /Feresa iPhone/ })).click();
    simulators.turn("B");
    tell({ udid: "B", state: "running" });
    expect(simulators.isTurned("B")).toBe(true);
    tell({ udid: "B", state: "off" });
    expect(simulators.isTurned("B")).toBe(false);
  });

  it("a_mac_that_does_not_answer_can_be_asked_again", async () => {
    const { shell } = open((fake) => fake.list.mockRejectedValueOnce(new Error("The Mac does not answer.")));
    await screen.findByText("The Mac does not answer.");
    expect(screen.queryByRole("button", { name: /iPhone 18 Pro/ })).toBeNull();
    screen.getByRole("button", { name: "Try again" }).click();
    await screen.findByRole("button", { name: /iPhone 18 Pro/ });
    expect(shell.list).toHaveBeenCalledTimes(2);
  });
});

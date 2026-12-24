import { batch, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { type Ask, type ClaudeWork, createWorks, isWorking } from "../browser/works";
import type { Connection } from "../client/connection";
import type { Attempt } from "../flows/Notice";
import type { ImageInput } from "../protocol/ImageInput";
import type { MacCommand } from "../protocol/MacCommand";
import type { PageAnswer } from "../protocol/PageAnswer";
import type { SimulatorAsked } from "../protocol/SimulatorAsked";
import type { SimulatorTask } from "../protocol/SimulatorTask";
import { carry } from "../shell/carry";
import type { AppState } from "../state/app";
import { createButtons, later } from "./buttons";
import { keyOf, usageOf } from "./keys";
import type { Simulator, SimulatorOrder } from "./shell";
import type { Simulators } from "./simulators";
import { createFinger, placeOn } from "./touch";

const WORDS = {
  taken: "The owner took the simulator over.",
  late: "The simulator took too long.",
  again: "What you asked for may have been done: look at the simulator before you do it again.",
  yours: "You have this simulator",
  back: "Has the simulator back",
};
const NONE_OPEN = "No simulator is open in this session. Open one with simulator_open.";
const STILL_STARTING = "It is still starting. Call simulator_open again to go on waiting.";

/** What Claude sees is at most this long, which its places are given in. */
const LONGEST = 1000;
const LOOK_EVERY_MS = 100;
/** Less than the time a tool call is given. */
const STARTS_WITHIN = 38_000;
/**
 * A started simulator shows a black screen, then a bare one, and takes no input before its home screen is drawn. That
 * one has far more in it, and then stands still.
 */
const HOME_SHOWS = { width: 300, letters: 16_000, still: 2_000 };
/** After this it has long started, and an app that shows little is no sign of anything. */
const SURELY_STARTED = 90_000;
const STILL_MS = 700;
/** A busy Mac takes this long to begin to show what was done. */
const ANSWERS_WITHIN = 1_500;
/** A cursor that blinks never leaves the screen still. */
const MOVES_AT_MOST = 3_000;

const TAP_MS = 80;
const LONG_PRESS_MS = 800;
const SWIPE_MS = 300;
const SWIPE_STEPS = 15;
const KEY_MS = 15;
const COMMAND = usageOf("ControlLeft")!;
const SHIFT = usageOf("ShiftLeft")!;
const KEYS: Record<string, string> = {
  enter: "Enter", backspace: "Backspace", tab: "Tab", escape: "Escape", up: "ArrowUp", down: "ArrowDown", left: "ArrowLeft", right: "ArrowRight",
};

/** What a command opened on the Mac is seen at most this long after its connection has ended. */
const MAY_HAVE_OPENED_MS = 30_000;

const PREVIEW_EVERY_MS = 300;
const PREVIEW_W = 400;

type Use = MacCommand & { udid: string };

function doing(task: SimulatorTask, name: string): string {
  if (task.tool === "open") return `Opening ${name}`;
  if (task.tool === "look") return "Looking at the screen";
  switch (task.action) {
    case "tap":
      return "Tapping";
    case "swipe":
      return "Swiping";
    case "type":
      return "Typing";
    case "press":
      return `Pressing ${task.text ?? "a button"}`;
    case "turn":
      return "Turning it";
  }
}

/**
 * Lets the chats' Claudes use the simulators, and opens a session's tab by itself when Claude or one of its commands
 * begins to use one. Call inside a reactive root.
 */
export function createClaudeSimulators(conn: Connection, state: AppState, simulators: Simulators, attempt: Attempt) {
  const { shell } = simulators;
  const works = createWorks("simulators", conn, attempt, WORDS, () => {});
  /** Its screen as Claude sees it, for as long as Claude uses it. */
  const screens = new Map<string, ReturnType<Simulators["view"]> & { size: { width: number; height: number } }>();
  /** Since when each has run that was started here. */
  const started = new Map<string, number>(carry("simulators started", (): [string, number][] => [...started]));

  const [commands, setCommands] = createSignal<MacCommand[]>([]);
  const [uses, setUses] = createSignal<Use[]>([]);
  /** Tabs that opened by themselves and the owner has not looked at yet, with the chat each opened for. */
  const [unseen, setUnseen] = createSignal<Record<string, string>>(carry("simulators unseen", (): Record<string, string> => unseen()) ?? {});
  /** The chats known to be done; any other may be at work. */
  const [idle, setIdle] = createSignal<ReadonlySet<string>>(new Set());

  const projectOf = (session: string) => {
    const project = state.sessions().find(({ id }) => id === session)?.project_id;
    return state.projects().find(({ id }) => id === project)?.name;
  };

  /** Puts the simulator in the session's tab; one the owner opened with another in it is theirs. */
  function put(session: string, thread: string, one: Omit<Simulator, "on">): boolean {
    const now = simulators.of(session);
    if (now?.udid === one.udid) return true;
    const had = state.hasSimulator(session);
    if (had && now !== undefined && unseen()[session] === undefined) return false;
    batch(() => {
      if (!had) {
        state.openSimulator(session, { behind: true });
        if (!state.hasSimulator(session)) return;
        setUnseen((all) => ({ ...all, [session]: thread }));
      }
      simulators.choose(session, one);
    });
    return simulators.of(session)?.udid === one.udid;
  }

  async function known(): Promise<Simulator[]> {
    await simulators.look();
    const problem = simulators.problem();
    if (problem !== undefined) throw new Error(problem);
    return simulators.list() ?? [];
  }

  async function find(name: string | undefined, session: string): Promise<Omit<Simulator, "on">> {
    const now = simulators.of(session);
    if (name === undefined && now !== undefined) return now;
    const all = await known();
    const listed = all.map((one) => `${one.name} (${one.system})${one.on ? ", running" : ""}`).join("\n");
    if (name === undefined) {
      const own = all.find((one) => simulators.isOwn(projectOf(session), one));
      if (own === undefined) throw new Error(`Say which simulator:\n${listed}`);
      return own;
    }
    const wanted = name.trim().toLowerCase();
    const found = all.find((one) => one.udid.toLowerCase() === wanted || one.name.toLowerCase() === wanted);
    if (found === undefined) throw new Error(`There is no simulator ${name}. There are:\n${listed}`);
    return found;
  }

  function screenOf(udid: string) {
    const known = screens.get(udid);
    if (known !== undefined) return known;
    const size = simulators.sizeOf(udid) ?? { width: 0, height: 0 };
    const view = simulators.view(udid, document.createElement("canvas"), { size: (now) => Object.assign(screen.size, now) }, true);
    const screen = { ...view, size: { ...size } };
    screens.set(udid, screen);
    void view.show().catch(() => {});
    return screen;
  }

  /** Waits until it takes input. */
  async function ready(udid: string, ask: Ask, session: string) {
    const until = performance.now() + STARTS_WITHIN;
    const screen = screenOf(udid);
    for (;;) {
      works.goOn(ask);
      if (simulators.of(session)?.udid !== udid) throw new Error(`${simulators.endedOf(session) ?? "The simulator was shut down."} ${NONE_OPEN}`);
      const still = screen.stillFor();
      if (still !== undefined && simulators.stateOf(udid)?.state === "running") {
        const since = started.get(udid);
        if (since === undefined || performance.now() - since > SURELY_STARTED) return screen;
        const { width, letters, still: long } = HOME_SHOWS;
        if (still >= long && (screen.picture(false, width)?.length ?? 0) >= letters) {
          started.delete(udid);
          return screen;
        }
      }
      if (performance.now() > until) throw new Error(STILL_STARTING);
      await later(LOOK_EVERY_MS);
    }
  }

  /** Waits until the screen has answered and is still; whether it changed since `before`, a count of its changes. */
  async function settled(udid: string, before: number) {
    const screen = screenOf(udid);
    const began = performance.now();
    const passed = () => performance.now() - began;
    while (screen.changes() === before && passed() < ANSWERS_WITHIN) await later(LOOK_EVERY_MS);
    while ((screen.stillFor() ?? 0) < STILL_MS && passed() < MOVES_AT_MOST) await later(LOOK_EVERY_MS);
    return screen.changes() !== before;
  }

  /** The picture's size as Claude gets it. */
  function shownSize(udid: string) {
    const { width, height } = screenOf(udid).size;
    const scale = Math.min(1, LONGEST / Math.max(width, height));
    const [w, h] = [Math.round(width * scale), Math.round(height * scale)];
    return simulators.isTurned(udid) ? { width: h, height: w } : { width: w, height: h };
  }

  function seen(udid: string): ImageInput {
    const data = screenOf(udid).picture(simulators.isTurned(udid), shownSize(udid).width)?.split(",")[1];
    if (data === undefined) throw new Error("The simulator gave no picture.");
    return { media_type: "image/jpeg", data_base64: data };
  }

  function placeIn(udid: string, said: string | undefined, what: string) {
    const { width, height } = shownSize(udid);
    const [, x, y] = /^\s*(\d+(?:\.\d+)?)\s*,\s*(\d+(?:\.\d+)?)\s*$/.exec(said ?? "") ?? [];
    if (x === undefined || Number(x) > width || Number(y) > height) {
      throw new Error(`Give ${what} as x,y in the picture, which is ${width} by ${height}. Nothing was done.`);
    }
    return placeOn({ left: 0, top: 0, width, height }, simulators.isTurned(udid), Number(x), Number(y));
  }

  async function act(udid: string, ask: Ask, task: Extract<SimulatorTask, { tool: "act" }>, begins: () => void): Promise<string> {
    // In order, and each before the next: a lost one would leave a finger or a key down.
    const send = (order: SimulatorOrder) => void shell.order(udid, order).catch(() => {});
    const key = async (usage: number, held: number[] = []) => {
      for (const one of [...held, usage]) send({ do: "key", usage: one, down: true });
      await later(KEY_MS);
      for (const one of [usage, ...held]) send({ do: "key", usage: one, down: false });
      await later(KEY_MS);
    };
    const finger = createFinger(send);
    const turned = simulators.isTurned(udid);
    switch (task.action) {
      case "tap": {
        const at = placeIn(udid, task.at, "at");
        finger.down(at, turned);
        await later(TAP_MS);
        finger.lift();
        return `Tapped ${task.at}.`;
      }
      case "swipe": {
        const [from, to] = [placeIn(udid, task.at, "at"), placeIn(udid, task.to, "to")];
        const long = from.x === to.x && from.y === to.y;
        finger.down(from, turned);
        if (long) await later(LONG_PRESS_MS);
        else {
          for (let step = 1; step <= SWIPE_STEPS; step++) {
            await later(SWIPE_MS / SWIPE_STEPS);
            const part = step / SWIPE_STEPS;
            finger.move({ x: from.x + (to.x - from.x) * part, y: from.y + (to.y - from.y) * part });
          }
        }
        finger.lift();
        return long ? `Pressed ${task.at} long.` : `Swiped from ${task.at} to ${task.to}.`;
      }
      case "type": {
        const text = task.text ?? "";
        if (text === "") throw new Error("Give the text to type. Nothing was done.");
        const keys = [...text].map(keyOf);
        if (keys.every((one) => one !== undefined)) {
          for (const { usage, shift } of keys) {
            works.goOn(ask);
            await key(usage, shift ? [SHIFT] : []);
          }
        }
        else {
          await shell.copy(udid, text);
          works.goOn(ask);
          begins();
          await key(usageOf("KeyV")!, [COMMAND]);
        }
        return "Typed it.";
      }
      case "press": {
        const name = (task.text ?? "").trim().toLowerCase();
        const buttons = createButtons(send);
        if (name === "home" || name === "lock" || name === "switcher") await buttons[name]();
        else if (Object.hasOwn(KEYS, name)) await key(usageOf(KEYS[name]!)!);
        else throw new Error(`There is no button ${task.text ?? ""}. There are home, lock, switcher, ${Object.keys(KEYS).join(", ")}.`);
        return `Pressed ${name}.`;
      }
      case "turn":
        simulators.turn(udid);
        return simulators.isTurned(udid) ? "Turned it on its left side." : "Turned it upright.";
    }
  }

  async function run({ thread_id: thread, session_id: session, task }: SimulatorAsked, ask: Ask): Promise<PageAnswer> {
    if (task.tool === "open") {
      const one = await find(task.simulator, session);
      works.goOn(ask);
      ask.place = one.udid;
      works.goOn(ask);
      if (!put(session, thread, one)) {
        const now = simulators.of(session);
        throw new Error(
          now === undefined
            ? "This session can take no simulator now."
            : `The owner has ${now.name} open in this session's tab. Use that one, by leaving the name out, or ask them.`,
        );
      }
    }
    const one = simulators.of(session);
    if (one === undefined) throw new Error(NONE_OPEN);
    const { udid } = one;
    ask.place = udid;
    works.goOn(ask);
    return works.inTurn(udid, ask, async () => {
      works.use(udid, thread, session, doing(task, one.name));
      const screen = await ready(udid, ask, session);
      let text = "";
      let before = screen.changes();
      if (task.tool === "open") text = `${one.name} (${one.system}, udid ${udid}) is ready.`;
      else if (task.tool === "act") {
        ask.begun = true;
        text = await act(udid, ask, task, () => (before = screen.changes()));
        if (!(await settled(udid, before))) text += " The screen did not change.";
      }
      works.goOn(ask);
      return { text, image: seen(udid) };
    });
  }

  onCleanup(conn.on("simulator.asked", (asked) => works.reply(asked, (ask) => run(asked, ask))));

  onCleanup(
    shell.onState((now) => {
      if (now.state === "starting" && now.step === "starting") started.set(now.udid, Infinity);
      else if (now.state === "running" && started.get(now.udid) === Infinity) started.set(now.udid, performance.now());
      else if (now.state === "off") started.delete(now.udid);
    }),
  );

  // Which simulator a command uses is only seen on the Mac.
  onCleanup(conn.on("mac.commands", ({ commands }) => setCommands(commands)));
  createEffect(
    on(conn.state, (now) => {
      // The commands go on meanwhile; the core tells of them as soon as it is back.
      if (now !== "open") setIdle(new Set<string>());
    }),
  );
  createEffect(
    on(
      commands,
      (now) => {
        void shell.watch(now.map(({ port }) => port)).catch(() => {});
        setUses((all) => all.filter(({ port }) => now.some((one) => one.port === port)));
      },
      { defer: true },
    ),
  );
  onCleanup(
    shell.onUsed(({ port, udid }) => {
      void (async () => {
        const all = simulators.list() ?? [];
        const one = all.find((one) => one.udid === udid) ?? (await known()).find((one) => one.udid === udid);
        const command = commands().find((one) => one.port === port);
        if (one === undefined || command === undefined) return;
        // At once: a tab that nothing uses yet would close, as the turn may be over.
        batch(() => {
          if (!put(command.session_id, command.thread_id, one)) return;
          setUses((all) => [...all.filter((use) => use.port !== port || use.udid !== udid), { ...command, udid }]);
        });
      })().catch((error: unknown) => console.warn("a simulator in use was not shown", error));
    }),
  );
  // Which command opened it is not seen there, and its connection may have ended by then.
  const connected = new Map<string, number>();
  createEffect(on(commands, (_, before) => before?.forEach((one) => connected.set(one.thread_id, performance.now()))));
  onCleanup(
    shell.onClosed(({ what }) => {
      const lately = [...connected].filter(([, at]) => performance.now() - at < MAY_HAVE_OPENED_MS).map(([thread]) => thread);
      for (const thread_id of new Set([...commands().map((one) => one.thread_id), ...lately])) {
        void conn.request("mac.closed", { thread_id, what }).catch(() => {});
      }
    }),
  );
  onCleanup(
    conn.on("thread.changed", (thread) => {
      if (idle().has(thread.id) !== isWorking(thread)) return;
      setIdle((all) => {
        const next = new Set(all);
        if (isWorking(thread)) next.delete(thread.id);
        else next.add(thread.id);
        return next;
      });
    }),
  );

  const usedIn = (session: string) => {
    const udid = simulators.of(session)?.udid;
    return uses().findLast((use) => use.session_id === session && use.udid === udid);
  };
  const workFor = (session: string) => {
    const udid = simulators.of(session)?.udid;
    return udid === undefined ? undefined : works.workIn(udid);
  };
  /** What Claude does in the session's simulator, itself or by a command. */
  function atWork(session: string): { work: ClaudeWork; command: boolean } | undefined {
    const work = workFor(session);
    if (work !== undefined) return { work, command: false };
    const use = usedIn(session);
    if (use === undefined) return undefined;
    return {
      command: true,
      work: { place: use.udid, thread: use.thread_id, session, what: use.what, taken: false, over: false },
    };
  }

  createEffect(() => {
    if (state.lists().state === "ready") works.drop((work) => simulators.of(work.session)?.udid !== work.place);
  });
  createEffect(() => {
    // One that went off or left its tab begins anew when it comes back: its last picture says nothing then.
    const used = uses().filter((use) => simulators.of(use.session_id)?.udid === use.udid);
    const needed = new Set([...works.works().filter((work) => !work.over).map(({ place }) => place), ...used.map(({ udid }) => udid)]);
    for (const udid of needed) screenOf(udid);
    for (const [udid, screen] of screens) {
      if (needed.has(udid)) continue;
      screens.delete(udid);
      screen.close();
    }
  });
  onCleanup(() => screens.forEach((screen) => screen.close()));

  createEffect(() => {
    const shown = state.shownTab();
    if (shown?.kind === "simulator" && unseen()[shown.id] !== undefined) setUnseen(({ [shown.id]: _, ...rest }) => rest);
  });
  createEffect(() => {
    if (state.lists().state !== "ready") return;
    for (const [session, thread] of Object.entries(unseen())) {
      if (state.hasSimulator(session)) {
        if (!idle().has(thread) || atWork(session) !== undefined) continue;
        state.closeTab({ kind: "simulator", id: session });
      }
      setUnseen(({ [session]: _, ...rest }) => rest);
    }
  });

  const [previews, setPreviews] = createSignal(0);
  const [picture, setPicture] = createSignal<string>();
  const previewed = createMemo(() => {
    const session = state.selectedSession()?.id;
    const at = session === undefined ? undefined : atWork(session)?.work;
    return at?.over === false ? at : undefined;
  });
  createEffect(
    on([() => previewed()?.place, () => previews() > 0], ([udid, wanted]) => {
      setPicture();
      if (udid === undefined || !wanted) return;
      let drawn = 0;
      const every = setInterval(() => {
        const screen = screens.get(udid);
        if (document.hidden || screen === undefined || screen.changes() === drawn) return;
        drawn = screen.changes();
        setPicture(screen.picture(simulators.isTurned(udid), PREVIEW_W));
      }, PREVIEW_EVERY_MS);
      onCleanup(() => clearInterval(every));
    }),
  );

  return {
    busy: works.busy,
    atWork,
    isUsedByCommand: (udid: string) => uses().some((use) => use.udid === udid),
    previewed,
    picture,
    nameOf: (udid: string) => simulators.list()?.find((one) => one.udid === udid)?.name ?? simulators.of(previewed()?.session ?? "")?.name ?? "",
    /** Pictures come while a preview is on the screen. Call as it is made. */
    watch() {
      setPreviews((count) => count + 1);
      onCleanup(() => setPreviews((count) => count - 1));
    },
    takeOver: works.takeOver,
    giveBack: works.giveBack,
    stop: works.stop,
  };
}

export type ClaudeSimulators = ReturnType<typeof createClaudeSimulators>;

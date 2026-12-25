import { batch, createEffect, createMemo, onCleanup } from "solid-js";
import { createPreviews } from "../browser/previews";
import { createUnseen } from "../browser/unseen";
import { type Ask, createWorks } from "../browser/works";
import type { Connection } from "../client/connection";
import type { Attempt } from "../flows/Notice";
import type { PageAnswer } from "../protocol/PageAnswer";
import type { ScreenAsk } from "../protocol/ScreenAsk";
import type { ScreenAsked } from "../protocol/ScreenAsked";
import type { ScreenButton } from "../protocol/ScreenButton";
import type { ScreenTask } from "../protocol/ScreenTask";
import { later } from "../simulator/buttons";
import type { AppState } from "../state/app";
import type { DeviceScreen } from "./device";
import { keysOf } from "./keys";
import type { Place } from "./place";
import type { Screens } from "./screens";

const WORDS = {
  taken: "The owner took the screen over.",
  late: "The screen took too long.",
  again: "What you asked for may have been done: look at the screen before you do it again.",
  yours: "You have this screen",
  back: "Has the screen back",
};
const NONE_OPEN = "No screen is open in this session. Open one with screen_open.";
const STILL_CONNECTING = "It is still connecting. Call screen_open again to go on waiting.";

/** What Claude sees is at most this long, which its places are given in. */
const LONGEST = 1600;
const PREVIEW_W = 640;
const LOOK_EVERY_MS = 50;
/** Less than the time a tool call is given. */
const CONNECTS_WITHIN = 38_000;
/** A first picture comes at once; without one the last stands. */
const FRESH_WITHIN = 1_500;
const STILL_MS = 500;
const ANSWERS_WITHIN = 1_200;
/** A cursor that blinks or a video never leaves the screen still. */
const MOVES_AT_MOST = 3_000;

const STEP_MS = 40;
const TWICE_MS = 70;
const DRAG_STEPS = 20;
/** Programs take a drag for one only after a moment on either end. */
const DRAG_HOLD_MS = 120;
const NOTCH = 120;
const USUAL_NOTCHES = 3;
const MOST_NOTCHES = 50;
const TYPED_AT_ONCE = 40;

function doing(task: ScreenTask, name: string): string {
  if (task.tool === "open") return `Opening ${name}`;
  if (task.tool === "look") return "Looking at the screen";
  switch (task.action) {
    case "click":
    case "double_click":
    case "right_click":
      return "Clicking";
    case "drag":
      return "Dragging";
    case "scroll":
      return "Scrolling";
    case "type":
      return "Typing";
    case "press":
      return `Pressing ${task.text ?? "a key"}`;
  }
}

/** Lets the chats' Claudes see and use the screens of the owner's other devices. Call inside a reactive root. */
export function createClaudeScreens(conn: Connection, state: AppState, screens: Screens, attempt: Attempt) {
  const works = createWorks("screens", conn, attempt, WORDS, (device) => void screens.known(device)?.send({ ask: "let_go" }));

  /** Puts the device's screen in the session's tab; one the owner opened with another in it is theirs. */
  function put(session: string, thread: string, device: string): boolean {
    const now = state.screenOf(session);
    if (now === device) return true;
    if (now !== undefined && !unseen.has(session)) return false;
    batch(() => {
      state.openScreen(session, device, { behind: true });
      if (now === undefined && state.screenOf(session) !== undefined) unseen.opened(session, thread);
    });
    return state.screenOf(session) === device;
  }

  function find(name: string | undefined, session: string): string {
    const all = screens.offered();
    if (all.length === 0) throw new Error("No other computer is paired with Feresa here. The owner pairs one in Feresa's settings.");
    const now = state.screenOf(session);
    if (name === undefined && now !== undefined) return now;
    const listed = all.map((one) => one.name).join(", ");
    if (name === undefined) {
      if (all.length > 1) throw new Error(`Say which computer: ${listed}.`);
      return all[0]!.id;
    }
    const wanted = name.trim().toLowerCase();
    const found = all.find((one) => one.name.toLowerCase() === wanted || one.id === wanted);
    if (found === undefined) throw new Error(`There is no computer ${name}. There are: ${listed}.`);
    return found.id;
  }

  /** Waits until its picture is here and is of now. */
  async function ready(screen: DeviceScreen, name: string, ask: Ask, session: string) {
    const until = performance.now() + CONNECTS_WITHIN;
    if (["away", "ended", "update"].includes(screen.state().is)) screen.open();
    screen.look("claude", true);
    for (;;) {
      works.goOn(ask);
      if (state.screenOf(session) !== screen.id) throw new Error(`The Screen tab was closed. ${NONE_OPEN}`);
      const now = screen.state();
      if (now.is === "not_set_up") {
        unseen.keep(session);
        throw new Error(`${name} is not set up to show its screen. The owner does that once with the button in this session's Screen tab: ask them to.`);
      }
      if (now.is === "away" || now.is === "ended" || now.is === "update") throw new Error(`${name} does not show its screen: ${now.why}`);
      const watched = screen.watched();
      if (now.is === "on" && screen.drawn() && (watched.changed || watched.for > FRESH_WITHIN)) return;
      if (performance.now() > until) throw new Error(STILL_CONNECTING);
      await later(LOOK_EVERY_MS);
    }
  }

  /** Waits until the screen has answered and is still; whether it changed since `before`, a count of its changes. */
  async function settled(screen: DeviceScreen, before: number) {
    const began = performance.now();
    const passed = () => performance.now() - began;
    while (screen.changes() === before && passed() < ANSWERS_WITHIN) await later(LOOK_EVERY_MS);
    while ((screen.stillFor() ?? 0) < STILL_MS && passed() < MOVES_AT_MOST) await later(LOOK_EVERY_MS);
    return screen.changes() !== before;
  }

  function placeIn({ canvas }: DeviceScreen, said: string | undefined, what: string): Place {
    const scale = Math.min(1, LONGEST / Math.max(canvas.width, canvas.height));
    const [width, height] = [Math.round(canvas.width * scale), Math.round(canvas.height * scale)];
    const [, x, y] = /^\s*(\d+(?:\.\d+)?)\s*,\s*(\d+(?:\.\d+)?)\s*$/.exec(said ?? "") ?? [];
    if (x === undefined || Number(x) > width || Number(y) > height) {
      throw new Error(`Give ${what} as x,y in the picture, which is ${width} by ${height}. Nothing was done.`);
    }
    return { x: Number(x) / width, y: Number(y) / height };
  }

  async function act(screen: DeviceScreen, name: string, ask: Ask, task: Extract<ScreenTask, { tool: "act" }>): Promise<string> {
    let begun = false;
    let holds = false;
    /** The one way Claude's input goes there: each is checked by itself, as the lock screen can come between two, and marked as Claude's, for the check there. */
    const input = (one: ScreenAsk) => {
      works.goOn(ask);
      if (screen.guarded() !== false) {
        throw new Error(
          `${name} has its lock screen or an admin prompt in view, which only the owner may deal with. ` +
            `${begun ? "This was stopped part way" : "Nothing was done"}. Ask the owner to deal with it, in this session's Screen tab or on ${name} itself, and go on once they say so.`,
        );
      }
      if (!screen.send({ ask: "from_claude", input: one })) throw new Error(`The connection to ${name} dropped. ${WORDS.again}`);
      begun = true;
      ask.begun = true;
      if ("down" in one) holds = one.down;
    };
    const click = async (button: ScreenButton) => {
      input({ ask: "button", button, down: true });
      await later(STEP_MS);
      input({ ask: "button", button, down: false });
    };
    const pointAt = async (at: Place) => {
      input({ ask: "move", ...at });
      await later(STEP_MS);
    };
    try {
      switch (task.action) {
        case "click":
          await pointAt(placeIn(screen, task.at, "at"));
          await click("left");
          return `Clicked ${task.at}.`;
        case "right_click":
          await pointAt(placeIn(screen, task.at, "at"));
          await click("right");
          return `Right-clicked ${task.at}.`;
        case "double_click":
          await pointAt(placeIn(screen, task.at, "at"));
          await click("left");
          await later(TWICE_MS);
          await click("left");
          return `Double-clicked ${task.at}.`;
        case "drag": {
          const [from, to] = [placeIn(screen, task.at, "at"), placeIn(screen, task.to, "to")];
          await pointAt(from);
          input({ ask: "button", button: "left", down: true });
          await later(DRAG_HOLD_MS);
          for (let step = 1; step <= DRAG_STEPS; step++) {
            const part = step / DRAG_STEPS;
            input({ ask: "move", x: from.x + (to.x - from.x) * part, y: from.y + (to.y - from.y) * part });
            await later(STEP_MS / 2);
          }
          await later(DRAG_HOLD_MS);
          input({ ask: "button", button: "left", down: false });
          return `Dragged from ${task.at} to ${task.to}.`;
        }
        case "scroll": {
          const at = placeIn(screen, task.at, "at");
          const [, way, count] = /^\s*(up|down|left|right)(?:\s+(\d+))?\s*$/i.exec(task.text ?? "") ?? [];
          if (way === undefined) throw new Error("Give text as up, down, left or right, with how many notches after it, such as down 5. Nothing was done.");
          const notches = Math.min(Number(count ?? USUAL_NOTCHES), MOST_NOTCHES);
          const [x, y] = { up: [0, NOTCH], down: [0, -NOTCH], left: [-NOTCH, 0], right: [NOTCH, 0] }[way.toLowerCase()] as [number, number];
          await pointAt(at);
          for (let notch = 0; notch < notches; notch++) {
            input({ ask: "wheel", x, y });
            await later(STEP_MS / 2);
          }
          return `Scrolled ${way.toLowerCase()} ${notches}.`;
        }
        case "type": {
          const characters = [...(task.text ?? "")];
          if (characters.length === 0) throw new Error("Give the text to type. Nothing was done.");
          for (let at = 0; at < characters.length; at += TYPED_AT_ONCE) {
            input({ ask: "type", text: characters.slice(at, at + TYPED_AT_ONCE).join("") });
            await later(STEP_MS);
          }
          return "Typed it.";
        }
        case "press": {
          const keys = keysOf(task.text ?? "");
          for (const code of keys) {
            input({ ask: "key", code, down: true });
            await later(STEP_MS / 2);
          }
          for (const code of keys.reverse()) input({ ask: "key", code, down: false });
          return `Pressed ${task.text}.`;
        }
      }
    } finally {
      // Never an input of its own: it only lets go of what a call that was cut short still holds.
      if (holds) screen.send({ ask: "let_go" });
    }
  }

  async function run({ thread_id: thread, session_id: session, task }: ScreenAsked, ask: Ask): Promise<PageAnswer> {
    if (task.tool === "open") {
      const wanted = find(task.device, session);
      ask.place = wanted;
      works.goOn(ask);
      if (!put(session, thread, wanted)) {
        const now = state.screenOf(session);
        throw new Error(
          now === undefined
            ? "This session can take no screen now."
            : `The owner has ${screens.nameOf(now)} open in this session's tab. Use that one, by leaving the name out, or ask them.`,
        );
      }
    }
    const device = state.screenOf(session);
    if (device === undefined) throw new Error(NONE_OPEN);
    const name = screens.nameOf(device);
    ask.place = device;
    works.goOn(ask);
    return works.inTurn(device, ask, async () => {
      works.use(device, thread, session, doing(task, name));
      const screen = screens.of(device);
      await ready(screen, name, ask, session);
      let text = "";
      if (task.tool === "open") text = `${name}'s screen is open.`;
      else if (task.tool === "act") {
        const before = screen.changes();
        text = await act(screen, name, ask, task);
        if (!(await settled(screen, before))) text += " The screen did not change.";
      }
      works.goOn(ask);
      if (screen.guarded() === true) text += " Its lock screen or an admin prompt is in view, which only the owner may deal with.";
      const data = screen.picture(LONGEST)?.split(",")[1];
      if (data === undefined) throw new Error("The screen gave no picture.");
      return { text: text.trim(), image: { media_type: "image/jpeg", data_base64: data } };
    });
  }

  onCleanup(conn.on("screen.asked", (asked) => works.reply(asked, (ask) => run(asked, ask))));

  const workFor = (session: string) => {
    const device = state.screenOf(session);
    return device === undefined ? undefined : works.workIn(device);
  };
  /** What Claude does on the screen in the session's tab, also when it is another session's Claude. */
  const atWork = (session: string) => {
    const work = workFor(session);
    return work && { work, command: false };
  };
  const unseen = createUnseen("screen", conn, state, (session) => state.screenOf(session) !== undefined, (session) => workFor(session) !== undefined);

  createEffect(() => {
    if (state.lists().state === "ready") works.drop((work) => state.screenOf(work.session) !== work.place);
  });
  createEffect<string[]>((before) => {
    const used = works.works().filter((work) => !work.over).map(({ place }) => place);
    const shown = state.screensShown();
    for (const device of before) if (!used.includes(device) && shown.includes(device)) screens.of(device).look("claude", false);
    return used;
  }, []);

  const previewed = createMemo(() => {
    const session = state.selectedSession()?.id;
    const work = session === undefined ? undefined : workFor(session);
    return work?.over === false && work.session === session ? work : undefined;
  });
  const previews = createPreviews(
    () => previewed()?.place,
    (device) => {
      const screen = screens.of(device);
      return { changes: screen.changes, picture: () => screen.picture(PREVIEW_W) };
    },
  );

  return {
    busy: works.busy,
    atWork,
    previewed,
    ...previews,
    nameOf: screens.nameOf,
    takeOver: works.takeOver,
    giveBack: works.giveBack,
    stop: works.stop,
  };
}

export type ClaudeScreens = ReturnType<typeof createClaudeScreens>;

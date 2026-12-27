import { createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { createUnseen } from "../browser/unseen";
import { type Ask, type ClaudeWork, createWorks } from "../browser/works";
import type { Connection } from "../client/connection";
import type { Attempt } from "../flows/Notice";
import type { AppAsked } from "../protocol/AppAsked";
import type { AppKind } from "../protocol/AppKind";
import type { AppProgram } from "../protocol/AppProgram";
import type { AppTask } from "../protocol/AppTask";
import type { PageAnswer } from "../protocol/PageAnswer";
import { later } from "../simulator/buttons";
import { carry } from "../shell/carry";
import type { AppState } from "../state/app";
import type { Apps, Starting } from "./apps";
import { keyOf } from "./keys";
import { APPS } from "./kinds";
import type { AppAct, AppPicture, AppWindow } from "./shell";

const WORDS = {
  taken: "The owner took the app over.",
  late: "The app took too long.",
  again: "What you asked for may have been done: look at the app before you do it again.",
  yours: "You have this app",
  back: "Has the app back",
};
const NONE_OPEN = "No app is open in this session. Open one with app_open.";

/** What Claude sees is at most this long, which its places are given in. */
const LONGEST = 1400;
const PREVIEW_W = 640;
const PREVIEW_EVERY_MS = 500;
const LOOK_EVERY_MS = 100;
/** Less than the time a tool call is given. */
const STARTS_WITHIN = 36_000;
/** An app draws its first pictures, or what an act has changed, within these. A game never stands still. */
const DRAWN_AFTER_MS = 1_200;
const ANSWERS_AFTER_MS = 400;
const LONGEST_HOLD = 10_000;
const USUAL_NOTCHES = 3;
const MOST_NOTCHES = 50;

function doing(task: AppTask): string {
  if (task.tool === "open") return `Opening ${APPS[task.app].name}`;
  if (task.tool === "look") return "Looking at the app";
  switch (task.action) {
    case "click":
    case "double_click":
    case "right_click":
      return "Clicking";
    case "drag":
      return "Dragging";
    case "hover":
      return "Pointing";
    case "scroll":
      return "Scrolling";
    case "type":
      return "Typing";
    case "press":
      return `Pressing ${task.text ?? "a key"}`;
    case "close":
      return "Closing it";
  }
}

/**
 * Lets the chats' Claudes use the apps in the sessions' tabs, and opens a session's tab by itself when Claude or one of
 * its commands has such an app running. Call inside a reactive root.
 */
export function createClaudeApps(conn: Connection, state: AppState, apps: Apps, attempt: Attempt) {
  const { shell } = apps;
  const works = createWorks("apps", conn, attempt, WORDS, () => {});
  const [programs, setPrograms] = createSignal<AppProgram[]>([]);
  /** Windows of commands whose tab the owner closed. */
  const closed = new Set<string>(carry("apps closed", (): string[] => [...closed]) ?? []);
  /** The game each session's Claude opened last. */
  const games = new Map<string, string>();
  /** The games it has started whose window is still to come, which can be after `app_open` gave up. */
  const comes = new Map<string, Starting>();
  function noteGames() {
    for (const [session, starting] of comes) {
      const one = apps.startedBy(session, starting);
      if (one === undefined) continue;
      games.set(session, one.id);
      comes.delete(session);
    }
  }
  createEffect(on(apps.windows, noteGames));

  function put(session: string, thread: string, app: AppKind): boolean {
    if (state.appOf(session) !== undefined) return true;
    state.openApp(session, app, { behind: true });
    if (state.appOf(session) === undefined) return false;
    unseen.opened(session, thread);
    return true;
  }

  const listed = (session: string) => {
    const all = apps.ofSession(session);
    if (all.length < 2) return "";
    const front = apps.inFront(session)?.id;
    return `Windows: ${all.map((one, at) => `${at + 1} ${APPS[one.app].label(one.title)}${one.id === front ? " (this one)" : ""}`).join(", ")}.`;
  };

  async function folderOf(session: string, app: AppKind, folder: string | undefined): Promise<string> {
    const of = state.sessions().find(({ id }) => id === session);
    const at = of?.works_in ?? of?.workdir;
    if (folder !== undefined) return /^([a-z]:|[\\/])/i.test(folder) || at === undefined ? folder : `${at}\\${folder}`;
    const all = at === undefined ? [] : await shell.projects(app, at);
    if (all.length === 1) return all[0]!.folder;
    if (all.length === 0) throw new Error(`There is no ${APPS[app].projectFile} in this session's folder. Give the project's folder.`);
    throw new Error(`Say which project, with folder:\n${all.map((one) => one.folder).join("\n")}`);
  }

  /** Waits for the window of what was started. */
  async function opened(session: string, starting: Starting, ask: Ask): Promise<AppWindow> {
    const until = performance.now() + STARTS_WITHIN;
    for (;;) {
      works.goOn(ask);
      const one = apps.startedBy(session, starting);
      if (one !== undefined) return one;
      const end = apps.endOf(session);
      if (end?.run === starting.run) {
        throw new Error(`It ended${end.code === null ? "" : ` with code ${end.code}`} before it had a window.\n${end.said.trim() || "It printed nothing."}`);
      }
      if (state.appOf(session) === undefined) throw new Error(`The tab was closed. ${NONE_OPEN}`);
      if (performance.now() > until) throw new Error("It is still starting. Call app_look, which waits for it.");
      await later(LOOK_EVERY_MS);
    }
  }

  function placeIn({ width, height, full }: AppPicture, said: string | undefined, what: string) {
    const [, x, y] = /^\s*(\d+(?:\.\d+)?)\s*,\s*(\d+(?:\.\d+)?)\s*$/.exec(said ?? "") ?? [];
    if (x === undefined || Number(x) > width || Number(y) > height) {
      throw new Error(`Give ${what} as x,y in the picture, which is ${width} by ${height}. Nothing was done.`);
    }
    return { x: Math.round((Number(x) / width) * full.width), y: Math.round((Number(y) / height) * full.height) };
  }

  function actOf(task: Extract<AppTask, { tool: "act" }>, now: AppPicture): [AppAct, string] {
    const ms = task.ms === undefined ? {} : { ms: Math.min(task.ms, LONGEST_HOLD) };
    const at = () => placeIn(now, task.at, "at");
    switch (task.action) {
      case "click":
        return [{ do: "press", ...at(), ...ms }, `Clicked ${task.at}.`];
      case "double_click":
        return [{ do: "press", ...at(), twice: true }, `Double-clicked ${task.at}.`];
      case "right_click":
        return [{ do: "press", ...at(), right: true, ...ms }, `Right-clicked ${task.at}.`];
      case "hover":
        return [{ do: "hover", ...at() }, `Pointed at ${task.at}.`];
      case "drag": {
        const to = placeIn(now, task.to, "to");
        return [{ do: "drag", ...at(), to_x: to.x, to_y: to.y, ...ms }, `Dragged from ${task.at} to ${task.to}.`];
      }
      case "scroll": {
        const [, way, count] = /^\s*(up|down)(?:\s+(\d+))?\s*$/i.exec(task.text ?? "") ?? [];
        if (way === undefined) throw new Error("Give text as up or down, with how many notches after it, such as down 5. Nothing was done.");
        const notches = Math.min(Number(count ?? USUAL_NOTCHES), MOST_NOTCHES);
        return [{ do: "scroll", ...at(), notches: way.toLowerCase() === "up" ? notches : -notches }, `Scrolled ${way.toLowerCase()} ${notches}.`];
      }
      case "type":
        if (!task.text) throw new Error("Give the text to type. Nothing was done.");
        return [{ do: "type", text: task.text }, "Typed it."];
      case "press":
        return [{ do: "key", ...keyOf(task.text ?? ""), ...ms }, `Pressed ${task.text}.`];
      case "close":
        throw new Error("Closing is no act in the window.");
    }
  }

  async function run({ thread_id: thread, session_id: session, task }: AppAsked, ask: Ask): Promise<PageAnswer> {
    ask.place = session;
    works.goOn(ask);
    return works.inTurn(session, ask, async () => {
      let text = "";
      let one: AppWindow | undefined;
      if (task.tool === "open") {
        const folder = await folderOf(session, task.app, task.folder);
        const program = task.program ?? (await apps.findProgram(task.app));
        if (program === undefined) throw new Error(`Feresa does not know yet where ${APPS[task.app].name} is. Give its exe as program; it is remembered.`);
        works.goOn(ask);
        if (!put(session, thread, task.app)) throw new Error("This session can take no app now.");
        works.use(session, thread, session, doing(task));
        ask.begun = true;
        const last = task.editor ? undefined : games.get(session);
        if (last !== undefined && apps.windows().some(({ id }) => id === last)) await shell.close(last).catch(() => {});
        // What that one printed is not of this one.
        await shell.said(session);
        const starting = await apps.start(session, task.app, folder, { editor: task.editor, args: task.args, program });
        if (!task.editor) {
          comes.set(session, starting);
          noteGames();
        }
        one = await opened(session, starting, ask);
        await later(DRAWN_AFTER_MS);
        text = `${APPS[task.app].label(one.title)} is open.`;
      } else {
        const starting = apps.startingIn(session);
        if (task.tool === "look" && task.window === undefined && starting !== undefined) {
          works.use(session, thread, session, doing(task));
          await opened(session, starting, ask).catch((error: Error) => {
            // It can be one that asks something before it goes on, which is to be seen.
            if (apps.ofSession(session).length === 0) throw error;
            text = error.message;
          });
        }
        const all = apps.ofSession(session);
        one = task.tool === "look" && task.window !== undefined ? all[task.window - 1] : apps.inFront(session);
        if (one === undefined) {
          if (all.length > 0) throw new Error(`There is no such window. ${listed(session)}`);
          const end = apps.endOf(session);
          const starts = apps.startingIn(session) === undefined ? NONE_OPEN : "It is still starting. Call app_look again.";
          throw new Error(end === undefined ? starts : `It ended${end.code === null ? "" : ` with code ${end.code}`}.\n${end.said.trim()}\n${NONE_OPEN}`);
        }
        works.use(session, thread, session, doing(task));
        apps.choose(session, one.id);
        if (task.tool === "act") {
          if (task.action === "close") {
            ask.begun = true;
            await shell.close(one.id);
            return { text: "Asked it to close." };
          }
          const [act, done] = actOf(task, await shell.look(one.id, LONGEST));
          works.goOn(ask);
          ask.begun = true;
          await shell.act(one.id, act);
          await later(ANSWERS_AFTER_MS);
          text = done;
        }
      }
      works.goOn(ask);
      const said = (await shell.said(session)).trim();
      // What was done can have closed it.
      const shown = apps.ofSession(session).some(({ id }) => id === one.id) ? await shell.look(one.id, LONGEST).catch(() => undefined) : undefined;
      const texts = [text, shown === undefined ? "Its window is closed now." : "", listed(session), said === "" ? "" : `It printed:\n${said}`];
      const image = shown && { media_type: "image/jpeg", data_base64: shown.src.split(",")[1]! };
      return { text: texts.filter((one) => one !== "").join("\n"), ...(image === undefined ? {} : { image }) };
    });
  }

  onCleanup(conn.on("app.asked", (asked) => works.reply(asked, (ask) => run(asked, ask))));
  onCleanup(
    conn.on("app.programs", ({ programs }) => {
      setPrograms(programs);
      void shell.follow(programs).catch(() => {});
    }),
  );

  const commandIn = (session: string) => apps.ofSession(session).findLast(({ command }) => command !== undefined);
  createEffect(() => {
    if (state.lists().state !== "ready") return;
    for (const { id, app, session, command } of apps.windows()) if (command !== undefined && !closed.has(id)) put(session, command.thread, app);
  });
  // One the owner closes does not come back for the same window.
  createEffect(
    on(state.appsShown, (now, before = []) => {
      for (const session of before) if (!now.includes(session)) for (const { id } of apps.ofSession(session)) closed.add(id);
    }),
  );

  /** What Claude does in the session's app, itself or by a command. */
  function atWork(session: string): { work: ClaudeWork; command: boolean } | undefined {
    const work = works.workIn(session);
    if (work !== undefined) return { work, command: false };
    const { command } = commandIn(session) ?? {};
    return command && { command: true, work: { place: session, thread: command.thread, session, what: command.what, taken: false, over: false } };
  }
  const isUsed = (session: string) => atWork(session) !== undefined || programs().some((one) => one.session_id === session && commandIn(session) !== undefined);
  const unseen = createUnseen("app", conn, state, (session) => state.appOf(session) !== undefined, isUsed, apps.closeTab);

  createEffect(() => {
    if (state.lists().state === "ready") works.drop((work) => state.appOf(work.session) === undefined);
  });

  const previewed = createMemo(() => {
    const session = state.selectedSession()?.id;
    const work = session === undefined ? undefined : atWork(session)?.work;
    return work?.over === false && apps.inFront(work.session) !== undefined ? work : undefined;
  });
  const [previews, setPreviews] = createSignal(0);
  const [picture, setPicture] = createSignal<string>();
  const seen = createMemo(() => (previews() > 0 && previewed() !== undefined ? apps.inFront(previewed()!.session)?.id : undefined));
  createEffect(
    on(seen, (id) => {
      setPicture();
      if (id === undefined) return;
      let isAsked = false;
      const look = async () => {
        if (document.hidden || isAsked) return;
        isAsked = true;
        const now = await shell.look(id, PREVIEW_W).catch(() => undefined);
        isAsked = false;
        if (now !== undefined && seen() === id) setPicture(now.src);
      };
      void look();
      const every = setInterval(() => void look(), PREVIEW_EVERY_MS);
      onCleanup(() => clearInterval(every));
    }),
  );

  return {
    busy: works.busy,
    atWork,
    previewed,
    picture,
    /** Pictures come while a preview is on the screen. Call as it is made. */
    watch() {
      setPreviews((count) => count + 1);
      onCleanup(() => setPreviews((count) => count - 1));
    },
    nameOf(session: string) {
      const one = apps.inFront(session);
      return one === undefined ? "" : APPS[one.app].label(one.title);
    },
    takeOver: works.takeOver,
    giveBack: works.giveBack,
    stop: works.stop,
  };
}

export type ClaudeApps = ReturnType<typeof createClaudeApps>;

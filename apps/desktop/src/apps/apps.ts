import { createEffect, createSignal, onCleanup } from "solid-js";
import type { AppKind } from "../protocol/AppKind";
import { carry } from "../shell/carry";
import type { AppState } from "../state/app";
import { APPS } from "./kinds";
import type { AppEnd, AppsShell, AppWindow } from "./shell";

const PROGRAMS_KEY = "feresa.apps";
/** An editor on a full PC takes far longer than usual. An app that has no window by then never opens one. */
const OPENS_WITHIN = 240_000;

function readPrograms(): Partial<Record<AppKind, string>> {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(PROGRAMS_KEY) ?? "{}");
    return saved !== null && typeof saved === "object" ? saved : {};
  } catch {
    return {};
  }
}

/** `before` are the windows that were there already. */
export type Starting = { run: number; editor: boolean; before: readonly string[] };

/** Other apps' windows in the sessions' tabs. Call inside a reactive root. */
export function createApps(shell: AppsShell, state: AppState) {
  const [windows, setWindows] = createSignal<AppWindow[]>(carry("app windows", (): AppWindow[] => windows()) ?? []);
  const [programs, setPrograms] = createSignal(readPrograms());
  const [chosen, setChosen] = createSignal<Record<string, string | undefined>>(carry("apps chosen", (): Record<string, string | undefined> => chosen()) ?? {});
  const [starting, setStarting] = createSignal<Record<string, Starting | undefined>>(carry("apps being started", (): Record<string, Starting | undefined> => starting()) ?? {});
  /** The sessions whose tab goes once their editor has closed. */
  const [closing, setClosing] = createSignal<readonly string[]>([]);
  const [ends, setEnds] = createSignal<Record<string, AppEnd | undefined>>({});
  /** The size of the tab's room, in the screen's pixels. */
  let room = { width: 1280, height: 720 };

  const setIn = <T,>(set: (change: (all: Record<string, T | undefined>) => Record<string, T | undefined>) => unknown, session: string, to: T | undefined) =>
    set((all) => ({ ...all, [session]: to }));
  const ofSession = (session: string) => windows().filter((one) => one.session === session);
  const inFront = (session: string) => {
    const all = ofSession(session);
    return all.find(({ id }) => id === chosen()[session]) ?? all.at(-1);
  };

  const giveUpOn = (session: string, run: number) => void setTimeout(() => starting()[session]?.run === run && setIn(setStarting, session, undefined), OPENS_WITHIN);
  for (const [session, one] of Object.entries(starting())) if (one !== undefined) giveUpOn(session, one.run);

  /** The window of what was started, once it can be used. */
  const startedBy = (session: string, { editor, before }: Starting) =>
    ofSession(session).findLast(({ id, app, title, command }) => command === undefined && !before.includes(id) && !APPS[app].isLoading(title, editor));

  /** The editors there that Feresa started. Any can hold work that is not saved, which only the editor itself knows. */
  const editorsIn = (session: string) => ofSession(session).filter(({ app, title, command }) => command === undefined && APPS[app].isEditor(title));

  function remember(app: AppKind, program: string | undefined) {
    const quiet = program && APPS[app].quiet(program);
    if (programs()[app] === quiet) return;
    const next = setPrograms((all) => ({ ...all, [app]: quiet }));
    try {
      localStorage.setItem(PROGRAMS_KEY, JSON.stringify(next));
    } catch {
      // A full or blocked storage only forgets it for the next start.
    }
  }

  /** Where its program is, as long as it is still there: a new version often has a new name. */
  async function findProgram(app: AppKind) {
    const program = programs()[app];
    if (program !== undefined && !(await shell.exists(program))) remember(app, undefined);
    return programs()[app];
  }

  onCleanup(
    shell.onWindows((now) => {
      const before = new Set(windows().map(({ id }) => id));
      setWindows(now);
      for (const { id, app, session, program, command } of now) {
        if (before.has(id)) continue;
        // A command's can be a copy that is soon gone, or a game under a name of its own.
        if (command === undefined || (programs()[app] === undefined && APPS[app].isProgram(program))) remember(app, program);
        setIn(setChosen, session, id);
        setIn(setEnds, session, undefined);
      }
      for (const [session, one] of Object.entries(starting())) if (one !== undefined && startedBy(session, one) !== undefined) setIn(setStarting, session, undefined);
    }),
  );
  onCleanup(
    shell.onEnded((end) => {
      // One that ended with its tab is no news to the next.
      if (state.appOf(end.session) !== undefined) setIn(setEnds, end.session, end);
      if (starting()[end.session]?.run === end.run) setIn(setStarting, end.session, undefined);
    }),
  );

  // What Feresa started for a session ends with its tab.
  createEffect<string[]>((before) => {
    if (state.lists().state !== "ready") return before;
    const now = state.appsShown();
    for (const session of before) {
      if (now.includes(session)) continue;
      setIn(setStarting, session, undefined);
      setIn(setEnds, session, undefined);
      void shell.leave(session).catch(() => {});
    }
    return now;
  }, []);

  createEffect(() => {
    for (const session of closing()) {
      if (editorsIn(session).length > 0) continue;
      setClosing((all) => all.filter((one) => one !== session));
      state.closeTab({ kind: "app", id: session }, session);
    }
  });

  return {
    shell,
    windows,
    ofSession,
    inFront,
    editorsIn,
    /** An editor is asked first: its own question about unsaved work stands in the tab until it is answered. */
    closeTab(session: string) {
      const editors = editorsIn(session);
      if (editors.length === 0) return state.closeTab({ kind: "app", id: session }, session);
      setClosing((all) => [...new Set([...all, session])]);
      setIn(setChosen, session, editors[0]!.id);
      for (const { id } of editors) void shell.close(id).catch(() => {});
    },
    choose: (session: string, id: string) => setIn(setChosen, session, id),
    programOf: (app: AppKind) => programs()[app],
    findProgram,
    remember,
    startingIn: (session: string) => starting()[session],
    startedBy,
    /** How the last one ended that Feresa started there. */
    endOf: (session: string) => ends()[session],
    setRoom: (size: { width: number; height: number }) => (room = size),
    async start(session: string, app: AppKind, folder: string, { editor = false, args = [] as string[], program = undefined as string | undefined } = {}) {
      program ??= await findProgram(app);
      if (program === undefined) throw new Error(`Feresa does not know yet where ${APPS[app].name} is.`);
      setIn(setEnds, session, undefined);
      const before = windows().map(({ id }) => id);
      const run = await shell.start({ session, app, program, folder, editor, args, size: room });
      remember(app, program);
      const one: Starting = { run, editor, before };
      if (startedBy(session, one) === undefined) setIn(setStarting, session, one);
      giveUpOn(session, run);
      return one;
    },
    /** Those an update that replaces the window would close, which are those Feresa started. */
    holding: () =>
      [...new Set(windows().filter((one) => one.command === undefined).map((one) => one.session))].map((session) => ({
        title: APPS[inFront(session)!.app].name,
        why: editorsIn(session).length > 0 ? ("unsaved" as const) : ("running" as const),
      })),
  };
}

export type Apps = ReturnType<typeof createApps>;

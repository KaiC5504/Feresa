import { createEffect, createSignal, onCleanup } from "solid-js";
import type { AppKind } from "../protocol/AppKind";
import { carry } from "../shell/carry";
import type { AppState } from "../state/app";
import { APPS } from "./kinds";
import type { AppEnd, AppsShell, AppWindow } from "./shell";

const PROGRAMS_KEY = "feresa.apps";
/** An app that has no window by then says why itself, or never opens one. */
const OPENS_WITHIN = 40_000;

function readPrograms(): Partial<Record<AppKind, string>> {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(PROGRAMS_KEY) ?? "{}");
    return saved !== null && typeof saved === "object" ? saved : {};
  } catch {
    return {};
  }
}

type Starting = { run: number; editor: boolean };

/** Other apps' windows in the sessions' tabs. Call inside a reactive root. */
export function createApps(shell: AppsShell, state: AppState) {
  const [windows, setWindows] = createSignal<AppWindow[]>(carry("app windows", (): AppWindow[] => windows()) ?? []);
  const [programs, setPrograms] = createSignal(readPrograms());
  const [chosen, setChosen] = createSignal<Record<string, string | undefined>>({});
  const [starting, setStarting] = createSignal<Record<string, Starting | undefined>>({});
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

  /** Whether what Feresa started there has work that would go with its tab. */
  const unsaved = (session: string) => ofSession(session).some(({ app, title, command }) => command === undefined && APPS[app].isUnsaved(title));

  function remember(app: AppKind, program: string) {
    const quiet = APPS[app].quiet(program);
    if (programs()[app] === quiet) return;
    const next = setPrograms((all) => ({ ...all, [app]: quiet }));
    try {
      localStorage.setItem(PROGRAMS_KEY, JSON.stringify(next));
    } catch {
      // A full or blocked storage only forgets it for the next start.
    }
  }

  onCleanup(
    shell.onWindows((now) => {
      const before = new Set(windows().map(({ id }) => id));
      setWindows(now);
      for (const { id, app, session, program } of now) {
        if (before.has(id)) continue;
        remember(app, program);
        setIn(setChosen, session, id);
        setIn(setStarting, session, undefined);
        setIn(setEnds, session, undefined);
      }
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

  return {
    shell,
    windows,
    ofSession,
    inFront,
    unsaved,
    choose: (session: string, id: string) => setIn(setChosen, session, id),
    programOf: (app: AppKind) => programs()[app],
    remember,
    startingIn: (session: string) => starting()[session],
    /** How the last one ended that Feresa started there. */
    endOf: (session: string) => ends()[session],
    setRoom: (size: { width: number; height: number }) => (room = size),
    async start(session: string, app: AppKind, folder: string, { editor = false, args = [] as string[], program = programs()[app] } = {}) {
      if (program === undefined) throw new Error(`Feresa does not know yet where ${APPS[app].name} is.`);
      setIn(setEnds, session, undefined);
      const run = await shell.start({ session, app, program, folder, editor, args, size: room });
      remember(app, program);
      setIn(setStarting, session, { run, editor });
      setTimeout(() => starting()[session]?.run === run && setIn(setStarting, session, undefined), OPENS_WITHIN);
      return run;
    },
    /** Those an update that replaces the window would close, which are those Feresa started. */
    holding: () =>
      [...new Set(windows().filter((one) => one.command === undefined).map((one) => one.session))].map((session) => ({
        title: APPS[inFront(session)!.app].name,
        why: unsaved(session) ? ("unsaved" as const) : ("running" as const),
      })),
  };
}

export type Apps = ReturnType<typeof createApps>;

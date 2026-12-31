import { batch, createEffect, createSignal, onCleanup } from "solid-js";
import { carry } from "../shell/carry";
import { type AppState, messageOf } from "../state/app";
import { readStored, writeStored } from "../state/stored";
import { createScreen } from "./screen";
import type { Simulator, SimulatorShell, SimulatorState } from "./shell";

/** One used before, so that it is there to pick before the Mac has answered. */
export type UsedSimulator = Omit<Simulator, "on"> & { used_ms: number; picture?: string; size?: { width: number; height: number } };

const USED_KEY = "feresa.simulators";
const MOST_CARDS = 3;
const UPRIGHT = 1;
const TURNED_LEFT = 3;

function readUsed(): UsedSimulator[] {
  const saved = readStored<unknown>(USED_KEY, []);
  return Array.isArray(saved) ? saved.filter((one) => typeof one?.udid === "string" && typeof one.name === "string") : [];
}

/** `isPicked` when the owner opened it, not Claude. */
type Chosen = UsedSimulator & { isPicked?: true };

type Kept = {
  chosen: Record<string, Chosen | undefined>;
  states: Record<string, SimulatorState | undefined>;
  ended: Record<string, string | undefined>;
  turned: Record<string, boolean | undefined>;
};

/** Which simulator each session's tab shows, and what the Mac has. Call inside a reactive root. */
export function createSimulators(shell: SimulatorShell, state: AppState) {
  const [list, setList] = createSignal<Simulator[]>();
  const [problem, setProblem] = createSignal<string>();
  const kept = carry("simulators", (): Kept => ({ chosen: chosen(), states: states(), ended: ended(), turned: turned() }));
  const [chosen, setChosen] = createSignal(kept?.chosen ?? {});
  const [states, setStates] = createSignal(kept?.states ?? {});
  /** Why the one a session had is gone. */
  const [ended, setEnded] = createSignal(kept?.ended ?? {});
  const [last, setLast] = createSignal(carry("simulators last", (): Record<string, UsedSimulator | undefined> => last()) ?? {});
  const [turned, setTurned] = createSignal(kept?.turned ?? {});
  const [used, setUsed] = createSignal(readUsed());

  const remember = (change: (all: UsedSimulator[]) => UsedSimulator[]) => writeStored(USED_KEY, JSON.stringify(setUsed(change)));

  const sessionsWith = (udid: string) => Object.keys(chosen()).filter((id) => chosen()[id]?.udid === udid);

  function forget(sessionId: string) {
    const had = chosen()[sessionId];
    setChosen(({ [sessionId]: _, ...rest }) => rest);
    if (had === undefined || sessionsWith(had.udid).length > 0) return;
    setTurned((all) => ({ ...all, [had.udid]: false }));
    void shell.leave(had.udid);
  }

  createEffect(() => {
    if (state.lists().state !== "ready") return;
    for (const id of Object.keys(chosen())) if (!state.hasSimulator(id)) forget(id);
  });

  onCleanup(
    shell.onState((now) => {
      batch(() => {
        setStates((all) => ({ ...all, [now.udid]: now }));
        if (now.state !== "off") return;
        setTurned((all) => ({ ...all, [now.udid]: false }));
        for (const id of sessionsWith(now.udid)) {
          if (now.why !== undefined) setEnded((all) => ({ ...all, [id]: `${chosen()[id]!.name} is off. ${now.why}` }));
          setLast((all) => ({ ...all, [id]: chosen()[id] }));
          setChosen(({ [id]: _, ...rest }) => rest);
        }
      });
    }),
  );

  async function look() {
    setProblem();
    try {
      const found = await shell.list();
      batch(() => {
        setList(found);
        remember((all) => all.filter((one) => found.some(({ udid }) => udid === one.udid)));
      });
    } catch (error) {
      setProblem(messageOf(error));
    }
  }

  const isOwn = (project: string | undefined, one: { name: string }) =>
    project !== undefined && one.name.toLowerCase().startsWith(`${project.toLowerCase()} `);
  const isTurned = (udid: string) => turned()[udid] === true;

  return {
    shell,
    list,
    problem,
    look,
    of: (sessionId: string) => chosen()[sessionId],
    stateOf: (udid: string) => states()[udid],
    /** On its left side, for as long as it runs. */
    isTurned,
    turn(udid: string) {
      setTurned((all) => ({ ...all, [udid]: all[udid] !== true }));
      // One that is gone says so itself.
      void shell.order(udid, { do: "turn", to: isTurned(udid) ? TURNED_LEFT : UPRIGHT }).catch(() => {});
    },
    /** Draws it on `canvas`, starting it when it is off, until `close`. `claude` when it is not for the owner's eyes. */
    view(udid: string, canvas: HTMLCanvasElement, on: { first?(): void; size?(size: { width: number; height: number }): void }, claude = false) {
      const show = () => shell.show(udid, claude);
      const screen = createScreen(canvas, { first: () => on.first?.(), lost: () => void show().catch(() => {}) });
      const unheard = shell.onPart((part) => {
        if (part.udid !== udid) return;
        if (part.kind === "size") on.size?.(JSON.parse(new TextDecoder().decode(part.data)) as { width: number; height: number });
        else screen.take(part);
      });
      return {
        ...screen,
        show,
        close() {
          unheard();
          void shell.rest(udid, claude).catch(() => {});
          screen.close();
        },
      };
    },
    isOwn,
    endedOf: (sessionId: string) => ended()[sessionId],
    /** The one it had when that ended. */
    lastOf: (sessionId: string) => last()[sessionId],
    /** The owner opened it, in any session. */
    isPicked: (udid: string) => Object.values(chosen()).some((one) => one?.udid === udid && one.isPicked),
    /** The project's own and the last used first. */
    cards(project: string | undefined): UsedSimulator[] {
      const own = (one: { name: string }) => isOwn(project, one);
      const all = [...used()].sort((a, b) => b.used_ms - a.used_ms);
      const fresh = (list() ?? []).filter((one) => own(one) && !all.some(({ udid }) => udid === one.udid));
      return [...all.filter(own), ...fresh.map((one) => ({ ...one, used_ms: 0 })), ...all.filter((one) => !own(one))].slice(0, MOST_CARDS);
    },
    choose(sessionId: string, { udid, name, system, pad }: Omit<Simulator, "on">, isPicked = false) {
      const before = chosen()[sessionId];
      const known = used().find((one) => one.udid === udid);
      const one: UsedSimulator = { ...known, udid, name, system, pad, used_ms: Date.now() };
      batch(() => {
        if (before !== undefined && before.udid !== udid) forget(sessionId);
        setEnded((all) => ({ ...all, [sessionId]: undefined }));
        setChosen((all) => ({ ...all, [sessionId]: isPicked ? { ...one, isPicked } : one }));
        remember((all) => [one, ...all.filter((other) => other.udid !== udid)]);
      });
    },
    seen(udid: string, what: Pick<UsedSimulator, "picture" | "size">) {
      remember((all) => all.map((one) => (one.udid === udid ? { ...one, ...what } : one)));
    },
    sizeOf: (udid: string) => used().find((one) => one.udid === udid)?.size,
    /** Those an update would take away from their tabs. */
    holding: () =>
      [...new Map(Object.values(chosen()).flatMap((one) => (one === undefined ? [] : [[one.udid, one.name] as const])))].map(([udid, title]) => ({ udid, title, why: "running" as const })),
  };
}

export type Simulators = ReturnType<typeof createSimulators>;

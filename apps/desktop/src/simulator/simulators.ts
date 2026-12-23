import { batch, createEffect, createSignal, onCleanup } from "solid-js";
import { type AppState, messageOf } from "../state/app";
import type { Simulator, SimulatorShell, SimulatorState } from "./shell";

/** One used before, so that it is there to pick before the Mac has answered. */
export type UsedSimulator = Omit<Simulator, "on"> & { used_ms: number; picture?: string; size?: { width: number; height: number } };

const USED_KEY = "feresa.simulators";
const MOST_CARDS = 3;

function readUsed(): UsedSimulator[] {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(USED_KEY) ?? "[]");
    return Array.isArray(saved) ? saved.filter((one) => typeof one?.udid === "string" && typeof one.name === "string") : [];
  } catch {
    return [];
  }
}

/** Which simulator each session's tab shows, and what the Mac has. Call inside a reactive root. */
export function createSimulators(shell: SimulatorShell, state: AppState) {
  const [list, setList] = createSignal<Simulator[]>();
  const [problem, setProblem] = createSignal<string>();
  const [chosen, setChosen] = createSignal<Record<string, UsedSimulator | undefined>>({});
  const [states, setStates] = createSignal<Record<string, SimulatorState | undefined>>({});
  /** Why the one a session had is gone. */
  const [ended, setEnded] = createSignal<Record<string, string | undefined>>({});
  const [turned, setTurned] = createSignal<Record<string, boolean | undefined>>({});
  const [used, setUsed] = createSignal(readUsed());

  function remember(change: (all: UsedSimulator[]) => UsedSimulator[]) {
    const next = setUsed(change);
    try {
      localStorage.setItem(USED_KEY, JSON.stringify(next));
    } catch {
      // A full or blocked storage only forgets the cards for the next start.
    }
  }

  const sessionsWith = (udid: string) => Object.keys(chosen()).filter((id) => chosen()[id]?.udid === udid);

  function forget(sessionId: string) {
    const had = chosen()[sessionId];
    setChosen(({ [sessionId]: _, ...rest }) => rest);
    if (had === undefined || sessionsWith(had.udid).length > 0) return;
    setTurned((all) => ({ ...all, [had.udid]: false }));
    void shell.leave(had.udid);
  }

  createEffect(() => {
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

  return {
    shell,
    list,
    problem,
    look,
    of: (sessionId: string) => chosen()[sessionId],
    stateOf: (udid: string) => states()[udid],
    /** On its left side, for as long as it runs. */
    isTurned: (udid: string) => turned()[udid] === true,
    turn: (udid: string) => setTurned((all) => ({ ...all, [udid]: all[udid] !== true })),
    endedOf: (sessionId: string) => ended()[sessionId],
    /** The project's own and the last used first. */
    cards(project: string | undefined): UsedSimulator[] {
      const own = (one: { name: string }) => project !== undefined && one.name.toLowerCase().startsWith(`${project.toLowerCase()} `);
      const all = [...used()].sort((a, b) => b.used_ms - a.used_ms);
      const fresh = (list() ?? []).filter((one) => own(one) && !all.some(({ udid }) => udid === one.udid));
      return [...all.filter(own), ...fresh.map((one) => ({ ...one, used_ms: 0 })), ...all.filter((one) => !own(one))].slice(0, MOST_CARDS);
    },
    choose(sessionId: string, { udid, name, system, pad }: Omit<Simulator, "on">) {
      const before = chosen()[sessionId];
      const known = used().find((one) => one.udid === udid);
      const one: UsedSimulator = { ...known, udid, name, system, pad, used_ms: Date.now() };
      batch(() => {
        if (before !== undefined && before.udid !== udid) forget(sessionId);
        setEnded((all) => ({ ...all, [sessionId]: undefined }));
        setChosen((all) => ({ ...all, [sessionId]: one }));
        remember((all) => [one, ...all.filter((other) => other.udid !== udid)]);
      });
    },
    seen(udid: string, what: Pick<UsedSimulator, "picture" | "size">) {
      remember((all) => all.map((one) => (one.udid === udid ? { ...one, ...what } : one)));
    },
    sizeOf: (udid: string) => used().find((one) => one.udid === udid)?.size,
    /** Those an update would shut down. */
    holding: () =>
      [...new Map(Object.values(chosen()).flatMap((one) => (one === undefined ? [] : [[one.udid, one.name] as const]))).values()].map((title) => ({ title, why: "running" })),
  };
}

export type Simulators = ReturnType<typeof createSimulators>;

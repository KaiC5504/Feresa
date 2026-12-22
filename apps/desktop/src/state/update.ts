import { type Accessor, createEffect, createSignal, on, onCleanup } from "solid-js";
import { type Connection, RpcFailure } from "../client/connection";
import type { Attempt } from "../flows/Notice";
import { detectHost, type UpdateReady, type UpdateShell } from "../shell/host";
import type { AppState } from "./app";
import { type Activity, createActivity, quiet } from "./idle";
import { countWorking, type Going } from "./sessions";

/** "2 agents working, 1 session moving, 1 terminal", for the confirm before the core restarts. */
export function runningSummary(agents: number, terminals: number, moves = 0, deletes = 0): string {
  const parts: string[] = [];
  if (agents > 0) parts.push(`${agents} ${agents === 1 ? "agent" : "agents"} working`);
  if (moves > 0) parts.push(`${moves} ${moves === 1 ? "session" : "sessions"} moving`);
  if (terminals > 0) parts.push(`${terminals} ${terminals === 1 ? "terminal" : "terminals"}`);
  if (deletes > 0) parts.push(`${deletes} ${deletes === 1 ? "session" : "sessions"} being deleted`);
  return parts.join(", ");
}

/** What the window shows that nothing else keeps, handed to the window an update starts. */
export interface Handover {
  sidebarHidden?: boolean;
  /** The project whose start page is open. */
  startIn?: string;
  /** No agent or terminal was stopped: the update changed only the window, or the core handed them over. */
  nothingStopped?: boolean;
}

const HANDOVER_KEY = "feresa.handover";
/** Older than this, a handover is from an update that never finished, not from this start. */
const HANDOVER_FRESH_MS = 2 * 60_000;
/** How often a waiting window-only update looks for its moment. */
const LOOK_EVERY_MS = 500;
/** How often an update waiting for quiet asks what runs; each look asks the core for every session's terminals. */
const QUIET_EVERY_MS = 2_000;

function leaveHandover(handover: Handover) {
  try {
    localStorage.setItem(HANDOVER_KEY, JSON.stringify({ ...handover, at: Date.now() }));
  } catch {
    // A full or blocked storage only loses the sidebar's state and the notice.
  }
}

function dropHandover() {
  try {
    localStorage.removeItem(HANDOVER_KEY);
  } catch {
    // Nothing was kept.
  }
}

/** Read once by a window an update started; undefined for any other start. */
export function takeHandover(now = Date.now()): Handover | undefined {
  let saved: unknown;
  try {
    saved = JSON.parse(localStorage.getItem(HANDOVER_KEY) ?? "null");
  } catch {
    saved = null;
  }
  dropHandover();
  if (saved === null || typeof saved !== "object") return undefined;
  const { at, sidebarHidden, startIn, nothingStopped } = saved as {
    at?: unknown;
    sidebarHidden?: unknown;
    startIn?: unknown;
    nothingStopped?: unknown;
  };
  if (typeof at !== "number" || now - at > HANDOVER_FRESH_MS || at > now) return undefined;
  return {
    sidebarHidden: sidebarHidden === true,
    startIn: typeof startIn === "string" ? startIn : undefined,
    nothingStopped: nothingStopped === true,
  };
}

export interface Updater {
  ready: Accessor<UpdateReady | undefined>;
  /** A window-only update waiting for a quiet moment to put itself in; nothing is shown for it. */
  waiting: Accessor<boolean>;
  /** An update that restarts the core, held until nothing runs; one that hands over, until it breaks no move. */
  waitingForQuiet: Accessor<boolean>;
  waitForQuiet(): void;
  /** What a core restart would interrupt; empty when nothing runs. */
  running(): Promise<string>;
  /** Whether putting the staged update in now would stop something, so the owner is asked first. */
  interrupts(): boolean;
  /** With the core, a seamless update hands its agents and terminals over; any other restarts it. */
  apply(withCore: boolean): Promise<void>;
}

/** What a core from before protocol 4 answers to `core.handover`. */
function unknownMethod(error: unknown): boolean {
  return error instanceof RpcFailure && error.code === "bad_request" && error.message.startsWith("Unknown method");
}

/** Call inside a reactive root. */
export function createUpdater(
  conn: Connection,
  state: AppState,
  shell: UpdateShell,
  options: {
    keep?: () => Handover;
    /** The page shows what it is for, with the lists and the chat in front loaded. */
    contentReady?: () => boolean;
    /** Reports a window-only update that failed to put itself in. */
    attempt?: Attempt;
    activity?: Activity;
    /** The sessions on their way to another device or from one. */
    moving?: () => Going[];
    /** Something the owner has yet to read that the next window would not show. */
    unread?: () => boolean;
  } = {},
): Updater {
  const [ready, setReady] = createSignal<UpdateReady>();
  onCleanup(shell.onUpdateReady((status) => setReady(status ?? undefined)));
  createEffect(
    on(state.everOpen, (open) => {
      // The shell knows only that it started; reaching the core shows this build works.
      if (open) shell.updateSettled().catch(() => {});
    }),
  );
  // Asked again on focus too, in case the shell's word came before this page listened.
  createEffect(
    on(state.windowFocused, (focused) => {
      if (!focused && ready() !== undefined) return;
      shell
        .updateStatus()
        .then((status) => setReady(status ?? undefined))
        // The shell checks again within a minute and says so.
        .catch(() => {});
    }),
  );

  let toldReady = false;
  createEffect(() => {
    if (toldReady || !(options.contentReady?.() ?? true)) return;
    toldReady = true;
    // Two frames: the content is painted by then.
    requestAnimationFrame(() => requestAnimationFrame(() => void shell.pageReady().catch(() => {})));
  });

  // An automatic update that failed waits for the owner, who then gets the plain relaunch.
  const [failedBuild, setFailedBuild] = createSignal<number>();
  const waiting = () => {
    const status = ready();
    return status !== undefined && !status.with_core && failedBuild() !== status.built_ms;
  };

  const moving = () => options.moving?.() ?? [];
  /** Agents and terminals live on in the helper, but a new core undoes a move that is before its hand-over. */
  const breaksMove = () => moving().some((move) => !move.handing);

  async function apply(withCore: boolean, takeOver: boolean) {
    // A core that cannot be asked to stop would still hold the data folder when the new one starts.
    if (withCore && conn.state() !== "open")
      throw new Error("Feresa's core is not answering. Update once it is back.");
    const seamless = withCore && ready()?.seamless === true;
    const broke = withCore && breaksMove();
    await shell.swapUpdate(withCore);
    let handedOver = false;
    if (withCore) {
      try {
        if (seamless) handedOver = await handOver();
        if (!handedOver) await conn.request("core.shutdown", {});
      } catch (error) {
        await shell.undoUpdate();
        throw error;
      }
    }
    leaveHandover({ ...options.keep?.(), nothingStopped: !withCore || (handedOver && !broke) });
    try {
      await shell.relaunch(takeOver);
    } catch (error) {
      dropHandover();
      throw error;
    }
  }

  /** False when the core is too old to hand over, so it has to be stopped. */
  async function handOver(): Promise<boolean> {
    try {
      await conn.request("core.handover", {});
      return true;
    } catch (error) {
      if (unknownMethod(error)) return false;
      throw error;
    }
  }

  const activity = options.activity ?? createActivity({ fileDrags: detectHost()?.onFileDrag });
  const attempt: Attempt =
    options.attempt ??
    (async (_failed, action) => {
      await action().catch(() => {});
    });
  let applying = false;
  createEffect(() => {
    if (!waiting()) return;
    const timer = setInterval(() => {
      // How a delete ended is told only in this window.
      if (applying || state.beingDeleted() > 0 || options.unread?.() || !quiet(activity.moment())) return;
      const built = ready()?.built_ms;
      // Once relaunched this window is on its way out, so it never tries again.
      applying = true;
      void attempt("Feresa could not update itself.", async () => {
        try {
          await apply(false, true);
        } catch (error) {
          setFailedBuild(built);
          applying = false;
          throw error;
        }
      });
    }, LOOK_EVERY_MS);
    onCleanup(() => clearInterval(timer));
  });

  async function running() {
    const sessions = state.sessions().filter((s) => !s.archived);
    const agents = countWorking(sessions);
    const lists = await Promise.all(
      sessions.map((s) => conn.request("terminal.list", { session_id: s.id }).catch(() => [])),
    );
    const terminals = lists.flat().filter((t) => t.status === "running").length;
    return runningSummary(agents, terminals, moving().length, state.beingDeleted());
  }

  const nothingInTheWay = async () => (ready()?.seamless ? !breaksMove() : (await running()) === "");

  const [waitingForQuiet, setWaitingForQuiet] = createSignal(false);
  createEffect(() => {
    if (!waitingForQuiet() || ready()?.with_core !== true) return;
    let looking = false;
    const timer = setInterval(() => {
      if (looking) return;
      looking = true;
      void nothingInTheWay()
        .then((free) => {
          if (!free || !waitingForQuiet()) return;
          setWaitingForQuiet(false);
          return attempt("Feresa could not update.", () => apply(true, failedBuild() === undefined));
        })
        .finally(() => (looking = false));
    }, QUIET_EVERY_MS);
    onCleanup(() => clearInterval(timer));
  });

  return {
    ready,
    waiting,
    waitingForQuiet,
    waitForQuiet: () => setWaitingForQuiet(true),
    running,
    interrupts() {
      const status = ready();
      return status !== undefined && status.with_core && (!status.seamless || breaksMove());
    },
    apply: (withCore) => apply(withCore, failedBuild() === undefined),
  };
}

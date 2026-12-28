import { type Accessor, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { type Connection, RpcFailure } from "../client/connection";
import type { Attempt } from "../flows/Notice";
import { detectHost, type NextCore, type UpdateReady, type UpdateShell } from "../shell/host";
import { type AppState, messageOf } from "./app";
import { type Activity, createActivity, quiet } from "./idle";
import { countWorking, type Going } from "./sessions";
import { within } from "./within";

/** "2 agents working, 1 session moving, 1 terminal", for the confirm before the core restarts. */
export function runningSummary(agents: number, terminals: number, moves = 0, deletes = 0, files = 0): string {
  const parts: string[] = [];
  if (agents > 0) parts.push(`${agents} ${agents === 1 ? "agent" : "agents"} working`);
  if (moves > 0) parts.push(`${moves} ${moves === 1 ? "session" : "sessions"} moving`);
  if (files > 0) parts.push(`${files} ${files === 1 ? "file transfer" : "file transfers"}`);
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
  /** The core was swapped too, so the new one knows whether it took back all the old one left running. */
  handedOver?: boolean;
  /** How far down each web page was, by its id. */
  scroll?: Record<string, number>;
  /** What stood in each web page's address box and was not sent, by the page's id. */
  typed?: Record<string, string>;
}

/** Something open that an update would take from the owner when it replaces the window. */
export type Holding = {
  /** The page's, while its tab is there. */
  page?: string;
  title: string;
  why: "claude" | "typed" | "playing" | "downloading" | "popup" | "running" | "answers" | "unsaved";
};

/** What a page goes on with when an update leaves it in this window. Claude's work goes through the interface, which ends. */
const STAY_WITH_PAGE = new Set<Holding["why"]>(["typed", "playing", "downloading", "popup"]);

const HANDOVER_KEY = "feresa.handover";
/** Older than this, a handover is from an update that never finished, not from this start. */
const HANDOVER_FRESH_MS = 2 * 60_000;
/** How often an update that puts itself in looks for its moment. */
const LOOK_EVERY_MS = 500;
/** How often an update waiting for quiet asks what runs; each look asks the core for every session's terminals. */
const QUIET_EVERY_MS = 2_000;
/** How long an update waits for a page before it offers its button. */
const PAGE_WAIT_MS = 10 * 60_000;
/** How long after a sent version could not be put in place it is tried again. */
const AGAIN_MS = 10 * 60_000;
/** How long after the core had no moment without a request it is asked for one again. */
const BUSY_AGAIN_MS = 30_000;
/** How often an update looks whether Claude still waits for a page. */
const BUSY_LOOK_MS = 50;
/** How long the pages get to save their sign-ins and scroll positions. */
const SETTLE_MS = 3_000;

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

function only<T extends "number" | "string">(type: T, saved: unknown) {
  if (saved === null || typeof saved !== "object") return undefined;
  return Object.fromEntries(Object.entries(saved).filter(([, value]) => typeof value === type)) as Record<string, T extends "number" ? number : string>;
}

/**
 * What the interface before an update showed; undefined for any other start. Read once by the one the update `brought`:
 * the one from before, loading again meanwhile, goes on with it too but leaves it for that one.
 */
export function takeHandover(brought = true, now = Date.now()): Handover | undefined {
  let saved: unknown;
  try {
    saved = JSON.parse(localStorage.getItem(HANDOVER_KEY) ?? "null");
  } catch {
    saved = null;
  }
  if (brought) dropHandover();
  if (saved === null || typeof saved !== "object") return undefined;
  const { at, sidebarHidden, startIn, nothingStopped, handedOver, scroll, typed } = saved as {
    at?: unknown;
    sidebarHidden?: unknown;
    startIn?: unknown;
    nothingStopped?: unknown;
    handedOver?: unknown;
    scroll?: unknown;
    typed?: unknown;
  };
  if (typeof at !== "number" || now - at > HANDOVER_FRESH_MS || at > now) return undefined;
  return {
    sidebarHidden: sidebarHidden === true,
    startIn: typeof startIn === "string" ? startIn : undefined,
    nothingStopped: nothingStopped === true,
    handedOver: handedOver === true,
    scroll: only("number", scroll),
    typed: only("string", typed),
  };
}

/** Whether the update that started this window stopped nothing; undefined until the new core can tell. */
export function createNothingStopped(conn: Connection, state: AppState, handover: Handover): Accessor<boolean | undefined> {
  const asks = handover.nothingStopped === true && handover.handedOver === true;
  const [nothing, setNothing] = createSignal(asks ? undefined : handover.nothingStopped === true);
  createEffect(() => {
    if (!state.everOpen() || nothing() !== undefined) return;
    conn.request("core.taken_back", {}).then(
      ({ all }) => setNothing(all),
      () => setNothing(false),
    );
  });
  return nothing;
}

export interface Updater {
  ready: Accessor<UpdateReady | undefined>;
  /** A window-only update, or any another device sent, waiting for a quiet moment to put itself in; nothing is shown for it. */
  waiting: Accessor<boolean>;
  /** A page alone has kept the update waiting long enough to offer its button, and still does. */
  heldByPages: Accessor<boolean>;
  /** The owner pressed Update, and it goes in by itself once this is over; undefined when it waits for no page. */
  waitsFor: Accessor<Holding | undefined>;
  /** The staged update leaves this window, its web pages and its simulators as they are. */
  staysInWindow(): boolean;
  /** An update that restarts the core, held until nothing runs; one that hands over, until it breaks no move. */
  waitingForQuiet: Accessor<boolean>;
  waitForQuiet(): void;
  /** What a core restart would interrupt; empty when nothing runs. */
  running(): Promise<string>;
  /** Whether putting the staged update in now would stop something, so the owner is asked first. */
  interrupts(): boolean;
  /**
   * Puts in what the owner agreed to. With the core, a seamless update hands its agents and terminals
   * over; any other restarts it. False when nothing was done, as the build ready by now would do more
   * than that and has its own question.
   */
  apply(offered: UpdateReady): Promise<boolean>;
}

/**
 * Whether what was agreed to covers `now`: a core that hands over may go in for one that restarts, never the other way,
 * and so may an update that leaves the window for one that replaces it.
 */
const covers = (agreed: UpdateReady, now: UpdateReady) =>
  agreed.with_core === now.with_core && (now.seamless || !agreed.seamless) && (now.in_place === true || agreed.in_place !== true);

/** The staged programs were not put in place, so nothing has changed. */
class NotSwapped extends Error {}

/** Claude has asked something of a page since, and only this interface can answer it. */
class Asked extends Error {}

/** Something that the update would break has begun since. */
class CalledOff extends Error {}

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
    /** Reports an update that failed to put itself in. */
    attempt?: Attempt;
    activity?: Activity;
    /** The sessions on their way to another device or from one. */
    moving?: () => Going[];
    /** The web pages: whether one is in front, what replacing the window would take, and whether Claude waits for one. */
    /** `settle` keeps what the pages hold for the next window, and gives those that have not handed theirs over. */
    /** With `mayStay` they can go on in this window, over the next one. `comeHome` brings those over that did so before, while `may` allows it. */
    pages?: {
      front(): boolean;
      holding(): Holding[];
      busy?(): boolean;
      settle(stays: boolean): Promise<Holding[]>;
      mayStay?(): boolean;
      comeHome?(may: () => boolean): Promise<boolean>;
    };
    /** Something the owner has yet to read that the next window would not show. */
    unread?: () => boolean;
    /** An update changed the core alone, under this window. */
    coreChanged?: () => void;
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
  /** A build whose core cannot warm up beside the running one, or reads the data differently: the owner puts it in. */
  const [needsGap, setNeedsGap] = createSignal<number>();
  const gapless = (build: UpdateReady) => build.no_gap === true && needsGap() !== build.built_ms;
  /** Only the core changes, so nothing in the window has to wait for it. */
  const unseen = (build: UpdateReady) => gapless(build) && build.same_window === true && conn.changeOver !== undefined;
  const goesInByItself = (build: UpdateReady) => !build.with_core || gapless(build) || build.sent_from !== undefined;
  const waiting = () => {
    const status = ready();
    return status !== undefined && goesInByItself(status) && failedBuild() !== status.built_ms;
  };

  const moving = () => options.moving?.() ?? [];
  /** Agents and terminals live on in the helper, but a new core undoes a move that is before its hand-over. */
  const breaksMove = () => moving().some((move) => !move.handing);

  const { pages } = options;
  const inPlace = (build: UpdateReady | undefined) => build?.in_place === true && failedBuild() !== build.built_ms;
  /** The pages can go on in this window while another takes its place. */
  const mayStay = (build: UpdateReady | undefined) => !inPlace(build) && pages?.mayStay?.() === true && (build === undefined || (build.leaves_pages === true && failedBuild() !== build.built_ms));
  /** Pages notice nothing of an update inside the window, but the text of a file is in the interface that goes. */
  const holding = () =>
    (pages?.holding() ?? []).filter(({ why }) => why === "unsaved" || (!inPlace(ready()) && !(STAY_WITH_PAGE.has(why) && mayStay(ready()))));
  const isInFront = () => pages?.front() === true;
  const held = createMemo(() => holding().length > 0 || (!inPlace(ready()) && !mayStay(ready()) && isInFront()));
  /** The next window would take something from a page. */
  const wouldLose = () => isInFront() || (pages?.holding() ?? []).some(({ why }) => STAY_WITH_PAGE.has(why));
  /** The pages have handed over what they hold, so they can also open in the next window. */
  let areSettled = false;
  /** What a pressed update waits for. Simulators are asked about instead, as they run until they are shut down. */
  const blocking = () => holding().find(({ why }) => why !== "running");
  /** A page that a pressed update waits for though nothing in it is known to hold one. */
  const [slow, setSlow] = createSignal<Holding>();
  /**
   * Before any program is swapped, so an update put off after it has changed nothing. False when a page has yet to hand
   * over what it holds, or `may` answers no for those in the window before this one.
   */
  async function settlePages(may: () => boolean): Promise<boolean> {
    setSlow(undefined);
    if (pages === undefined) return true;
    if (!inPlace(ready()) && (await pages.comeHome?.(may)) === false) return false;
    const stay = mayStay(ready()) && wouldLose();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<never>((_, reject) => (timer = setTimeout(() => reject(new Error("The open pages and files did not hand over what they hold.")), SETTLE_MS)));
    const [owing] = await Promise.race([pages.settle(inPlace(ready()) || stay), late]).finally(() => clearTimeout(timer));
    setSlow(owing);
    areSettled = !stay;
    return owing === undefined;
  }

  const [waitingForQuiet, setWaitingForQuiet] = createSignal(false);
  const [nothingRuns, setNothingRuns] = createSignal(false);
  const waits = createMemo(() => waiting() || waitingForQuiet());
  const heldByPageAlone = createMemo(() => held() && (waiting() || nothingRuns()));
  const [overdue, setOverdue] = createSignal(false);
  createEffect(() => {
    if (!waits()) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    // Runs on once started: an owner who keeps going back to a page would never see the button.
    createEffect(() => {
      if (heldByPageAlone()) timer ??= setTimeout(() => setOverdue(true), PAGE_WAIT_MS);
    });
    onCleanup(() => {
      clearTimeout(timer);
      setOverdue(false);
    });
  });
  const heldByPages = () => overdue() && heldByPageAlone();

  let busyUntil = 0;
  /**
   * `calledOff` is asked once the programs are swapped; false when it was. One that goes in `byItself` does so without a
   * gap or not at all, where it was to have none.
   */
  async function apply(
    offered: UpdateReady,
    takeOver: boolean,
    calledOff?: () => boolean | Promise<boolean>,
    byItself = false,
  ): Promise<boolean> {
    const { with_core: withCore } = offered;
    const stays = takeOver && inPlace(offered);
    // A core that cannot be asked to stop would still hold the data folder when the new one starts.
    if (withCore && conn.state() !== "open")
      throw new Error("Feresa's core is not answering. Update once it is back.");
    const seamless = await shell.swapUpdate({ ...offered, in_place: stays }).catch((error: unknown) => {
      throw new NotSwapped(messageOf(error));
    });
    const isOff = async () => calledOff !== undefined && (await calledOff());
    if (await isOff()) {
      await shell.undoUpdate();
      return false;
    }
    let next: NextCore | undefined;
    if (withCore && seamless && gapless(offered)) {
      next = await shell.nextCore().catch((error: unknown) => {
        console.warn("the next core cannot take over beside the running one", error);
        setNeedsGap(offered.built_ms);
        return undefined;
      });
      // Warming up takes long enough for something to start.
      if ((next === undefined && byItself) || (await isOff())) {
        await shell.undoUpdate();
        return false;
      }
    }
    if (next !== undefined && offered.same_window === true && conn.changeOver !== undefined) return changeCore(next);
    async function leave() {
      const broke = breaksMove();
      let handedOver = false;
      if (withCore) {
        try {
          if (seamless) handedOver = await handOver(next);
          if (!handedOver) await conn.request("core.shutdown", {});
        } catch (error) {
          await shell.undoUpdate();
          throw noMoment(error) ? new CalledOff() : error;
        }
      }
      leaveHandover({ ...options.keep?.(), nothingStopped: !withCore || (handedOver && !broke), handedOver });
    }
    if (stays) {
      let isLeft = false;
      try {
        await swapInterface(withCore, isOff, async () => {
          isLeft = true;
          await leave();
        });
        return true;
      } catch (error) {
        if (!isLeft) await shell.undoUpdate();
        if (error instanceof CalledOff) return false;
        throw error;
      }
    }
    try {
      await leave();
    } catch (error) {
      if (error instanceof CalledOff) return false;
      throw error;
    }
    try {
      await shell.relaunch(takeOver, takeOver && mayStay(offered) && (wouldLose() || !areSettled));
    } catch (error) {
      dropHandover();
      throw error;
    }
    return true;
  }

  /** Between two things Claude asks of a page, as an answer would have nobody to give it any more. */
  async function swapInterface(withCore: boolean, isOff: () => Promise<boolean>, leave: () => Promise<void>) {
    let hasWaited = false;
    try {
      for (;;) {
        while (pages?.busy?.()) {
          hasWaited = true;
          setSlow(pages.holding().find(({ why }) => why === "claude"));
          await new Promise((resolve) => setTimeout(resolve, BUSY_LOOK_MS));
        }
        // The owner may have begun something in the meantime.
        if (hasWaited && ((await isOff()) || !quiet(activity.moment()))) throw new CalledOff();
        try {
          return await shell.swapInterface(withCore, async () => {
            if (pages?.busy?.()) throw new Asked();
            await leave();
          });
        } catch (error) {
          if (!(error instanceof Asked)) throw error;
        }
      }
    } finally {
      setSlow(undefined);
    }
  }

  /** This window goes over to the next core as it is. */
  async function changeCore(next: NextCore): Promise<boolean> {
    try {
      await conn.changeOver!(next, () => conn.request("core.handover", { next: next.pid }));
    } catch (error) {
      await shell.undoUpdate();
      if (noMoment(error)) return false;
      throw error;
    }
    staysHere = true;
    setReady(undefined);
    await shell.coreChanged();
    options.coreChanged?.();
    return true;
  }

  /** The core was asked things all the time, so there was no moment to hand over in. */
  function noMoment(error: unknown): boolean {
    if (!(error instanceof RpcFailure && error.code === "conflict")) return false;
    busyUntil = Date.now() + BUSY_AGAIN_MS;
    return true;
  }

  /** False when the core is too old to hand over, so it has to be stopped. */
  async function handOver(next: NextCore | undefined): Promise<boolean> {
    try {
      await conn.request("core.handover", next === undefined ? {} : { next: next.pid });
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
  // How a delete ended is told only in this window.
  const costsSomething = () => held() || state.beingDeleted() > 0 || options.unread?.() === true;
  const disturbsNothing = () => !costsSomething() && quiet(activity.moment());
  let settling = false;
  let applying = false;
  /** Only the core changed, and this window goes on. */
  let staysHere = false;
  /** Once relaunched this window is on its way out, so only one that failed or was put off lets another try. */
  async function once(update: () => Promise<boolean>): Promise<boolean> {
    if (applying) return true;
    applying = true;
    try {
      const wentIn = await update();
      applying = wentIn && !staysHere;
      return wentIn;
    } catch (error) {
      applying = false;
      throw error;
    } finally {
      staysHere = false;
    }
  }

  /**
   * Whether an update with a new core finds this device idle: the owner may be away from it, so
   * it waits even for what the helper would carry over, but for a terminal only when that would end. One without a gap
   * waits only for what the running core does itself.
   */
  async function stopsNothing(build: UpdateReady): Promise<boolean> {
    if (!build.with_core) return true;
    if (conn.state() !== "open" || moving().length > 0) return false;
    try {
      const { agents, moves, commands, files, screens, arriving } = await conn.request("core.at_work", {});
      if (moves + commands + files > 0 || screens > 0 || arriving) return false;
      return gapless(build) || (agents === 0 && (build.seamless || (await running()) === ""));
    } catch {
      return false;
    }
  }

  let lookedAt = 0;
  createEffect(() => {
    if (!waiting()) return;
    const timer = setInterval(async () => {
      const found = ready();
      if (applying || settling || found === undefined || Date.now() < busyUntil) return;
      if (!unseen(found) && !disturbsNothing()) return;
      if (found.with_core && Date.now() - lookedAt < QUIET_EVERY_MS) return;
      settling = true;
      lookedAt = Date.now();
      const isReady = (await stopsNothing(found)) && (unseen(found) || (await settlePages(() => !held()).catch(() => false)));
      settling = false;
      if (!isReady) return;
      const offered = ready();
      if (applying || offered === undefined || !waiting()) return;
      if (offered.built_ms !== found.built_ms || !covers(found, offered)) return;
      if (!unseen(offered) && !disturbsNothing()) return;
      const calledOff = async () => (!unseen(offered) && costsSomething()) || !(await stopsNothing(offered));
      const putIn = async () => {
        try {
          // The swap checks files and backs up the data, long enough for something to start.
          await once(() => apply(offered, true, calledOff, gapless(offered)));
        } catch (error) {
          setFailedBuild(offered.built_ms);
          throw error;
        }
      };
      if (offered.sent_from === undefined) return void attempt("Feresa could not update itself.", putIn);
      // Nobody may be there to dismiss a notice, which would hold back the next version too.
      void putIn().catch((error: unknown) => {
        console.warn("the version another device sent did not go in", error);
        if (error instanceof NotSwapped) setTimeout(() => setFailedBuild(undefined), AGAIN_MS);
      });
    }, LOOK_EVERY_MS);
    onCleanup(() => clearInterval(timer));
  });

  /** The build the owner pressed Update for, while a page holds it. */
  const [agreedTo, setAgreedTo] = createSignal<{ build: UpdateReady; breaksMove: boolean }>();
  createEffect(() => {
    if (agreedTo() === undefined) return;
    const timer = setInterval(() => {
      const agreed = agreedTo();
      const now = ready();
      if (applying || agreed === undefined || Date.now() < busyUntil) return;
      if (now === undefined || !covers(agreed.build, now)) return void setAgreedTo(undefined);
      if (blocking() !== undefined || !quiet(activity.moment())) return;
      if (now.with_core && !agreed.breaksMove && breaksMove()) return;
      void attempt("Feresa could not update.", async () => {
        await applyByHand(agreed.build, agreed.breaksMove);
      });
    }, LOOK_EVERY_MS);
    onCleanup(() => clearInterval(timer));
  });

  /** `agreed`: the owner knows that it calls a move off. */
  const applyByHand = (offered: UpdateReady, agreed = breaksMove()) =>
    once(async () => {
      const isKept = await settlePages(() => blocking() === undefined);
      const now = ready() ?? offered;
      const later = () => setAgreedTo({ build: now, breaksMove: agreed });
      if (!covers(offered, now)) {
        setAgreedTo(undefined);
        return false;
      }
      if (!isKept || blocking() !== undefined) {
        later();
        return false;
      }
      let byMove = false;
      try {
        // A move that starts from here on was in no question the owner answered.
        const wentIn = await apply(now, failedBuild() !== now.built_ms, () => {
          byMove = now.with_core && now.seamless && !agreed && breaksMove();
          return byMove || blocking() !== undefined;
        });
        if (wentIn || byMove) setAgreedTo(undefined);
        else later();
        return wentIn;
      } catch (error) {
        setAgreedTo(undefined);
        // While a page holds it no automatic try follows, whose failure would lead to the plain relaunch.
        if (goesInByItself(offered) && held()) setFailedBuild(now.built_ms);
        throw error;
      }
    });

  async function running() {
    const sessions = () => state.sessions().filter((s) => !s.archived);
    const lists = await Promise.all(
      sessions().map((s) => conn.request("terminal.list", { session_id: s.id }).catch(() => [])),
    );
    const files = await conn.request("core.at_work", {}).then((work) => work.files, () => 0);
    const terminals = lists.flat().filter((t) => t.status === "running").length;
    // Only now, so one that started while the lists came counts too.
    return runningSummary(countWorking(sessions()), terminals, moving().length, state.beingDeleted(), files);
  }

  /** The build the shell refused while this waits, as it turned out to restart the core. */
  let refusedBuild: number | undefined;
  /** Whether the next look can offer what the shell has now; a second refusal of one build ends the wait. */
  async function refusedForItsKind(build: UpdateReady): Promise<boolean> {
    if (refusedBuild === build.built_ms) return false;
    const now = await shell.updateStatus().catch(() => null);
    if (now === null || !now.with_core || covers(build, now)) return false;
    refusedBuild = build.built_ms;
    setReady(now);
    return true;
  }

  async function updateIfQuiet() {
    // A delete ends in this window, so even a handover waits for it.
    const quietFor = async (build: UpdateReady | undefined) =>
      build?.seamless ? !breaksMove() && state.beingDeleted() === 0 : (await running()) === "";
    setNothingRuns(await quietFor(ready()));
    if (!nothingRuns() || held()) return;
    if (!(await settlePages(() => !held()).catch(() => false)) || !(await quietFor(ready()))) return;
    const build = ready();
    if (applying || held() || !waitingForQuiet() || build?.with_core !== true || Date.now() < busyUntil) return;
    // The swap checks files and backs up the data, long enough for an agent, a terminal or a move to start.
    const calledOff = async () => !(await quietFor(build)) || held();
    await attempt("Feresa could not update.", async () => {
      try {
        if (await once(() => apply(build, failedBuild() !== build.built_ms, calledOff))) setWaitingForQuiet(false);
      } catch (error) {
        if (error instanceof NotSwapped && (await refusedForItsKind(build))) return;
        setWaitingForQuiet(false);
        throw error;
      }
    });
  }
  createEffect(() => {
    if (!waitingForQuiet() || ready()?.with_core !== true) return;
    let looking = false;
    const timer = setInterval(() => {
      if (looking) return;
      looking = true;
      void updateIfQuiet().finally(() => (looking = false));
    }, QUIET_EVERY_MS);
    onCleanup(() => clearInterval(timer));
  });

  return {
    ready,
    waiting,
    heldByPages,
    waitsFor: () => (agreedTo() === undefined ? undefined : (blocking() ?? slow())),
    staysInWindow: () => inPlace(ready()),
    waitingForQuiet,
    waitForQuiet() {
      setNothingRuns(false);
      refusedBuild = undefined;
      setWaitingForQuiet(true);
    },
    running,
    interrupts() {
      const status = ready();
      return status !== undefined && status.with_core && (!status.seamless || breaksMove());
    },
    // One left waiting for a page was agreed to as it is, and asks nothing more.
    apply: async (offered) => (await applyByHand(offered)) || agreedTo() !== undefined,
  };
}

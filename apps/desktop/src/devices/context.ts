import { type Accessor, type Context, createContext, useContext } from "solid-js";
import type { ThreadStore } from "../chat/threadStore";
import type { Connection } from "../client/connection";
import type { DeviceKind } from "../protocol/DeviceKind";
import type { Move } from "../protocol/Move";
import type { SessionPlace } from "../protocol/SessionPlace";
import type { AppState } from "../state/app";
import { type DevicesState, type Reach, underWay } from "../state/devices";
import { countStillHere, movesUnderWay } from "../state/sessions";
import type { Afar, Hub } from "./hub";

/** What a chat needs to know of its session's moves, and of the device it runs on. */
export type MovesEnv = {
  /** The other device the chat's session runs on. */
  afar(threadId: string): Afar | undefined;
  /** That device's core; undefined once it is not paired any more. */
  connectionTo(deviceId: string): Connection | undefined;
  /** Where the chat's session is, when that is not here. */
  placeOf(threadId: string): SessionPlace | undefined;
  /** The move to show in the chat. */
  moveIn(threadId: string): Move | undefined;
  /** When the chat's session left, when that is known. */
  movedAt(threadId: string): number | undefined;
  /** The device the chat's session moves from. */
  from(threadId: string): { kind: DeviceKind; name?: string };
  kindOf(deviceId: string): DeviceKind;
  reachOf(deviceId: string): Reach;
  reached(move: Move): number;
  /** How many other sessions still need this device. */
  stillHere(move: Move): number;
  /** Asks, then makes the session run here again. */
  useHere(threadId: string): void;
  /** Rejects with the reason when the move is refused. */
  tryAgain(threadId: string): Promise<void>;
  /** The owner wrote in the chat. */
  wroteIn(threadId: string): void;
};

export const MovesContext: Context<MovesEnv> = createContext<MovesEnv>({
  afar: () => undefined,
  connectionTo: () => undefined,
  placeOf: () => undefined,
  moveIn: () => undefined,
  movedAt: () => undefined,
  from: (): { kind: DeviceKind } => ({ kind: "desktop" }),
  kindOf: (): DeviceKind => "desktop",
  reachOf: (): Reach => "on",
  reached: () => 0,
  stillHere: () => 0,
  useHere: () => {},
  tryAgain: () => Promise.resolve(),
  wroteIn: () => {},
});

export function useMoves(): MovesEnv {
  return useContext(MovesContext);
}

/** Whether the chat's session stays where it is and its device can be asked: only then can anything in the chat be answered. */
export function useIsHere(store: Pick<ThreadStore, "thread">): Accessor<boolean> {
  const moves = useMoves();
  const id = () => store.thread()?.id ?? "";
  return () => moves.placeOf(id()) === undefined && moves.afar(id())?.away === undefined;
}

export function createMovesEnv(
  state: Pick<AppState, "thread" | "sessions" | "tabs">,
  devices: DevicesState,
  hub: Hub,
  ask: { useHere(sessionId: string): void; tryAgain(move: Move): Promise<void> },
): MovesEnv {
  const sessionOf = (threadId: string) => {
    const id = state.thread(threadId)?.session_id;
    return state.sessions().find((s) => s.id === id);
  };
  const moveOf = (threadId: string) => {
    const session = sessionOf(threadId);
    return session === undefined ? undefined : devices.moveOf(session.id);
  };
  /** A move that ended is shown while it still says how things are: gone there, or here and not yet gone on. */
  const current = (move: Move, place: SessionPlace | undefined) => {
    if (move.arriving !== undefined) return false;
    if (underWay(move)) return true;
    if (move.phase.type === "done") {
      if (place?.type === "moved") return place.device_id === move.device_id;
      return hub.movedTo(move.session_id) === move.device_id && !devices.goneOnFrom(move);
    }
    return place === undefined && !devices.goneOnFrom(move);
  };
  const here = () => state.sessions().filter((s) => hub.deviceOf(s.id) === undefined);
  return {
    afar: (threadId) => hub.deviceOf(sessionOf(threadId)?.id ?? ""),
    connectionTo: hub.connectionTo,
    placeOf: (threadId) => sessionOf(threadId)?.place,
    moveIn(threadId) {
      const move = moveOf(threadId);
      if (move === undefined || !current(move, sessionOf(threadId)?.place)) return undefined;
      // The chat that asked shows it while it is open; otherwise whichever chat is in front.
      const askedIsOpen = state.tabs().some((tab) => tab.kind === "chat" && tab.id === move.thread_id);
      return !askedIsOpen || move.thread_id === threadId ? move : undefined;
    },
    movedAt(threadId) {
      const move = moveOf(threadId);
      return move?.phase.type === "done" && move.arriving === undefined ? move.updated_ms : undefined;
    },
    from(threadId) {
      const move = moveOf(threadId);
      // Once it is done, the session is on the device it went to.
      const other = move !== undefined && move.phase.type !== "done" ? hub.deviceOf(move.session_id) : undefined;
      return other ?? { kind: devices.devices()?.kind ?? "desktop" };
    },
    kindOf: devices.kindOf,
    reachOf: devices.reachOf,
    reached: devices.reached,
    stillHere: (move) => countStillHere(here(), movesUnderWay(devices.underWay(), here()), move.session_id),
    useHere(threadId) {
      const session = sessionOf(threadId);
      if (session !== undefined) ask.useHere(session.id);
    },
    async tryAgain(threadId) {
      const move = moveOf(threadId);
      if (move !== undefined) await ask.tryAgain(move);
    },
    wroteIn(threadId) {
      const session = sessionOf(threadId);
      if (session !== undefined) devices.wroteIn(session.id);
    },
  };
}

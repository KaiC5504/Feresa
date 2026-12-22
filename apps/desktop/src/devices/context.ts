import { type Context, createContext, useContext } from "solid-js";
import type { DeviceKind } from "../protocol/DeviceKind";
import type { Move } from "../protocol/Move";
import type { SessionPlace } from "../protocol/SessionPlace";
import type { AppState } from "../state/app";
import { type DevicesState, underWay } from "../state/devices";

/** What a chat needs to know of its session's moves. */
export type MovesEnv = {
  /** Where the chat's session is, when that is not here. */
  placeOf(threadId: string): SessionPlace | undefined;
  /** The move to show in the chat. */
  moveIn(threadId: string): Move | undefined;
  /** When the chat's session left, when that is known. */
  movedAt(threadId: string): number | undefined;
  kindOf(deviceId: string): DeviceKind;
  reached(move: Move): number;
  /** Asks, then makes the session run here again. */
  useHere(threadId: string): void;
  tryAgain(threadId: string): void;
  /** The owner wrote in the chat. */
  wroteIn(threadId: string): void;
};

export const MovesContext: Context<MovesEnv> = createContext<MovesEnv>({
  placeOf: () => undefined,
  moveIn: () => undefined,
  movedAt: () => undefined,
  kindOf: (): DeviceKind => "desktop",
  reached: () => 0,
  useHere: () => {},
  tryAgain: () => {},
  wroteIn: () => {},
});

export function useMoves(): MovesEnv {
  return useContext(MovesContext);
}

export function createMovesEnv(
  state: Pick<AppState, "thread" | "sessions" | "tabs">,
  devices: DevicesState,
  ask: { useHere(sessionId: string): void; tryAgain(move: Move): void },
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
    if (move.phase.type === "done") return place?.type === "moved" && place.device_id === move.device_id;
    return place === undefined && !devices.goneOnFrom(move);
  };
  return {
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
    kindOf: devices.kindOf,
    reached: devices.reached,
    useHere(threadId) {
      const session = sessionOf(threadId);
      if (session !== undefined) ask.useHere(session.id);
    },
    tryAgain(threadId) {
      const move = moveOf(threadId);
      if (move !== undefined) ask.tryAgain(move);
    },
    wroteIn(threadId) {
      const session = sessionOf(threadId);
      if (session !== undefined) devices.wroteIn(session.id);
    },
  };
}

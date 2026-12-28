import { batch, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import type { Devices } from "../protocol/Devices";
import type { DeviceSendFilesParams } from "../protocol/DeviceSendFilesParams";
import type { DeviceSendProjectParams } from "../protocol/DeviceSendProjectParams";
import type { Move } from "../protocol/Move";
import type { MovePhase } from "../protocol/MovePhase";
import type { SessionMoveParams } from "../protocol/SessionMoveParams";
import { messageOf } from "./app";
import { createJournal } from "./journal";

const GONE_ON_KEY = "feresa.moves.done";
/** The first wait before asking for the moves again after a failure; it doubles up to the longest. */
const AGAIN_MS = 1_000;
const AGAIN_MOST_MS = 60_000;

export type Reach = "on" | "off" | "unpaired";

const ENDED: ReadonlySet<MovePhase["type"]> = new Set(["done", "failed", "cancelled"]);

export const underWay = (move: Move) => !ENDED.has(move.phase.type);

function partOf(phase: MovePhase): number | undefined {
  if (phase.type === "sending") return phase.total === 0 ? 0 : Math.min(1, phase.sent / phase.total);
  if (phase.type === "waiting" || phase.type === "closing") return 0;
  return phase.type === "failed" || phase.type === "cancelled" ? undefined : 1;
}

function rememberedGoneOn(): Record<string, string> {
  try {
    return JSON.parse(localStorage.getItem(GONE_ON_KEY) ?? "{}") as Record<string, string>;
  } catch {
    return {};
  }
}

/** The paired devices and the sessions moving between them. Call inside a reactive root. */
export function createDevices(conn: Connection) {
  const [devices, setDevices] = createSignal<Devices>();
  const [problem, setProblem] = createSignal<string>();
  const [moves, setMoves] = createSignal<Record<string, Move>>({});
  const [goneOn, setGoneOn] = createSignal(rememberedGoneOn());
  const journal = createJournal();
  const lastPart = new Map<string, number>();
  // The whole list travels each time, so one number tells whether an event came after a request.
  let heard = 0;

  function notePart(move: Move) {
    const part = partOf(move.phase);
    if (part !== undefined) lastPart.set(move.id, part);
  }

  function keepMove(move: Move) {
    notePart(move);
    setMoves((all) => ({ ...all, [move.session_id]: move }));
  }

  onCleanup(
    conn.on("devices.changed", (next) => {
      heard += 1;
      setDevices(next);
      setProblem();
    }),
  );
  onCleanup(
    conn.on("move.changed", (move) => {
      journal.touch(move.session_id);
      keepMove(move);
    }),
  );
  onCleanup(
    conn.on("session.removed", ({ session_id }) => {
      journal.touch(session_id);
      setMoves(({ [session_id]: _, ...rest }) => rest);
    }),
  );

  /** Applies a reply that is the whole list, unless an event has said something newer meanwhile. */
  async function whole(ask: () => Promise<Devices>) {
    const mark = heard;
    const reply = await ask();
    if (heard !== mark) return;
    batch(() => {
      setDevices(reply);
      setProblem();
    });
  }

  async function reloadMoves() {
    const mark = journal.now();
    const reply = await conn.request("move.list", {});
    const touched = journal.since(mark);
    setMoves((now) => {
      const next: Record<string, Move> = {};
      for (const move of reply) if (!touched(move.session_id)) next[move.session_id] = move;
      for (const move of Object.values(now)) if (touched(move.session_id)) next[move.session_id] = move;
      return next;
    });
    for (const move of Object.values(moves())) notePart(move);
  }

  let again: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(again));
  /** Without its moves a session could look gone or free when it is not, so they are asked for until they come. */
  async function listMoves(wait = AGAIN_MS) {
    clearTimeout(again);
    try {
      await reloadMoves();
    } catch {
      clearTimeout(again);
      // A lost connection lists them itself once it is back.
      if (conn.state() === "open") again = setTimeout(() => void listMoves(Math.min(wait * 2, AGAIN_MOST_MS)), wait);
    }
  }

  async function reload() {
    await Promise.all([
      whole(() => conn.request("device.list", {})).catch((error: unknown) => {
        // What is already shown stays: the next reconnect lists them again.
        if (devices() === undefined) setProblem(messageOf(error));
      }),
      listMoves(),
    ]);
  }

  createEffect(
    on(conn.state, (state) => {
      if (state === "open") void reload();
    }),
  );

  const current = createMemo(() => Object.values(moves()).filter(underWay));
  const device = (deviceId: string) => devices()?.devices.find((d) => d.id === deviceId);
  const isThis = (deviceId: string) => devices()?.id === deviceId;
  const startPairing = () => whole(() => conn.request("device.pair_start", {}));

  return {
    /** This device, the paired ones and any pairing under way; undefined until the core has listed them. */
    devices,
    /** Why they could not be listed. */
    problem,
    /** What the device looks like; a desktop when it is not paired any more. */
    kindOf: (deviceId: string) => (isThis(deviceId) ? devices()?.kind : device(deviceId)?.kind) ?? "desktop",
    /** The paired device; undefined when it is not paired (any more). */
    device,
    /** The session's latest move, finished ones included. */
    moveOf: (sessionId: string) => moves()[sessionId],
    /** Whether the device can be reached; `unpaired` when it cannot be again. */
    reachOf(deviceId: string) {
      // Until the devices are listed nothing is known to be wrong.
      if (devices() === undefined || isThis(deviceId)) return "on";
      const found = device(deviceId);
      return found === undefined ? "unpaired" : found.online ? "on" : "off";
    },
    /** Every move under way, from and to this device. */
    underWay: current,
    /** The moves bringing a session to this device. */
    arrivals: createMemo(() => current().filter((m) => m.arriving !== undefined)),
    /** The moves taking a session from this device that are not over, those still waiting included. */
    departures: createMemo(() => current().filter((m) => m.arriving === undefined)),
    /** How much of the work has gone over, from 0 to 1; a move that ended early keeps the part it reached. */
    reached: (move: Move) => partOf(move.phase) ?? lastPart.get(move.id) ?? 0,

    /** The owner wrote in the session, which leaves a failed or cancelled move behind. */
    wroteIn(sessionId: string) {
      const move = moves()[sessionId];
      if (move === undefined || underWay(move)) return;
      setGoneOn((all) => ({ ...all, [sessionId]: move.id }));
      try {
        localStorage.setItem(GONE_ON_KEY, JSON.stringify(goneOn()));
      } catch {
        // A full or blocked storage only shows the ended move once more after a restart.
      }
    },
    goneOnFrom: (move: Move) => goneOn()[move.session_id] === move.id,

    reload,
    startPairing,
    stopPairing: () => whole(() => conn.request("device.pair_stop", {})),
    async pick(deviceId: string) {
      await conn.request("device.pair_pick", { device_id: deviceId });
    },
    /** Pairs with the device at a typed address, opening Pair a device first if it has closed. */
    async connect(address: string) {
      const pairing = devices()?.pairing;
      if (pairing === undefined || pairing.failed !== undefined) await startPairing();
      await conn.request("device.pair_address", { address: address.trim() });
    },
    async confirm(same: boolean) {
      await conn.request("device.pair_confirm", { same });
    },
    /** This device when no id is given. */
    async rename(deviceId: string | undefined, name: string) {
      await conn.request("device.rename", deviceId === undefined ? { name } : { device_id: deviceId, name });
    },
    /** Has other devices' commands run in this folder of this device. */
    async setRunsFolder(folder: string) {
      await conn.request("device.set_runs_folder", { folder });
    },
    async unpair(deviceId: string) {
      await conn.request("device.unpair", { device_id: deviceId });
    },
    /** What git leaves out of a project here, against the same project there. */
    localFiles: (deviceId: string, projectId: string) => conn.request("device.local_files", { device_id: deviceId, project_id: projectId }),
    /** Resolves once they are on their way; the device's `files` say how it goes. */
    async sendFiles(params: DeviceSendFilesParams) {
      await conn.request("device.send_files", params);
    },
    /** Puts a project there that the device does not have; as with files, its `files` say how it goes. */
    async sendProject(params: DeviceSendProjectParams) {
      await conn.request("device.send_project", params);
    },
    async stopFiles(deviceId: string) {
      await conn.request("device.stop_files", { device_id: deviceId });
    },
    /** A folder of the device, its Downloads when no path is given. */
    folders: (deviceId: string, path?: string) =>
      conn.request("device.folders", path === undefined ? { device_id: deviceId } : { device_id: deviceId, path }),
    check: (sessionId: string, deviceId: string) => conn.request("session.move_check", { session_id: sessionId, device_id: deviceId }),
    async move(params: SessionMoveParams) {
      const mark = journal.now();
      const move = await conn.request("session.move", params);
      if (!journal.since(mark)(move.session_id)) keepMove(move);
    },
    async cancel(sessionId: string) {
      await conn.request("session.move_cancel", { session_id: sessionId });
    },
    /** Makes a session run here again, or carry on here without the device it comes from. */
    async take(sessionId: string) {
      await conn.request("session.take", { session_id: sessionId });
    },
  };
}

export type DevicesState = ReturnType<typeof createDevices>;

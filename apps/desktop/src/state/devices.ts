import { type Accessor, batch, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import type { Device } from "../protocol/Device";
import type { DeviceKind } from "../protocol/DeviceKind";
import type { DeviceFolders } from "../protocol/DeviceFolders";
import type { Devices } from "../protocol/Devices";
import type { DeviceSendFilesParams } from "../protocol/DeviceSendFilesParams";
import type { DeviceSendProjectParams } from "../protocol/DeviceSendProjectParams";
import type { LocalFiles } from "../protocol/LocalFiles";
import type { Move } from "../protocol/Move";
import type { MoveCheck } from "../protocol/MoveCheck";
import type { MovePhase } from "../protocol/MovePhase";
import type { SessionMoveParams } from "../protocol/SessionMoveParams";
import { messageOf } from "./app";
import { createJournal } from "./journal";

const GONE_ON_KEY = "feresa.moves.done";
/** The first wait before asking for the moves again after a failure; it doubles up to the longest. */
const AGAIN_MS = 1_000;
const AGAIN_MOST_MS = 60_000;

export type Reach = "on" | "off" | "unpaired";

export type DevicesState = {
  /** This device, the paired ones and any pairing under way; undefined until the core has listed them. */
  devices: Accessor<Devices | undefined>;
  /** Why they could not be listed. */
  problem: Accessor<string | undefined>;
  /** What the device looks like; a desktop when it is not paired any more. */
  kindOf(deviceId: string): DeviceKind;
  /** The paired device; undefined when it is not paired (any more). */
  device(deviceId: string): Device | undefined;
  /** Whether the device can be reached; `unpaired` when it cannot be again. */
  reachOf(deviceId: string): Reach;
  /** The session's latest move, finished ones included. */
  moveOf(sessionId: string): Move | undefined;
  /** Every move under way, from and to this device. */
  underWay: Accessor<Move[]>;
  /** The moves bringing a session to this device. */
  arrivals: Accessor<Move[]>;
  /** The moves taking a session from this device that are not over, those still waiting included. */
  departures: Accessor<Move[]>;
  /** How much of the work has gone over, from 0 to 1; a move that ended early keeps the part it reached. */
  reached(move: Move): number;
  /** The owner wrote in the session, which leaves a failed or cancelled move behind. */
  wroteIn(sessionId: string): void;
  goneOnFrom(move: Move): boolean;
  reload(): Promise<void>;
  startPairing(): Promise<void>;
  stopPairing(): Promise<void>;
  pick(deviceId: string): Promise<void>;
  /** Pairs with the device at a typed address, opening Pair a device first if it has closed. */
  connect(address: string): Promise<void>;
  confirm(same: boolean): Promise<void>;
  /** This device when no id is given. */
  rename(deviceId: string | undefined, name: string): Promise<void>;
  /** Has other devices' commands run in this folder of this device. */
  setRunsFolder(folder: string): Promise<void>;
  unpair(deviceId: string): Promise<void>;
  /** What git leaves out of a project here, against the same project there. */
  localFiles(deviceId: string, projectId: string): Promise<LocalFiles>;
  /** Resolves once they are on their way; the device's `files` say how it goes. */
  sendFiles(params: DeviceSendFilesParams): Promise<void>;
  /** Puts a project there that the device does not have; as with files, its `files` say how it goes. */
  sendProject(params: DeviceSendProjectParams): Promise<void>;
  stopFiles(deviceId: string): Promise<void>;
  /** A folder of the device, its Downloads when no path is given. */
  folders(deviceId: string, path?: string): Promise<DeviceFolders>;
  check(sessionId: string, deviceId: string): Promise<MoveCheck>;
  move(params: SessionMoveParams): Promise<void>;
  cancel(sessionId: string): Promise<void>;
  /** Makes a session run here again, or carry on here without the device it comes from. */
  take(sessionId: string): Promise<void>;
};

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
export function createDevices(conn: Connection): DevicesState {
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
    devices,
    problem,
    kindOf: (deviceId) => (isThis(deviceId) ? devices()?.kind : device(deviceId)?.kind) ?? "desktop",
    device,
    moveOf: (sessionId) => moves()[sessionId],
    reachOf(deviceId) {
      // Until the devices are listed nothing is known to be wrong.
      if (devices() === undefined || isThis(deviceId)) return "on";
      const found = device(deviceId);
      return found === undefined ? "unpaired" : found.online ? "on" : "off";
    },
    underWay: current,
    arrivals: createMemo(() => current().filter((m) => m.arriving !== undefined)),
    departures: createMemo(() => current().filter((m) => m.arriving === undefined)),
    reached: (move) => partOf(move.phase) ?? lastPart.get(move.id) ?? 0,

    wroteIn(sessionId) {
      const move = moves()[sessionId];
      if (move === undefined || underWay(move)) return;
      setGoneOn((all) => ({ ...all, [sessionId]: move.id }));
      try {
        localStorage.setItem(GONE_ON_KEY, JSON.stringify(goneOn()));
      } catch {
        // A full or blocked storage only shows the ended move once more after a restart.
      }
    },
    goneOnFrom: (move) => goneOn()[move.session_id] === move.id,

    reload,
    startPairing,
    stopPairing: () => whole(() => conn.request("device.pair_stop", {})),
    async pick(deviceId) {
      await conn.request("device.pair_pick", { device_id: deviceId });
    },
    async connect(address) {
      const pairing = devices()?.pairing;
      if (pairing === undefined || pairing.failed !== undefined) await startPairing();
      await conn.request("device.pair_address", { address: address.trim() });
    },
    async confirm(same) {
      await conn.request("device.pair_confirm", { same });
    },
    async rename(deviceId, name) {
      await conn.request("device.rename", deviceId === undefined ? { name } : { device_id: deviceId, name });
    },
    async setRunsFolder(folder) {
      await conn.request("device.set_runs_folder", { folder });
    },
    async unpair(deviceId) {
      await conn.request("device.unpair", { device_id: deviceId });
    },
    localFiles: (deviceId, projectId) => conn.request("device.local_files", { device_id: deviceId, project_id: projectId }),
    async sendFiles(params) {
      await conn.request("device.send_files", params);
    },
    async sendProject(params) {
      await conn.request("device.send_project", params);
    },
    async stopFiles(deviceId) {
      await conn.request("device.stop_files", { device_id: deviceId });
    },
    folders: (deviceId, path) =>
      conn.request("device.folders", path === undefined ? { device_id: deviceId } : { device_id: deviceId, path }),
    check: (sessionId, deviceId) => conn.request("session.move_check", { session_id: sessionId, device_id: deviceId }),
    async move(params) {
      const mark = journal.now();
      const move = await conn.request("session.move", params);
      if (!journal.since(mark)(move.session_id)) keepMove(move);
    },
    async cancel(sessionId) {
      await conn.request("session.move_cancel", { session_id: sessionId });
    },
    async take(sessionId) {
      await conn.request("session.take", { session_id: sessionId });
    },
  };
}

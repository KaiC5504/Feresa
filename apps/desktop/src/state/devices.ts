import { batch, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import { onEvent } from "../client/watch";
import type { CheckedDevice } from "../protocol/CheckedDevice";
import type { DefaultBranches } from "../protocol/DefaultBranches";
import type { Devices } from "../protocol/Devices";
import type { DeviceSendFilesParams } from "../protocol/DeviceSendFilesParams";
import type { DeviceSendProjectParams } from "../protocol/DeviceSendProjectParams";
import type { LocalFiles } from "../protocol/LocalFiles";
import type { Methods } from "../protocol/methods";
import type { Move } from "../protocol/Move";
import type { MovePhase } from "../protocol/MovePhase";
import type { SessionMoveParams } from "../protocol/SessionMoveParams";
import { messageOf } from "./app";
import { without } from "./collections";
import { createJournal } from "./journal";
import { readStored, writeStored } from "./stored";

const GONE_ON_KEY = "feresa.moves.done";
/** The first wait before asking for the moves again after a failure; it doubles up to the longest. */
const AGAIN_MS = 1_000;
const AGAIN_MOST_MS = 60_000;

/** How a project stood on a device when it was last compared, as `SendFiles` found it. */
export interface Compared {
  files: LocalFiles;
  branches?: DefaultBranches | string;
}

export type Reach = "on" | "off" | "unpaired";

const ENDED: ReadonlySet<MovePhase["type"]> = new Set(["done", "failed", "cancelled"]);

export const underWay = (move: Move) => !ENDED.has(move.phase.type);

function partOf(phase: MovePhase): number | undefined {
  if (phase.type === "sending") return phase.total === 0 ? 0 : Math.min(1, phase.sent / phase.total);
  if (phase.type === "waiting" || phase.type === "closing") return 0;
  return phase.type === "failed" || phase.type === "cancelled" ? undefined : 1;
}

/** The paired devices and the sessions moving between them. Call inside a reactive root. */
export function createDevices(conn: Connection) {
  const [devices, setDevices] = createSignal<Devices>();
  const [problem, setProblem] = createSignal<string>();
  const [moves, setMoves] = createSignal<Record<string, Move>>({});
  const [goneOn, setGoneOn] = createSignal(readStored<Record<string, string>>(GONE_ON_KEY, {}));
  const journal = createJournal();
  const lastPart = new Map<string, number>();
  const compared = new Map<string, Map<string, Compared>>();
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

  onEvent(conn, "devices.changed", (next) => {
    heard += 1;
    setDevices(next);
    setProblem();
  });
  onEvent(conn, "move.changed", (move) => {
    journal.touch(move.session_id);
    keepMove(move);
  });
  onEvent(conn, "session.removed", ({ session_id }) => {
    journal.touch(session_id);
    setMoves((all) => without(all, session_id));
  });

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
  /** For what an event answers, or how it ended alone. */
  const tell = <M extends keyof Methods>(method: M, params: Methods[M]["params"]) => conn.request(method, params).then(() => undefined);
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
      writeStored(GONE_ON_KEY, JSON.stringify(goneOn()));
    },
    goneOnFrom: (move: Move) => goneOn()[move.session_id] === move.id,

    reload,
    startPairing,
    stopPairing: () => whole(() => conn.request("device.pair_stop", {})),
    pick: (deviceId: string) => tell("device.pair_pick", { device_id: deviceId }),
    /** Pairs with the device at a typed address, opening Pair a device first if it has closed. */
    async connect(address: string) {
      const pairing = devices()?.pairing;
      if (pairing === undefined || pairing.failed !== undefined) await startPairing();
      await conn.request("device.pair_address", { address: address.trim() });
    },
    confirm: (same: boolean) => tell("device.pair_confirm", { same }),
    /** This device when no id is given. */
    rename: (deviceId: string | undefined, name: string) => tell("device.rename", { device_id: deviceId, name }),
    /** Has other devices' commands run in this folder of this device. */
    setRunsFolder: (folder: string) => tell("device.set_runs_folder", { folder }),
    unpair: (deviceId: string) => tell("device.unpair", { device_id: deviceId }),
    /** What the last look at each project found on the device, to show until the next one is through. */
    lastCompared(deviceId: string) {
      const known = compared.get(deviceId) ?? new Map<string, Compared>();
      compared.set(deviceId, known);
      return known;
    },
    /** What git leaves out of a project here, against the same project there. */
    localFiles: (deviceId: string, projectId: string, pick?: string) =>
      conn.request("device.local_files", { device_id: deviceId, project_id: projectId, pick }),
    /** How the project's default branch is on both against GitHub's, brought up to date first with `update`. */
    defaultBranch: (deviceId: string, projectId: string, update: boolean) =>
      conn.request("device.default_branch", { device_id: deviceId, project_id: projectId, update }),
    /** Resolves once they are on their way; the device's `files` say how it goes. */
    sendFiles: (params: DeviceSendFilesParams) => tell("device.send_files", params),
    /** Puts a project there that the device does not have; as with files, its `files` say how it goes. */
    sendProject: (params: DeviceSendProjectParams) => tell("device.send_project", params),
    stopFiles: (deviceId: string) => tell("device.stop_files", { device_id: deviceId }),
    /** A folder of the device, its Downloads when no path is given. */
    folders: (deviceId: string, path?: string) => conn.request("device.folders", { device_id: deviceId, path }),
    /** How the last check of each device went; the Mac is among them when this one can reach it over SSH. */
    checkUps: () => conn.request("device.check_ups", {}),
    /** Checks now whether the device is ready for work. */
    checkUp: (of: CheckedDevice) => conn.request("device.check_up", { of }),
    check: (sessionId: string, deviceId: string) => conn.request("session.move_check", { session_id: sessionId, device_id: deviceId }),
    async move(params: SessionMoveParams) {
      const mark = journal.now();
      const move = await conn.request("session.move", params);
      if (!journal.since(mark)(move.session_id)) keepMove(move);
    },
    cancel: (sessionId: string) => tell("session.move_cancel", { session_id: sessionId }),
    /** Makes a session run here again, or carry on here without the device it comes from. */
    take: (sessionId: string) => tell("session.take", { session_id: sessionId }),
  };
}

export type DevicesState = ReturnType<typeof createDevices>;

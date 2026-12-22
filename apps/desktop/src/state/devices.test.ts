import { createRoot } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { Move } from "../protocol/Move";
import { createDevices, type DevicesState } from "./devices";

type Seed = Parameters<typeof createFakeConnection>[0];

let dispose: () => void = () => {};

function start(seed: Seed = fixtures) {
  const conn = createFakeConnection(seed);
  let devices!: DevicesState;
  createRoot((done) => {
    dispose = done;
    devices = createDevices(conn);
  });
  return { conn, devices };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const called = (conn: FakeConnection, method: string) => conn.calls.filter((c) => c.method === method);
const laptop = "5f0c".repeat(16);

function moveOf(sessionId: string, extra: Partial<Move> = {}): Move {
  return {
    id: `move-${sessionId}`,
    session_id: sessionId,
    device_id: laptop,
    device: "Laptop",
    phase: { type: "waiting" },
    updated_ms: 0,
    left_out: [],
    ...extra,
  };
}

beforeEach(() => localStorage.clear());
afterEach(() => {
  dispose();
  vi.useRealTimers();
});

describe("devices", () => {
  it("loads both lists, and again on a reconnect", async () => {
    const { conn, devices } = start({ ...fixtures, moves: [moveOf("toast")] });
    expect(devices.devices()).toBeUndefined();
    await settle();
    expect(devices.devices()?.devices.map((d) => d.name)).toEqual(["Laptop", "Mac mini"]);
    expect(devices.moveOf("toast")?.phase.type).toBe("waiting");
    expect(devices.moveOf("resume")).toBeUndefined();

    conn.setState("closed");
    conn.setState("open");
    await settle();
    expect(called(conn, "device.list")).toHaveLength(2);
    expect(called(conn, "move.list")).toHaveLength(2);
  });

  it("says why the devices could not be listed, and loads them on another try", async () => {
    const conn = createFakeConnection(fixtures);
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      if (method === "device.list") throw new Error("The database is busy.");
      return request(method, params);
    };
    const devices = createRoot((done) => {
      dispose = done;
      return createDevices(conn);
    });
    await settle();
    expect(devices.problem()).toBe("The database is busy.");
    conn.request = request;
    await devices.reload();
    expect(devices.problem()).toBeUndefined();
    expect(devices.devices()?.name).toBe("PC");
  });

  it("asks for the moves again until they are listed", async () => {
    vi.useFakeTimers();
    const conn = createFakeConnection({ ...fixtures, moves: [moveOf("toast")] });
    const request = conn.request.bind(conn);
    let refused = 0;
    conn.request = async (method, params) => {
      if (method === "move.list" && refused++ < 2) throw new Error("The database is busy.");
      return request(method, params);
    };
    const devices = createRoot((done) => {
      dispose = done;
      return createDevices(conn);
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(devices.moveOf("toast")).toBeUndefined();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(devices.moveOf("toast")?.phase.type).toBe("waiting");
    expect(called(conn, "move.list")).toHaveLength(1);
  });

  it("keeps what an event said over a list read before it", async () => {
    const conn = createFakeConnection({ ...fixtures, moves: [moveOf("toast"), moveOf("resume")] });
    const request = conn.request.bind(conn);
    let release = () => {};
    conn.request = async (method, params) => {
      const reply = await request(method, params);
      await new Promise<void>((resolve) => {
        const before = release;
        release = () => (before(), resolve());
      });
      return reply;
    };
    const devices = createRoot((done) => {
      dispose = done;
      return createDevices(conn);
    });
    await settle();
    conn.emit("devices.changed", { name: "Desk", kind: "desktop", linked: true, addresses: [], devices: [] });
    conn.emit("move.changed", moveOf("toast", { phase: { type: "closing" } }));
    await settle();
    release();
    await settle();
    expect(devices.devices()?.name).toBe("Desk");
    expect(devices.moveOf("toast")?.phase.type).toBe("closing");
    expect(devices.moveOf("resume")?.phase.type).toBe("waiting");
  });

  it("follows a move, and a failed one stays at the part it reached", async () => {
    const { conn, devices } = start();
    await settle();
    const at = async (phase: Move["phase"]) => {
      conn.emit("move.changed", moveOf("toast", { phase }));
      await settle();
      return devices.reached(devices.moveOf("toast")!);
    };
    expect(await at({ type: "waiting" })).toBe(0);
    expect(await at({ type: "sending", sent: 30, total: 120 })).toBe(0.25);
    expect(await at({ type: "failed", why: "Laptop went off." })).toBe(0.25);
    expect(await at({ type: "sending", sent: 0, total: 0 })).toBe(0);
    expect(await at({ type: "starting" })).toBe(1);
    expect(await at({ type: "done" })).toBe(1);
  });

  it("forgets a deleted session's move", async () => {
    const { conn, devices } = start({ ...fixtures, moves: [moveOf("toast")] });
    await settle();
    conn.emit("session.removed", { session_id: "toast" });
    await settle();
    expect(devices.moveOf("toast")).toBeUndefined();
  });

  it("remembers a finished move the owner has gone on from", async () => {
    const failed = moveOf("toast", { phase: { type: "failed", why: "Laptop went off." } });
    const first = start({ ...fixtures, moves: [failed, moveOf("resume")] });
    await settle();
    first.devices.wroteIn("toast");
    first.devices.wroteIn("resume");
    expect(first.devices.goneOnFrom(failed)).toBe(true);
    // Still waiting when the message went, which is what cancels it.
    expect(first.devices.goneOnFrom(first.devices.moveOf("resume")!)).toBe(false);
    dispose();
    const second = start({ ...fixtures, moves: [failed] });
    await settle();
    expect(second.devices.goneOnFrom(failed)).toBe(true);
    expect(second.devices.goneOnFrom({ ...failed, id: "another" })).toBe(false);
  });

  it("lists what is on its way here, without a row of its own to show", async () => {
    const coming = moveOf("from-pc", {
      device: "PC",
      phase: { type: "sending", sent: 1, total: 2 },
      arriving: { title: "Fix the login", project: "Sona" },
    });
    const { conn, devices } = start({ ...fixtures, moves: [coming, moveOf("toast")] });
    await settle();
    expect(devices.arrivals().map((m) => m.session_id)).toEqual(["from-pc"]);
    conn.emit("move.changed", { ...coming, phase: { type: "cancelled" } });
    await settle();
    expect(devices.arrivals()).toEqual([]);
  });

  it("asks the core for each thing the owner can do", async () => {
    const { conn, devices } = start();
    await settle();
    await devices.startPairing();
    const found = devices.devices()?.pairing?.found[0];
    await devices.pick(found!.id);
    expect(devices.devices()?.pairing?.confirm?.device).toEqual(found);
    await devices.confirm(false);
    expect(devices.devices()?.pairing?.failed).toBeDefined();
    await devices.stopPairing();
    expect(devices.devices()?.pairing).toBeUndefined();
    // Pair a device is closed, so typing an address opens it first.
    await devices.connect(" 192.168.1.24:51820 ");
    expect(called(conn, "device.pair_address").at(-1)?.params).toEqual({ address: "192.168.1.24:51820" });
    expect(devices.devices()?.pairing?.confirm).toBeDefined();
    await devices.stopPairing();
    await devices.rename(undefined, "Desk");
    await devices.rename(laptop, "Travel");
    await settle();
    expect(devices.devices()?.name).toBe("Desk");
    expect(devices.kindOf(laptop)).toBe("laptop");
    expect(devices.kindOf("gone")).toBe("desktop");
    expect(devices.device(laptop)?.online).toBe(true);

    expect(await devices.check("toast", laptop)).toEqual({ running: [], shares_folder: [] });
    await devices.move({ session_id: "toast", device_id: laptop });
    expect(devices.moveOf("toast")?.phase.type).toBe("waiting");
    await devices.cancel("toast");
    await settle();
    expect(devices.moveOf("toast")?.phase.type).toBe("cancelled");
    await devices.unpair(laptop);
    await settle();
    expect(devices.devices()?.devices.map((d) => d.name)).toEqual(["Mac mini"]);
    expect(devices.device(laptop)).toBeUndefined();
  });
});

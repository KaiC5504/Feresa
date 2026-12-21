// @vitest-environment node
import { createRequire } from "node:module";
import type { AddressInfo } from "node:net";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WebSocket as ServerSocket, WebSocketServer as Server } from "ws";
import { PROTOCOL_VERSION } from "../protocol/methods";
import { NotConnected, RpcFailure } from "./connection";
import { createWsConnection, type WsConnection } from "./ws";

// The unit project resolves packages for the browser, where `ws` is only a stub.
const { WebSocketServer } = createRequire(import.meta.url)("ws") as typeof import("ws");

type Frame = { id: number; method: string; params: unknown };

/** A stand-in core: hands hello to `hello` and every other request to `answer`. */
class FakeCore {
  readonly server: Server;
  readonly frames: Frame[] = [];
  readonly offered: string[][] = [];
  sockets: ServerSocket[] = [];
  closed = 0;
  hello: (frame: Frame, socket: ServerSocket) => void = (frame, socket) => {
    const result = { protocol_version: PROTOCOL_VERSION, core_version: "test", dev: true };
    socket.send(JSON.stringify({ id: frame.id, result }));
  };
  answer: (frame: Frame, socket: ServerSocket) => void = (frame, socket) =>
    socket.send(JSON.stringify({ id: frame.id, result: { echo: frame.method } }));

  private constructor(server: Server) {
    this.server = server;
    server.on("connection", (socket, request) => {
      this.offered.push((request.headers["sec-websocket-protocol"] ?? "").split(",").map((p) => p.trim()));
      this.sockets.push(socket);
      socket.on("close", () => this.closed++);
      socket.on("message", (data) => {
        const frame = JSON.parse(String(data)) as Frame;
        this.frames.push(frame);
        if (frame.method === "hello") this.hello(frame, socket);
        else this.answer(frame, socket);
      });
    });
  }

  static start(): Promise<FakeCore> {
    return new Promise((resolve) => {
      const server = new WebSocketServer({
        host: "127.0.0.1",
        port: 0,
        handleProtocols: (protocols) => (protocols.has("feresa.v1") ? "feresa.v1" : false),
      });
      server.on("listening", () => resolve(new FakeCore(server)));
    });
  }

  get port(): number {
    return (this.server.address() as AddressInfo).port;
  }

  send(frame: unknown) {
    for (const socket of this.sockets) socket.send(JSON.stringify(frame));
  }

  drop() {
    for (const socket of this.sockets) socket.terminate();
    this.sockets = [];
  }

  stop(): Promise<void> {
    this.drop();
    return new Promise((resolve) => this.server.close(() => resolve()));
  }
}

const cores: FakeCore[] = [];
const connections: WsConnection[] = [];

async function core(): Promise<FakeCore> {
  const started = await FakeCore.start();
  cores.push(started);
  return started;
}

function connect(endpoint: () => Promise<{ port: number; token: string }>): WsConnection {
  const connection = createWsConnection(endpoint, "test");
  connections.push(connection);
  return connection;
}

const realSetTimeout = globalThis.setTimeout;

/** Polls on real time, for tests that fake the connection's timers. */
async function until(check: () => boolean, ms = 2_000): Promise<void> {
  const deadline = Date.now() + ms;
  while (!check()) {
    if (Date.now() > deadline) throw new Error(`still false after ${ms} ms: ${check}`);
    await new Promise((resolve) => realSetTimeout(resolve, 10));
  }
}

afterEach(async () => {
  for (const connection of connections.splice(0)) connection.close();
  vi.useRealTimers();
  vi.restoreAllMocks();
  await Promise.all(cores.splice(0).map((c) => c.stop()));
});

describe("createWsConnection", () => {
  it("says_hello_then_resolves_requests_by_id", async () => {
    const fake = await core();
    const held: Frame[] = [];
    fake.answer = (frame, socket) => {
      held.push(frame);
      if (held.length < 2) return;
      // Answered in reverse, so only the ids can match them up.
      for (const f of held.reverse()) socket.send(JSON.stringify({ id: f.id, result: [f.method] }));
    };
    const connection = connect(async () => ({ port: fake.port, token: "t" }));

    const [projects, sessions] = await Promise.all([
      connection.request("project.list", {}),
      connection.request("session.list", {}),
    ]);

    expect(fake.frames[0]).toMatchObject({
      method: "hello",
      params: { protocol_version: PROTOCOL_VERSION, client: "test" },
    });
    expect(projects).toEqual(["project.list"]);
    expect(sessions).toEqual(["session.list"]);
    expect(connection.state()).toBe("open");
  });

  it("keeps_what_the_core_said_in_hello", async () => {
    const fake = await core();
    fake.hello = (frame, socket) => {
      const result = { protocol_version: PROTOCOL_VERSION, core_version: "test", dev: true, restored_from_ms: 42 };
      socket.send(JSON.stringify({ id: frame.id, result }));
    };
    const connection = connect(async () => ({ port: fake.port, token: "t" }));
    expect(connection.hello()).toBeUndefined();

    await connection.request("project.list", {});
    expect(connection.hello()).toEqual({
      protocol_version: PROTOCOL_VERSION,
      core_version: "test",
      dev: true,
      restored_from_ms: 42,
    });
  });

  it("an_error_frame_rejects_with_its_code", async () => {
    const fake = await core();
    fake.answer = (frame, socket) =>
      socket.send(JSON.stringify({ id: frame.id, error: { code: "not_found", message: "no such project" } }));
    const connection = connect(async () => ({ port: fake.port, token: "t" }));

    const failure = await connection.request("project.remove", { project_id: "p" }).catch((err: unknown) => err);

    expect(failure).toBeInstanceOf(RpcFailure);
    expect(failure).toMatchObject({ code: "not_found", message: "no such project" });
    expect(failure).not.toBeInstanceOf(NotConnected);
  });

  it("events_reach_handlers_until_unsubscribed", async () => {
    const fake = await core();
    const connection = connect(async () => ({ port: fake.port, token: "t" }));
    const seen: unknown[] = [];
    const unsubscribe = connection.on("project.removed", (data) => seen.push(data));
    await connection.request("project.list", {});

    fake.send({ event: "project.removed", data: { project_id: "a" } });
    await vi.waitFor(() => expect(seen).toEqual([{ project_id: "a" }]));
    unsubscribe();
    fake.send({ event: "project.removed", data: { project_id: "b" } });
    // A round trip after the event, so the event has surely arrived.
    await connection.request("project.list", {});

    expect(seen).toEqual([{ project_id: "a" }]);
  });

  it("reconnects_and_asks_for_the_endpoint_again", async () => {
    const first = await core();
    const second = await core();
    const ports = [first.port, second.port];
    let asked = 0;
    const connection = connect(async () => ({ port: ports[Math.min(asked++, 1)]!, token: "t" }));
    let reconnects = 0;
    connection.onReconnect(() => reconnects++);
    await connection.request("project.list", {});

    first.drop();
    await first.stop();
    await vi.waitFor(() => expect(connection.state()).not.toBe("open"));
    const answered = await connection.request("project.list", {});

    expect(asked).toBe(2);
    expect(answered).toEqual({ echo: "project.list" });
    expect(second.frames.map((f) => f.method)).toEqual(["hello", "project.list"]);
    expect(connection.state()).toBe("open");
    expect(reconnects).toBe(1);
  });

  it("in_flight_requests_fail_when_the_socket_drops", async () => {
    const fake = await core();
    fake.answer = () => {};
    const connection = connect(async () => ({ port: fake.port, token: "t" }));

    const pending = connection.request("project.list", {}).catch((err: unknown) => err);
    await vi.waitFor(() => expect(fake.frames.map((f) => f.method)).toContain("project.list"));
    fake.drop();

    const failure = await pending;
    expect(failure).toBeInstanceOf(NotConnected);
    expect(failure).toMatchObject({ code: "unavailable" });
  });

  it("an_unavailable_answer_from_the_core_is_not_a_lost_connection", async () => {
    const fake = await core();
    fake.answer = (frame, socket) =>
      socket.send(JSON.stringify({ id: frame.id, error: { code: "unavailable", message: "git push failed: rejected" } }));
    const connection = connect(async () => ({ port: fake.port, token: "t" }));

    const failure = await connection.request("project.list", {}).catch((err: unknown) => err);

    expect(failure).toMatchObject({ code: "unavailable", message: "git push failed: rejected" });
    expect(failure).not.toBeInstanceOf(NotConnected);
  });

  it("sends_the_token_as_a_subprotocol", async () => {
    const fake = await core();
    const connection = connect(async () => ({ port: fake.port, token: "s3cret" }));

    await connection.request("project.list", {});

    expect(fake.offered).toEqual([["feresa.v1", "feresa.token.s3cret"]]);
  });

  it("keeps_the_last_failure_and_a_waiting_request_fails_with_it", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const reason = "Cannot start the Feresa core (C:\\Feresa\\feresa-core.exe): the file is missing";
    // A Tauri command's Err(String) arrives as the bare string.
    const connection = connect(() => Promise.reject(reason));

    const pending = connection.request("project.list", {}).catch((err: unknown) => err);
    await vi.advanceTimersByTimeAsync(10_000);

    expect(connection.lastError()).toBe(reason);
    const failure = await pending;
    expect(failure).toBeInstanceOf(NotConnected);
    expect(failure).toMatchObject({ code: "unavailable", message: reason });
  });

  it("a_refused_hello_is_final", async () => {
    const fake = await core();
    fake.hello = (frame, socket) =>
      socket.send(
        JSON.stringify({ id: frame.id, error: { code: "bad_request", message: "protocol version 99 is not spoken" } }),
      );
    let asked = 0;
    const connection = connect(async () => {
      asked++;
      return { port: fake.port, token: "t" };
    });

    const failure = await connection.request("project.list", {}).catch((err: unknown) => err);
    // Past the first retry delay.
    await new Promise((resolve) => setTimeout(resolve, 600));

    expect(failure).toBeInstanceOf(RpcFailure);
    expect(failure).toMatchObject({
      code: "unavailable",
      message: expect.stringContaining("protocol version 99 is not spoken"),
    });
    expect(connection.lastError()).toContain("protocol version 99 is not spoken");
    expect(asked).toBe(1);
    expect(fake.frames.map((f) => f.method)).toEqual(["hello"]);
    expect(connection.state()).toBe("closed");
  });

  it("a_hello_that_never_comes_closes_the_socket", async () => {
    const fake = await core();
    fake.hello = () => {};
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const connection = connect(async () => ({ port: fake.port, token: "t" }));

    await until(() => fake.frames.some((f) => f.method === "hello"));
    expect(fake.closed).toBe(0);
    vi.advanceTimersByTime(10_000);
    await until(() => fake.closed === 1 && connection.lastError() !== undefined);

    expect(connection.lastError()).toContain("did not answer hello");
    expect(connection.state()).toBe("closed");
  });

  it("a_throwing_reconnect_handler_leaves_the_socket_and_the_other_handlers_alone", async () => {
    const reported = vi.spyOn(console, "error").mockImplementation(() => {});
    const first = await core();
    const second = await core();
    const ports = [first.port, second.port];
    let asked = 0;
    const connection = connect(async () => ({ port: ports[Math.min(asked++, 1)]!, token: "t" }));
    let reloads = 0;
    connection.onReconnect(() => {
      throw new Error("the store could not reload");
    });
    connection.onReconnect(() => reloads++);
    await connection.request("project.list", {});

    await first.stop();
    await vi.waitFor(() => expect(reloads).toBe(1));
    const answered = await connection.request("project.list", {});

    expect(answered).toEqual({ echo: "project.list" });
    expect(connection.state()).toBe("open");
    expect(second.sockets).toHaveLength(1);
    expect(second.closed).toBe(0);
    expect(reported).toHaveBeenCalled();
  });

  it("a_throwing_event_handler_leaves_the_other_handlers_alone", async () => {
    const reported = vi.spyOn(console, "error").mockImplementation(() => {});
    const fake = await core();
    const connection = connect(async () => ({ port: fake.port, token: "t" }));
    const seen: unknown[] = [];
    connection.on("project.removed", () => {
      throw new Error("a broken handler");
    });
    connection.on("project.removed", (data) => seen.push(data));
    await connection.request("project.list", {});

    fake.send({ event: "project.removed", data: { project_id: "a" } });
    await vi.waitFor(() => expect(seen).toEqual([{ project_id: "a" }]));

    expect(await connection.request("project.list", {})).toEqual({ echo: "project.list" });
    expect(connection.state()).toBe("open");
    expect(reported).toHaveBeenCalled();
  });
});

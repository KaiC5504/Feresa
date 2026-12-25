import { type Accessor, createSignal } from "solid-js";
import type { HelloResult } from "../protocol/HelloResult";
import type { Events, Methods } from "../protocol/methods";
import { PROTOCOL_VERSION } from "../protocol/methods";
import type { ServerFrame } from "../protocol/ServerFrame";
import { type Connection, NotConnected, RpcFailure } from "./connection";

const FIRST_DELAY_MS = 250;
const MAX_DELAY_MS = 5_000;
const OPEN_WAIT_MS = 10_000;
const HELLO_WAIT_MS = 10_000;
/** The core closes with this when the device asked for needs an update first: trying again cannot help. */
const UPDATE_FIRST = 4001;

export type WsConnection = Connection & {
  /** Runs after every reconnect, so stores can reload what they missed. Returns the unsubscribe function. */
  onReconnect(handler: () => void): () => void;
  /** Closes the socket for good. */
  close(): void;
  /** Why the connection is not open, as the last attempt failed; undefined while open. */
  lastError: Accessor<string | undefined>;
  /** What the core last answered to hello; undefined until one has. */
  hello: Accessor<HelloResult | undefined>;
  /** An endpoint said the core from before an update was put back. */
  rolledBack: Accessor<boolean>;
  /** It was refused for good, for the reason in `lastError`. */
  refused: Accessor<boolean>;
};

type Pending = { resolve: (result: unknown) => void; reject: (err: RpcFailure) => void };
type OpenWaiter = { open: (socket: WebSocket) => void; fail: () => void };
type Outcome = { opened: boolean; failure: string; final: boolean };

/** Fails requests in flight when the socket closes, told apart from the core's own error answers. */
class Dropped extends NotConnected {
  constructor() {
    super("the connection to the core dropped");
  }
}

function reasonOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/** A connection to a path of the core, which is told the token as the protocol. */
export const openSocket = ({ port, token }: { port: number; token: string }, path: string) =>
  new WebSocket(`ws://127.0.0.1:${port}${path}`, ["feresa.v1", `feresa.token.${token}`]);

export function createWsConnection(
  endpoint: () => Promise<{ port: number; token: string; path?: string; rolled_back?: boolean }>,
  client: string,
): WsConnection {
  const [state, setState] = createSignal<"connecting" | "open" | "closed">("connecting");
  const [lastError, setLastError] = createSignal<string | undefined>(undefined);
  const [hello, setHello] = createSignal<HelloResult>();
  const [rolledBack, setRolledBack] = createSignal(false);
  const [refused, setRefused] = createSignal(false);
  const pending = new Map<number, Pending>();
  const listeners = new Map<string, Set<(data: unknown) => void>>();
  const reconnectHandlers = new Set<() => void>();
  const openWaiters = new Set<OpenWaiter>();
  let socket: WebSocket | undefined;
  let nextId = 1;
  let closed = false;
  let wake: (() => void) | undefined;

  function send(ws: WebSocket, method: string, params: unknown): Promise<unknown> {
    const id = nextId++;
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject });
      ws.send(JSON.stringify({ id, method, params }));
    });
  }

  function receive(text: string) {
    const frame = JSON.parse(text) as ServerFrame;
    if ("event" in frame) {
      for (const handler of listeners.get(frame.event) ?? []) {
        try {
          handler(frame.data);
        } catch (err) {
          console.error(`a handler for ${frame.event} failed`, err);
        }
      }
      return;
    }
    const waiting = pending.get(frame.id);
    if (waiting === undefined) return;
    pending.delete(frame.id);
    if ("error" in frame) waiting.reject(new RpcFailure(frame.error.code, frame.error.message));
    else waiting.resolve(frame.result);
  }

  function failInFlight() {
    for (const waiting of pending.values()) waiting.reject(new Dropped());
    pending.clear();
  }

  function pause(ms: number): Promise<void> {
    return new Promise((resolve) => {
      const timer = setTimeout(done, ms);
      function done() {
        clearTimeout(timer);
        wake = undefined;
        resolve();
      }
      wake = done;
    });
  }

  /** Opens the socket and says hello; returns why that failed, or undefined once the core has answered. */
  async function greet(ws: WebSocket, port: number, ended: Promise<void>): Promise<Omit<Outcome, "opened"> | undefined> {
    const opened = await Promise.race([
      new Promise<boolean>((resolve) => ws.addEventListener("open", () => resolve(true))),
      ended.then(() => false),
    ]);
    if (!opened) return { failure: `the core on port ${port} did not accept the connection`, final: false };
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      ws.close();
    }, HELLO_WAIT_MS);
    try {
      setHello((await send(ws, "hello", { protocol_version: PROTOCOL_VERSION, client })) as HelloResult);
    } catch (err) {
      if (timedOut) return { failure: `the core did not answer hello within ${HELLO_WAIT_MS / 1000} s`, final: false };
      // The core itself said no (to a protocol version it does not speak, say), so retrying cannot help.
      const refused = err instanceof RpcFailure && !(err instanceof Dropped);
      return { failure: refused ? `the core refused this app: ${err.message}` : reasonOf(err), final: refused };
    } finally {
      clearTimeout(timer);
    }
    return closed ? { failure: "the connection is closed", final: true } : undefined;
  }

  /** Resolves once the socket closes, whether or not it ever opened. */
  async function session(port: number, token: string, path: string, reconnect: boolean): Promise<Outcome> {
    const ws = openSocket({ port, token }, path);
    let said: { failure: string; final: boolean } | undefined;
    const ended = new Promise<void>((resolve) =>
      ws.addEventListener("close", ({ code, reason }) => {
        if (reason) said = { failure: reason, final: code === UPDATE_FIRST };
        if (socket === ws) socket = undefined;
        failInFlight();
        resolve();
      }),
    );
    ws.addEventListener("message", (event) => receive(String(event.data)));
    const failed = await greet(ws, port, ended);
    if (failed !== undefined) {
      ws.close();
      await ended;
      return { opened: false, ...failed, ...said };
    }
    socket = ws;
    setLastError(undefined);
    setState("open");
    for (const waiter of openWaiters) waiter.open(ws);
    openWaiters.clear();
    if (reconnect) {
      for (const handler of reconnectHandlers) {
        try {
          handler();
        } catch (err) {
          console.error("a reconnect handler failed", err);
        }
      }
    }
    await ended;
    return { opened: true, failure: "the connection to the core dropped", final: false, ...said };
  }

  async function run() {
    let delay = FIRST_DELAY_MS;
    let everOpened = false;
    while (!closed) {
      setState("connecting");
      try {
        // Asked every time: a restarted core may be on another port.
        const { port, token, path = "", rolled_back } = await endpoint();
        if (closed) break;
        if (rolled_back === true) setRolledBack(true);
        const outcome = await session(port, token, path, everOpened);
        if (outcome.opened) {
          everOpened = true;
          delay = FIRST_DELAY_MS;
        }
        if (!closed) setLastError(outcome.failure);
        if (outcome.final) {
          if (!closed) setRefused(true);
          stop();
        }
      } catch (err) {
        // The core could not be found or started; try again after the delay.
        setLastError(reasonOf(err));
      }
      if (closed) break;
      setState("closed");
      await pause(delay);
      delay = Math.min(delay * 2, MAX_DELAY_MS);
    }
    setState("closed");
  }

  function whenOpen(method: string): Promise<WebSocket> {
    if (socket !== undefined) return Promise.resolve(socket);
    if (closed) return Promise.reject(new NotConnected(lastError() ?? `the connection is closed: ${method}`));
    return new Promise((resolve, reject) => {
      const waiter: OpenWaiter = {
        open: (ws) => {
          clearTimeout(timer);
          resolve(ws);
        },
        fail: () => {
          clearTimeout(timer);
          openWaiters.delete(waiter);
          reject(new NotConnected(lastError() ?? `not connected to the core: ${method}`));
        },
      };
      const timer = setTimeout(waiter.fail, OPEN_WAIT_MS);
      openWaiters.add(waiter);
    });
  }

  function stop() {
    closed = true;
    wake?.();
    socket?.close();
    for (const waiter of [...openWaiters]) waiter.fail();
  }

  void run();

  return {
    async request<M extends keyof Methods>(method: M, params: Methods[M]["params"]) {
      const ws = await whenOpen(method);
      return (await send(ws, method, params)) as Methods[M]["result"];
    },
    on<E extends keyof Events>(event: E, handler: (data: Events[E]) => void) {
      let handlers = listeners.get(event);
      if (handlers === undefined) {
        handlers = new Set();
        listeners.set(event, handlers);
      }
      const registered = handler as (data: unknown) => void;
      handlers.add(registered);
      return () => handlers.delete(registered);
    },
    state,
    lastError,
    hello,
    rolledBack,
    refused,
    onReconnect(handler) {
      reconnectHandlers.add(handler);
      return () => reconnectHandlers.delete(handler);
    },
    close: stop,
  };
}

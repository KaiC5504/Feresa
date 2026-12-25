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
/** The core before closes its connections itself once it has answered what it was asked. */
const LAST_ANSWERS_MS = 5_000;
/** How long what is asked waits for what the core before may have refused, so that nothing overtakes it. */
const REFUSALS_MS = 300;
/** What a core says to anything it is asked while it hands over. */
const UPDATING = "Feresa is updating.";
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

type Pending = { ws: WebSocket; resolve: (result: unknown) => void; reject: (err: RpcFailure) => void };
/** `turn` is its place among all that was asked. */
type OpenWaiter = { turn: number; open: (socket: WebSocket) => void; fail: () => void };
type Failure = { failure: string; final: boolean };
type Line = { ws: WebSocket; port: number; opened: Promise<boolean>; ended: Promise<void>; said(): Failure | undefined };
/** From the core at `from` to the next one, which is still to answer while it `isOpen`. */
type Change = { from: WebSocket | undefined; isOpen: boolean; isAccepted: boolean };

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
  let nextTurn = 1;
  let closed = false;
  let wake: (() => void) | undefined;
  let change: Change | undefined;
  let inUse: Line | undefined;
  /** Hears that the line in use has ended with no other to take its place. */
  let lost: (line: Line) => void = () => {};

  function send(ws: WebSocket, method: string, params: unknown): Promise<unknown> {
    const id = nextId++;
    return new Promise((resolve, reject) => {
      pending.set(id, { ws, resolve, reject });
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

  function failInFlight(ws: WebSocket) {
    for (const [id, waiting] of pending) {
      if (waiting.ws !== ws) continue;
      pending.delete(id);
      waiting.reject(new Dropped());
    }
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

  function dial(port: number, token: string, path: string): Line {
    const ws = openSocket({ port, token }, path);
    let said: Failure | undefined;
    const ended = new Promise<void>((resolve) =>
      ws.addEventListener("close", ({ code, reason }) => {
        if (reason) said = { failure: reason, final: code === UPDATE_FIRST };
        if (socket === ws) socket = undefined;
        failInFlight(ws);
        resolve();
      }),
    );
    const opened = Promise.race([
      new Promise<boolean>((resolve) => ws.addEventListener("open", () => resolve(true))),
      ended.then(() => false),
    ]);
    ws.addEventListener("message", (event) => receive(String(event.data)));
    const line = { ws, port, opened, ended, said: () => said };
    void ended.then(() => left(line));
    return line;
  }

  function left(line: Line) {
    if (line !== inUse || (change?.isOpen && change.from === line.ws)) return;
    inUse = undefined;
    lost(line);
  }

  /** Says hello once the socket is open; returns why that failed, or undefined once the core has answered. */
  async function greet({ ws, port, opened, said }: Line): Promise<Failure | undefined> {
    if (!(await opened)) return said() ?? { failure: `the core on port ${port} did not accept the connection`, final: false };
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

  /** What waits is sent in the order it was asked. */
  function letGo(ws: WebSocket) {
    const waiting = [...openWaiters].sort((one, other) => one.turn - other.turn);
    openWaiters.clear();
    for (const waiter of waiting) waiter.open(ws);
  }

  async function answeredAll(ws: WebSocket | undefined) {
    const until = Date.now() + REFUSALS_MS;
    while ([...pending.values()].some((waiting) => waiting.ws === ws) && Date.now() < until) await new Promise((resolve) => setTimeout(resolve, 2));
  }

  function use(line: Line, reconnect: boolean) {
    const { ws } = line;
    inUse = line;
    socket = ws;
    setLastError(undefined);
    // After a change this is all anyone sees of it: whatever reads things again when the core is back does so now.
    setState("connecting");
    setState("open");
    letGo(ws);
    if (!reconnect) return;
    for (const handler of reconnectHandlers) {
      try {
        handler();
      } catch (err) {
        console.error("a reconnect handler failed", err);
      }
    }
  }

  /** Why the core at `line` could not be used, or undefined once a connection that was open has ended. */
  async function session(line: Line, reconnect: boolean): Promise<Failure | undefined> {
    const failed = await greet(line);
    if (failed !== undefined) {
      line.ws.close();
      await line.ended;
      return line.said() ?? failed;
    }
    const over = new Promise<Line>((resolve) => (lost = resolve));
    use(line, reconnect);
    const said = (await over).said();
    if (said?.final) return said;
    setLastError(said?.failure ?? "the connection to the core dropped");
    return undefined;
  }

  async function changeOver({ port, token }: { port: number; token: string }, handOver: () => Promise<unknown>) {
    const line = dial(port, token, "");
    const from = socket;
    const before = inUse;
    const own: Change = { from, isOpen: true, isAccepted: false };
    change = own;
    let isOver = false;
    try {
      await handOver();
      own.isAccepted = true;
      // Should this one fail too, that is news again.
      setRolledBack(false);
      if (socket === from) socket = undefined;
      const failed = await greet(line);
      await answeredAll(from);
      isOver = failed === undefined && line.ws.readyState === WebSocket.OPEN;
      if (isOver) use(line, true);
      // Without the next core the connection starts over, which finds out what runs now.
      if (from !== undefined) setTimeout(() => from.close(), isOver ? LAST_ANSWERS_MS : 0);
    } finally {
      own.isOpen = false;
      if (!isOver) line.ws.close();
      if (socket !== undefined) letGo(socket);
      if (from?.readyState === WebSocket.CLOSED && before !== undefined) left(before);
    }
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
        const failed = await session(dial(port, token, path), everOpened);
        if (failed === undefined) {
          everOpened = true;
          delay = FIRST_DELAY_MS;
        } else {
          if (!closed) setLastError(failed.failure);
          if (failed.final) {
            if (!closed) setRefused(true);
            stop();
          }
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

  function whenOpen(method: string, turn: number, isRefused = false): Promise<WebSocket> {
    if (socket !== undefined && !(isRefused && change?.isOpen)) return Promise.resolve(socket);
    if (closed) return Promise.reject(new NotConnected(lastError() ?? `the connection is closed: ${method}`));
    return new Promise((resolve, reject) => {
      const waiter: OpenWaiter = {
        turn,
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
      const turn = nextTurn++;
      const ws = await whenOpen(method, turn);
      try {
        return (await send(ws, method, params)) as Methods[M]["result"];
      } catch (err) {
        // The core before took nothing more on while it handed over: the next one is asked. What it left without an
        // answer it never read, as it hands over only once it has answered all it was asked.
        const refused = err instanceof RpcFailure && err.message === UPDATING;
        const unread = err instanceof Dropped && change?.isAccepted === true;
        if ((!refused && !unread) || change?.from !== ws) throw err;
        return (await send(await whenOpen(method, turn, true), method, params)) as Methods[M]["result"];
      }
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
    changeOver,
    close: stop,
  };
}

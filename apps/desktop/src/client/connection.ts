import { type Accessor, type Context, createContext, useContext } from "solid-js";
import type { ErrorCode } from "../protocol/ErrorCode";
import type { Events, Methods } from "../protocol/methods";

export interface Connection {
  request<M extends keyof Methods>(method: M, params: Methods[M]["params"]): Promise<Methods[M]["result"]>;
  /** Returns the unsubscribe function. */
  on<E extends keyof Events>(event: E, handler: (data: Events[E]) => void): () => void;
  state: Accessor<"connecting" | "open" | "closed">;
}

/** A request the core answered with an error. */
export class RpcFailure extends Error {
  readonly code: ErrorCode;

  constructor(code: ErrorCode, message: string) {
    super(message);
    this.name = "RpcFailure";
    this.code = code;
  }
}

/** The window has no working connection to the core, as opposed to the core answering `unavailable` itself. */
export class NotConnected extends RpcFailure {
  constructor(message: string) {
    super("unavailable", message);
    this.name = "NotConnected";
  }
}

const disconnected: Connection = {
  request: (method) => Promise.reject(new NotConnected(`not connected to the core: ${method}`)),
  on: () => () => {},
  state: () => "closed",
};

export const ConnectionContext: Context<Connection> = createContext<Connection>(disconnected);

export function useConnection(): Connection {
  return useContext(ConnectionContext);
}

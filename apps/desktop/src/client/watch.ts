import { createEffect, createSignal, on, onCleanup, untrack } from "solid-js";
import type { Events } from "../protocol/methods";
import type { Connection } from "./connection";

/** Makes one of these for each connection, the first time it is asked for, and answers with that one from then on. */
export function perConnection<T>(create: (conn: Connection) => T): (conn: Connection) => T {
  const made = new WeakMap<Connection, { it: T }>();
  return (conn) => {
    let known = made.get(conn);
    if (known === undefined) {
      known = { it: create(conn) };
      made.set(conn, known);
    }
    return known.it;
  };
}

/** Hears an event for as long as the owner of this lives. */
export function onEvent<E extends keyof Events>(conn: Connection, event: E, handler: (data: Events[E]) => void) {
  onCleanup(conn.on(event, handler));
}

/** Runs when the connection is back after it was lost, not for its first opening. */
export function onReopened(conn: Connection, run: () => void) {
  createEffect(on(conn.state, (now, before) => now === "open" && before !== undefined && before !== "open" && run()));
}

/** Keeps the core watching something while the owner of this is shown in a visible window with a connection. */
export function watchWhileVisible(conn: Connection, watch: (on: boolean) => Promise<unknown>): void {
  const [visible, setVisible] = createSignal(document.visibilityState === "visible");
  const onVisibility = () => setVisible(document.visibilityState === "visible");
  document.addEventListener("visibilitychange", onVisibility);
  onCleanup(() => document.removeEventListener("visibilitychange", onVisibility));

  createEffect(() => {
    if (conn.state() !== "open" || !visible()) return;
    watch(true).catch(() => {});
    onCleanup(() => {
      // A core that is gone has forgotten who watched.
      if (untrack(conn.state) === "open") watch(false).catch(() => {});
    });
  });
}

import { createEffect, createSignal, onCleanup, untrack } from "solid-js";
import type { Connection } from "./connection";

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

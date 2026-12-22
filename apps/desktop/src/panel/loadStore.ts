import { type Accessor, createEffect, createSignal, onCleanup, untrack } from "solid-js";
import type { Connection } from "../client/connection";
import type { Load } from "../protocol/Load";

/** The PC's load, read by the core only while the owner of this is shown in a visible window. */
export function createLoad(conn: Connection): Accessor<Load | undefined> {
  const [load, setLoad] = createSignal<Load>();
  const [visible, setVisible] = createSignal(document.visibilityState === "visible");
  const onVisibility = () => setVisible(document.visibilityState === "visible");
  document.addEventListener("visibilitychange", onVisibility);
  onCleanup(() => document.removeEventListener("visibilitychange", onVisibility));
  onCleanup(conn.on("load.changed", setLoad));

  createEffect(() => {
    if (conn.state() !== "open" || !visible()) return;
    conn.request("load.watch", { on: true }).then(
      (latest) => latest !== null && setLoad(latest),
      () => {},
    );
    onCleanup(() => {
      // A core that is gone has forgotten who watched.
      if (untrack(conn.state) === "open") conn.request("load.watch", { on: false }).catch(() => {});
    });
  });
  return load;
}

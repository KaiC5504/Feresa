import { type Accessor, createSignal, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import { watchWhileVisible } from "../client/watch";
import type { Load } from "../protocol/Load";

/** The PC's load, read by the core only while the owner of this is shown in a visible window. */
export function createLoad(conn: Connection): Accessor<Load | undefined> {
  const [load, setLoad] = createSignal<Load>();
  onCleanup(conn.on("load.changed", setLoad));
  watchWhileVisible(conn, async (on) => {
    const latest = await conn.request("load.watch", { on });
    if (on && latest !== null) setLoad(latest);
  });
  return load;
}

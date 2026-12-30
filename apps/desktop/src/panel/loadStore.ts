import { type Accessor, createSignal, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import { onEvent, watchWhileVisible } from "../client/watch";
import type { Load } from "../protocol/Load";
import { listen } from "../ui/listen";

/** Feresa counts as left alone after this long without a key or the mouse in it. */
export const ALONE_AFTER_MS = 60_000;
/** Each reading shown has the window drawn, so one left alone shows them this far apart. */
export const ALONE_EVERY_MS = 10_000;

/** The PC's load, read by the core only while the owner of this is shown in a visible window. */
export function createLoad(conn: Connection): Accessor<Load | undefined> {
  const [load, setLoad] = createSignal<Load>();
  let latest: Load | undefined;
  let shownAt = 0;
  let touchedAt = performance.now();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pointer = "";

  const isAlone = () => performance.now() - touchedAt >= ALONE_AFTER_MS;
  const show = () => {
    clearTimeout(timer);
    timer = undefined;
    shownAt = performance.now();
    setLoad(latest);
  };
  const take = (next: Load) => {
    latest = next;
    const wait = shownAt + ALONE_EVERY_MS - performance.now();
    if (!isAlone() || wait <= 0) show();
    else timer ??= setTimeout(show, wait);
  };
  const touch = () => {
    touchedAt = performance.now();
    if (timer !== undefined) show();
  };
  for (const event of ["keydown", "pointerdown", "wheel", "focus"] as const) listen(window, event, touch, { capture: true, passive: true });
  listen(window, "pointermove", ({ screenX, screenY }) => {
    // Windows also reports a pointer lying still when a window changes under it.
    const at = `${screenX},${screenY}`;
    if (at !== pointer) touch();
    pointer = at;
  }, true);
  onCleanup(() => clearTimeout(timer));

  onEvent(conn, "load.changed", take);
  watchWhileVisible(conn, async (on) => {
    const now = await conn.request("load.watch", { on });
    if (!on || now === null) return;
    latest = now;
    show();
  });
  return load;
}

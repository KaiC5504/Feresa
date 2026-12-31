import { createEffect, createSignal, on, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import { isWorking } from "./works";

/** Which chats are known to be done; any other may be at work. Call inside a reactive root. */
export function createDone(conn: Connection) {
  const [done, setDone] = createSignal<ReadonlySet<string>>(new Set());

  function set(thread: string, isDone: boolean) {
    if (done().has(thread) === isDone) return;
    setDone((all) => {
      const next = new Set(all);
      if (isDone) next.add(thread);
      else next.delete(thread);
      return next;
    });
  }

  createEffect(
    on(conn.state, (now) => {
      // The commands go on meanwhile; the core tells of them as soon as it is back.
      if (now !== "open") setDone(new Set<string>());
    }),
  );
  onCleanup(conn.on("thread.changed", (thread) => set(thread.id, !isWorking(thread))));

  return {
    has: (thread: string) => done().has(thread),
    /** Asks the core about one that may have ended unheard. A chat that is gone is done. */
    async ask(thread: string) {
      let isHeard = false;
      const unheard = conn.on("thread.changed", ({ id }) => (isHeard ||= id === thread));
      const isDone = await conn.request("thread.get", { thread_id: thread }).then((it) => !isWorking(it), () => conn.state() === "open");
      unheard();
      if (!isHeard) set(thread, isDone);
    },
  };
}

export type Done = ReturnType<typeof createDone>;

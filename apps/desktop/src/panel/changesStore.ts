import { type Accessor, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import type { Changes } from "../protocol/Changes";
import type { ThreadStatus } from "../protocol/ThreadStatus";
import { messageOf } from "../state/app";

const WORKING: Record<ThreadStatus, boolean> = {
  starting: true,
  running: true,
  resuming: true,
  idle: false,
  needs_approval: false,
  needs_answer: false,
  failed: false,
};

export type ChangesStore = {
  changes: Accessor<Changes | undefined>;
  problem: Accessor<string | undefined>;
  refresh(): Promise<void>;
};

/**
 * The session's changed files, read again when one of its agents stops working, when the window gets focus,
 * when the session works in another `folder` and when its core is back.
 */
export function createChangesStore(conn: Connection, sessionId: string, folder: Accessor<string | undefined>): ChangesStore {
  const [changes, setChanges] = createSignal<Changes>();
  const [problem, setProblem] = createSignal<string>();
  const was = new Map<string, ThreadStatus>();

  let asked = 0;

  async function refresh() {
    const mine = ++asked;
    try {
      const read = await conn.request("changes.list", { session_id: sessionId });
      // An answer that comes late can be about the folder the session was in before.
      if (mine !== asked) return;
      setChanges(read);
      setProblem(undefined);
    } catch (error) {
      if (mine === asked) setProblem(messageOf(error));
    }
  }

  const off = conn.on("thread.changed", (thread) => {
    if (thread.session_id !== sessionId) return;
    const before = was.get(thread.id);
    was.set(thread.id, thread.status);
    // A thread first heard of after this store started may have been working before; one that is not working now is read for.
    if (before === undefined ? !WORKING[thread.status] : WORKING[before] && !WORKING[thread.status]) void refresh();
  });
  const onFocus = () => void refresh();
  window.addEventListener("focus", onFocus);
  onCleanup(() => {
    off();
    window.removeEventListener("focus", onFocus);
  });
  void refresh();
  createEffect(on(createMemo(folder), () => void refresh(), { defer: true }));
  createEffect(on(conn.state, (state) => void (state === "open" && refresh()), { defer: true }));

  return {
    changes,
    problem,
    refresh,
  };
}

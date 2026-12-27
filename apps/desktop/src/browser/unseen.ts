import { createEffect, createSignal, on, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import { carry } from "../shell/carry";
import type { AppState } from "../state/app";
import { isWorking } from "./works";

/**
 * The tabs of one `kind` that opened by themselves for a chat's Claude: one the owner has not looked at closes once
 * the chat is done and nothing is `atWork` in it. Call inside a reactive root.
 */
export function createUnseen(
  kind: "simulator" | "screen" | "app",
  conn: Connection,
  state: AppState,
  has: (session: string) => boolean,
  atWork: (session: string) => boolean,
  close = (session: string) => state.closeTab({ kind, id: session }),
) {
  /** The chat each opened for, by session. */
  const [unseen, setUnseen] = createSignal<Record<string, string>>(carry(`${kind}s unseen`, (): Record<string, string> => unseen()) ?? {});
  /** The chats known to be done; any other may be at work. */
  const [idle, setIdle] = createSignal<ReadonlySet<string>>(new Set());
  const keep = (session: string) => setUnseen(({ [session]: _, ...rest }) => rest);

  createEffect(
    on(conn.state, (now) => {
      // The commands go on meanwhile; the core tells of them as soon as it is back.
      if (now !== "open") setIdle(new Set<string>());
    }),
  );
  onCleanup(
    conn.on("thread.changed", (thread) => {
      if (idle().has(thread.id) !== isWorking(thread)) return;
      setIdle((all) => {
        const next = new Set(all);
        if (isWorking(thread)) next.delete(thread.id);
        else next.add(thread.id);
        return next;
      });
    }),
  );
  createEffect(() => {
    const shown = state.shownTab();
    if (shown?.kind === kind && unseen()[shown.id] !== undefined) keep(shown.id);
  });
  createEffect(() => {
    if (state.lists().state !== "ready") return;
    for (const [session, thread] of Object.entries(unseen())) {
      if (has(session)) {
        if (!idle().has(thread) || atWork(session)) continue;
        close(session);
      }
      keep(session);
    }
  });

  return {
    has: (session: string) => unseen()[session] !== undefined,
    opened: (session: string, thread: string) => setUnseen((all) => ({ ...all, [session]: thread })),
    /** It stays, as if the owner had looked at it. */
    keep,
  };
}

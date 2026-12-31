import { createEffect, createSignal } from "solid-js";
import type { Connection } from "../client/connection";
import { carry } from "../shell/carry";
import type { AppState } from "../state/app";
import { createDone } from "./done";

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
  done = createDone(conn),
) {
  /** The chat each opened for, by session. */
  const [unseen, setUnseen] = createSignal<Record<string, string>>(carry(`${kind}s unseen`, (): Record<string, string> => unseen()) ?? {});
  const keep = (session: string) => setUnseen(({ [session]: _, ...rest }) => rest);

  createEffect(() => {
    const shown = state.shownTab();
    if (shown?.kind === kind && unseen()[shown.id] !== undefined) keep(shown.id);
  });
  createEffect(() => {
    if (state.lists().state !== "ready") return;
    for (const [session, thread] of Object.entries(unseen())) {
      if (has(session)) {
        if (!done.has(thread) || atWork(session)) continue;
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

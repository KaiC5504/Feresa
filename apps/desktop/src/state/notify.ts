import { onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import type { AppShell } from "../shell/host";
import type { AppState } from "./app";
import { sameTab } from "./tabs";

const FINISHED_GAP_MS = 10_000;

/**
 * Turns the core's alerts into Windows notifications for what the owner is not looking at, and
 * acts on what they do with one. Call inside a reactive root.
 */
export function createNotifier(
  conn: Connection,
  state: AppState,
  shell: Pick<AppShell, "notify" | "onToast">,
  now: () => number = Date.now,
  /** The name of the other device a session is on. */
  deviceOf: (sessionId: string) => string | undefined = () => undefined,
) {
  const lastFinished = new Map<string, number>();
  // A toast names only its chat, which may be in a session whose chats were never loaded.
  const sessionOf = new Map<string, string>();

  onCleanup(
    conn.on("thread.alert", (alert) => {
      const inFront =
        state.windowFocused() &&
        !state.covered() &&
        state.selectedSession()?.id === alert.session_id &&
        sameTab(state.frontTab(), { kind: "chat", id: alert.thread_id });
      if (inFront) return;
      if (alert.kind === "finished") {
        const last = lastFinished.get(alert.thread_id);
        if (last !== undefined && now() - last < FINISHED_GAP_MS) return;
        lastFinished.set(alert.thread_id, now());
      }
      sessionOf.set(alert.thread_id, alert.session_id);
      const title =
        state.thread(alert.thread_id)?.title ??
        state.sessions().find((s) => s.id === alert.session_id)?.title ??
        "Feresa";
      const device = deviceOf(alert.session_id);
      // A notification that does not show costs only the reminder; the chat keeps its unread mark.
      shell
        .notify({ title: device === undefined ? title : `${title} · ${device}`, body: alert.text, thread_id: alert.thread_id, kind: alert.kind, item_id: alert.item_id })
        .catch(() => {});
    }),
  );

  const answered = new Set<string>();
  onCleanup(
    shell.onToast(({ thread_id, item_id, action }) => {
      if (action === "open") {
        const session = state.thread(thread_id)?.session_id ?? sessionOf.get(thread_id);
        if (session !== undefined) state.showChat(session, thread_id);
        return;
      }
      if (item_id === undefined || answered.has(item_id)) return;
      answered.add(item_id);
      // The card in the chat shows whether the answer landed, so a refusal needs no word here;
      // the toast's button may be pressed again.
      conn
        .request("thread.answer_approval", {
          thread_id,
          item_id,
          decision: action === "allow" ? "allowed" : "denied",
        })
        .catch(() => answered.delete(item_id));
    }),
  );
}

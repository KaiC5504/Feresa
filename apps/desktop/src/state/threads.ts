import { createSignal } from "solid-js";
import type { Thread } from "../protocol/Thread";
import { mergeReply } from "./journal";

export type Loading = { state: "loading" } | { state: "ready" } | { state: "failed"; message: string };

/** Each session's chats as loaded from the core; which are open as tabs is `tabs.ts`'s. */
export function createThreads() {
  const [lists, setLists] = createSignal<Record<string, Thread[]>>({});
  const [status, setStatus] = createSignal<Record<string, Loading>>({});
  const listOf = (sessionId: string) => lists()[sessionId] ?? [];

  return {
    status: (sessionId: string): Loading | undefined => status()[sessionId],
    setStatus(sessionId: string, value: Loading) {
      setStatus((all) => ({ ...all, [sessionId]: value }));
    },
    /** Takes a fresh list; chats an event touched while it was on its way keep the event's copy. */
    loaded(sessionId: string, fresh: Thread[], touched: (threadId: string) => boolean) {
      setLists((all) => ({ ...all, [sessionId]: mergeReply(all[sessionId] ?? [], fresh, touched) }));
      setStatus((all) => ({ ...all, [sessionId]: { state: "ready" } }));
    },
    upsert(thread: Thread) {
      setLists((all) => {
        const list = all[thread.session_id] ?? [];
        const next = list.some((t) => t.id === thread.id)
          ? list.map((t) => (t.id === thread.id ? thread : t))
          : [...list, thread];
        return { ...all, [thread.session_id]: next };
      });
    },
    /** Marks one session's list as old, or every list, so it is read again when next opened; the tabs stay meanwhile. */
    stale(sessionId?: string) {
      setStatus((all) => {
        if (sessionId === undefined) return {};
        const { [sessionId]: _, ...rest } = all;
        return rest;
      });
    },
    dropSession(sessionId: string) {
      const without = <T>(all: Record<string, T>) => {
        const { [sessionId]: _, ...rest } = all;
        return rest;
      };
      setLists(without);
      setStatus(without);
    },
    find(threadId: string): Thread | undefined {
      for (const list of Object.values(lists())) {
        const hit = list.find((t) => t.id === threadId);
        if (hit !== undefined) return hit;
      }
      return undefined;
    },
    list: listOf,
  };
}

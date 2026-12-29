import { createSignal } from "solid-js";
import type { Thread } from "../protocol/Thread";
import { findIn, without, withItem } from "./collections";
import { mergeReply } from "./journal";

export type Loading = { state: "loading" } | { state: "ready" } | { state: "failed"; message: string };

/** Each session's chats as loaded from the core; which are open as tabs is `tabs.ts`'s. */
export function createThreads() {
  const [lists, setLists] = createSignal<Record<string, Thread[]>>({});
  const [status, setStatus] = createSignal<Record<string, Loading>>({});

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
      setLists((all) => ({ ...all, [thread.session_id]: withItem(all[thread.session_id] ?? [], thread) }));
    },
    /** Marks one session's list as old, or every list, so it is read again when next opened; the tabs stay meanwhile. */
    stale(sessionId?: string) {
      setStatus((all) => (sessionId === undefined ? {} : without(all, sessionId)));
    },
    dropSession(sessionId: string) {
      setLists((all) => without(all, sessionId));
      setStatus((all) => without(all, sessionId));
    },
    find: (threadId: string) => findIn(lists(), threadId),
    list: (sessionId: string) => lists()[sessionId] ?? [],
  };
}

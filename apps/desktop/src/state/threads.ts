import { createSignal } from "solid-js";
import type { Thread } from "../protocol/Thread";
import { createOwned, without } from "./collections";
import { mergeReply } from "./journal";

export type Loading = { state: "loading" } | { state: "ready" } | { state: "failed"; message: string };

/** Each session's chats as loaded from the core; which are open as tabs is `tabs.ts`'s. */
export function createThreads() {
  const threads = createOwned<Thread>();
  const [status, setStatus] = createSignal<Record<string, Loading>>({});

  return {
    status: (sessionId: string): Loading | undefined => status()[sessionId],
    setStatus(sessionId: string, value: Loading) {
      setStatus((all) => ({ ...all, [sessionId]: value }));
    },
    /** Takes a fresh list; chats an event touched while it was on its way keep the event's copy. */
    loaded(sessionId: string, fresh: Thread[], touched: (threadId: string) => boolean) {
      threads.replace(sessionId, mergeReply(threads.of(sessionId), fresh, touched));
      setStatus((all) => ({ ...all, [sessionId]: { state: "ready" } }));
    },
    upsert: threads.upsert,
    /** Marks one session's list as old, or every list, so it is read again when next opened; the tabs stay meanwhile. */
    stale(sessionId?: string) {
      setStatus((all) => (sessionId === undefined ? {} : without(all, sessionId)));
    },
    dropSession(sessionId: string) {
      threads.replace(sessionId, []);
      setStatus((all) => without(all, sessionId));
    },
    find: threads.get,
    list: threads.of,
  };
}

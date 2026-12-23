import { type Accessor, createSignal, onCleanup } from "solid-js";
import type { Connection } from "../client/connection";
import { watchWhileVisible } from "../client/watch";
import type { ChatPrograms } from "../protocol/ChatPrograms";
import type { ThreadId } from "../protocol/ThreadId";

/** What the chat's Claude has running on the PC, read by the core only while this is shown in a visible window. */
export function createPrograms(conn: Connection, threadId: Accessor<ThreadId | undefined>): Accessor<ChatPrograms | undefined> {
  const [programs, setPrograms] = createSignal<ChatPrograms>();
  onCleanup(
    conn.on("programs.changed", (now) => {
      if (now.thread_id === threadId()) setPrograms(now);
    }),
  );
  watchWhileVisible(conn, async (on) => {
    const thread_id = threadId();
    if (thread_id !== undefined) await conn.request("programs.watch", on ? { thread_id } : {});
  });
  return programs;
}

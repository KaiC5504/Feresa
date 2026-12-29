import type { createFakeConnection } from "../client/fake";
import type { Item } from "../protocol/Item";
import type { ItemBody } from "../protocol/ItemBody";
import type { Project } from "../protocol/Project";
import type { ProjectProposal } from "../protocol/ProjectProposal";
import type { Session } from "../protocol/Session";
import type { Thread } from "../protocol/Thread";
import type { ThreadSnapshot } from "../protocol/ThreadSnapshot";

type Seed = Parameters<typeof createFakeConnection>[0];

const now = Date.now();
const MINUTE = 60_000;

const chats: Project = {
  id: "chats",
  name: "Chats",
  path: "C:\\Users\\kai\\AppData\\Local\\Feresa\\chats",
  is_git: false,
  chats: true,
  position: 0.5,
  collapsed: false,
  created_ms: now,
};

const session = (id: string, title: string, extra: Partial<Session> = {}): Session => ({
  id,
  project_id: chats.id,
  title,
  workdir: `${chats.path}\\${id}`,
  pinned: false,
  archived: false,
  status: "idle",
  unread: false,
  position: 100,
  created_ms: now - 40 * MINUTE,
  updated_ms: now - 12 * MINUTE,
  ...extra,
});

const said: Record<string, ItemBody[]> = {
  "chat-timer": [
    { type: "user_message", text: "I want something that keeps two people studying at the same time. Not sure what yet.", images: [], mentions: [], queued: false },
    { type: "assistant_text", text: "A shared timer is the smallest version: both see the same countdown, and a break starts for both. I wrote what we settled in plan.md.", streaming: false },
    { type: "user_message", text: "Make this a project.", images: [], mentions: [], queued: false },
    { type: "project_card", proposal_id: "tandem", name: "Tandem", status: "done" },
  ],
  "chat-zip": [
    { type: "user_message", text: "Why does a zip of photos hardly get smaller?", images: [], mentions: [], queued: false },
    { type: "assistant_text", text: "JPEG photos are compressed already, so zip finds little left to take out.", streaming: false },
  ],
};

const proposal: ProjectProposal = {
  id: "tandem",
  revision: 1,
  thread_id: "chat-timer-1",
  name: "Tandem",
  prompt: "Build the first version of Tandem, a study timer two people share. Read plan.md first.",
  state: "open",
  parent: "D:\\Repos\\Apps",
  files: ["plan.md", "names.md", "sketches/"],
};

/** `seed` with two chats that belong to no project, one of them about to become one. */
export function withChats(seed: Seed): Seed {
  const sessions = [session("chat-timer", "A study timer for two"), session("chat-zip", "Why photos zip badly", { position: 101 })];
  const threads = sessions.map(
    ({ id, title }): Thread => ({
      id: `${id}-1`,
      session_id: id,
      agent: "claude",
      title,
      status: "idle",
      unread: false,
      created_ms: now - 40 * MINUTE,
      updated_ms: now - 12 * MINUTE,
    }),
  );
  const snapshots = threads.map((thread): [string, ThreadSnapshot] => {
    const items = said[thread.session_id]!.map((body, i): Item => ({ id: `${thread.id}-${i}`, at_ms: now - (40 - i) * MINUTE, body }));
    const meta = { models: [], efforts: [], modes: [], slash_commands: [], rate_limits: [], mcp_servers: [] };
    return [thread.id, { thread, seq: 0, total_items: items.length, first_index: 0, items, meta }];
  });
  return {
    ...seed,
    projects: [...seed.projects, chats],
    sessions: [...seed.sessions, ...sessions],
    threads: [...seed.threads, ...threads],
    snapshots: { ...seed.snapshots, ...Object.fromEntries(snapshots) },
    proposals: [proposal],
    made: { ...seed.made, "chat-timer": [{ path: sessions[0]!.workdir, kind: "chat", uncommitted: 3, unbranched: 0 }] },
  };
}

import { RpcFailure } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import type { Dialed } from "../devices/hub";
import type { Methods } from "../protocol/methods";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { Thread } from "../protocol/Thread";
import type { ThreadSnapshot } from "../protocol/ThreadSnapshot";
import type { Trip } from "../protocol/Trip";

type Seed = Parameters<typeof createFakeConnection>[0];
export type FakeAfar = FakeConnection & Dialed;

const now = Date.now();
const MINUTE = 60_000;

/** The laptop's own id for a project this device has as well, matched by its repository. */
const feresa: Project = {
  id: "laptop-feresa",
  name: "Feresa",
  path: "C:\\Work\\Feresa",
  is_git: true,
  github: { owner: "KaiC5504", repo: "Feresa" },
  position: 0,
  collapsed: false,
  created_ms: now,
};
const notes: Project = { ...feresa, id: "laptop-notes", name: "Trip notes", path: "C:\\Work\\notes", github: undefined, position: 1 };

const jq: Trip = { id: "1", kind: "program", name: "jq", times: 14, chats: 6, since_ms: now - 5 * 24 * 60 * MINUTE, install: "winget install --id jqlang.jq --exact" };

const session = (id: string, project: Project, title: string, branch: string, extra: Partial<Session> = {}): Session => ({
  id,
  project_id: project.id,
  title,
  workdir: project.path,
  branch,
  pinned: false,
  archived: false,
  status: "idle",
  unread: false,
  position: 0,
  created_ms: now - 30 * MINUTE,
  updated_ms: now - 5 * MINUTE,
  ...extra,
});

const chatOf = ({ id, title, status }: Session): Thread => ({
  id: `${id}-chat`,
  session_id: id,
  agent: "claude",
  title,
  status: status === "running" ? "running" : "idle",
  unread: false,
  created_ms: now - 30 * MINUTE,
  updated_ms: now - 5 * MINUTE,
});

const snapshotOf = (thread: Thread): ThreadSnapshot => ({
  thread,
  seq: 2,
  total_items: 2,
  first_index: 0,
  items: [
    { id: `${thread.id}-1`, at_ms: now - 6 * MINUTE, body: { type: "user_message", text: thread.title, images: [], mentions: [], queued: false } },
    { id: `${thread.id}-2`, at_ms: now - 5 * MINUTE, body: { type: "assistant_text", text: "I am on it, here on the laptop.", streaming: false } },
  ],
  meta: { models: [], efforts: [], modes: [], slash_commands: [], rate_limits: [], mcp_servers: [] },
});

/** What a new session on it finds on this device: work GitHub does not have, and a project only this one has. */
export const besideAfar: Pick<Seed, "ownWork" | "projectChecks"> = {
  ownWork: { feresa: { has_remote: true, commits: 2, files: 3 } },
  projectChecks: { lockbox: { missing_project: { bytes: 120_000_000, folder: "C:\\Work\\Lockbox" } } },
};

/** What a core does only for its own window. */
const ITS_OWN: (keyof Methods)[] = ["skill.approve", "skill.lock", "skill.set_lock"];

/** Another device's core. */
export function createFakeAfar(seed: Partial<Seed> = {}): FakeAfar {
  const sessions = seed.sessions ?? [
    session("laptop-offline", feresa, "Offline notes on the train", "offline-notes", { status: "running" }),
    session("laptop-tidy", feresa, "Tidy the settings page", "tidy-settings"),
    session("laptop-trip", notes, "Pack list", "main"),
  ];
  const threads = seed.threads ?? sessions.map(chatOf);
  const snapshots = seed.snapshots ?? Object.fromEntries(threads.map((thread) => [thread.id, snapshotOf(thread)]));
  const fake = createFakeConnection({ firstId: 1000, projects: [feresa, notes], trips: [jq], ...seed, sessions, threads, snapshots });
  const { request } = fake;
  return Object.assign(fake, {
    request: (async (method, params) => {
      if (ITS_OWN.includes(method)) throw new RpcFailure("bad_request", "Only the window on that device can do this.");
      return request(method, params);
    }) as typeof request,
    lastError: () => undefined,
    refused: () => false,
    close: () => {},
  });
}

import type { Load } from "../protocol/Load";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { SessionStatus } from "../protocol/SessionStatus";
import type { Thread } from "../protocol/Thread";
import type { ThreadSnapshot } from "../protocol/ThreadSnapshot";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const now = Date.now();

const feresa: Project = {
  id: "feresa",
  name: "Feresa",
  path: "D:\\Repos\\Apps\\Feresa",
  is_git: true,
  position: 0,
  collapsed: false,
  created_ms: now - 30 * DAY,
};
const canvasalert: Project = {
  id: "canvasalert",
  name: "CanvasAlert",
  path: "D:\\Repos\\Apps\\CanvasAlert",
  is_git: true,
  position: 1,
  collapsed: false,
  created_ms: now - 90 * DAY,
};
const lockbox: Project = {
  id: "lockbox",
  name: "Lockbox",
  path: "D:\\Repos\\Tools\\Lockbox",
  is_git: true,
  position: 2,
  collapsed: false,
  created_ms: now - 60 * DAY,
};

function session(
  id: string,
  project: Project,
  title: string,
  status: SessionStatus,
  ago: number,
  branch?: string,
  pinned = false,
): Session {
  const made: Session = {
    id,
    project_id: project.id,
    title,
    workdir: project.path,
    pinned,
    archived: false,
    unread: false,
    status,
    position: 0,
    created_ms: now - ago - DAY,
    updated_ms: now - ago,
  };
  if (branch !== undefined) {
    made.workdir = `${project.path}\\.worktrees\\${branch}`;
    made.worktree = { branch, base: "main", made_by_feresa: true };
    made.branch = branch;
  }
  return made;
}

// Placed in the order listed, as the sidebar first showed them: by their latest activity.
const sessions: Session[] = [
  session("issue-view", feresa, "Issue view for GitHub", "running", 0, "issue-12", true),
  session("typing-lag", feresa, "Typing lag under load", "needs_you", 4 * MINUTE, "perf-typing", true),
  session("worktree-cleanup", feresa, "Worktree cleanup on delete", "idle", HOUR, "issue-9"),
  session("toast", feresa, "Windows toast when done", "idle", 3 * HOUR, "notify"),
  session("resume", feresa, "Resume a killed agent", "failed", 2 * DAY, "issue-4"),
  session("snooze", canvasalert, "Snooze from the notification", "running", 25 * MINUTE, "snooze"),
  session("widget-date", canvasalert, "Widget shows wrong date", "idle", 5 * DAY, "fix-widget"),
  session("lock-after-sleep", lockbox, "Lock again after sleep", "idle", DAY),
].map((s, position) => ({ ...s, position }));

const threadStatus: Record<SessionStatus, Thread["status"]> = {
  idle: "idle",
  running: "running",
  needs_you: "needs_approval",
  failed: "failed",
};

function thread(s: Session, agent: Thread["agent"]): Thread {
  return {
    id: `${s.id}-${agent}`,
    session_id: s.id,
    agent,
    title: agent === "claude" ? "Claude Code" : "Codex",
    status: agent === "claude" ? threadStatus[s.status] : "idle",
    unread: false,
    created_ms: s.created_ms,
    updated_ms: s.updated_ms,
  };
}

const threads: Thread[] = sessions.flatMap((s) =>
  s.id === "issue-view" ? [thread(s, "claude"), thread(s, "codex")] : [thread(s, "claude")],
);

const snapshots: Record<string, ThreadSnapshot> = Object.fromEntries(
  threads.map((t) => [
    t.id,
    {
      thread: t,
      seq: 0,
      total_items: 0,
      first_index: 0,
      items: [],
      meta: { models: [], efforts: [], modes: [], slash_commands: [], rate_limits: [], mcp_servers: [] },
    },
  ]),
);

const visit = (minutes: number, title: string, url: string) => ({ title, url, visited_ms: now - minutes * MINUTE });

const browser = {
  history: [
    visit(4, "Kite Shop", "http://localhost:5173/checkout"),
    visit(26, "report.html", "file:///D:/Repos/kite-shop/docs/report.html"),
    visit(48, "kite-shop: pull requests", "https://github.com/you/kite-shop/pulls"),
    visit(75, "CSS grid layout", "https://developer.mozilla.org/en-US/docs/Web/CSS/grid"),
    visit(94, "Test cards", "https://docs.stripe.com/testing"),
    visit(119, "How to sew a delta kite", "https://youtube.com/watch?v=k1te"),
    visit(136, "Vite config", "https://vite.dev/config"),
    visit(151, "Colour sheet", "file:///D:/Repos/kite-shop/docs/colours.html"),
  ],
  bookmarks: [
    { title: "Colour sheet", url: "file:///D:/Repos/kite-shop/docs/colours.html", created_ms: now - 5 * DAY },
    { title: "Vite config", url: "https://vite.dev/config", created_ms: now - 4 * DAY },
    { title: "Test cards", url: "https://docs.stripe.com/testing", created_ms: now - 3 * DAY },
    { title: "CSS grid layout", url: "https://developer.mozilla.org/en-US/docs/Web/CSS/grid", created_ms: now - 2 * DAY },
    { title: "kite-shop: pull requests", url: "https://github.com/you/kite-shop/pulls", created_ms: now - DAY },
  ],
  downloads: [
    { name: "invoice-0412.pdf", minutes: 66, state: "done" as const },
    { name: "kite-sizes.csv", minutes: 104, state: "done" as const },
    { name: "fabric.png", minutes: 130, state: "cancelled" as const },
  ].map(({ name, minutes, state }) => ({
    id: name,
    url: `https://kites.example/${name}`,
    path: `D:\\Downloads\\${name}`,
    started_ms: now - minutes * MINUTE,
    state,
  })),
};

const GB = 1024 ** 3;
const load: Load = {
  cpu: 14,
  threads: 24,
  ram_used: 13.125 * GB,
  ram_total: 31.875 * GB,
  drives: [
    { letter: "C", free: 277 * GB, total: 476 * GB, low: false },
    { letter: "D", free: 535 * GB, total: 787 * GB, low: false },
  ],
  temp_drive: "C",
  cpu_high: false,
  ram_high: false,
};

export const fixtures = { projects: [feresa, canvasalert, lockbox], sessions, threads, snapshots, browser, load };

import { localIssues, onGithub } from "./issueFixtures";
import type { CheckLine } from "../protocol/CheckLine";
import type { DeviceCheckUp } from "../protocol/DeviceCheckUp";
import type { Item } from "../protocol/Item";
import type { ItemBody } from "../protocol/ItemBody";
import type { Load } from "../protocol/Load";
import type { ProgramLeft } from "../protocol/ProgramLeft";
import type { Programs } from "../protocol/Programs";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { SessionStatus } from "../protocol/SessionStatus";
import type { StepStatus } from "../protocol/StepStatus";
import type { Thread } from "../protocol/Thread";
import type { ThreadSnapshot } from "../protocol/ThreadSnapshot";
import type { ToolKind } from "../protocol/ToolKind";
import type { Trip } from "../protocol/Trip";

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
  github: { owner: "you", repo: "canvasalert" },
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

const RUNNING_CHAT = "snooze-claude";
const MB = 1024 ** 2;
const SECOND = 1_000;

snapshots[RUNNING_CHAT]!.meta.background_tasks = [
  { id: "t1", kind: "agent", name: "Review the change", detail: "code-reviewer", item_id: "call-review", started_ms: now - 130 * SECOND },
  { id: "t2", kind: "command", name: "Start the dev server", detail: "npm run dev", item_id: "call-dev", started_ms: now - 14 * MINUTE },
  { id: "t3", kind: "command", name: "Test what changed", detail: "cargo test -p feresa-core", item_id: "call-test", started_ms: now - 48 * SECOND },
];

const work = (id: string, body: ItemBody): Item => ({ id, parent_id: "call-review", at_ms: now - 100 * SECOND, body });
const looked = (id: string, kind: ToolKind, title: string, detail: string, status: StepStatus = "done"): Item =>
  work(id, { type: "tool_step", kind, title, detail, status, input: {} });

snapshots[RUNNING_CHAT]!.items = [
  { id: "ask", at_ms: now - 140 * SECOND, body: { type: "user_message", text: "Review what we have on this branch before it goes in.", images: [], mentions: [], queued: false } },
  { id: "call-review", at_ms: now - 130 * SECOND, body: { type: "subagent", label: "Review the change", prompt: "Review the diff on this branch. Look for bugs in how a snoozed issue comes back, and say which hold up.", status: "running", background: true, latest_step: "Running the snooze tests" } },
  work("r1", { type: "thinking", text: "The diff touches three files. I start with where the time is worked out, since two paths lead there.", streaming: false }),
  looked("r2", "command", "Ran", "git diff main...HEAD"),
  looked("r3", "read", "Read", "src/snooze/time.rs"),
  work("r4", { type: "assistant_text", text: "Both paths end in `wake_at`. I check whether it holds over a change of the clock:\n\n- one in spring, which skips an hour\n- one in autumn, which has it twice", streaming: false }),
  looked("r5", "search", "Searched for", "wake_at("),
  looked("r6", "command", "Ran", "cargo test snooze", "running"),
  { id: "going", at_ms: now - 90 * SECOND, body: { type: "assistant_text", text: "The review is under way. I test what changed while it runs.", streaming: false } },
];
snapshots[RUNNING_CHAT]!.total_items = snapshots[RUNNING_CHAT]!.items.length;

const inside = (pid: number, name: string, cpu: number, mb: number) => ({ id: String(pid), pid, name, cpu, ram: mb * MB });

const programs: Record<string, Programs> = {
  [RUNNING_CHAT]: {
    programs: [
      {
        id: "8120",
        pid: 8120,
        kind: "command",
        name: "Start the dev server",
        command: "npm run dev",
        title: "Start the dev server",
        item_id: "call-dev",
        started_ms: now - 14 * MINUTE,
        cpu: 3,
        ram: 412 * MB,
        inside: [inside(8133, "node vite", 2, 301), inside(8140, "esbuild --service=0.28.1 --ping", 1, 84), inside(8121, "node npm-cli.js run dev", 0, 27)],
      },
      {
        id: "9004",
        pid: 9004,
        kind: "background",
        name: "python -m http.server 8080",
        from: "Check the page",
        title: "Check the page",
        item_id: "call-page",
        started_ms: now - 31 * MINUTE,
        cpu: 0,
        ram: 22 * MB,
        inside: [inside(9004, "python -m http.server 8080", 0, 22)],
      },
      {
        id: "9310",
        pid: 9310,
        kind: "background",
        name: "adb logcat",
        from: "Watch the logs",
        title: "Watch the logs",
        started_ms: now - 64 * MINUTE,
        cpu: 1.2,
        ram: 38 * MB,
        inside: [inside(9310, "adb logcat", 1.2, 38)],
      },
      ...([[9410, "VCTIP", 61], [9422, "mspdbsrv -start -spawn", 12]] as const).map(([pid, name, mb]) => ({
        id: String(pid),
        pid,
        kind: "background" as const,
        name,
        from: "Build the app",
        title: "Build the app",
        started_ms: now - 6 * MINUTE,
        cpu: 0,
        ram: mb * MB,
        inside: [inside(pid, name, 0, mb)],
      })),
      {
        id: "9500",
        pid: 9500,
        kind: "command",
        name: "Test what changed",
        command: "cargo test -p feresa-core",
        title: "Test what changed",
        item_id: "call-test",
        started_ms: now - 48 * SECOND,
        cpu: 61.4,
        ram: 2150 * MB,
        inside: [inside(9533, "rustc --crate-name feresa_core --edition=2024", 44, 1430), inside(9540, "rustc --crate-name feresa_core --test", 17.4, 640), inside(9501, "cargo test -p feresa-core", 0, 62)],
      },
    ],
    unsure: [],
  },
};

const programsLeft: Record<string, ProgramLeft[]> = {
  "9310": [{ name: "adb logcat", pid: 9310, why: "Windows did not let Feresa end it: Access is denied." }],
};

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

const fine = (what: string, says: string): CheckLine => ({ what, state: "fine", says });

/** A PC that is ready, a laptop that is not, one that is off, and the Mac. */
export const checkUps: DeviceCheckUp[] = [
  {
    of: { type: "here" },
    reached: true,
    last: {
      checked_ms: Date.now(),
      lines: [
        fine("Claude Code", "2.1.355, signed in"),
        fine("GitHub CLI", "Signed in"),
        fine("Git", "2.49.0"),
        fine("Rust", "1.100.1"),
        fine("Disk", "178 GB free on C:, 305 GB free on D:"),
        fine("Sleep", "Never while plugged in"),
        fine("Feresa", "Newest, reaches Laptop"),
      ],
    },
  },
  {
    of: { type: "paired", device_id: "5f0c".repeat(16) },
    reached: true,
    last: {
      checked_ms: Date.now(),
      lines: [
        fine("Claude Code", "2.1.355, signed in"),
        { what: "GitHub CLI", state: "problem", says: "GitHub CLI is signed out", todo: "Sign in with", command: "gh auth login" },
        fine("Git", "2.49.0"),
        {
          what: "Rust",
          state: "problem",
          says: "Rust 1.92.0 is too old",
          todo: "Lockbox needs 1.96. Update it with",
          command: "rustup update",
        },
        { what: "Python", state: "unknown", says: "Python could not be checked", todo: "It took too long to answer." },
        {
          what: "Disk C:",
          state: "problem",
          says: "Only 9 GB free on C:",
          todo: "Free up some space. Under 12 GB, it takes no commands from other devices.",
        },
        fine("Sleep", "Kept awake by Feresa while plugged in"),
        fine("Feresa", "Newest, reached from here"),
      ],
    },
  },
  {
    of: { type: "paired", device_id: "a91e".repeat(16) },
    reached: false,
    last: { checked_ms: Date.now() - 86_400_000, lines: [fine("Git", "2.49.0"), fine("Disk", "210 GB free on C:")] },
  },
  {
    of: { type: "mac" },
    reached: true,
    last: {
      checked_ms: Date.now(),
      lines: [fine("Xcode", "27.2"), fine("Git", "2.54.0"), fine("Builds", "Set up"), fine("Disk", "194 GB free"), fine("Sleep", "Kept awake while it works")],
    },
  },
];

/** What the start settings of a project can pick from. */
export const startPicks = {
  defaultBranches: {
    feresa: {
      here: { branch: "main", remote: "GitHub", state: { type: "same" as const } },
      there: { branch: "main", remote: "GitHub", state: { type: "behind" as const, commits: 591 } },
    },
  },
  localFiles: {
    feresa: {
      files: [
        { path: ".env", bytes: 1_240, state: "newer" as const, there: "a1" },
        { path: "apps/desktop/.env.local", bytes: 420, state: "both" as const, there: "b2" },
        { path: "docs/ui/send-files.html", bytes: 48_200, state: "new" as const },
        { path: "fixtures/recorded-run.jsonl", bytes: 6_150_000, state: "new" as const },
        { path: "AuthKey.p8", bytes: 257, state: "not_compared" as const, key: "a key or certificate" },
      ],
      folders: ["node_modules", "target"],
      left_out: [],
      only_there: [],
    },
    lockbox: {
      files: [{ path: ".env", bytes: 310, state: "new" as const }],
      folders: [],
      left_out: [],
      only_there: [],
      missing_project: { bytes: 120_000_000, folder: "C:\\Work\\Lockbox" },
    },
  },
  commands: {
    feresa: [
      { name: "efficient", description: "Half the time and usage at the same quality, with hard limits (user)" },
      { name: "running-a-slice", description: "How one slice of work is planned, built and checked (project)" },
      { name: "ship", description: "Get a finished change into main and staged for the owner (project)" },
      { name: "code-review", description: "Review the current diff for bugs (user)" },
      { name: "usage-report", description: "Where the tokens of a piece of work went (user)" },
      { name: "compact", description: "Free up context by summarizing the conversation so far" },
    ],
  },
  untracked: {
    feresa: {
      "": [
        { name: "config", folder: true, copyable: false },
        { name: "node_modules", folder: true, copyable: true },
        { name: ".env", folder: false, copyable: true, size: 412 },
        { name: "CLAUDE.md", folder: false, copyable: true, size: 5120 },
      ],
      config: [{ name: "local.json", folder: false, copyable: true, size: 230 }],
    },
  },
};

const ssh = {
  hosts: ["vps", "backup-box", "media-box"],
  files: {
    "/etc/hostname": "vps\n",
    "/etc/nginx/nginx.conf": "worker_processes auto;\n",
    "/home/me/.bashrc": "export EDITOR=nano\n",
    "/home/me/apps/api/Cargo.toml": '[package]\nname = "api"\n',
    "/home/me/apps/api/src/main.rs": 'fn main() {\n    println!("up");\n}\n',
    "/home/me/apps/shop/docker-compose.yml": "services:\n  web:\n    image: node:24\n    ports:\n      - 8080:8080\n",
    "/home/me/apps/shop/package.json": '{\n  "name": "shop",\n  "type": "module"\n}\n',
    "/home/me/apps/shop/public/index.html": "<h1>Shop</h1>\n",
    "/home/me/apps/shop/server.js": 'import http from "node:http";\n\n// Behind nginx, which has the certificate.\nconst port = 8080;\nhttp.createServer((_, reply) => reply.end("ok")).listen(port);\n',
    "/home/me/backups/2026-12-23.tar.gz": "x",
    "/home/me/logs/access.log": '203.0.113.7 - - "GET / HTTP/1.1" 200\n'.repeat(4000),
    "/home/me/logs/error.log": "",
    "/home/me/notes.md": "# Notes\n\nThe backup runs at three.\n",
  } as Record<string, string>,
};

/** The files of every session's folder. */
export const sessionFiles = {
  files: [
    ".env.example",
    ".gitignore",
    "Cargo.toml",
    "README.md",
    "docs/keys.md",
    "docs/window.png",
    "src/github/client.rs",
    "src/github/issues.rs",
    "src/github/labels.rs",
    "ui/app.css",
    "ui/issues/IssueList.tsx",
    "ui/issues/filter.ts",
  ],
  ignored: [".env", "node_modules/solid-js/index.js", "target/debug/feresa.exe"],
  fileTexts: {
    ".env.example": "# Copy to .env\nGITHUB_TOKEN=\nREPORTS_KEY=\n",
    ".env": "# Only on this PC, never in git\nGITHUB_TOKEN=\nREPORTS_KEY=\nREPORTS_URL=http://localhost:4141\n",
    ".gitignore": "/target\nnode_modules\n.env\n",
    "Cargo.toml": '[package]\nname = "issues"\nversion = "0.1.0"\nedition = "2024"\n\n[dependencies]\nserde = { version = "1", features = ["derive"] }\n',
    "README.md": "# Issues\n\nShows the issues of a repository, read with `gh`. **Nothing** is kept: each list is read again when it opens, and a long line of text like this one goes on to the next row in place of running off the page, as prose is easier to read that way.\n\n- Labels\n- Filters\n",
    "docs/window.png": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAYAAADED76LAAAAGUlEQVR42mNkYPhfz0AEYBxVSF+FAP5FDvcfRYWgAAAAAElFTkSuQmCC",
    "target/debug/feresa.exe": "MZ\0\0",
    "src/github/client.rs":
      "use std::process::Command;\n\n/// The one place that knows how `gh` is started.\npub fn gh(args: &[&str]) -> Command {\n    let mut command = Command::new(\"gh\");\n    command.args(args).env(\"GH_PROMPT_DISABLED\", \"1\");\n    command\n}\n",
    "src/github/issues.rs":
      Array.from({ length: 40 }, (_, i) => `/// Page ${i + 1} of the list.\npub async fn page_${i + 1}(repo: &Repo) -> Result<Vec<Issue>> {\n    let out = gh(&["issue", "list", "--page", "${i + 1}"]).output().await?;\n    Ok(parse(&out.stdout)?)\n}\n`).join("\n"),
    "ui/issues/filter.ts":
      'import type { Issue } from "./types";\n\n/** The issues that carry every label picked. */\nexport function filterIssues(issues: Issue[], labels: Set<string>): Issue[] {\n  if (labels.size === 0) return issues;\n  return issues.filter((issue) => [...labels].every((label) => issue.labels.includes(label)));\n}\n\nexport const MOST = 30;\n',
  } as Record<string, string>,
};

/** What the fake core's Claudes keep failing on. */
const trips: Trip[] = [
  { id: "1", kind: "python_library", name: "Pillow", times: 51, chats: 29, since_ms: now - 12 * 24 * 60 * MINUTE, install: "python -m pip install --no-input Pillow" },
  { id: "2", kind: "not_bash", name: "pgrep", times: 9, chats: 6, since_ms: now - 8 * 24 * 60 * MINUTE, fix: { state: "working", session_id: "issue-view" } },
  { id: "3", kind: "path", name: "package.json", project: "Feresa", times: 53, chats: 4, since_ms: now - 5 * 24 * 60 * MINUTE, found_in: ["apps/desktop"] },
  { id: "4", kind: "program", name: "jq", times: 4, chats: 3, since_ms: now - 3 * 24 * 60 * MINUTE, install: "winget install --id jqlang.jq --exact" },
];

export const fixtures = { projects: [feresa, canvasalert, lockbox], github: onGithub, localIssues, sessions, threads, snapshots, browser, load, programs, programsLeft, ssh, trips, ...sessionFiles };

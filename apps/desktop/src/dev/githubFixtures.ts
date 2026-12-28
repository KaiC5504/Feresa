import type { FakeGithub } from "../client/fake";
import type { FileDiff } from "../protocol/FileDiff";
import type { GithubAround } from "../protocol/GithubAround";
import type { GithubIssue } from "../protocol/GithubIssue";
import type { GithubLabel } from "../protocol/GithubLabel";
import type { GithubMilestone } from "../protocol/GithubMilestone";
import type { GithubPull } from "../protocol/GithubPull";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { Thread } from "../protocol/Thread";
import type { ThreadSnapshot } from "../protocol/ThreadSnapshot";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const now = Date.now();

export const GH_OWNER = "KaiC5504";

const project = (id: string, name: string, repo?: string): Project => ({
  id,
  name,
  path: `D:\\Repos\\Apps\\${name}`,
  is_git: true,
  ...(repo === undefined ? {} : { github: { owner: GH_OWNER, repo } }),
  created_ms: now - 30 * DAY,
  position: 0,
  collapsed: false,
});

export const ghProjects: Project[] = [
  project("feresa", "Feresa", "Feresa"),
  project("kazumi", "Kazumi", "Kazumi"),
  project("notes", "Notes"),
];

const session = (id: string, title: string, branch: string, extra: Partial<Session> = {}): Session => ({
  id,
  project_id: "feresa",
  title,
  workdir: `D:\\Repos\\Apps\\Feresa\\.worktrees\\${branch}`,
  worktree: { branch, base: "main", made_by_feresa: true },
  branch,
  position: 0,
  pinned: false,
  archived: false,
  unread: false,
  status: "idle",
  created_ms: now - 2 * DAY,
  updated_ms: now - 2 * HOUR,
  ...extra,
});

const url = (kind: "issues" | "pull", n: number) => `https://github.com/${GH_OWNER}/Feresa/${kind}/${n}`;

export const ghSessions: Session[] = [
  session("scrollback", "Scrollback after update", "issue-58", {
    issue: { kind: "issue", number: 58, title: "Terminal loses its scrollback after a core update", url: url("issues", 58) },
  }),
  session("agent-helper", "Agent helper", "agent-helper", { status: "running", updated_ms: now }),
  session("file-chips", "File chips", "main", { worktree: undefined, workdir: "D:\\Repos\\Apps\\Feresa" }),
];

const threads: Thread[] = ghSessions.map((s) => ({
  id: `${s.id}-claude`,
  session_id: s.id,
  agent: "claude",
  title: "Claude Code",
  status: "idle",
  unread: false,
  created_ms: s.created_ms,
  updated_ms: s.updated_ms,
}));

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

const label = (name: string, color: string): GithubLabel => ({ name, color });
const bug = label("bug", "ff9592");
const terminal = label("terminal", "8e8e8e");
const ui = label("ui", "c2e4ff");
const core = label("core", "8e8e8e");

function summary(kind: "issue" | "pull", number: number, title: string, ago: number, extra: Partial<GithubSummary> = {}): GithubSummary {
  return {
    kind,
    number,
    title,
    state: "open",
    draft: false,
    author: GH_OWNER,
    created_ms: now - ago,
    updated_ms: now - ago,
    comments: 0,
    labels: [],
    url: url(kind === "issue" ? "issues" : "pull", number),
    ...extra,
  };
}

const issue58 = summary("issue", 58, "Terminal loses its scrollback after a core update", 2 * HOUR, {
  comments: 2,
  labels: [bug, terminal],
  session_id: "scrollback",
});

/** Enough open issues for a second page. */
const fillers = Array.from({ length: 40 }, (_, i) =>
  summary("issue", 50 - i - 6, `Smaller fix number ${i + 1}`, (i + 3) * DAY, { labels: i % 3 === 0 ? [ui] : [] }),
);

export const ghIssues: GithubSummary[] = [
  issue58,
  summary("issue", 57, "Show the PDF mark for dropped PDFs in sent messages", 5 * HOUR, { labels: [ui] }),
  summary("issue", 55, "Codex driver: approvals for file changes", DAY, { comments: 5 }),
  summary("issue", 54, "Ctrl+Tab should cycle tabs in the order they were used", DAY + HOUR, { comments: 1 }),
  summary("issue", 51, "Worktree names fall back to a date", 9 * DAY, { state: "completed", comments: 4 }),
  summary("issue", 50, "A second window for the same project", 12 * DAY, { state: "closed" }),
  ...fillers,
];

const pull59 = summary("pull", 59, "Fix #58: keep terminal scrollback through a swap", 3 * HOUR, {
  labels: [bug],
  checks: { state: "pending", passed: 2, failed: 0, pending: 1 },
  review: "changes_requested",
});

export const ghPulls: GithubSummary[] = [
  summary("pull", 60, "Agent helper: claude and shells outlive a core update", HOUR, {
    comments: 2,
    labels: [core],
    checks: { state: "success", passed: 3, failed: 0, pending: 0 },
  }),
  pull59,
  summary("pull", 52, "Remember the sidebar width", 6 * DAY, { state: "merged" }),
];

/** A text on GitHub: the signed-in account may edit its own, and delete it when it is a comment. */
const around = (url: string, author: string, extra: Partial<GithubAround> = {}): GithubAround => ({
  reactions: [],
  edited: false,
  can_react: true,
  can_edit: author === GH_OWNER,
  can_delete: author === GH_OWNER && url.includes("#"),
  url,
  ...extra,
});

const milestones: GithubMilestone[] = [
  { number: 1, title: "Version 1.0", done_percent: 60 },
  { number: 2, title: "iPhone app", done_percent: 85 },
];

const issueDetail: GithubIssue = {
  summary: issue58,
  markdown:
    "After an update that restarts the core, a terminal comes back empty.\n\n- [x] Reproduce it\n- [ ] Fix it and add a test\n\n```rust\nlet history = ring.snapshot(); // lost on swap\n```",
  around: around(issue58.url, GH_OWNER, {
    reactions: [
      { kind: "thumbs_up", count: 2, mine: false },
      { kind: "rocket", count: 2, mine: true },
    ],
  }),
  details: { milestone: milestones[0], locked: false, subscribed: true, can_manage: true },
  pinned: false,
  sub_issues: [
    { kind: "issue", number: 51, title: "Worktree names fall back to a date", url: url("issues", 51), state: "completed" },
    { kind: "issue", number: 57, title: "Show the PDF mark for dropped PDFs in sent messages", url: url("issues", 57), state: "open" },
    { kind: "issue", number: 7, title: "Resizing drops the scrollback of an alternate screen", url: "https://github.com/xtermjs/xterm.js/issues/7", state: "open" },
  ],
  body_html:
    '<p dir="auto">After an update that restarts the core, a terminal comes back empty.</p>' +
    '<ul class="contains-task-list"><li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" checked disabled> Reproduce it</li>' +
    '<li class="task-list-item"><input type="checkbox" class="task-list-item-checkbox" disabled> Fix it and add a test</li></ul>' +
    '<div class="highlight highlight-source-rust"><pre><span class="pl-k">let</span> history <span class="pl-c1">=</span> ring.<span class="pl-en">snapshot</span>(); <span class="pl-c">// lost on swap</span></pre></div>',
  assignees: [GH_OWNER],
  timeline: [
    { type: "event", kind: "labeled", actor: GH_OWNER, at_ms: now - 2 * HOUR + MINUTE, subject: "bug", color: "ff9592" },
    {
      type: "comment",
      id: "c1",
      author: "reviewer-bot",
      association: "CONTRIBUTOR",
      created_ms: now - HOUR,
      body_html: '<p dir="auto">Seen it too after <code>tools\\update.ps1</code>.</p>',
      markdown: "Seen it too after `tools\\update.ps1`.",
      around: around(`${issue58.url}#issuecomment-1`, "reviewer-bot", { reactions: [{ kind: "heart", count: 1, mine: false }] }),
    },
    { type: "event", kind: "assigned", actor: GH_OWNER, at_ms: now - 50 * MINUTE, subject: GH_OWNER },
    {
      type: "comment",
      id: "c2",
      author: GH_OWNER,
      association: "OWNER",
      created_ms: now - 30 * MINUTE,
      body_html: '<p dir="auto">The store keeps it; the new core does not read it back.</p>',
      markdown: "The store keeps it; the new core does not read it back.",
      around: around(`${issue58.url}#issuecomment-2`, GH_OWNER),
    },
  ],
  more_on_github: false,
  linked: [{ kind: "pull", number: 59, title: pull59.title, url: pull59.url }],
};

const pullDetail: GithubPull = {
  summary: pull59,
  markdown: "Fixes #58. The new core reads the scrollback from the store before it opens the terminals.",
  around: around(pull59.url, GH_OWNER),
  details: { locked: false, subscribed: true, can_manage: true },
  body_html: '<p dir="auto">Fixes #58. The new core reads the scrollback from the store before it opens the terminals.</p>',
  assignees: [GH_OWNER],
  timeline: [
    {
      type: "review",
      id: "r1",
      author: "reviewer-bot",
      state: "changes_requested",
      submitted_ms: now - 2 * HOUR,
      body_html: "",
      markdown: "",
      around: around(`${pull59.url}#pullrequestreview-1`, "reviewer-bot"),
      comments: [
        {
          id: "rc1",
          author: "reviewer-bot",
          path: "crates/core/src/terminals/pty.rs",
          line: 142,
          diff_hunk:
            "@@ -139,4 +139,5 @@ pub fn open(id: &TerminalId) -> Result<Terminal> {\n     let ring = Ring::new(SCROLLBACK);\n-    let history = ring.snapshot();\n+    let history = store.scrollback(&id).await?;\n+    ring.restore(history);",
          body_html:
            '<p dir="auto">If the store has no scrollback for this terminal, <code>?</code> turns it into an error and the terminal never opens.</p>',
          markdown: "If the store has no scrollback for this terminal, `?` turns it into an error and the terminal never opens.",
          around: around(`${pull59.url}#discussion_r1`, "reviewer-bot", { reactions: [{ kind: "eyes", count: 1, mine: true }] }),
          created_ms: now - 2 * HOUR,
        },
      ],
    },
    {
      type: "comment",
      id: "pc1",
      author: GH_OWNER,
      association: "OWNER",
      created_ms: now - 40 * MINUTE,
      body_html: "<p>Fixed in the last commit.</p>",
      markdown: "Fixed in the last commit.",
      around: around(`${pull59.url}#issuecomment-3`, GH_OWNER),
    },
  ],
  more_on_github: false,
  base: "main",
  head: "issue-58",
  additions: 83,
  deletions: 6,
  changed_files: 3,
  commits: [
    { sha: "a41c9e2d0f", headline: "Terminals read their scrollback from the store first", author: GH_OWNER, committed_ms: now - 3 * HOUR },
    { sha: "7be0d13aa1", headline: "Test: a clean update keeps the history", author: GH_OWNER, committed_ms: now - 2 * HOUR },
    { sha: "c09f6aa77b", headline: "An empty history opens the terminal as before", author: GH_OWNER, committed_ms: now - 40 * MINUTE },
  ],
  checks: [
    {
      name: "cargo test (windows-latest)",
      state: "success",
      started_ms: now - 30 * MINUTE,
      completed_ms: now - 30 * MINUTE + 252_000,
      url: "https://github.com/KaiC5504/Feresa/actions/runs/1/job/1",
    },
    {
      name: "clippy",
      state: "success",
      started_ms: now - 30 * MINUTE,
      completed_ms: now - 30 * MINUTE + 63_000,
      url: "https://github.com/KaiC5504/Feresa/actions/runs/1/job/2",
    },
    { name: "npm test", state: "pending", started_ms: now - 52_000, url: "https://github.com/KaiC5504/Feresa/actions/runs/1/job/3" },
  ],
};

/** Taller and wider than any window, so both ways of scrolling a diff show. */
const longTest = [
  "#[test]",
  "fn a_clean_update_keeps_the_history() {",
  ...Array.from({ length: 160 }, (_, i) => `    assert_eq!(history.line(${i}), "${`line ${i} `.repeat(i % 20 === 5 ? 50 : 3).trim()}");`),
  "}",
];

const pullFiles: FileDiff[] = [
  {
    path: "crates/core/src/terminals/pty.rs",
    change: "modified",
    added: 2,
    removed: 1,
    truncated: false,
    hunks: [
      {
        old_start: 139,
        old_lines: 4,
        new_start: 139,
        new_lines: 5,
        lines: [
          { kind: "context", text: "    let ring = Ring::new(SCROLLBACK);" },
          { kind: "del", text: "    let history = ring.snapshot();" },
          { kind: "add", text: "    let history = store.scrollback(&id).await?;" },
          { kind: "add", text: "    ring.restore(history);" },
          { kind: "context", text: "    Ok(Terminal { ring, pty })" },
        ],
      },
    ],
  },
  {
    path: "crates/core/tests/terminals.rs",
    change: "added",
    added: longTest.length,
    removed: 0,
    truncated: false,
    hunks: [
      {
        old_start: 0,
        old_lines: 0,
        new_start: 1,
        new_lines: longTest.length,
        lines: longTest.map((text) => ({ kind: "add", text })),
      },
    ],
  },
  { path: "docs/shots/terminal.png", change: "added", added: 0, removed: 0, truncated: false, hunks: [] },
];

export const ghFake: FakeGithub = {
  status: { state: "ready", login: GH_OWNER },
  meta: {
    labels: [bug, terminal, ui, core, label("keys", "8e8e8e")],
    assignees: [GH_OWNER, "reviewer-bot"],
    milestones,
    default_branch: "main",
    viewer: GH_OWNER,
  },
  pages: { issue: ghIssues, pull: ghPulls },
  issues: { 58: issueDetail },
  pulls: { 59: pullDetail },
  files: { 59: pullFiles },
  previews: {
    scrollback: {
      branch: "issue-58",
      base: "main",
      to_push: [
        { sha: "a41c9e2d0f", headline: "Terminals read their scrollback from the store first", author: GH_OWNER, committed_ms: now - 3 * HOUR },
        { sha: "7be0d13aa1", headline: "Test: a clean update keeps the history", author: GH_OWNER, committed_ms: now - 2 * HOUR },
      ],
      ahead: 2,
      uncommitted: 2,
      title: "Fix #58: Terminal loses its scrollback after a core update",
      body: "Fixes #58.",
    },
  },
};

/** A fake core whose projects are on GitHub, for the GitHub page in the dev page and its tests. */
export const githubFixtures = { projects: ghProjects, sessions: ghSessions, threads, snapshots, github: ghFake };

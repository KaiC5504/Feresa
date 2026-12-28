import type { FakeGithub } from "../client/fake";
import type { GithubIssue } from "../protocol/GithubIssue";
import type { GithubLabel } from "../protocol/GithubLabel";

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const now = Date.now();

const bug: GithubLabel = { name: "bug", color: "d73a4a" };
const enhancement: GithubLabel = { name: "enhancement", color: "a2eeef" };
const documentation: GithubLabel = { name: "documentation", color: "0075ca" };
const high: GithubLabel = { name: "priority: high", color: "b60205" };
const medium: GithubLabel = { name: "priority: medium", color: "d93f0b" };
const low: GithubLabel = { name: "priority: low", color: "fbca04" };
const rare: GithubLabel = { name: "rare", color: "8b949e" };

function kept(number: number, title: string, ago: number, labels: GithubLabel[], more: Partial<GithubIssue> & { author?: string; closed?: boolean } = {}): GithubIssue {
  const { author = "You", closed = false, ...rest } = more;
  const timeline = rest.timeline ?? [];
  return {
    summary: {
      kind: "issue",
      number,
      title,
      state: closed ? "completed" : "open",
      draft: false,
      author,
      created_ms: now - ago,
      updated_ms: now - ago,
      comments: timeline.filter((entry) => entry.type === "comment").length,
      labels,
      url: "",
    },
    body_html: "",
    markdown: "",
    assignees: [],
    more_on_github: false,
    linked: [],
    ...rest,
    timeline,
  };
}

/** Lockbox has no GitHub remote; CanvasAlert got one after its first issues. */
export const localIssues: Record<string, GithubIssue[]> = {
  lockbox: [
    kept(5, "Lock the vault when the PC goes to sleep", 2 * HOUR, [enhancement, medium]),
    kept(4, "Copying a password leaves it in the clipboard", 5 * HOUR, [bug, high], {
      author: "Claude",
      markdown:
        "**What happens**\n\nA copied password stays in the clipboard until something else is copied.\n\n**What should happen**\n\n- It is cleared after 30 seconds\n- Clipboard history never gets it\n\n```rust\nclipboard.set_text(password)?;\n```",
      timeline: [
        { type: "comment", id: "kept-1", author: "Claude", created_ms: now - 3 * HOUR, body_html: "", markdown: "Windows takes `ExcludeClipboardContentFromMonitorProcessing` for the history." },
        { type: "comment", id: "kept-2", author: "You", created_ms: now - 2 * HOUR, body_html: "", markdown: "Good, do both." },
      ],
    }),
    kept(3, "Write down how the vault file is laid out", 2 * DAY, [documentation, low, rare]),
    kept(2, "Search does not find entries with an accent", 4 * DAY, [bug], { closed: true }),
  ],
  canvasalert: [
    kept(3, "Mute one course's announcements", DAY, [enhancement]),
    kept(2, "The due date is an hour off after the clocks change", 3 * DAY, [bug, high]),
    kept(1, "Say in the README how to get a token", 6 * DAY, [documentation, low, rare]),
  ],
};

const posted = (number: number, title: string, ago: number, labels: GithubLabel[]): GithubIssue => {
  const issue = kept(number, title, ago, labels, { author: "you" });
  const { markdown: _, ...rest } = issue;
  return { ...rest, body_html: "<p>Seen on the phone and on the PC.</p>", summary: { ...issue.summary, url: `https://github.com/you/canvasalert/issues/${number}` } };
};
const issues = [
  posted(7, "A graded quiz sends its alert twice", 6 * HOUR, [bug, medium]),
  posted(3, "Group alerts of the same course", 9 * DAY, [enhancement]),
];

export const onGithub: FakeGithub = {
  status: { state: "ready", login: "you" },
  meta: { labels: [bug, enhancement, documentation, high, medium, low, rare], assignees: ["you"], default_branch: "main", viewer: "you" },
  pages: { issue: issues.map((issue) => issue.summary) },
  issues: Object.fromEntries(issues.map((issue) => [issue.summary.number, issue])),
};

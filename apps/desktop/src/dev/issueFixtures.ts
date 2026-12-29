import type { FakeGithub } from "../client/fake";
import { KEPT_AROUND, KEPT_DETAILS } from "../client/fakeLocalIssues";
import type { GithubAround } from "../protocol/GithubAround";
import type { GithubComment } from "../protocol/GithubComment";
import type { GithubIssue } from "../protocol/GithubIssue";
import type { GithubLabel } from "../protocol/GithubLabel";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubMilestone } from "../protocol/GithubMilestone";
import { outsideItems } from "./outsideFixtures";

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
    around: KEPT_AROUND,
    details: KEPT_DETAILS,
    pinned: false,
    sub_issues: [],
    assignees: [],
    more_on_github: false,
    linked: [],
    ...rest,
    timeline,
  };
}

const keptComment = (id: string, author: string, ago: number, markdown: string): { type: "comment" } & GithubComment => ({
  type: "comment",
  id,
  author,
  created_ms: now - ago,
  body_html: "",
  markdown,
  around: { ...KEPT_AROUND, can_delete: true },
});

/** Lockbox has no GitHub remote; CanvasAlert got one after its first issues. */
export const localIssues: Record<string, GithubIssue[]> = {
  lockbox: [
    kept(5, "Lock the vault when the PC goes to sleep", 2 * HOUR, [enhancement, medium]),
    kept(4, "Copying a password leaves it in the clipboard", 5 * HOUR, [bug, high], {
      author: "Claude",
      markdown:
        "**What happens**\n\nA copied password stays in the clipboard until something else is copied.\n\n**What should happen**\n\n- It is cleared after 30 seconds\n- Clipboard history never gets it\n\n```rust\nclipboard.set_text(password)?;\n```",
      timeline: [
        keptComment("kept-1", "Claude", 3 * HOUR, "Windows takes `ExcludeClipboardContentFromMonitorProcessing` for the history."),
        keptComment("kept-2", "You", 2 * HOUR, "Good, do both."),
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
  const text = "Seen on the phone and on the PC.";
  const issue = kept(number, title, ago, labels, { author: "you", markdown: text, body_html: `<p>${text}</p>` });
  const url = `https://github.com/you/canvasalert/issues/${number}`;
  return { ...issue, around: { ...KEPT_AROUND, can_react: true, url }, details: { ...KEPT_DETAILS, subscribed: true }, summary: { ...issue.summary, url } };
};
const milestones: GithubMilestone[] = [
  { number: 1, title: "Before the exams", done_percent: 60 },
  { number: 2, title: "On the phone", done_percent: 85 },
];
const linkTo = ({ summary }: GithubIssue): GithubLink => ({
  kind: "issue",
  number: summary.number,
  title: summary.title,
  url: summary.url,
  state: summary.state,
});
const said = (id: number, author: string, ago: number, markdown: string, more: Partial<GithubAround> = {}): { type: "comment" } & GithubComment => ({
  type: "comment",
  id: `c${id}`,
  author,
  association: author === "you" ? "OWNER" : "CONTRIBUTOR",
  created_ms: now - ago,
  body_html: `<p>${markdown}</p>`,
  markdown,
  around: {
    reactions: [],
    edited: false,
    can_react: true,
    can_edit: author === "you",
    can_delete: author === "you",
    url: `https://github.com/you/canvasalert/issues/7#issuecomment-${id}`,
    ...more,
  },
});

const under = [
  { ...posted(6, "Only the first alert of a quiz has a sound", 2 * DAY, [bug, low]), closed_as: "completed" as const },
  posted(5, "An alert says when its grade changed", 3 * DAY, [enhancement]),
];
under[0]!.summary.state = "completed";
const quiz = posted(7, "[BUG] A graded quiz sends its alert twice", 6 * HOUR, [bug, medium]);
const issues: GithubIssue[] = [
  {
    ...quiz,
    around: {
      ...quiz.around,
      reactions: [
        { kind: "thumbs_up", count: 2, mine: false },
        { kind: "rocket", count: 2, mine: true },
      ],
    },
    details: { ...quiz.details, milestone: milestones[0] },
    summary: { ...quiz.summary, comments: 2 },
    sub_issues: [
      ...under.map(linkTo),
      { kind: "issue", number: 412, title: "Grades arrive in two messages", url: "https://github.com/instructure/canvas-lms/issues/412", state: "open" },
    ],
    assignees: ["you"],
    timeline: [
      { type: "event", kind: "labeled", actor: "you", at_ms: now - 6 * HOUR, subject: "bug", color: "d73a4a" },
      said(1, "you", 5 * HOUR, "It happens only when the grade and the comment come together."),
      { type: "event", kind: "renamed", actor: "you", at_ms: now - 4 * HOUR, subject: "[BUG] A graded quiz sends its alert twice" },
      said(2, "mira-dev", HOUR, "The same here with an assignment.", { reactions: [{ kind: "heart", count: 1, mine: false }] }),
    ],
  },
  ...under.map((issue) => ({ ...issue, parent: linkTo(quiz) })),
  posted(3, "Group alerts of the same course", 9 * DAY, [enhancement]),
];

const outsiders = outsideItems("you", "https://github.com/you/canvasalert", 8);
issues.push(...outsiders.issues);

export const onGithub: FakeGithub = {
  status: { state: "ready", login: "you" },
  meta: { labels: [bug, enhancement, documentation, high, medium, low, rare], assignees: ["you", "mira-dev"], milestones, default_branch: "main", viewer: "you" },
  pages: { issue: issues.map((issue) => issue.summary), pull: outsiders.pulls.map((pull) => pull.summary) },
  issues: Object.fromEntries(issues.map((issue) => [issue.summary.number, issue])),
  pulls: Object.fromEntries(outsiders.pulls.map((pull) => [pull.summary.number, pull])),
};

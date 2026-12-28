import { applied, type GithubItem } from "../github/applied";
import type { GithubAround } from "../protocol/GithubAround";
import type { GithubChange } from "../protocol/GithubChange";
import type { GithubClosedAs } from "../protocol/GithubClosedAs";
import type { GithubComment } from "../protocol/GithubComment";
import type { GithubDetails } from "../protocol/GithubDetails";
import type { GithubIssue } from "../protocol/GithubIssue";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubMeta } from "../protocol/GithubMeta";
import type { GithubSummary } from "../protocol/GithubSummary";
import { RpcFailure } from "./connection";

const OWNER = "You";
/** What the owner may do with a text Feresa keeps itself. */
export const KEPT_AROUND: GithubAround = { reactions: [], edited: false, can_react: false, can_edit: true, can_delete: false };
const KEPT_COMMENT: GithubAround = { ...KEPT_AROUND, can_delete: true };
export const KEPT_DETAILS: GithubDetails = { locked: false, subscribed: false, can_manage: true };

function textsOf(item: GithubItem) {
  const texts: { id: string; markdown?: string }[] = [];
  for (const entry of item.timeline) {
    if (entry.type !== "event") texts.push(entry);
    if (entry.type === "review") texts.push(...entry.comments);
  }
  return texts;
}

/** Refuses what the core refuses: a comment that is gone, and an edit from a text that is another one by now. */
export function refuseChange(item: GithubItem, change: GithubChange) {
  const id = change.type === "edit_comment" || change.type === "delete_comment" || change.type === "reaction" ? change.id : undefined;
  const text: { markdown?: string } | undefined = id === undefined ? item : textsOf(item).find((one) => one.id === id);
  if (text === undefined) throw new RpcFailure("not_found", "This comment is gone.");
  const now = change.type === "title" ? item.summary.title : (text.markdown ?? "");
  if ((change.type === "title" || change.type === "body" || change.type === "edit_comment") && now !== change.was)
    throw new RpcFailure("conflict", "The text was changed meanwhile, so yours was not saved.");
}
const LABELS = [
  { name: "bug", color: "d73a4a" },
  { name: "performance", color: "f9a03f" },
  { name: "feature", color: "2da44e" },
  { name: "improvement", color: "a2eeef" },
  { name: "design", color: "e99ad0" },
  { name: "security", color: "8250df" },
  { name: "tests", color: "bfd4f2" },
  { name: "documentation", color: "0075ca" },
  { name: "question", color: "d876e3" },
  { name: "priority: high", color: "b60205" },
  { name: "priority: medium", color: "d93f0b" },
  { name: "priority: low", color: "fbca04" },
  { name: "rare", color: "8b949e" },
];

/** The issues the core keeps itself, per project; `changed` tells the window of one. */
export function createFakeLocalIssues(
  seed: Record<string, GithubIssue[]>,
  changed: (projectId: string, number: number) => void,
  newId: () => string,
) {
  const kept = structuredClone(seed);
  // A number is not given twice, though its issue was posted to GitHub since.
  const last = new Map<string, number>();
  const posted: { projectId: string; number: number; title: string; there: number }[] = [];
  const of = (projectId: string) => (kept[projectId] ??= []);
  const issue = (projectId: string, number: number): GithubIssue => {
    const found = of(projectId).find((it) => it.summary.number === number);
    if (found === undefined) throw new RpcFailure("not_found", `There is no issue #${number} on this PC.`);
    return found;
  };
  const change = (projectId: string, number: number, part: Partial<GithubIssue>, summary: Partial<GithubSummary> = {}) => {
    const now = issue(projectId, number);
    kept[projectId] = of(projectId).map((it) =>
      it === now ? { ...now, ...part, summary: { ...now.summary, updated_ms: Date.now(), ...summary } } : it,
    );
    changed(projectId, number);
  };
  return {
    summaries: (projectId: string) => of(projectId).map((it) => it.summary),
    issue,
    meta: (): GithubMeta => ({ labels: LABELS, assignees: [], milestones: [], default_branch: "", viewer: OWNER }),
    create(projectId: string, title: string, body: string, labels: string[]): GithubLink {
      const number = Math.max(last.get(projectId) ?? 0, ...of(projectId).map((it) => it.summary.number)) + 1;
      last.set(projectId, number);
      const now = Date.now();
      of(projectId).unshift({
        summary: {
          kind: "issue",
          number,
          title,
          state: "open",
          draft: false,
          author: OWNER,
          created_ms: now,
          updated_ms: now,
          comments: 0,
          labels: labels.map((name) => LABELS.find((label) => label.name === name) ?? { name, color: "ededed" }),
          url: "",
        },
        body_html: "",
        markdown: body,
        around: KEPT_AROUND,
        details: KEPT_DETAILS,
        pinned: false,
        sub_issues: [],
        assignees: [],
        timeline: [],
        more_on_github: false,
        linked: [],
      });
      changed(projectId, number);
      return { kind: "issue", number, title, url: "" };
    },
    comment(projectId: string, number: number, body: string): GithubComment {
      const comment = { id: newId(), author: OWNER, created_ms: Date.now(), body_html: "", markdown: body, around: KEPT_COMMENT };
      const { timeline, summary } = issue(projectId, number);
      change(projectId, number, { timeline: [...timeline, { type: "comment", ...comment }] }, { comments: summary.comments + 1 });
      return comment;
    },
    setOpen(projectId: string, number: number, open: boolean, as: GithubClosedAs = "completed", of?: number): GithubSummary {
      const { timeline } = issue(projectId, number);
      const other = of === undefined ? undefined : issue(projectId, of).summary;
      const event = {
        type: "event" as const,
        kind: open ? ("reopened" as const) : ("closed" as const),
        actor: OWNER,
        at_ms: Date.now(),
        ...(open || as === "completed" ? {} : { subject: as === "not_planned" ? "not planned" : `a duplicate of #${of} ${other?.title}` }),
      };
      change(
        projectId,
        number,
        {
          timeline: [...timeline, event],
          closed_as: open ? undefined : as,
          duplicate_of: open || other === undefined ? undefined : { kind: "issue", number: other.number, title: other.title, url: "", state: other.state },
        },
        { state: open ? "open" : as === "completed" ? "completed" : "closed" },
      );
      return issue(projectId, number).summary;
    },
    change(projectId: string, number: number, what: GithubChange) {
      const now = issue(projectId, number);
      refuseChange(now, what);
      const { summary, ...rest } = applied(now, what, { meta: { labels: LABELS, assignees: [], milestones: [], default_branch: "", viewer: OWNER } });
      change(projectId, number, rest, { title: summary.title, labels: summary.labels, comments: summary.comments });
    },
    /** The number on GitHub of an issue posted there. */
    postedAs: (projectId: string, number: number, title: string) =>
      posted.find((it) => it.projectId === projectId && it.number === number && it.title === title)?.there,
    remove(projectId: string, number: number, there: number) {
      posted.push({ projectId, number, title: issue(projectId, number).summary.title, there });
      last.set(projectId, Math.max(last.get(projectId) ?? 0, ...of(projectId).map((it) => it.summary.number)));
      kept[projectId] = of(projectId).filter((it) => it.summary.number !== number);
      changed(projectId, number);
    },
  };
}

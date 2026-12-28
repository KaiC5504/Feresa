import type { GithubComment } from "../protocol/GithubComment";
import type { GithubIssue } from "../protocol/GithubIssue";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubMeta } from "../protocol/GithubMeta";
import type { GithubSummary } from "../protocol/GithubSummary";
import { RpcFailure } from "./connection";

const OWNER = "You";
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
    meta: (): GithubMeta => ({ labels: LABELS, assignees: [], default_branch: "", viewer: OWNER }),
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
        assignees: [],
        timeline: [],
        more_on_github: false,
        linked: [],
      });
      changed(projectId, number);
      return { kind: "issue", number, title, url: "" };
    },
    comment(projectId: string, number: number, body: string): GithubComment {
      const comment = { id: newId(), author: OWNER, created_ms: Date.now(), body_html: "", markdown: body };
      const { timeline, summary } = issue(projectId, number);
      change(projectId, number, { timeline: [...timeline, { type: "comment", ...comment }] }, { comments: summary.comments + 1 });
      return comment;
    },
    setOpen(projectId: string, number: number, open: boolean): GithubSummary {
      const { timeline } = issue(projectId, number);
      const event = { type: "event" as const, kind: open ? ("reopened" as const) : ("closed" as const), actor: OWNER, at_ms: Date.now() };
      change(projectId, number, { timeline: [...timeline, event] }, { state: open ? "open" : "completed" });
      return issue(projectId, number).summary;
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

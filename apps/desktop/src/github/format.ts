import { count } from "../flows/losses";
import type { ChecksSummary } from "../protocol/ChecksSummary";
import type { GithubClosedAs } from "../protocol/GithubClosedAs";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { GhIconName } from "./icons";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** GitHub's own way of saying when: "3 hours ago", "yesterday", then a date. */
export function ago(ms: number, now: number): string {
  const gap = Math.max(0, now - ms);
  if (gap < MINUTE) return "just now";
  if (gap < HOUR) return `${count(Math.floor(gap / MINUTE), "minute")} ago`;
  if (gap < DAY) return `${count(Math.floor(gap / HOUR), "hour")} ago`;
  const days = Math.floor(gap / DAY);
  if (days === 1) return "yesterday";
  if (days < 30) return `${days} days ago`;
  return `on ${new Date(ms).toLocaleDateString("en-GB", { day: "numeric", month: "short", year: "numeric" })}`;
}

export function dayLabel(ms: number, now: number): string {
  const day = (t: number) => new Date(t).toDateString();
  if (day(ms) === day(now)) return "Today";
  if (day(ms) === day(now - DAY)) return "Yesterday";
  return new Date(ms).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric" });
}

export function duration(ms: number): string {
  const seconds = Math.max(0, Math.round(ms / 1000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ${String(seconds % 60).padStart(2, "0")}s`;
  return `${Math.floor(minutes / 60)}h ${String(minutes % 60).padStart(2, "0")}m`;
}

export const kindWords: Record<GithubKind, { one: string; many: string; path: string }> = {
  issue: { one: "issue", many: "Issues", path: "issues" },
  pull: { one: "pull request", many: "Pull requests", path: "pull" },
};

export type Tone = "open" | "done" | "closed";

/** The state's icon and colour, as GitHub shows them. */
export function stateMark(item: Pick<GithubSummary, "kind" | "state" | "draft">): { icon: GhIconName; tone: Tone } {
  if (item.kind === "issue") {
    if (item.state === "open") return { icon: "issue", tone: "open" };
    if (item.state === "completed") return { icon: "issueDone", tone: "done" };
    return { icon: "issueSkipped", tone: "closed" };
  }
  if (item.state === "merged") return { icon: "merged", tone: "done" };
  return { icon: "pr", tone: item.state === "open" && !item.draft ? "open" : "closed" };
}

export function stateWord(item: Pick<GithubSummary, "state" | "draft">): string {
  if (item.state === "open") return item.draft ? "Draft" : "Open";
  return item.state === "merged" ? "Merged" : "Closed";
}

/** The state in the head of an issue's page, which says why it is closed. */
export function closedMark(as: GithubClosedAs): { icon: GhIconName; tone: Tone; word: string } {
  if (as === "completed") return { icon: "issueDone", tone: "done", word: "Closed" };
  return { icon: "issueSkipped", tone: "closed", word: as === "duplicate" ? "Duplicate" : "Not planned" };
}

export function checksWords(checks: ChecksSummary): { text: string; tone: "run" | "fail" | "pass" } {
  const total = checks.passed + checks.failed + checks.pending;
  if (checks.pending > 0) return { text: `${count(checks.pending, "check")} running`, tone: "run" };
  if (checks.failed > 0) return { text: `${count(checks.failed, "check")} failed`, tone: "fail" };
  return { text: `${checks.passed} of ${count(total, "check")} passed`, tone: "pass" };
}

export const commentsWord = (n: number) => count(n, "comment");

export const BY_OUTSIDER = "Written by an outsider";
/** Why no session starts from an issue whose description agents cannot read. */
export const ALLOW_FIRST = `${BY_OUTSIDER}. Allow it on its page first`;

const associations: Record<string, string> = {
  OWNER: "Owner",
  MEMBER: "Member",
  COLLABORATOR: "Collaborator",
  CONTRIBUTOR: "Contributor",
  FIRST_TIME_CONTRIBUTOR: "First-time contributor",
  FIRST_TIMER: "First-time contributor",
};

export const associationWord = (association?: string) =>
  association === undefined ? undefined : associations[association.toUpperCase()];

import type { GithubAround } from "../protocol/GithubAround";
import type { GithubChange } from "../protocol/GithubChange";
import type { GithubIssue } from "../protocol/GithubIssue";
import type { GithubLabel } from "../protocol/GithubLabel";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubMeta } from "../protocol/GithubMeta";
import type { GithubPull } from "../protocol/GithubPull";
import type { GithubReactionKind } from "../protocol/GithubReactionKind";
import { sameRepository } from "./links";
import { CATEGORY_LABELS, LOW, PRIORITIES, RARE } from "./lists";
import { REACTIONS } from "./reactionKinds";

export type GithubItem = GithubIssue | GithubPull;

/** What a change can name that the item itself does not say. */
export type Known = { meta?: GithubMeta; issue?(number: number): GithubLink | undefined };

type Text = { body_html: string; markdown?: string; around: GithubAround };

/** The grey GitHub gives a label it makes itself. */
export const NEW_LABEL = "ededed";
const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
const has = (labels: GithubLabel[], name: string) => labels.some((label) => same(label.name, name));
const without = (labels: GithubLabel[], names: string[]) => labels.filter((label) => !names.some((name) => same(label.name, name)));

export const isCategory = (name: string) => CATEGORY_LABELS.some((category) => same(category, name));
/** GitHub's own label for a feature, which stands for a category without being one a title has. */
const SAYS_CATEGORY = [...CATEGORY_LABELS, "enhancement"];

const wordOf = (label: string) => (label === "documentation" ? "DOCS" : label.toUpperCase());

/** The category label of the word in brackets a title starts with, and the title after it. */
function split(title: string): { category: string; rest: string } | undefined {
  const [, word, rest] = /^\s*\[([^\]]*)\](.*)$/s.exec(title) ?? [];
  const category = word === undefined ? undefined : CATEGORY_LABELS.find((label) => same(wordOf(label), word.trim()));
  return category === undefined ? undefined : { category, rest: rest!.trim() };
}

/** The label of the category an issue's title starts with. */
export const categoryOf = (title: string) => split(title)?.category;

function titled(category: string, title: string): string {
  let rest = title.trim();
  for (let at = split(rest); at !== undefined; at = split(rest)) rest = at.rest;
  return rest === "" ? title : `[${wordOf(category)}] ${rest}`;
}

/** The labels with that of the title's category in place of any other category's, as the core sets them. */
function matching(title: string, labels: GithubLabel[], made: (name: string) => GithubLabel): GithubLabel[] {
  const category = categoryOf(title);
  if (category === undefined) return labels;
  return [labels.find((label) => same(label.name, category)) ?? made(category), ...without(labels, SAYS_CATEGORY)];
}

function ticked(title: string, labels: GithubLabel[], name: string, on: boolean, isIssue: boolean, made: (name: string) => GithubLabel) {
  if (isIssue && categoryOf(title) !== undefined && isCategory(name)) {
    const next = on ? titled(name.toLowerCase(), title) : title;
    return { title: next, labels: matching(next, labels, made) };
  }
  if (isIssue && categoryOf(title) !== undefined && SAYS_CATEGORY.some((category) => same(category, name))) return { title, labels: matching(title, labels, made) };
  const isPriority = PRIORITIES.some((priority) => same(priority, name));
  const put = (names: string[], ...drop: string[]) => ({ title, labels: [...without(labels, [...names, ...drop]), ...names.map(made)] });
  if (on && isPriority) return same(name, LOW) && has(labels, RARE) ? put([name, RARE], ...PRIORITIES) : put([name], ...PRIORITIES, RARE);
  if (on && same(name, RARE) && PRIORITIES.some((priority) => has(labels, priority))) return put([LOW, RARE], ...PRIORITIES);
  if (on) return has(labels, name) ? { title, labels } : put([name]);
  return { title, labels: without(labels, isPriority ? [name, RARE] : [name]) };
}

function reacted(around: GithubAround, kind: GithubReactionKind, on: boolean): GithubAround {
  const now = around.reactions.find((reaction) => reaction.kind === kind) ?? { kind, count: 0, mine: false };
  if (now.mine === on) return around;
  const next = { kind, count: now.count + (on ? 1 : -1), mine: on };
  const all = [...around.reactions.filter((reaction) => reaction.kind !== kind), ...(next.count > 0 ? [next] : [])];
  return { ...around, reactions: REACTIONS.flatMap((one) => all.filter((reaction) => reaction.kind === one.kind)) };
}

/** Without GitHub's rendering, which is of the old text. */
const rewritten = <T extends Text>(text: T, body: string): T => ({ ...text, markdown: body, body_html: "", around: { ...text.around, edited: true } });

/** The item with one of its comments, reviews or review comments changed. */
function withText<T extends GithubItem>(item: T, id: string, change: <U extends Text>(text: U) => U): T {
  return {
    ...item,
    timeline: item.timeline.map((entry) => {
      if (entry.type === "event") return entry;
      if (entry.id === id) return change(entry);
      if (entry.type !== "review" || !entry.comments.some((comment) => comment.id === id)) return entry;
      return { ...entry, comments: entry.comments.map((comment) => (comment.id === id ? change(comment) : comment)) };
    }),
  };
}

function withoutText<T extends GithubItem>(item: T, id: string): T {
  const timeline = item.timeline.flatMap((entry) => {
    if (entry.type === "event") return entry;
    if (entry.type === "comment") return entry.id === id ? [] : entry;
    return entry.comments.some((comment) => comment.id === id) ? { ...entry, comments: entry.comments.filter((comment) => comment.id !== id) } : entry;
  });
  const gone = item.timeline.length - timeline.length;
  return { ...item, timeline, summary: { ...item.summary, comments: item.summary.comments - gone } };
}

/**
 * The item as it will be once the core has made the change, by the core's own rules for labels
 * (`issue_rules.rs`). Making a change twice is the same as making it once.
 */
export function applied<T extends GithubItem>(item: T, change: GithubChange, known: Known = {}): T {
  const { summary } = item;
  const isIssue = summary.kind === "issue";
  const made = (name: string): GithubLabel =>
    summary.labels.find((label) => same(label.name, name)) ?? known.meta?.labels.find((label) => same(label.name, name)) ?? { name, color: NEW_LABEL };
  switch (change.type) {
    case "title": {
      const title = change.title.trim();
      return { ...item, summary: { ...summary, title, labels: isIssue ? matching(title, summary.labels, made) : summary.labels } };
    }
    case "label":
      return { ...item, summary: { ...summary, ...ticked(summary.title, summary.labels, change.name, change.on, isIssue, made) } };
    case "body":
      return rewritten(item, change.body);
    case "edit_comment":
      return withText(item, change.id, (text) => rewritten(text, change.body));
    case "delete_comment":
      return withoutText(item, change.id);
    case "assignee": {
      const others = item.assignees.filter((login) => login !== change.login);
      return { ...item, assignees: change.on ? (others.length < item.assignees.length ? item.assignees : [...others, change.login]) : others };
    }
    case "milestone":
      return { ...item, details: { ...item.details, milestone: known.meta?.milestones.find((milestone) => milestone.number === change.number) } };
    case "reaction": {
      const { id, kind, on } = change;
      const react = <U extends Text>(text: U): U => ({ ...text, around: reacted(text.around, kind, on) });
      return id === undefined ? react(item) : withText(item, id, react);
    }
    case "locked":
      return { ...item, details: { ...item.details, locked: change.on } };
    case "subscribed":
      return { ...item, details: { ...item.details, subscribed: change.on } };
    case "pinned":
      return { ...item, pinned: change.on };
    case "sub_issue": {
      if (!("sub_issues" in item)) return item;
      const isIt = (link: GithubLink) => link.number === change.number && sameRepository(link, summary);
      if (change.on && item.sub_issues.some(isIt)) return item;
      const added = change.on ? known.issue?.(change.number) : undefined;
      return { ...item, sub_issues: added === undefined ? item.sub_issues.filter((link) => !isIt(link)) : [...item.sub_issues, added] };
    }
  }
}

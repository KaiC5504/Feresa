import { describe, expect, it } from "vitest";
import { ghFake } from "../dev/githubFixtures";
import type { GithubChange } from "../protocol/GithubChange";
import type { GithubIssue } from "../protocol/GithubIssue";
import { applied, type Known } from "./applied";

const meta = {
  labels: ["bug", "documentation", "feature", "enhancement", "priority: high", "priority: medium", "priority: low", "rare", "ui"].map((name) => ({ name, color: "123456" })),
  assignees: ["a", "b"],
  milestones: [{ number: 4, title: "One", done_percent: 10 }],
  default_branch: "main",
  viewer: "a",
};
const known: Known = { meta, issue: (number) => ({ kind: "issue", number, title: `Issue ${number}`, url: `https://github.com/KaiC5504/Feresa/issues/${number}`, state: "open" }) };

const base = ghFake.issues![58]!;
const issue = (title: string, ...labels: string[]): GithubIssue => ({
  ...base,
  summary: { ...base.summary, title, labels: labels.map((name) => ({ name, color: "123456" })) },
});
const after = (item: GithubIssue, change: GithubChange) => {
  const { summary } = applied(item, change, known);
  return `${summary.title} | ${summary.labels.map((label) => label.name).join(", ")}`;
};
const tick = (name: string, on = true): GithubChange => ({ type: "label", name, on });

// The same cases as `a_ticked_label_keeps_to_the_rules` in the core's issue_rules.rs.
describe("labels on an issue", () => {
  it("one_priority_at_a_time_and_only_the_lowest_is_rare", () => {
    const low = issue("[FEATURE] A", "feature", "priority: low", "rare", "ui");
    expect(after(low, tick("priority: high"))).toBe("[FEATURE] A | feature, ui, priority: high");
    expect(after(low, tick("priority: low", false))).toBe("[FEATURE] A | feature, ui");
    expect(after(issue("[FEATURE] A", "feature", "priority: high"), tick("rare"))).toBe("[FEATURE] A | feature, priority: low, rare");
    expect(after(issue("A", "ui"), tick("rare"))).toBe("A | ui, rare");
    expect(after(issue("A", "priority: low", "rare"), tick("rare", false))).toBe("A | priority: low");
  });

  it("a_category_takes_the_title_with_it_and_cannot_be_taken_off", () => {
    const feature = issue("[FEATURE] A", "feature", "ui");
    expect(after(feature, tick("bug"))).toBe("[BUG] A | bug, ui");
    expect(after(feature, tick("documentation"))).toBe("[DOCS] A | documentation, ui");
    expect(after(feature, tick("feature", false))).toBe("[FEATURE] A | feature, ui");
    expect(after(issue("[docs] A", "documentation"), tick("bug"))).toBe("[BUG] A | bug");
    expect(after(issue("[BUG] A", "bug"), tick("enhancement"))).toBe("[BUG] A | bug");
  });

  it("is_an_ordinary_label_without_a_category_in_the_title_and_on_a_pull_request", () => {
    expect(after(issue("A", "feature"), tick("bug"))).toBe("A | feature, bug");
    expect(after(issue("[iPhone] A", "feature"), tick("feature", false))).toBe("[iPhone] A | ");
    const pull = ghFake.pulls![59]!;
    const titled = { ...pull, summary: { ...pull.summary, title: "[BUG] A" } };
    const changed = applied(titled, tick("feature"), known).summary;
    expect([changed.title, ...changed.labels.map((label) => label.name)]).toEqual(["[BUG] A", "bug", "feature"]);
  });

  it("a_new_title_brings_its_category_and_one_without_leaves_the_labels", () => {
    const bug = issue("[BUG] A", "bug", "enhancement", "ui");
    expect(after(bug, { type: "title", was: "[BUG] A", title: " [DOCS] B " })).toBe("[DOCS] B | documentation, ui");
    expect(after(bug, { type: "title", was: "[BUG] A", title: "B" })).toBe("B | bug, enhancement, ui");
  });
});

describe("the rest of an item", () => {
  it("a_reaction_counts_once_in_githubs_order_and_goes_with_its_last", () => {
    const kinds = (item: GithubIssue) => item.around.reactions.map((r) => `${r.kind} ${r.count}${r.mine ? " mine" : ""}`);
    const heart: GithubChange = { type: "reaction", kind: "heart", on: true };
    const once = applied(base, heart, known);
    expect(kinds(once)).toEqual(["thumbs_up 2", "heart 1 mine", "rocket 2 mine"]);
    expect(kinds(applied(once, heart, known))).toEqual(kinds(once));
    expect(kinds(applied(once, { ...heart, on: false }, known))).toEqual(kinds(base));
  });

  it("a_text_changed_here_shows_as_written_until_github_renders_it", () => {
    const edited = applied(base, { type: "edit_comment", id: "c2", was: "", body: "New" }, known).timeline.find((e) => e.type === "comment" && e.id === "c2");
    expect(edited).toMatchObject({ markdown: "New", body_html: "", around: { edited: true } });
    expect(applied(base, { type: "body", was: "", body: "New" }, known)).toMatchObject({ markdown: "New", body_html: "" });
  });

  it("a_deleted_comment_goes_from_the_timeline_and_the_count_once", () => {
    const gone: GithubChange = { type: "delete_comment", id: "c2" };
    const once = applied(base, gone, known);
    expect(once.timeline).toHaveLength(base.timeline.length - 1);
    expect(once.summary.comments).toBe(base.summary.comments - 1);
    expect(applied(once, gone, known).summary.comments).toBe(once.summary.comments);
  });

  it("a_review_comment_changes_inside_its_review", () => {
    const pull = applied(ghFake.pulls![59]!, { type: "reaction", id: "rc1", kind: "eyes", on: false }, known);
    const review = pull.timeline.find((entry) => entry.type === "review");
    expect(review?.type === "review" && review.comments[0]!.around.reactions).toEqual([]);
  });

  it("a_sub_issue_of_another_repository_stays_when_its_number_goes", () => {
    const numbers = (change: GithubChange) => applied(base, change, known).sub_issues.map((link) => link.number);
    expect(numbers({ type: "sub_issue", number: 7, on: false })).toEqual([51, 57, 7]);
    expect(numbers({ type: "sub_issue", number: 57, on: false })).toEqual([51, 7]);
    expect(numbers({ type: "sub_issue", number: 54, on: true })).toEqual([51, 57, 7, 54]);
  });

  it("the_milestone_is_one_of_the_projects_or_none", () => {
    expect(applied(base, { type: "milestone", number: 4 }, known).details.milestone?.title).toBe("One");
    expect(applied(base, { type: "milestone" }, known).details.milestone).toBeUndefined();
  });
});

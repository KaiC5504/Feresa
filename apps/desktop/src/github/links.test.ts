import { describe, expect, it } from "vitest";
import type { GithubLink } from "../protocol/GithubLink";
import type { Session } from "../protocol/Session";
import type { GithubSummary } from "../protocol/GithubSummary";
import { linkedSession } from "./GithubList";
import { githubItemOf, issuesOf, numbersWords, refOf, startText, startTextFor } from "./links";

const link = (kind: "issue" | "pull", number: number): GithubLink => ({
  kind,
  number,
  title: `Item ${number}`,
  url: `https://github.com/KaiC5504/Feresa/${kind === "issue" ? "issues" : "pull"}/${number}`,
});

const session = (links: Partial<Pick<Session, "issue" | "more_issues" | "pull">>): Session => ({
  id: "s1",
  project_id: "feresa",
  title: "Session",
  workdir: "D:\\Repos\\Apps\\Feresa",
  pinned: false,
  archived: false,
  status: "idle",
  unread: false,
  position: 0,
  created_ms: 0,
  updated_ms: 0,
  ...links,
});

describe("a session's issues", () => {
  it("issues_of_lists_the_first_then_the_rest", () => {
    expect(issuesOf(session({}))).toEqual([]);
    expect(issuesOf(session({ issue: link("issue", 58) }))).toEqual([link("issue", 58)]);
    expect(issuesOf(session({ issue: link("issue", 2), more_issues: [link("issue", 3), link("issue", 4)] }))).toEqual([
      link("issue", 2),
      link("issue", 3),
      link("issue", 4),
    ]);
    expect(issuesOf(session({ pull: link("pull", 59) }))).toEqual([]);
  });

  it("ref_of_names_the_first_and_counts_the_rest", () => {
    expect(refOf(session({}))).toBeUndefined();
    expect(refOf(session({ issue: link("issue", 58) }))).toBe("#58");
    expect(refOf(session({ issue: link("issue", 2), more_issues: [link("issue", 3), link("issue", 4)] }))).toBe("#2 +2");
    expect(refOf(session({ pull: link("pull", 59) }))).toBeUndefined();
    expect(refOf(session({ issue: link("issue", 58), pull: link("pull", 59) }))).toBe("#58");
  });

  it("linked_session_finds_any_of_a_sessions_issues", () => {
    const summary = { kind: "issue", number: 3 } as GithubSummary;
    const several = session({ issue: link("issue", 2), more_issues: [link("issue", 3)] });
    expect(linkedSession(summary, [several], "feresa")).toBe("s1");
    const archived = { ...several, id: "s0", archived: true };
    expect(linkedSession(summary, [archived], "feresa")).toBe("s0");
    expect(linkedSession(summary, [archived, several], "feresa")).toBe("s1");
    expect(linkedSession({ ...summary, session_id: "removed" }, [], "feresa")).toBeUndefined();
    expect(linkedSession({ kind: "pull", number: 3 } as GithubSummary, [several], "feresa")).toBeUndefined();
  });

  it("start_text_for_one_issue_is_the_start_pages", () => {
    expect(startTextFor([link("issue", 58)])).toBe(startText(link("issue", 58)));
  });

  it("start_text_for_several_lists_each_by_number", () => {
    expect(startTextFor([link("issue", 4), link("issue", 2), link("issue", 3)])).toBe(
      [
        "Work on issues #2, #3 and #4:",
        "#2: Item 2",
        "https://github.com/KaiC5504/Feresa/issues/2",
        "#3: Item 3",
        "https://github.com/KaiC5504/Feresa/issues/3",
        "#4: Item 4",
        "https://github.com/KaiC5504/Feresa/issues/4",
      ].join("\n"),
    );
    expect(numbersWords([2])).toBe("#2");
    expect(numbersWords([2, 3])).toBe("#2 and #3");
  });

  it("start_text_for_issues_on_this_pc_says_how_to_read_them_once", () => {
    const here = (number: number) => ({ ...link("issue", number), url: "" });
    const how = "It is kept only in Feresa: read it with read_local_issues.";
    expect(startText(here(3))).toBe(startText(link("issue", 3)).replace(link("issue", 3).url, how));
    expect(startTextFor([here(4), here(3)])).toBe(["Work on issues #3 and #4:", "#3: Item 3", "#4: Item 4", how].join("\n"));
  });

  it("github_item_of_reads_issue_and_pull_request_links", () => {
    expect(githubItemOf("https://github.com/KaiC5504/Feresa/pull/7")).toEqual({
      repo: "kaic5504/feresa",
      link: { kind: "pull", number: 7, title: "#7", url: "https://github.com/KaiC5504/Feresa/pull/7" },
    });
    expect(githubItemOf("https://github.com/KaiC5504/Feresa/pull/7/files#diff-1")?.link.number).toBe(7);
    expect(githubItemOf("https://www.github.com/a/b/issues/12#issuecomment-3")?.link).toMatchObject({ kind: "issue", number: 12 });
    expect(githubItemOf("https://github.com/KaiC5504/Feresa/pulls")).toBeUndefined();
    expect(githubItemOf("https://github.com/KaiC5504/Feresa/commit/abc")).toBeUndefined();
    expect(githubItemOf("https://gist.github.com/a/b/issues/1")).toBeUndefined();
    expect(githubItemOf("file:///github.com/a/b/issues/1")).toBeUndefined();
    expect(githubItemOf("not a link")).toBeUndefined();
  });
});

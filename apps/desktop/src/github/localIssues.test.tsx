import { cleanup, fireEvent, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { FakeConnection } from "../client/fake";
import { ghProjects, githubFixtures } from "../dev/githubFixtures";
import { localIssues } from "../dev/issueFixtures";
import type { GithubSummary } from "../protocol/GithubSummary";
import { linkedSession } from "./GithubList";
import { callsOf, renderPage, type Seed, settle } from "./testing";

beforeEach(() => localStorage.clear());
afterEach(() => cleanup());

const seed: Seed = { ...githubFixtures, localIssues: { notes: localIssues.lockbox!, feresa: localIssues.canvasalert! } };
const LEFT = "Issues only on this PC";
const shownNumbers = (list: HTMLElement) => [...list.querySelectorAll(".gh-mono")].map((mark) => mark.textContent);
const askedOfGithub = (conn: FakeConnection) => conn.calls.filter((c) => c.method.startsWith("github.")).map((c) => c.method);

describe("a project without a GitHub remote", () => {
  it("shows_its_own_issues_and_never_asks_whether_gh_is_there", async () => {
    const page = renderPage({
      seed: { ...seed, projects: ghProjects.filter((p) => p.github === undefined), github: { status: { state: "missing" } } },
    });
    const list = await page.findByRole("list", { name: "Issues" });
    expect(shownNumbers(list)).toEqual(["#5", "#4"]);
    fireEvent.click(page.getByRole("button", { name: "1 rare or waiting" }));
    expect(shownNumbers(page.getByRole("list", { name: "Rare or waiting" }))).toEqual(["#3"]);
    page.getByRole("heading", { name: "Issues" });
    page.getByText("Only on this PC");
    page.getByRole("button", { name: "New issue" });
    expect(page.queryByRole("group", { name: "Kind" })).toBeNull();
    await settle();
    expect(askedOfGithub(page.conn)).toEqual([]);
  });

  it("shows_issues_when_pull_requests_were_shown_last", async () => {
    const page = renderPage({ seed, view: { projectId: "notes", kind: "pull" } });
    expect(shownNumbers(await page.findByRole("list", { name: "Issues" }))).toEqual(["#5", "#4"]);
  });

  it("an_issue_opens_with_its_text_and_takes_a_comment_a_close_and_a_reopen", async () => {
    const page = renderPage({ seed, view: { projectId: "notes" } });
    fireEvent.click(await page.findByRole("button", { name: /Copying a password/ }));
    const body = await page.findByRole("article", { name: "Claude opened this" });
    expect(body.querySelector("strong")?.textContent).toBe("What happens");
    expect(page.queryByRole("button", { name: "GitHub" })).toBeNull();
    expect(page.queryByRole("button", { name: "Post to GitHub" })).toBeNull();

    fireEvent.input(page.getByRole("textbox", { name: "Comment" }), { target: { value: "Also on **lock**." } });
    fireEvent.click(page.getByRole("button", { name: "Comment" }));
    await settle();
    const mine = page.getAllByRole("article", { name: "You commented" });
    expect(mine).toHaveLength(2);
    expect(mine[1]!.querySelector("strong")?.textContent).toBe("lock");

    fireEvent.click(page.getByRole("button", { name: "Close issue" }));
    await settle();
    expect(page.container.querySelector(".gh-state")!.textContent).toBe("Closed");
    fireEvent.click(page.getByRole("button", { name: "Reopen issue" }));
    await settle();
    expect(page.container.querySelector(".gh-state")!.textContent).toBe("Open");
    expect(askedOfGithub(page.conn)).toEqual([]);
  });

  it("a_new_issue_is_kept_here_and_offers_nobody_to_assign", async () => {
    const page = renderPage({ seed, view: { projectId: "notes", form: "new_issue" } });
    fireEvent.input(await page.findByRole("textbox", { name: "Title" }), { target: { value: "Back up the vault" } });
    expect(page.queryByRole("group", { name: "Assignees" })).toBeNull();
    fireEvent.click(page.getByRole("button", { name: "Create issue" }));
    await page.findByRole("article", { name: "You opened this" });
    expect(page.state().github()?.open).toEqual({ kind: "issue", number: 6, local: true });
  });

  it("what_claude_changes_shows_by_itself", async () => {
    const page = renderPage({ seed, view: { projectId: "notes" } });
    const list = await page.findByRole("list", { name: "Issues" });
    await page.conn.request("local_issues.set_state", { project_id: "notes", kind: "issue", number: 4, open: false });
    await waitFor(() => expect(shownNumbers(list)).toEqual(["#5"]));
  });

  it("names_the_other_device_when_the_project_is_only_there", async () => {
    const page = renderPage({ seed, view: { projectId: "notes" }, onlyOn: (id) => (id === "notes" ? { name: "Laptop" } : undefined) });
    await page.findByText("Only on Laptop");
    fireEvent.click(page.getByRole("button", { name: "Notes" }));
    page.getByRole("menuitemradio", { name: /^Notes ?Only on Laptop$/ });
  });

  it("turns_into_the_github_page_when_it_gets_a_remote", async () => {
    const page = renderPage({ seed, view: { projectId: "notes" } });
    await page.findByText("Only on this PC");
    const notes = ghProjects.find((p) => p.id === "notes")!;
    page.conn.emit("project.changed", { ...notes, github: { owner: "KaiC5504", repo: "Notes" } });
    await page.findByRole("group", { name: "Kind" });
    page.getByRole("heading", { name: "GitHub" });
    expect(callsOf(page.conn, "github.status")).toHaveLength(1);
  });
});

describe("issues left on this PC by a project now on GitHub", () => {
  const strip = (page: ReturnType<typeof renderPage>) => page.findByRole("region", { name: LEFT });

  it("stay_folded_until_asked_for_and_open_as_their_own", async () => {
    const page = renderPage({ seed });
    const left = within(await strip(page));
    left.getByText("3 issues are only on this PC");
    expect(left.queryByRole("list")).toBeNull();
    fireEvent.click(left.getByRole("button", { name: "Show" }));
    expect(shownNumbers(left.getByRole("list"))).toEqual(["#3", "#2", "#1"]);
    fireEvent.click(left.getByRole("button", { name: /Mute one course/ }));
    await page.findByRole("heading", { name: /Mute one course/ });
    page.getByRole("button", { name: "Post to GitHub" });
  });

  it("are_not_shown_above_pull_requests", async () => {
    const page = renderPage({ seed });
    await strip(page);
    fireEvent.click(page.getByRole("button", { name: /^Pull requests/ }));
    expect(page.queryByRole("region", { name: LEFT })).toBeNull();
  });

  it("one_that_is_posted_moves_into_the_github_list", async () => {
    const page = renderPage({ seed });
    const left = within(await strip(page));
    fireEvent.click(left.getByRole("button", { name: "Show" }));
    fireEvent.click(left.getAllByRole("button", { name: "Post to GitHub" })[0]!);
    await left.findByText("2 issues are only on this PC");
    expect(callsOf(page.conn, "local_issues.post")).toEqual([{ project_id: "feresa", number: 3 }]);
    await within(page.getByRole("list", { name: "Issues" })).findByText("Mute one course's announcements");
  });

  it("post_all_goes_oldest_first_and_the_strip_leaves_with_the_last", async () => {
    const page = renderPage({ seed });
    fireEvent.click(within(await strip(page)).getByRole("button", { name: "Post all" }));
    await waitFor(() => expect(page.queryByRole("region", { name: LEFT })).toBeNull());
    expect(callsOf(page.conn, "local_issues.post").map((c) => c.number)).toEqual([1, 2, 3]);
  });

  it("post_all_stops_at_the_first_that_fails_and_says_why", async () => {
    const page = renderPage({ seed });
    const request = page.conn.request.bind(page.conn);
    const tried: number[] = [];
    page.conn.request = async (method, params) => {
      if (method === "local_issues.post") {
        const { number } = params as { number: number };
        tried.push(number);
        if (number === 2) throw new Error("gh timed out after 30 s.");
      }
      return request(method, params);
    };
    const left = within(await strip(page));
    fireEvent.click(left.getByRole("button", { name: "Post all" }));
    expect((await left.findByRole("alert")).textContent).toBe("gh timed out after 30 s.");
    left.getByText("2 issues are only on this PC");
    expect(tried).toEqual([1, 2]);
    expect(left.getByRole("button", { name: "Post all" })).toHaveProperty("disabled", false);
  });

  it("an_unsent_comment_holds_the_post_until_it_is_sent_or_cleared", async () => {
    const page = renderPage({ seed, view: { projectId: "feresa", open: { kind: "issue", number: 1, local: true } } });
    const box = await page.findByRole("textbox", { name: "Comment" });
    const post = page.getByRole("button", { name: "Post to GitHub" }) as HTMLButtonElement;
    expect(post.disabled).toBe(false);
    fireEvent.input(box, { target: { value: "Not sent yet" } });
    expect(post.disabled).toBe(true);
    expect(post.title).toBe("Send or clear your comment first");
    fireEvent.input(box, { target: { value: "" } });
    expect(post.disabled).toBe(false);
    expect(post.title).toBe("");
    fireEvent.click(post);
    expect((page.getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement).readOnly).toBe(true);
    await page.findByRole("button", { name: "GitHub" });
  });

  it("an_open_one_that_is_posted_gives_way_to_the_one_on_github", async () => {
    const page = renderPage({ seed, view: { projectId: "feresa", open: { kind: "issue", number: 1, local: true } } });
    fireEvent.click(await page.findByRole("button", { name: "Post to GitHub" }));
    await page.findByRole("button", { name: "GitHub" });
    expect(page.state().github()?.open?.local).toBeUndefined();
    page.getByRole("heading", { name: /Say in the README/ });
  });
});

it("a_number_on_this_pc_and_the_same_on_github_are_two_issues", () => {
  const here = localIssues.canvasalert![0]!.summary;
  const there: GithubSummary = { ...here, url: `https://github.com/KaiC5504/Feresa/issues/${here.number}` };
  const session = {
    ...githubFixtures.sessions[0]!,
    issue: { kind: "issue" as const, number: here.number, title: here.title, url: "" },
  };
  expect(linkedSession(here, [session], session.project_id)).toBe(session.id);
  expect(linkedSession(there, [session], session.project_id)).toBeUndefined();
  // Another device numbers its own, so a session that came from there can name another #3.
  expect(linkedSession({ ...here, title: "This PC's own" }, [session], session.project_id)).toBeUndefined();
});

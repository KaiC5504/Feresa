import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { KEPT_AROUND, KEPT_DETAILS } from "../client/fakeLocalIssues";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubPull } from "../protocol/GithubPull";
import type { Project } from "../protocol/Project";
import { type Start, StartPage, WORKTREE_KEY } from "./StartPage";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const feresa: Project = {
  id: "feresa",
  name: "Feresa",
  path: "D:\\Repos\\Apps\\Feresa",
  is_git: true,
  github: { owner: "KaiC5504", repo: "Feresa" },
  created_ms: 0,
  position: 0,
  collapsed: false,
};

const issue: GithubLink = {
  kind: "issue",
  number: 58,
  title: "Terminal loses its scrollback after a core update",
  url: "https://github.com/KaiC5504/Feresa/issues/58",
};

const pullLink: GithubLink = {
  kind: "pull",
  number: 59,
  title: "Fix #58: keep terminal scrollback through a swap",
  url: "https://github.com/KaiC5504/Feresa/pull/59",
};

const pull = (head: string, head_owner?: string): GithubPull => ({
  summary: {
    kind: "pull",
    number: 59,
    title: pullLink.title,
    state: "open",
    draft: false,
    author: "KaiC5504",
    created_ms: 0,
    updated_ms: 0,
    comments: 0,
    labels: [],
    url: pullLink.url,
  },
  body_html: "",
  around: KEPT_AROUND,
  details: KEPT_DETAILS,
  assignees: [],
  timeline: [],
  more_on_github: false,
  base: "main",
  head,
  ...(head_owner === undefined ? {} : { head_owner }),
  additions: 0,
  deletions: 0,
  changed_files: 0,
  commits: [],
  checks: [],
});

function show(from: GithubLink, pulls: Record<number, GithubPull> = {}, skills: string[] = [], project = feresa) {
  const commands = { feresa: skills.map((name) => ({ name, description: "" })) };
  const conn = createFakeConnection({ projects: [project], sessions: [], threads: [], snapshots: {}, github: { pulls }, commands });
  const started: Start[] = [];
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <StartPage project={project} from={from} onStart={async (start) => void started.push(start)} onLeave={() => {}} />
    </ConnectionContext.Provider>
  ));
  const box = () => view.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement;
  return { conn, view, started, box };
}

describe("the start page from GitHub", () => {
  it("start_page_from_issue_prefills_and_locks_worktree", async () => {
    // The owner's usual pick is no worktree; a session from an issue has one all the same.
    localStorage.setItem(WORKTREE_KEY, "false");
    const { view, started, box } = show(issue);
    view.getByRole("heading", { name: "New session" });
    view.getByText("From issue #58 · Terminal loses its scrollback after a core update");
    expect(box().value).toBe(
      "Work on issue #58: Terminal loses its scrollback after a core update\nhttps://github.com/KaiC5504/Feresa/issues/58",
    );
    const worktree = view.getByRole("button", { name: "Worktree · issue-58" });
    expect(worktree.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(worktree);
    expect(worktree.getAttribute("aria-pressed")).toBe("true");
    expect(localStorage.getItem(WORKTREE_KEY)).toBe("false");

    fireEvent.keyDown(box(), { key: "Enter" });
    await settle();
    expect(started).toHaveLength(1);
    expect(started[0]).toMatchObject({
      worktree: true,
      from: issue,
      text: "Work on issue #58: Terminal loses its scrollback after a core update\nhttps://github.com/KaiC5504/Feresa/issues/58",
    });
    // The plain start page keeps its own draft.
    expect(localStorage.getItem("feresa.newSession.draft.feresa")).toBeNull();
  });

  it("an_issue_of_a_folder_without_git_starts_in_the_folder_itself", async () => {
    const folder = { ...feresa, is_git: false, github: undefined };
    const { view, started, box } = show({ ...issue, url: "" }, {}, [], folder);
    expect(box().value).toContain("It is kept only in Feresa: read it with read_local_issues.");
    expect(view.queryByRole("button", { name: /^Worktree/ })).toBeNull();
    fireEvent.keyDown(box(), { key: "Enter" });
    await settle();
    expect(started).toHaveLength(1);
    expect(started[0]!.worktree).toBe(false);
  });

  it("start_page_from_issue_opens_with_the_efficient_skill_where_there_is_one", async () => {
    const plain = "Work on issue #58: Terminal loses its scrollback after a core update\nhttps://github.com/KaiC5504/Feresa/issues/58";
    const { started, box } = show(issue, {}, ["efficient"]);
    await settle();
    expect(box().value).toBe(`/efficient ${plain}`);
    fireEvent.keyDown(box(), { key: "Enter" });
    await settle();
    expect(started[0]).toMatchObject({ text: `/efficient ${plain}` });
  });

  it("an_untouched_message_follows_the_skill_as_it_is_changed", async () => {
    const plain = "Work on issue #58: Terminal loses its scrollback after a core update\nhttps://github.com/KaiC5504/Feresa/issues/58";
    const { conn, view, box } = show(issue, {}, ["efficient", "running-a-slice"]);
    await settle();
    expect(box().value).toBe(`/efficient ${plain}`);
    await conn.request("project.set_start_settings", { project_id: "feresa", skill: "running-a-slice", files: [] });
    view.unmount();
    // The draft is kept as the page goes, and the page opened next follows the new skill.
    const [saved, setSaved] = createSignal(0);
    const next = render(() => (
      <ConnectionContext.Provider value={conn}>
        <StartPage project={feresa} from={issue} settingsSaved={saved()} onStart={() => {}} onLeave={() => {}} />
      </ConnectionContext.Provider>
    ));
    const message = () => (next.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement).value;
    await settle();
    expect(message()).toBe(`/running-a-slice ${plain}`);
    // Saved while the page is open.
    await conn.request("project.set_start_settings", { project_id: "feresa", files: [] });
    setSaved(1);
    await settle();
    expect(message()).toBe(plain);
  });

  it("the_skill_leaves_a_changed_draft_and_a_pull_request_alone", async () => {
    const edited = show(issue, {}, ["efficient"]);
    fireEvent.input(edited.box(), { target: { value: "Only look into it" } });
    await settle();
    expect(edited.box().value).toBe("Only look into it");
    cleanup();
    const fromPull = show(pullLink, { 59: pull("keep-scrollback") }, ["efficient"]);
    await settle();
    expect(fromPull.box().value).toMatch(/^Work on pull request #59/);
  });

  it("start_page_from_pull_names_the_pull_request", async () => {
    const { view, started, box, conn } = show(pullLink, { 59: pull("keep-scrollback") });
    view.getByText("From pull request #59 · Fix #58: keep terminal scrollback through a swap");
    expect(box().value).toBe(
      "Work on pull request #59: Fix #58: keep terminal scrollback through a swap\nhttps://github.com/KaiC5504/Feresa/pull/59",
    );
    // The branch is the pull request's head, once GitHub says what it is.
    await settle();
    expect(conn.calls.filter((c) => c.method === "github.pull").map((c) => c.params)).toEqual([
      { project_id: "feresa", number: 59 },
    ]);
    view.getByRole("button", { name: "Worktree · keep-scrollback" });

    fireEvent.keyDown(box(), { key: "Enter" });
    await settle();
    expect(started[0]).toMatchObject({ worktree: true, from: pullLink });
    cleanup();

    // A head in a fork is fetched into pr-n.
    const fork = show(pullLink, { 59: pull("main", "someone") });
    await settle();
    fork.view.getByRole("button", { name: "Worktree · pr-59" });
  });
});

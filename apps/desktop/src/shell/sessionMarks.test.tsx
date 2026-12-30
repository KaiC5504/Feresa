import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal, Show } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { KEPT_AROUND, KEPT_DETAILS } from "../client/fakeLocalIssues";
import { Menu, type MenuEntry, type Point } from "../flows/Menu";
import type { Changes } from "../protocol/Changes";
import type { CheckState } from "../protocol/CheckState";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Session } from "../protocol/Session";
import type { Thread } from "../protocol/Thread";
import { summariesFor } from "../panel/summaries";
import { SessionMarks } from "./SessionMarks";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const called = (conn: FakeConnection, method: string) => conn.calls.filter((c) => c.method === method);

const issueLink: GithubLink = {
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

const summary = (link: GithubLink, extra: Partial<GithubSummary> = {}): GithubSummary => ({
  kind: link.kind,
  number: link.number,
  title: link.title,
  state: "open",
  draft: false,
  author: "KaiC5504",
  created_ms: 0,
  updated_ms: 0,
  comments: 3,
  labels: [],
  url: link.url,
  ...extra,
});

const session = (extra: Partial<Session> = {}): Session => ({
  id: "s1",
  project_id: "feresa",
  title: "Scrollback after update",
  workdir: "D:\\Repos\\Apps\\Feresa-worktrees\\issue-58",
  worktree: { branch: "issue-58", base: "main", made_by_feresa: true },
  branch: "issue-58",
  position: 0,
  pinned: false,
  archived: false,
  status: "idle",
  unread: false,
  created_ms: 0,
  updated_ms: 0,
  ...extra,
});

const changes: Changes = {
  is_git: true,
  base: "main",
  files: [{ path: "crates/core/src/terminals/pty.rs", change: "modified", added: 12, removed: 3, binary: false, uncommitted: false }],
};

/** The marks as the app has them at the end of the tab row, with whatever each one does left out unless given. */
function Marks(props: { session: Session; keptOn?: string; onOpen?(link: GithubLink): void; onReview?(): void; onMenu?(at: Point, entries: MenuEntry[]): void }) {
  return (
    <SessionMarks
      session={props.session}
      keptOn={props.keptOn}
      onOpen={(link) => props.onOpen?.(link)}
      onReview={() => props.onReview?.()}
      onMenu={(at, entries) => props.onMenu?.(at, entries)}
    />
  );
}

const show = (conn: FakeConnection, shown: () => Session, more: Omit<Parameters<typeof Marks>[0], "session"> = {}) =>
  render(() => (
    <ConnectionContext.Provider value={conn}>
      <Marks session={shown()} {...more} />
    </ConnectionContext.Provider>
  ));

const checksAre = (state: CheckState) => ({ checks: { state, passed: 0, failed: 0, pending: state === "pending" ? 1 : 0 } });

/** Keeps `seen` as the window's last look at them, `minutes` ago. */
const keep = (minutes: number, ...seen: GithubSummary[]) =>
  localStorage.setItem(
    "feresa.github.summaries",
    JSON.stringify(seen.map((s) => [`feresa/${s.kind}/${s.number}`, { summary: s, at: Date.now() - minutes * 60_000 }])),
  );

function connect(issues: GithubSummary[] = [summary(issueLink)], pulls: GithubSummary[] = [], kept: GithubSummary[] = []) {
  return createFakeConnection({
    projects: [],
    sessions: [],
    threads: [],
    snapshots: {},
    changes: { s1: changes },
    github: { pages: { issue: issues, pull: pulls } },
    localIssues: {
      feresa: kept.map((s) => ({
        summary: s,
        body_html: "",
        markdown: "",
        around: KEPT_AROUND,
        details: KEPT_DETAILS,
        pinned: false,
        sub_issues: [],
        assignees: [],
        timeline: [],
        more_on_github: false,
        linked: [],
      })),
    },
  });
}

describe("the session's marks in the tab row", () => {
  it("an_issue_is_its_mark_and_number_and_a_click_opens_it", async () => {
    const conn = connect();
    const onOpen = vi.fn();
    const view = show(conn, () => session({ issue: issueLink }), { onOpen });
    // The link's own title is said before GitHub answers, with a grey mark.
    const mark = view.getByRole("button", { name: `Issue #58: ${issueLink.title}` });
    expect(mark.textContent).toBe("#58");
    expect(mark.querySelector(".issue-mark-draft")).not.toBeNull();
    await settle();
    expect(mark.getAttribute("aria-label")).toBe(`Issue #58: ${issueLink.title}, Open`);
    expect(mark.querySelector(".issue-mark-open")).not.toBeNull();
    expect(called(conn, "github.summary").map((c) => c.params)).toEqual([{ project_id: "feresa", kind: "issue", number: 58 }]);
    fireEvent.click(mark);
    expect(onOpen).toHaveBeenCalledWith(issueLink);
  });

  it("an_issue_on_this_pc_is_not_the_one_on_github_with_its_number", async () => {
    keep(0, summary(issueLink));
    const conn = connect();
    const view = show(conn, () => session({ issue: { ...issueLink, title: "Kept here", url: "" } }));
    view.getByRole("button", { name: "Issue #58: Kept here" });
    await settle();
    expect(called(conn, "local_issues.summary").map((c) => c.params)).toEqual([{ project_id: "feresa", kind: "issue", number: 58 }]);
    expect(called(conn, "github.summary")).toEqual([]);
  });

  const here: GithubLink = { ...issueLink, title: "Kept here", url: "" };

  it("an_issue_feresa_keeps_shows_its_state_and_opens", async () => {
    const onOpen = vi.fn();
    const view = show(connect([], [], [summary(here)]), () => session({ issue: here }), { onOpen });
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Issue #58: Kept here, Open" }));
    expect(onOpen).toHaveBeenCalledWith(here);
  });

  it("an_issue_left_on_another_device_is_not_this_pcs_with_its_number", async () => {
    const onOpen = vi.fn();
    const conn = connect([], [], [summary(here, { title: "This PC's own", state: "completed" })]);
    const view = show(conn, () => session({ issue: here }), { onOpen });
    await settle();
    const mark = view.getByRole("button", { name: "Issue #58: Kept here, Kept on another device" });
    expect(mark.title).toBe("Kept here · Kept on another device");
    fireEvent.click(mark);
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("an_issue_of_a_session_on_another_device_names_the_device_and_stays_shut", async () => {
    const onOpen = vi.fn();
    const view = show(connect([], [], [summary(here)]), () => session({ issue: here }), { onOpen, keptOn: "Laptop" });
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Issue #58: Kept here, Open, Kept on Laptop" }));
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("several_issues_are_one_mark_with_a_list", async () => {
    const more = (number: number): GithubLink => ({
      kind: "issue",
      number,
      title: `Issue ${number}`,
      url: `https://github.com/KaiC5504/Feresa/issues/${number}`,
    });
    const conn = connect([summary(issueLink, { state: "completed" }), summary(more(60)), summary(more(61), { state: "completed" })], [summary(pullLink)]);
    const onOpen = vi.fn();
    const [menu, setMenu] = createSignal<MenuEntry[]>();
    const linked = session({ issue: issueLink, more_issues: [more(60), more(61)], pull: pullLink });
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <Marks session={linked} onOpen={onOpen} onMenu={(_, entries) => setMenu(entries)} />
        <Show when={menu()}>{(entries) => <Menu at={{ x: 0, y: 0 }} label="Issues" entries={entries()} onClose={() => setMenu()} />}</Show>
      </ConnectionContext.Provider>
    ));
    await settle();
    expect(view.getAllByRole("button").map((button) => button.textContent)).toEqual(["3", "#59"]);
    const mark = view.getByRole("button", { name: "3 issues" });
    // One of the three is still open.
    expect(mark.querySelector(".issue-mark-open")).not.toBeNull();
    fireEvent.click(mark);
    const list = within(view.getByRole("menu", { name: "Issues" }));
    expect(list.getAllByRole("menuitem").map((row) => row.textContent)).toEqual([`${issueLink.title}#58`, "Issue 60#60", "Issue 61#61"]);
    expect(list.getAllByRole("img").map((state) => state.getAttribute("aria-label"))).toEqual(["Closed", "Open", "Closed"]);
    fireEvent.click(list.getByRole("menuitem", { name: /Issue 61/ }));
    expect(onOpen).toHaveBeenCalledWith(more(61));
  });

  it("turns_are_counted_once_and_only_for_issues_or_a_pull_request", async () => {
    const conn = connect([summary(issueLink)], [summary(pullLink)]);
    const [shown, setShown] = createSignal(session());
    show(conn, shown);
    await settle();
    expect(called(conn, "thread.list")).toHaveLength(0);
    setShown(session({ issue: issueLink, pull: pullLink }));
    await settle();
    expect(called(conn, "thread.list")).toHaveLength(1);
    setShown(session({ issue: issueLink, pull: pullLink, status: "running" }));
    await settle();
    expect(called(conn, "thread.list")).toHaveLength(1);
  });

  it("a_pull_request_takes_the_place_of_the_changes", async () => {
    const conn = connect([], [summary(pullLink)]);
    const onOpen = vi.fn();
    const onReview = vi.fn();
    const [shown, setShown] = createSignal<Session>(session());
    const view = show(conn, shown, { onOpen, onReview });
    await settle();
    expect(view.getAllByRole("button")).toHaveLength(1);
    fireEvent.click(view.getByRole("button", { name: "Review changes, +12 −3" }));
    expect(onReview).toHaveBeenCalledTimes(1);

    setShown(session({ pull: { ...pullLink, state: "open" } }));
    await settle();
    expect(view.getAllByRole("button").map((button) => button.textContent)).toEqual(["#59"]);
    fireEvent.click(view.getByRole("button", { name: `Pull request #59: ${pullLink.title}, Open` }));
    expect(onOpen).toHaveBeenCalledWith({ ...pullLink, state: "open" });
  });

  it("the_changes_are_read_again_when_the_session_works_in_another_folder", async () => {
    const conn = connect([], []);
    const inProject = { worktree: undefined, workdir: "D:\\Repos\\Apps\\Feresa" };
    const [shown, setShown] = createSignal<Session>(session({ ...inProject, branch: "main" }));
    show(conn, shown);
    await settle();
    expect(called(conn, "changes.list")).toHaveLength(1);
    setShown(session({ ...inProject, branch: "main", title: "Renamed" }));
    await settle();
    expect(called(conn, "changes.list")).toHaveLength(1);
    setShown(session({ ...inProject, works_in: "D:\\w\\one", branch: "one" }));
    await settle();
    expect(called(conn, "changes.list")).toHaveLength(2);
  });

  it("the_pull_requests_own_mark_says_how_its_checks_go", async () => {
    const cases: [Partial<GithubSummary>, string, string][] = [
      [{}, "open", "Open"],
      [checksAre("neutral"), "open", "Open"],
      [checksAre("pending"), "checks-pending", "Open, Checks running"],
      [checksAre("success"), "checks-success", "Open, Checks passed"],
      [checksAre("failure"), "checks-failure", "Open, Checks failed"],
      [{ ...checksAre("failure"), state: "merged" }, "merged", "Merged"],
    ];
    for (const [extra, tone, words] of cases) {
      localStorage.clear();
      const view = show(connect([], [summary(pullLink, extra)]), () => session({ pull: pullLink }));
      await settle();
      const mark = view.getByRole("button", { name: `Pull request #59: ${pullLink.title}, ${words}` });
      expect(mark.querySelector(`.issue-mark-${tone}`), words).not.toBeNull();
      expect(mark.querySelectorAll(".issue-mark-light"), words).toHaveLength(tone === "checks-pending" ? 1 : 0);
      expect(mark.querySelectorAll(".issue-mark-cross"), words).toHaveLength(tone === "checks-failure" ? 1 : 0);
      cleanup();
    }
  });

  /** A connection whose pull request has the checks `now` gives at each look, and the clock to move it by. */
  const watched = async (now: () => Partial<GithubSummary>, run: (conn: FakeConnection, minutes: (n: number) => Promise<unknown>) => Promise<void>) => {
    vi.useFakeTimers();
    try {
      const conn = connect([], [summary(pullLink)]);
      const request = conn.request.bind(conn);
      conn.request = (async (method: string, params: never) => {
        const answer = await request(method as "github.summary", params);
        return method === "github.summary" ? { ...answer, ...now() } : answer;
      }) as typeof conn.request;
      await run(conn, (n) => vi.advanceTimersByTimeAsync(n * 60_000));
    } finally {
      cleanup();
      vi.useRealTimers();
    }
  };

  it("checks_are_asked_about_each_minute_until_none_is_left", async () => {
    let checks = checksAre("pending");
    await watched(
      () => checks,
      async (conn, minutes) => {
        const view = show(conn, () => session({ pull: pullLink }));
        const shows = (mark: HTMLElement, tone: string) => {
          expect(mark.querySelectorAll(".issue-mark")).toHaveLength(1);
          expect(mark.querySelector(`.issue-mark-checks-${tone}`)).not.toBeNull();
          expect(mark.querySelector(".issue-mark-light") !== null).toBe(tone === "pending");
        };
        await minutes(0);
        shows(view.getByRole("button", { name: /Checks running$/ }), "pending");
        // One failed while others still run: it says so, and what comes of the rest is still read.
        checks = { checks: { state: "failure", passed: 0, failed: 1, pending: 1 } };
        await minutes(1);
        shows(view.getByRole("button", { name: /Checks failed$/ }), "failure");
        expect(called(conn, "github.summary")).toHaveLength(2);
        checks = checksAre("success");
        await minutes(1);
        shows(view.getByRole("button", { name: /Checks passed$/ }), "success");
        expect(called(conn, "github.summary")).toHaveLength(3);
        await minutes(10);
        expect(called(conn, "github.summary")).toHaveLength(3);
      },
    );
  });

  it("a_new_pull_request_is_looked_at_again_for_checks_that_come_late", async () => {
    let checks: Partial<GithubSummary> = {};
    await watched(
      () => checks,
      async (conn, minutes) => {
        const view = show(conn, () => session({ pull: pullLink }));
        await minutes(0);
        view.getByRole("button", { name: /, Open$/ });
        checks = checksAre("pending");
        await minutes(1);
        view.getByRole("button", { name: /Checks running$/ });
      },
    );
    localStorage.clear();
    // One that never gets any is left alone after two more looks.
    await watched(
      () => ({}),
      async (conn, minutes) => {
        show(conn, () => session({ pull: pullLink }));
        await minutes(10);
        expect(called(conn, "github.summary")).toHaveLength(3);
      },
    );
  });

  it("running_checks_seen_over_a_minute_ago_are_asked_about_at_once", async () => {
    for (const [minutes, asked] of [[0.5, 0], [2, 1]] as const) {
      keep(minutes, summary(pullLink, checksAre("pending")));
      const conn = connect([], [summary(pullLink, checksAre("success"))]);
      const view = show(conn, () => session({ pull: pullLink }));
      await settle();
      expect(called(conn, "github.summary")).toHaveLength(asked);
      view.getByRole("button", { name: asked === 0 ? /Checks running$/ : /Checks passed$/ });
      cleanup();
    }
  });

  it("a_pull_request_shows_its_stored_state_before_github_answers", async () => {
    const view = show(connect([], []), () => session({ pull: { ...pullLink, state: "merged" } }));
    await settle();
    // The fake has no such pull request, so only the stored link speaks.
    view.getByRole("button", { name: /^Pull request #59: .*, Merged$/ });
  });

  it("the_marks_refresh_when_a_turn_ends", async () => {
    const conn = connect([summary(issueLink)], [summary(pullLink, checksAre("success"))]);
    const [shown, setShown] = createSignal(session({ issue: issueLink }));
    const view = show(conn, shown);
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(1);

    const thread: Thread = { id: "t1", session_id: "s1", agent: "claude", title: "x", status: "running", unread: false, created_ms: 0, updated_ms: 0 };
    conn.emit("thread.changed", thread);
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(1);
    conn.emit("thread.changed", { ...thread, status: "idle" });
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(2);
    // Another session's turn is not this one's.
    conn.emit("thread.changed", { ...thread, id: "t2", session_id: "s2", status: "running" });
    conn.emit("thread.changed", { ...thread, id: "t2", session_id: "s2", status: "idle" });
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(2);

    // The session gains its pull request: it comes in place of the changes and reads its summary.
    setShown(session({ issue: issueLink, pull: pullLink }));
    await settle();
    view.getByRole("button", { name: /Checks passed$/ });
    expect(called(conn, "github.summary").map((c) => (c.params as { kind: string }).kind)).toEqual(["issue", "issue", "pull"]);
    // A session update that changes neither link reads nothing again.
    setShown(session({ issue: issueLink, pull: { ...pullLink }, status: "running" }));
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(3);
    // The next turn's end reads both again.
    conn.emit("thread.changed", { ...thread, status: "running" });
    conn.emit("thread.changed", { ...thread, status: "idle" });
    await settle();
    expect(called(conn, "github.summary").map((c) => (c.params as { kind: string }).kind).slice(3).sort()).toEqual(["issue", "pull"]);
  });

  it("coming_back_shows_what_was_seen_without_asking_github", async () => {
    const conn = connect([summary(issueLink)], [summary(pullLink, { state: "merged" })]);
    const linked = session({ issue: issueLink, pull: pullLink });
    const [open, setOpen] = createSignal(true);
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <Show when={open()}>
          <Marks session={linked} />
        </Show>
      </ConnectionContext.Provider>
    ));
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(2);

    // Another session, then back: the marks are coloured at once and GitHub is not asked.
    setOpen(false);
    setOpen(true);
    view.getByRole("button", { name: /^Issue #58: .*, Open$/ });
    view.getByRole("button", { name: /^Pull request #59: .*, Merged$/ });
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(2);

    // A new window on the same storage starts from the kept copies too.
    cleanup();
    const next = connect([summary(issueLink)], [summary(pullLink, { state: "merged" })]);
    const again = show(next, () => linked);
    again.getByRole("button", { name: /^Issue #58: .*, Open$/ });
    await settle();
    expect(called(next, "github.summary")).toHaveLength(0);
  });

  it("a_kept_pull_request_is_asked_again_when_the_core_says_its_state_moved", async () => {
    const conn = connect([], [summary(pullLink, { state: "merged" })]);
    const [shown, setShown] = createSignal(session({ pull: { ...pullLink, state: "open" } }));
    const view = show(conn, shown);
    await settle();
    // GitHub's answer wins over the stored state, and is kept.
    view.getByRole("button", { name: /^Pull request #59: .*, Merged$/ });
    expect(called(conn, "github.summary")).toHaveLength(1);
    setShown(session({ pull: { ...pullLink, state: "merged" } }));
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(1);
    setShown(session({ pull: { ...pullLink, state: "closed" } }));
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(2);
  });

  it("the_cores_word_ahead_of_its_answer_asks_nothing_more", async () => {
    keep(11, summary(pullLink));
    const conn = connect([], [summary(pullLink, { state: "merged" })]);
    const [shown, setShown] = createSignal(session({ pull: { ...pullLink, state: "open" } }));
    const view = show(conn, shown);
    expect(called(conn, "github.summary")).toHaveLength(1);
    // The core stores GitHub's answer on the link and broadcasts it before replying.
    setShown(session({ pull: { ...pullLink, state: "merged" } }));
    await settle();
    view.getByRole("button", { name: /^Pull request #59: .*, Merged$/ });
    expect(called(conn, "github.summary")).toHaveLength(1);
  });

  it("a_link_that_moves_while_asking_is_weighed_when_the_answer_lands", async () => {
    keep(11, summary(pullLink));
    const conn = connect([], [summary(pullLink, { state: "merged" })]);
    const [shown, setShown] = createSignal(session({ pull: { ...pullLink, state: "open" } }));
    show(conn, shown);
    setShown(session({ pull: { ...pullLink, state: "closed" } }));
    await settle();
    // The answer says merged but the core now says closed: asked once more, and only once.
    expect(called(conn, "github.summary")).toHaveLength(2);
  });

  it("an_answer_after_the_pull_request_went_is_kept_and_nothing_more", async () => {
    keep(11, summary(pullLink));
    const conn = connect([], [summary(pullLink, { state: "merged" })]);
    const [shown, setShown] = createSignal(session({ pull: { ...pullLink, state: "open" } }));
    const view = show(conn, shown);
    // The link moves while GitHub is asked, then goes before the answer lands.
    setShown(session({ pull: { ...pullLink, state: "closed" } }));
    setShown(session());
    await settle();
    view.getByRole("button", { name: /^Review changes/ });
    expect(called(conn, "github.summary")).toHaveLength(1);
    expect(summariesFor(conn).get("feresa", "pull", 59)?.summary.state).toBe("merged");
  });

  it("a_renamed_pull_request_is_asked_again", async () => {
    keep(1, summary(pullLink));
    const renamed = "Keep terminal scrollback through a swap";
    const conn = connect([], [summary(pullLink, { title: renamed })]);
    const [shown, setShown] = createSignal(session({ pull: { ...pullLink, state: "open" } }));
    const view = show(conn, shown);
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(0);
    setShown(session({ pull: { ...pullLink, title: renamed, state: "open" } }));
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(1);
    view.getByRole("button", { name: `Pull request #59: ${renamed}, Open` });
  });

  it("a_turn_already_running_when_the_marks_show_refreshes_them_when_it_ends", async () => {
    const thread: Thread = { id: "t1", session_id: "s1", agent: "claude", title: "x", status: "running", unread: false, created_ms: 0, updated_ms: 0 };
    const conn = createFakeConnection({
      projects: [],
      sessions: [session({ issue: issueLink })],
      threads: [thread],
      snapshots: {},
      github: { pages: { issue: [summary(issueLink)] } },
    });
    show(conn, () => session({ issue: issueLink }));
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(1);
    conn.emit("thread.changed", { ...thread, status: "idle" });
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(2);
  });
});

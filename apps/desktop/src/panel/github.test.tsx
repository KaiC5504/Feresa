import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal, type JSX, Show } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import type { ThreadStore } from "../chat/threadStore";
import type { Changes } from "../protocol/Changes";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Session } from "../protocol/Session";
import type { Thread } from "../protocol/Thread";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import { ChangesCard } from "./ChangesCard";
import { createPanelTurns, IssuesCard } from "./GithubCards";
import { PanelCards } from "./PanelCards";
import { summariesFor } from "./summaries";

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

/** The panel's one turn counter for session `s1`, as the app makes it beside the cards. */
function Turns(props: { session: () => Session | undefined; children: (turns: () => number) => JSX.Element }) {
  const turns = createPanelTurns("s1", props.session);
  return <>{props.children(turns)}</>;
}

function connect(issues: GithubSummary[] = [summary(issueLink)], pulls: GithubSummary[] = []) {
  return createFakeConnection({
    projects: [],
    sessions: [],
    threads: [],
    snapshots: {},
    changes: { s1: changes },
    github: { pages: { issue: issues, pull: pulls } },
  });
}

describe("GitHub in the right panel", () => {
  it("an_issue_is_one_line_that_opens_it", async () => {
    const conn = connect();
    const onOpen = vi.fn();
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <IssuesCard session={session({ issue: issueLink })} turns={0} onOpen={onOpen} />
      </ConnectionContext.Provider>
    ));
    const card = within(view.getByRole("region", { name: "Issue" }));
    // The link's own title shows before GitHub answers, with a grey mark.
    card.getByText("Terminal loses its scrollback after a core update");
    card.getByText("#58");
    expect(card.queryByRole("img", { name: "Open" })).toBeNull();
    await settle();
    expect(card.getByRole("img", { name: "Open" })).toBeTruthy();
    // No words beyond the title and no button of its own: the line is the button.
    expect(card.queryByText(/comment/)).toBeNull();
    expect(card.getAllByRole("button")).toHaveLength(1);
    expect(called(conn, "github.summary").map((c) => c.params)).toEqual([
      { project_id: "feresa", kind: "issue", number: 58 },
    ]);
    fireEvent.click(card.getByRole("button", { name: /Terminal loses its scrollback/ }));
    expect(onOpen).toHaveBeenCalledWith(issueLink);
  });

  it("several_issues_share_one_card", async () => {
    const more = (number: number): GithubLink => ({
      kind: "issue",
      number,
      title: `Issue ${number}`,
      url: `https://github.com/KaiC5504/Feresa/issues/${number}`,
    });
    const conn = connect([summary(issueLink), summary(more(60), { state: "completed" }), summary(more(61))], [summary(pullLink)]);
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <IssuesCard session={session({ issue: issueLink, more_issues: [more(60), more(61)], pull: pullLink })} turns={0} onOpen={() => {}} />
      </ConnectionContext.Provider>
    ));
    await settle();
    expect(view.getAllByRole("region").map((r) => r.getAttribute("aria-label"))).toEqual(["Issues"]);
    const card = within(view.getByRole("region", { name: "Issues" }));
    card.getByText("3");
    expect(card.getAllByRole("button").map((row) => within(row).getByText(/^#\d+$/).textContent)).toEqual(["#58", "#60", "#61"]);
    expect(card.getAllByRole("img").map((mark) => mark.getAttribute("aria-label"))).toEqual(["Open", "Closed", "Open"]);
  });

  it("a_session_without_issues_has_no_issue_card", async () => {
    const conn = connect();
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <IssuesCard session={session({ pull: pullLink })} turns={0} onOpen={() => {}} />
      </ConnectionContext.Provider>
    ));
    await settle();
    expect(view.queryAllByRole("region")).toHaveLength(0);
  });

  it("the_panel_counts_turns_once_and_only_for_issues_or_a_pull_request", async () => {
    const conn = connect([summary(issueLink)], [summary(pullLink)]);
    const [shown, setShown] = createSignal(session());
    render(() => (
      <ConnectionContext.Provider value={conn}>
        <Turns session={shown}>
          {(turns) => (
            <>
              <IssuesCard session={shown()} turns={turns()} onOpen={() => {}} />
              <ChangesCard sessionId="s1" session={shown()} turns={turns()} onOpen={() => {}} />
            </>
          )}
        </Turns>
      </ConnectionContext.Provider>
    ));
    await settle();
    expect(called(conn, "thread.list")).toHaveLength(0);
    // Both cards read GitHub again on the same turns, so one counter asks for the chats once.
    setShown(session({ issue: issueLink, pull: pullLink }));
    await settle();
    expect(called(conn, "thread.list")).toHaveLength(1);
    setShown(session({ issue: issueLink, pull: pullLink, status: "running" }));
    await settle();
    expect(called(conn, "thread.list")).toHaveLength(1);
  });

  it("a_pull_request_takes_the_place_of_the_changes", async () => {
    const conn = connect(
      [],
      [summary(pullLink, { checks: { state: "pending", passed: 2, failed: 0, pending: 1 }, review: "changes_requested" })],
    );
    const onOpenGithub = vi.fn();
    const onOpen = vi.fn();
    const [shown, setShown] = createSignal<Session>(session());
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <ChangesCard sessionId="s1" session={shown()} turns={0} onOpen={onOpen} onOpenGithub={onOpenGithub} />
      </ConnectionContext.Provider>
    ));
    await settle();
    // No pull request yet: the totals, which review the changes, and nothing to make one with.
    const changes = within(view.getByRole("region", { name: "Changes" }));
    expect(changes.getAllByRole("button")).toHaveLength(1);
    fireEvent.click(changes.getByRole("button", { name: /^Review changes/ }));
    expect(onOpen).toHaveBeenCalledWith("*");

    setShown(session({ pull: { ...pullLink, state: "open" } }));
    await settle();
    expect(view.queryByRole("region", { name: "Changes" })).toBeNull();
    expect(view.queryByText("+12")).toBeNull();
    const card = within(view.getByRole("region", { name: "Pull request" }));
    card.getByText("Fix #58: keep terminal scrollback through a swap");
    card.getByText("#59");
    card.getByRole("img", { name: "Checks running" });
    card.getByRole("img", { name: "Open" });
    expect(card.queryByText(/Changes requested/)).toBeNull();
    fireEvent.click(card.getByRole("button", { name: /keep terminal scrollback/ }));
    expect(onOpenGithub).toHaveBeenCalledWith({ ...pullLink, state: "open" });
  });

  it("a_pull_request_shows_its_stored_state_before_github_answers", async () => {
    const conn = connect([], []);
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <ChangesCard sessionId="s1" session={session({ pull: { ...pullLink, state: "merged" } })} turns={0} onOpen={() => {}} />
      </ConnectionContext.Provider>
    ));
    await settle();
    // The fake has no such pull request, so only the stored link speaks.
    within(view.getByRole("region", { name: "Pull request" })).getByRole("img", { name: "Merged" });
  });

  it("rows_refresh_when_a_turn_ends", async () => {
    const conn = connect([summary(issueLink)], [summary(pullLink, { checks: { state: "success", passed: 3, failed: 0, pending: 0 } })]);
    const [shown, setShown] = createSignal(session({ issue: issueLink }));
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <Turns session={shown}>
          {(turns) => (
            <>
              <IssuesCard session={shown()} turns={turns()} onOpen={() => {}} />
              <ChangesCard sessionId="s1" session={shown()} turns={turns()} onOpen={() => {}} />
            </>
          )}
        </Turns>
      </ConnectionContext.Provider>
    ));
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
    within(view.getByRole("region", { name: "Pull request" })).getByRole("img", { name: "Checks passed" });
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

  it("opening_the_rows_again_shows_what_was_seen_without_asking_github", async () => {
    const conn = connect([summary(issueLink)], [summary(pullLink, { state: "merged" })]);
    const linked = session({ issue: issueLink, pull: pullLink });
    const [open, setOpen] = createSignal(true);
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <Show when={open()}>
          <IssuesCard session={linked} turns={0} onOpen={() => {}} />
          <ChangesCard sessionId="s1" session={linked} turns={0} onOpen={() => {}} />
        </Show>
      </ConnectionContext.Provider>
    ));
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(2);

    // Another session or tab, then back: the marks are coloured at once and GitHub is not asked.
    setOpen(false);
    setOpen(true);
    within(view.getByRole("region", { name: "Issue" })).getByRole("img", { name: "Open" });
    within(view.getByRole("region", { name: "Pull request" })).getByRole("img", { name: "Merged" });
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(2);

    // A new window on the same storage starts from the kept copies too.
    cleanup();
    const next = connect([summary(issueLink)], [summary(pullLink, { state: "merged" })]);
    const again = render(() => (
      <ConnectionContext.Provider value={next}>
        <IssuesCard session={linked} turns={0} onOpen={() => {}} />
      </ConnectionContext.Provider>
    ));
    within(again.getByRole("region", { name: "Issue" })).getByRole("img", { name: "Open" });
    await settle();
    expect(called(next, "github.summary")).toHaveLength(0);
  });

  it("a_kept_pull_request_is_asked_again_when_the_core_says_its_state_moved", async () => {
    const conn = connect([], [summary(pullLink, { state: "merged" })]);
    const [shown, setShown] = createSignal(session({ pull: { ...pullLink, state: "open" } }));
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <ChangesCard sessionId="s1" session={shown()} turns={0} onOpen={() => {}} />
      </ConnectionContext.Provider>
    ));
    await settle();
    // GitHub's answer wins over the stored state, and is kept.
    within(view.getByRole("region", { name: "Pull request" })).getByRole("img", { name: "Merged" });
    expect(called(conn, "github.summary")).toHaveLength(1);
    setShown(session({ pull: { ...pullLink, state: "merged" } }));
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(1);
    setShown(session({ pull: { ...pullLink, state: "closed" } }));
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(2);
  });

  /** Keeps `seen` as the window's last look at them, `minutes` ago. */
  const keep = (minutes: number, ...seen: GithubSummary[]) =>
    localStorage.setItem(
      "feresa.github.summaries",
      JSON.stringify(seen.map((s) => [`feresa/${s.kind}/${s.number}`, { summary: s, at: Date.now() - minutes * 60_000 }])),
    );

  const pullCard = (conn: FakeConnection, shown: () => Session) =>
    render(() => (
      <ConnectionContext.Provider value={conn}>
        <ChangesCard sessionId="s1" session={shown()} turns={0} onOpen={() => {}} />
      </ConnectionContext.Provider>
    ));

  it("the_cores_word_ahead_of_its_answer_asks_nothing_more", async () => {
    keep(11, summary(pullLink));
    const conn = connect([], [summary(pullLink, { state: "merged" })]);
    const [shown, setShown] = createSignal(session({ pull: { ...pullLink, state: "open" } }));
    const view = pullCard(conn, shown);
    expect(called(conn, "github.summary")).toHaveLength(1);
    // The core stores GitHub's answer on the link and broadcasts it before replying.
    setShown(session({ pull: { ...pullLink, state: "merged" } }));
    await settle();
    within(view.getByRole("region", { name: "Pull request" })).getByRole("img", { name: "Merged" });
    expect(called(conn, "github.summary")).toHaveLength(1);
  });

  it("a_link_that_moves_while_asking_is_weighed_when_the_answer_lands", async () => {
    keep(11, summary(pullLink));
    const conn = connect([], [summary(pullLink, { state: "merged" })]);
    const [shown, setShown] = createSignal(session({ pull: { ...pullLink, state: "open" } }));
    pullCard(conn, shown);
    setShown(session({ pull: { ...pullLink, state: "closed" } }));
    await settle();
    // The answer says merged but the core now says closed: asked once more, and only once.
    expect(called(conn, "github.summary")).toHaveLength(2);
  });

  it("an_answer_after_the_pull_request_went_is_kept_and_nothing_more", async () => {
    keep(11, summary(pullLink));
    const conn = connect([], [summary(pullLink, { state: "merged" })]);
    const [shown, setShown] = createSignal(session({ pull: { ...pullLink, state: "open" } }));
    const view = pullCard(conn, shown);
    // The link moves while GitHub is asked, then goes before the answer lands.
    setShown(session({ pull: { ...pullLink, state: "closed" } }));
    setShown(session());
    await settle();
    view.getByRole("region", { name: "Changes" });
    expect(called(conn, "github.summary")).toHaveLength(1);
    expect(summariesFor(conn).get("feresa", "pull", 59)?.summary.state).toBe("merged");
  });

  it("a_renamed_pull_request_is_asked_again", async () => {
    keep(1, summary(pullLink));
    const renamed = "Keep terminal scrollback through a swap";
    const conn = connect([], [summary(pullLink, { title: renamed })]);
    const [shown, setShown] = createSignal(session({ pull: { ...pullLink, state: "open" } }));
    const view = pullCard(conn, shown);
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(0);
    setShown(session({ pull: { ...pullLink, title: renamed, state: "open" } }));
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(1);
    within(view.getByRole("region", { name: "Pull request" })).getByText(renamed);
  });

  it("a_turn_already_running_when_the_rows_open_refreshes_them_when_it_ends", async () => {
    const thread: Thread = { id: "t1", session_id: "s1", agent: "claude", title: "x", status: "running", unread: false, created_ms: 0, updated_ms: 0 };
    const conn = createFakeConnection({
      projects: [],
      sessions: [session({ issue: issueLink })],
      threads: [thread],
      snapshots: {},
      github: { pages: { issue: [summary(issueLink)] } },
    });
    const shown = () => session({ issue: issueLink });
    render(() => (
      <ConnectionContext.Provider value={conn}>
        <Turns session={shown}>{(turns) => <IssuesCard session={shown()} turns={turns()} onOpen={() => {}} />}</Turns>
      </ConnectionContext.Provider>
    ));
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(1);
    conn.emit("thread.changed", { ...thread, status: "idle" });
    await settle();
    expect(called(conn, "github.summary")).toHaveLength(2);
  });

  it("the_issues_sit_at_the_top_of_the_panel", async () => {
    const conn = connect();
    const meta: ThreadMeta = {
      models: [],
      efforts: [],
      modes: [],
      slash_commands: [],
      mcp_servers: [],
      rate_limits: [],
    };
    const store = {
      thread: () => ({ id: "t" }),
      ids: () => ["todo"],
      kindOf: () => "todo",
      item: () => () => ({ id: "todo", at_ms: 0, body: { type: "todo", entries: [{ text: "Look", status: "pending" }] } }),
      meta: () => meta,
    } as unknown as ThreadStore;
    const onOpen = vi.fn();
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <PanelCards store={store} session={session({ issue: issueLink })} onOpenGithub={onOpen} />
      </ConnectionContext.Provider>
    ));
    await settle();
    expect(view.getAllByRole("region").map((r) => r.getAttribute("aria-label"))).toEqual(["Issue", "Progress"]);
    fireEvent.click(within(view.getByRole("region", { name: "Issue" })).getByRole("button"));
    expect(onOpen).toHaveBeenCalledWith(issueLink);
  });
});

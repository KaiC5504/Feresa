import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import { RpcFailure } from "../client/connection";
import { ghIssues, githubFixtures } from "../dev/githubFixtures";
import type { GithubLink } from "../protocol/GithubLink";
import type { MakingStep } from "../protocol/MakingStep";
import type { Session } from "../protocol/Session";
import type { SessionCreateParams } from "../protocol/SessionCreateParams";
import { issuesOf, startText, startTextFor } from "./links";
import { callsOf, renderPage, settle } from "./testing";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
} as unknown as typeof ResizeObserver;

// #58 is in a session already; #57, #55 and #54 are free.
const seed = () => {
  const copy = structuredClone(githubFixtures);
  copy.github.pages = { ...copy.github.pages, issue: ghIssues.filter((s) => s.state === "open" && s.number >= 54) };
  return copy;
};

const linkOf = (number: number): GithubLink => {
  const s = ghIssues.find((issue) => issue.number === number)!;
  return { kind: "issue", number, title: s.title, url: s.url };
};

/** Makes every new chat fail until `fail` is turned off. */
function failingChats(page: ReturnType<typeof renderPage>) {
  const request = page.conn.request.bind(page.conn);
  const chats = { fail: true };
  page.conn.request = ((method: string, params: never) =>
    method === "thread.create" && chats.fail
      ? Promise.reject(new RpcFailure("internal", "the chat could not be made."))
      : request(method as never, params)) as never;
  return chats;
}

const holding = (page: ReturnType<typeof renderPage>, number: number) =>
  page
    .state()
    .sessions()
    .filter((s) => issuesOf(s).some((issue) => issue.number === number));

async function open(extra: Parameters<typeof renderPage>[0] = {}) {
  const page = renderPage({ seed: seed(), startIssues: true, ...extra });
  await page.findByRole("list", { name: "Issues" });
  const box = (number: number) => page.getByRole("checkbox", { name: `Select #${number}` });
  const bar = () => page.queryByRole("toolbar", { name: "Ticked issues" });
  return { ...page, box, bar };
}

describe("starting several issues from the list", () => {
  it("ticking_shows_the_bar", async () => {
    const page = await open();
    expect(page.bar()).toBeNull();
    fireEvent.click(page.box(57));
    expect(page.box(57).getAttribute("aria-checked")).toBe("true");
    const bar = within(page.bar()!);
    bar.getByText("1 selected");
    bar.getByRole("button", { name: "Start session" });
    expect(bar.queryByRole("button", { name: "One session" })).toBeNull();

    fireEvent.click(page.box(55));
    bar.getByText("2 selected");
    bar.getByRole("button", { name: "One session" });
    bar.getByRole("button", { name: "2 sessions" });

    // The row itself still opens the issue.
    const row = page.box(54).closest("li")!;
    fireEvent.click(within(row as HTMLElement).getByRole("button"));
    expect(page.state().github()?.open).toEqual({ kind: "issue", number: 54 });
  });

  it("select_all_skips_issues_in_a_session", async () => {
    const page = await open();
    expect((page.box(58) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(page.box(58));
    expect(page.bar()).toBeNull();
    fireEvent.click(page.box(57));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "Select all" }));
    within(page.bar()!).getByText("3 selected");
    expect(page.box(58).getAttribute("aria-checked")).toBe("false");
  });

  it("clear_and_escape_untick", async () => {
    const page = await open();
    fireEvent.click(page.box(57));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "Clear" }));
    expect(page.bar()).toBeNull();
    expect(page.box(57).getAttribute("aria-checked")).toBe("false");

    fireEvent.click(page.box(55));
    fireEvent.keyDown(page.box(55), { key: "Escape" });
    expect(page.bar()).toBeNull();

    // Escape in the search box only empties the box.
    fireEvent.click(page.box(55));
    fireEvent.keyDown(page.getByRole("searchbox"), { key: "Escape" });
    expect(page.bar()).not.toBeNull();
  });

  it("start_each_makes_one_session_per_issue", async () => {
    const page = await open();
    fireEvent.click(page.box(57));
    fireEvent.click(page.box(55));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "2 sessions" }));
    await page.findByText("Started 2 sessions");

    const made = callsOf(page.conn, "session.create") as SessionCreateParams[];
    expect(made).toEqual([
      { project_id: "feresa", worktree: true, from: linkOf(55) },
      { project_id: "feresa", worktree: true, from: linkOf(57) },
    ]);
    await settle();
    expect(callsOf(page.conn, "thread.send").map((c) => c.text)).toEqual([startText(linkOf(55)), startText(linkOf(57))]);
    // The page stays where it was; the sessions only show in the sidebar.
    expect(page.state().github()).toBeDefined();
    expect(page.bar()).toBeNull();
    within(page.box(57).closest("li") as HTMLElement).getByText("In a session");
    // The sidebar lists a project's sessions by position, lowest first.
    const order = [...page.state().sessions()].sort((a, b) => a.position - b.position).map((s) => s.issue?.number);
    expect(order.indexOf(57)).toBeLessThan(order.indexOf(55));
  });

  it("several_issues_start_with_the_efficient_skill_where_there_is_one", async () => {
    const page = await open({ seed: { ...seed(), commands: { feresa: [{ name: "efficient", description: "" }] } } });
    fireEvent.click(page.box(57));
    fireEvent.click(page.box(55));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "One session" }));
    await page.findByText("Started one session for 2 issues");
    await settle();
    expect(callsOf(page.conn, "thread.send").map((c) => c.text)).toEqual([
      `/efficient ${startTextFor([linkOf(57), linkOf(55)])}`,
    ]);
  });

  it("start_together_makes_one_session", async () => {
    const page = await open();
    fireEvent.click(page.box(57));
    fireEvent.click(page.box(55));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "One session" }));
    await page.findByText("Started one session for 2 issues");

    expect(callsOf(page.conn, "session.create")).toEqual([
      { project_id: "feresa", worktree: true, from: linkOf(55), more_issues: [linkOf(57)] },
    ]);
    await settle();
    expect(callsOf(page.conn, "thread.send").map((c) => c.text)).toEqual([startTextFor([linkOf(57), linkOf(55)])]);
    const made = page.state().sessions().find((s) => s.issue?.number === 55)!;
    expect(made.worktree?.branch).toBe("issues-55-57");
    expect(made.more_issues).toEqual([linkOf(57)]);
    within(page.box(57).closest("li") as HTMLElement).getByText("In a session");
  });

  it("a_failed_start_stays_ticked", async () => {
    const page = await open();
    const request = page.conn.request.bind(page.conn);
    page.conn.request = ((method: string, params: SessionCreateParams) =>
      method === "session.create" && params.from?.number === 55
        ? Promise.reject(new RpcFailure("internal", "git could not add the worktree."))
        : request(method as never, params as never)) as never;
    fireEvent.click(page.box(57));
    fireEvent.click(page.box(55));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "2 sessions" }));

    const alert = await page.findByRole("alert");
    expect(alert.textContent).toBe("#55 did not start: git could not add the worktree.");
    expect(page.box(55).getAttribute("aria-checked")).toBe("true");
    within(page.bar()!).getByText("1 selected");
    within(page.box(57).closest("li") as HTMLElement).getByText("In a session");

    fireEvent.click(within(alert).getByRole("button", { name: "Dismiss" }));
    expect(page.queryByRole("alert")).toBeNull();
    expect(page.box(55).getAttribute("aria-checked")).toBe("true");
  });

  it("a_problem_with_no_ticks_left_can_be_dismissed", async () => {
    const page = await open();
    const request = page.conn.request.bind(page.conn);
    page.conn.request = ((method: string, params: SessionCreateParams) =>
      method === "session.create"
        ? Promise.reject(new RpcFailure("internal", "git could not add the worktree."))
        : request(method as never, params as never)) as never;
    fireEvent.click(page.box(55));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "Start session" }));
    await page.findByRole("alert");
    fireEvent.click(page.box(55));
    expect(page.bar()).toBeNull();
    fireEvent.keyDown(page.getByRole("list", { name: "Issues" }), { key: "Escape" });
    expect(page.queryByRole("alert")).toBeNull();
  });

  it("starting_twice_runs_once", async () => {
    const page = await open();
    fireEvent.click(page.box(57));
    fireEvent.click(page.box(55));
    const start = within(page.bar()!).getByRole("button", { name: "2 sessions" });
    fireEvent.click(start);
    fireEvent.click(start);
    await page.findByText("Started 2 sessions");
    expect(callsOf(page.conn, "session.create")).toHaveLength(2);
  });

  it("the_next_start_begins_once_the_one_before_has_the_newest_code", async () => {
    const page = await open();
    const request = page.conn.request.bind(page.conn);
    const release = new Map<number, () => void>();
    const asked: number[] = [];
    page.conn.request = (async (method: string, params: SessionCreateParams) => {
      if (method === "session.create") {
        const number = params.from!.number;
        asked.push(number);
        await new Promise<void>((resolve) => release.set(number, resolve));
      }
      return request(method as never, params as never);
    }) as never;
    const tell = (number: number, step: MakingStep) => page.conn.emit("session.making", { project_id: "feresa", from: linkOf(number), step });
    const bar = () => within(page.bar()!).getByRole("status").textContent;
    for (const number of [57, 55, 54]) fireEvent.click(page.box(number));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "3 sessions" }));
    await settle();
    expect(bar()).toBe("3 selected");

    tell(54, { type: "fetching" });
    await settle();
    expect(bar()).toBe("Getting the newest code, 3 sessions to go");
    expect(asked).toEqual([54]);
    tell(54, { type: "adding" });
    await settle();
    expect(asked).toEqual([54, 55]);
    tell(54, { type: "copying", files: 16129 });
    // It goes on while the first one's files are copied, which is what the owner waits for.
    tell(55, { type: "adding" });
    await settle();
    expect(asked).toEqual([54, 55, 57]);
    expect(bar()).toBe("Copying 16,129 files, 3 sessions to go");

    release.get(54)!();
    await settle();
    expect(bar()).toBe("Making the worktree, 2 sessions to go");
    release.get(55)!();
    release.get(57)!();
    await page.findByText("Started 3 sessions");
    expect(callsOf(page.conn, "thread.send").map((c) => c.text)).toEqual([54, 55, 57].map((n) => startText(linkOf(n))));
    // Nothing opened a session before its first chat was made, which would give it a second one.
    expect(callsOf(page.conn, "thread.create")).toHaveLength(3);
  });

  it("a_start_holds_through_the_list_shown_again", async () => {
    const page = await open();
    const request = page.conn.request.bind(page.conn);
    let release!: () => void;
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    page.conn.request = ((method: string, params: SessionCreateParams) =>
      method === "session.create" && params.from?.number === 57
        ? held.then(() => request(method as never, params as never))
        : request(method as never, params as never)) as never;
    fireEvent.click(page.box(57));
    fireEvent.click(page.box(55));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "2 sessions" }));
    await settle();
    // #55 has its session; the bar holds still until the start ends.
    within(page.bar()!).getByText("2 selected");

    fireEvent.click(page.getByRole("button", { name: /^Pull requests/ }));
    await page.findByRole("list", { name: "Pull requests" });
    fireEvent.click(page.getByRole("button", { name: /^Issues/ }));
    await page.findByRole("list", { name: "Issues" });
    const again = within(page.bar()!).getByRole("button", { name: "2 sessions" }) as HTMLButtonElement;
    expect(again.disabled).toBe(true);
    fireEvent.click(again);

    release();
    await page.findByText("Started 2 sessions");
    expect(callsOf(page.conn, "session.create")).toHaveLength(2);
    expect(page.bar()).toBeNull();
  });

  it("an_issue_whose_chat_failed_starts_again_in_its_session", async () => {
    const page = await open();
    const request = page.conn.request.bind(page.conn);
    let fail = true;
    page.conn.request = ((method: string, params: never) =>
      method === "thread.create" && fail
        ? Promise.reject(new RpcFailure("internal", "the chat could not be made."))
        : request(method as never, params)) as never;
    fireEvent.click(page.box(55));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "Start session" }));
    expect((await page.findByRole("alert")).textContent).toBe("#55 did not start: the chat could not be made.");

    // The session it left holds #55, yet #55 stays ticked and can be ticked again.
    within(page.box(55).closest("li") as HTMLElement).getByText("In a session");
    expect(page.box(55).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(page.box(55));
    expect((page.box(55) as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(page.box(55));

    fail = false;
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "Start session" }));
    await page.findByText("Started 1 session");
    expect(callsOf(page.conn, "session.create")).toHaveLength(1);
    expect(callsOf(page.conn, "thread.create")).toHaveLength(1);
    expect((page.box(55) as HTMLButtonElement).disabled).toBe(true);
  });

  it("a_left_session_that_gets_a_chat_locks_its_issue", async () => {
    const page = await open();
    const chats = failingChats(page);
    fireEvent.click(page.box(55));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "Start session" }));
    await page.findByRole("alert");

    chats.fail = false;
    const left = holding(page, 55)[0]!;
    await page.state().newChat(left.id, "claude");
    await settle();
    expect(page.bar()).toBeNull();
    expect((page.box(55) as HTMLButtonElement).disabled).toBe(true);
  });

  it("a_left_session_for_several_is_used_by_the_same_start", async () => {
    const page = await open();
    const chats = failingChats(page);
    fireEvent.click(page.box(57));
    fireEvent.click(page.box(55));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "One session" }));
    expect((await page.findByRole("alert")).textContent).toBe("#55 and #57 did not start: the chat could not be made.");

    chats.fail = false;
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "One session" }));
    await page.findByText("Started one session for 2 issues");
    expect(callsOf(page.conn, "session.create")).toHaveLength(1);
    expect(callsOf(page.conn, "session.delete")).toEqual([]);
  });

  it("a_left_session_for_several_gives_way_to_a_different_start", async () => {
    const page = await open();
    const chats = failingChats(page);
    fireEvent.click(page.box(57));
    fireEvent.click(page.box(55));
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "One session" }));
    await page.findByRole("alert");
    const left = holding(page, 55)[0]!;

    chats.fail = false;
    fireEvent.click(within(page.bar()!).getByRole("button", { name: "2 sessions" }));
    await page.findByText("Started 2 sessions");
    expect(callsOf(page.conn, "session.delete")).toEqual([{ session_id: left.id, delete_branch: true }]);
    expect(holding(page, 55).map((s) => s.id)).not.toContain(left.id);
    expect(holding(page, 55)).toHaveLength(1);
    expect(holding(page, 57)).toHaveLength(1);
  });

  it("each_chat_starts_on_the_picks_and_hands_back_a_first_message_that_failed", async () => {
    const page = await open();
    const request = page.conn.request.bind(page.conn);
    page.conn.request = ((method: string, params: never) =>
      method === "thread.send"
        ? Promise.reject(new RpcFailure("internal", "the agent is not there."))
        : request(method as never, params)) as never;
    const unsent: { threadId: string; text: string }[] = [];
    const picks = { agent: "claude" as const, model: "opus", effort: "high", mode: "plan" };
    const failed = await page
      .state()
      .startIssues("feresa", [linkOf(55)], false, picks, (threadId, text) => unsent.push({ threadId, text }));
    await settle();

    expect(failed).toEqual([]);
    const [model] = callsOf(page.conn, "thread.set_model");
    expect(model).toEqual({ thread_id: model!.thread_id, model: "opus", effort: "high" });
    expect(callsOf(page.conn, "thread.set_mode")).toEqual([{ thread_id: model!.thread_id, mode: "plan" }]);
    expect(unsent).toEqual([{ threadId: model!.thread_id, text: startText(linkOf(55)) }]);
  });

  it("a_ticked_issue_that_gets_a_session_drops_out", async () => {
    const page = await open();
    fireEvent.click(page.box(57));
    const elsewhere: Session = {
      ...page.state().sessions().find((s) => s.id === "scrollback")!,
      id: "elsewhere",
      issue: linkOf(57),
    };
    page.conn.emit("session.changed", elsewhere);
    await settle();
    expect(page.bar()).toBeNull();
    expect((page.box(57) as HTMLButtonElement).disabled).toBe(true);
  });

  it("ticks_survive_search_and_state_switch_but_not_another_project", async () => {
    const page = await open();
    fireEvent.click(page.box(57));
    const searchbox = page.getByRole("searchbox") as HTMLInputElement;
    fireEvent.input(searchbox, { target: { value: "nothing like it" } });
    fireEvent.submit(page.getByRole("search"));
    await settle();
    within(page.bar()!).getByText("1 selected");
    fireEvent.input(searchbox, { target: { value: "" } });
    await page.findByRole("list", { name: "Issues" });
    expect(page.box(57).getAttribute("aria-checked")).toBe("true");

    fireEvent.click(page.getByRole("button", { name: "Closed" }));
    await settle();
    within(page.bar()!).getByText("1 selected");
    fireEvent.click(page.getByRole("button", { name: "Open" }));
    await settle();
    expect(page.box(57).getAttribute("aria-checked")).toBe("true");

    // The pull requests keep their state marks and leave the issues' ticks alone.
    fireEvent.click(page.getByRole("button", { name: /^Pull requests/ }));
    await page.findByRole("list", { name: "Pull requests" });
    expect(page.queryByRole("checkbox")).toBeNull();
    expect(page.container.querySelector(".gh-ticking")).toBeNull();
    expect(page.bar()).toBeNull();
    fireEvent.keyDown(page.getByRole("list", { name: "Pull requests" }), { key: "Escape" });
    fireEvent.click(page.getByRole("button", { name: /^Issues/ }));
    await page.findByRole("list", { name: "Issues" });
    expect(page.box(57).getAttribute("aria-checked")).toBe("true");

    page.state().showGithub({ projectId: "kazumi" });
    await settle();
    page.state().showGithub({ projectId: "feresa", kind: "issue" });
    await page.findByRole("list", { name: "Issues" });
    expect(page.box(57).getAttribute("aria-checked")).toBe("false");
    expect(page.bar()).toBeNull();
  });
});

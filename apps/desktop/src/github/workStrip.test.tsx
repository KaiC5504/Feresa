import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import { RpcFailure } from "../client/connection";
import { ghIssues, githubFixtures } from "../dev/githubFixtures";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { WorkIssue } from "../protocol/WorkIssue";
import type { WorkPick } from "../protocol/WorkPick";
import type { WorkThrough } from "../protocol/WorkThrough";
import { callsOf, renderPage, type Seed, settle } from "./testing";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

const PROJECT = githubFixtures.projects.find((p) => p.github !== undefined)!.id;
const base = ghIssues.find((issue) => issue.number === 55)!;
const issue = (number: number, labels: string[] = [], more: Partial<GithubSummary> = {}): GithubSummary => ({
  ...base,
  number,
  title: `Issue ${number}`,
  labels: labels.map((name) => ({ name, color: "d73a4a" })),
  ...more,
});

const ISSUES = [issue(5, ["bug"]), issue(8, ["bug", "ui"]), issue(3, ["enhancement"]), issue(9, [], { session_id: "scrollback" })];

const taken = (number: number, state: WorkIssue["state"], more: Partial<WorkIssue> = {}): WorkIssue => ({
  link: { kind: "issue", number, title: `Issue ${number}`, url: "" },
  labels: [],
  state,
  ...more,
});

const work = (issues: WorkIssue[], more: Partial<WorkThrough> = {}): WorkThrough => ({
  project_id: PROJECT,
  state: "on",
  at_once: 1,
  issues,
  ...more,
});

async function show(workThroughs: WorkThrough[] = [], issues = ISSUES) {
  const seed = {
    ...githubFixtures,
    github: { ...githubFixtures.github, pages: { issue: issues, pull: [] } },
    workThroughs,
  } as Seed;
  const page = renderPage({ seed, view: { projectId: PROJECT } });
  await settle();
  await settle();
  const strip = () => within(page.getByRole("region", { name: "Claude works through the issues" }));
  const press = async (name: string) => {
    fireEvent.click(strip().getByRole("button", { name }));
    await settle();
  };
  const setUpByHand = async () => {
    await press("Set up");
    await press("I pick");
  };
  const listed = (name: string) =>
    within(strip().getByRole("list", { name }))
      .getAllByRole("listitem")
      .map((row) => row.textContent);
  return { ...page, strip, press, setUpByHand, listed };
}

const ORDER = "Issues to work on, in this order";

describe("the strip that sets Claude to work through the issues", () => {
  it("offers the free issues in the core's order and starts the ticked ones", async () => {
    const page = await show();
    await page.setUpByHand();
    expect(page.listed(ORDER)).toEqual(["#5Issue 5bug", "#8Issue 8bugui", "#3Issue 3enhancement"]);
    fireEvent.click(page.strip().getByRole("checkbox", { name: "Work on #8" }));
    await page.press("2");
    await page.press("Start 2 issues");
    expect(callsOf(page.conn, "work_through.start")).toEqual([{ project_id: PROJECT, issues: [5, 3], at_once: 2 }]);
    page.strip().getByText("0 of 2 done");
    page.strip().getByText("Working on #5, #3");
  });

  it("takes only one label's issues, and opens as it was last set", async () => {
    const page = await show();
    await page.setUpByHand();
    await page.press("bug");
    fireEvent.click(page.strip().getByRole("checkbox", { name: "Work on #5" }));
    expect(page.listed(ORDER)).toHaveLength(2);
    page.strip().getByRole("button", { name: "Start 1 issue" });
    await page.press("Cancel");
    await page.press("Set up");
    expect(page.strip().getByRole("button", { name: "bug" }).getAttribute("aria-pressed")).toBe("true");
    await page.press("Start 1 issue");
    expect(callsOf(page.conn, "work_through.start")).toEqual([{ project_id: PROJECT, issues: [8], at_once: 1 }]);
  });

  it("leaves the low ones unticked until ticked by hand or asked for by their label", async () => {
    const page = await show([], [issue(5, ["bug"]), issue(6, ["bug", "priority: low"]), issue(7, ["priority: low"]), issue(8, ["rare"])]);
    await page.setUpByHand();
    page.strip().getByRole("button", { name: "Start 1 issue" });
    fireEvent.click(page.strip().getByRole("checkbox", { name: "Work on #6" }));
    await page.press("Cancel");
    await page.press("Set up");
    page.strip().getByRole("button", { name: "Start 2 issues" });
    fireEvent.click(page.strip().getByRole("checkbox", { name: "Work on #6" }));
    page.strip().getByRole("button", { name: "Start 1 issue" });
    await page.press("priority: low");
    await page.press("Start 1 issue");
    expect(callsOf(page.conn, "work_through.start")).toEqual([{ project_id: PROJECT, issues: [7], at_once: 1 }]);
  });

  it("highlights the label and the number just picked, and only those", async () => {
    const page = await show();
    await page.setUpByHand();
    const highlighted = (group: string) =>
      within(page.strip().getByRole("group", { name: group }))
        .getAllByRole("button")
        .filter((chip) => chip.getAttribute("aria-pressed") === "true")
        .map((chip) => chip.textContent);
    expect(highlighted("Work on")).toEqual(["All issues"]);
    for (const label of ["bug", "ui", "All issues"]) {
      await page.press(label);
      expect.soft(highlighted("Work on")).toEqual([label]);
    }
    for (const count of ["2", "3", "1"]) {
      await page.press(count);
      expect.soft(highlighted("At once")).toEqual([count]);
    }
  });

  it("says what is worked on, what needs the owner and why nothing starts", async () => {
    const page = await show([
      work(
        [
          taken(5, "done", { session_id: "a", merged_in: 12 }),
          taken(8, "needs_you", { session_id: "b" }),
          taken(3, "waiting"),
        ],
        { held: "Waits for the 5-hour limit to reset, 84% used" },
      ),
    ]);
    page.strip().getByText("1 of 3 done");
    page.strip().getByText("#8 needs you");
    page.strip().getByText("Waits for the 5-hour limit to reset, 84% used");
    await page.press("Show");
    expect(page.listed("Issues")).toEqual(["#5Issue 5Merged in #12", "#8Issue 8Asks you something", "#3Issue 3"]);
    fireEvent.click(page.strip().getByText("Issue 8"));
    expect(page.onGoToSession.mock.calls).toEqual([["b"]]);
  });

  it("stops after the issue at work, then can be put away", async () => {
    const page = await show([work([taken(5, "working", { session_id: "a" }), taken(3, "waiting")])]);
    await page.press("Stop after this one");
    page.strip().getByText("Stops after #5");
    expect(page.strip().queryByRole("button", { name: /^Stop/ })).toBeNull();
    page.conn.emit("work_through.changed", {
      project_id: PROJECT,
      now: work([taken(5, "done"), taken(3, "waiting")], { state: "ended" }),
    });
    await settle();
    await page.press("Dismiss");
    page.strip().getByRole("button", { name: "Set up" });
  });

  it("says why a start failed and keeps the choice open", async () => {
    const page = await show();
    await page.setUpByHand();
    const request = page.conn.request.bind(page.conn);
    page.conn.request = ((method: string, params: never) =>
      method === "work_through.start"
        ? Promise.reject(new RpcFailure("conflict", "None of these issues is still open."))
        : request(method as never, params)) as typeof page.conn.request;
    await page.press("Start 3 issues");
    expect(page.strip().getByRole("alert").textContent).toBe("None of these issues is still open.");
    page.strip().getByRole("button", { name: "Start 3 issues" });
  });

  it("offers nothing where no issue is free, and stays off the pull requests", async () => {
    const page = await show([], [issue(9, [], { session_id: "scrollback" })]);
    await page.setUpByHand();
    page.strip().getByText(/No open issue of yours is free/);
    fireEvent.click(page.getByRole("button", { name: /^Pull requests/ }));
    await settle();
    expect(page.queryByRole("region", { name: "Claude works through the issues" })).toBeNull();
  });
});

const pick = (more: Partial<WorkPick> = {}): WorkPick => ({ how_many: 5, low_too: false, under_way: false, left_out: 0, ...more });
const together = { number: 1, why: "Both change the list" };
const alone = { number: 2, why: "Touches nothing else" };
const PICKED = [
  taken(5, "waiting", { why: "Hit every day", group: together }),
  taken(8, "waiting", { why: "Same code as #5", group: together }),
  taken(3, "waiting", { why: "Small", group: alone }),
];
const proposed = (more: Partial<WorkThrough> = {}) => work(PICKED, { state: "proposed", pick: pick({ picked_from: 32, left_out: 5 }), ...more });

describe("the strip where Claude picks the issues", () => {
  it("asks Claude for as many as set, and remembers all but the rare and low ones", async () => {
    const page = await show();
    await page.press("Set up");
    expect(callsOf(page.conn, "work_through.issues")).toEqual([]);
    await page.press("10");
    await page.press("2");
    await page.press("Rare and low ones");
    await page.press("Cancel");
    await page.press("Set up");
    const pressed = (name: string) => page.strip().getByRole("button", { name }).getAttribute("aria-pressed");
    expect(["Claude picks", "10", "2", "Rare and low ones"].map(pressed)).toEqual(["true", "true", "true", "false"]);
    await page.press("Let Claude pick");
    expect(callsOf(page.conn, "work_through.pick")).toEqual([
      { project_id: PROJECT, how_many: 10, low_too: false, at_once: 2, without: [] },
    ]);
    page.strip().getByText("Claude is picking");
  });

  it("asks without a number until the owner stops it, and goes back to the set-up when stopped", async () => {
    const page = await show();
    await page.press("Set up");
    await page.press("Until I stop");
    await page.press("Rare and low ones");
    await page.press("Let Claude pick");
    expect(callsOf(page.conn, "work_through.pick")).toEqual([{ project_id: PROJECT, low_too: true, at_once: 1, without: [] }]);
    page.conn.emit("work_through.changed", {
      project_id: PROJECT,
      now: proposed({ issues: [], pick: pick({ under_way: true, picked_from: 32 }) }),
    });
    await settle();
    page.strip().getByText("Reads 32 open issues and the code they touch");
    await page.press("Stop");
    expect(callsOf(page.conn, "work_through.clear")).toHaveLength(1);
    page.strip().getByRole("button", { name: "Let Claude pick" });
  });

  it("shows the picks by session with why, and starts those left in", async () => {
    const page = await show([proposed()]);
    page.strip().getByText("Claude picked 3 of 32");
    page.strip().getByText("5 rare or low ones left out");
    page.strip().getByText("Both change the list");
    expect(page.listed("Session 1")).toEqual(["#5Issue 5Hit every day", "#8Issue 8Same code as #5"]);
    expect(page.listed("Session 2")).toEqual(["#3Issue 3Small"]);
    page.strip().getByRole("button", { name: "Start 3 issues in 2 sessions" });
    fireEvent.click(page.strip().getByRole("checkbox", { name: "Work on #8" }));
    page.strip().getByRole("button", { name: "Start 2 issues in 2 sessions" });
    fireEvent.click(page.strip().getByRole("checkbox", { name: "Work on #3" }));
    await page.press("Start 1 issue in 1 session");
    expect(callsOf(page.conn, "work_through.start_picked")).toEqual([{ project_id: PROJECT, issues: [5] }]);
    page.strip().getByText("0 of 1 done");
  });

  it("picks again without those taken out, in earlier lists too", async () => {
    const page = await show([proposed({ at_once: 2 })]);
    fireEvent.click(page.strip().getByRole("checkbox", { name: "Work on #8" }));
    await page.press("Pick again");
    page.conn.emit("work_through.changed", { project_id: PROJECT, now: proposed({ issues: [PICKED[0]!, PICKED[2]!], at_once: 2 }) });
    await settle();
    page.strip().getByRole("button", { name: "Start 2 issues in 2 sessions" });
    fireEvent.click(page.strip().getByRole("checkbox", { name: "Work on #3" }));
    await page.press("Pick again");
    const asked = { project_id: PROJECT, how_many: 5, low_too: false, at_once: 2 };
    expect(callsOf(page.conn, "work_through.pick")).toEqual([
      { ...asked, without: [8] },
      { ...asked, without: [8, 3] },
    ]);
  });

  it("says why there are no picks, and tries again or is put away", async () => {
    const page = await show([proposed({ issues: [], held: "Claude did not answer." })]);
    page.strip().getByText("Claude picked no issues");
    page.strip().getByText("Claude did not answer.");
    await page.press("Try again");
    expect(callsOf(page.conn, "work_through.pick")).toHaveLength(1);
    page.conn.emit("work_through.changed", { project_id: PROJECT, now: proposed() });
    await settle();
    await page.press("Cancel");
    page.strip().getByRole("button", { name: "Set up" });
  });

  it("counts sessions, not issues, and says what goes on until the owner stops it", async () => {
    const inOne = { session_id: "a", group: together };
    const page = await show([
      work([taken(1, "done", { group: alone }), taken(5, "working", inOne), taken(8, "working", inOne), PICKED[2]!], {
        pick: pick({ how_many: undefined, under_way: true }),
      }),
    ]);
    page.strip().getByText("1 done, until you stop it");
    page.strip().getByText("Picking the next ones");
    page.strip().getByRole("button", { name: "Stop after this one" });
    await page.press("Show");
    expect(page.listed("Session 1")).toEqual(["#1Issue 1", "#3Issue 3Small"]);
    expect(page.listed("Session 2")).toEqual(["#5Issue 5Working", "#8Issue 8Working"]);
    page.conn.emit("work_through.changed", {
      project_id: PROJECT,
      now: work([taken(1, "done", { group: alone })], { state: "ended", held: "Picking failed three times.", pick: pick({ how_many: undefined }) }),
    });
    await settle();
    page.strip().getByText("1 done");
    page.strip().getByText("Picking failed three times.");
  });
});

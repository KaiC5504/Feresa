import { createRoot } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Connection } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { githubFixtures } from "../dev/githubFixtures";
import type { GithubListParams } from "../protocol/GithubListParams";
import type { GithubPage } from "../protocol/GithubPage";
import type { GithubSummary } from "../protocol/GithubSummary";
import { createLists, type ListFilter } from "./lists";
import { settle } from "./testing";

const START = Date.UTC(2026, 0, 10);
const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
const PLAIN: ListFilter = { closed: false, query: "", labels: [], priorityFirst: false };

let dispose: (() => void) | undefined;
beforeEach(() => vi.useFakeTimers({ toFake: ["Date"], now: START }));
afterEach(() => {
  dispose?.();
  vi.useRealTimers();
});

/** Issue `count` is the newest; every 40th is high, every 25th a bug. */
function manyIssues(count: number): GithubSummary[] {
  return Array.from({ length: count }, (_, i) => {
    const number = count - i;
    const at = START - DAY - i * MINUTE;
    const names = [...(number % 40 === 0 ? ["priority: high"] : []), ...(number % 25 === 0 ? ["bug"] : [])];
    return {
      kind: "issue",
      number,
      title: `Issue number ${number}`,
      state: "open",
      draft: false,
      author: "someone",
      created_ms: at,
      updated_ms: at,
      comments: 0,
      labels: names.map((name) => ({ name, color: "8e8e8e" })),
      url: `u/${number}`,
    };
  });
}

/** GitHub with `issues`, which a test may change; the word "body" matches the bodies in `bodies`. */
function setup(issues: GithubSummary[], bodies: number[] = []) {
  const calls: GithubListParams[] = [];
  const gates: (() => void)[] = [];
  const github = { issues, calls, holding: false, fail: false };
  const request = async (method: string, params: GithubListParams): Promise<GithubPage> => {
    if (params.cached !== true) {
      calls.push(params);
      if (github.holding) await new Promise<void>((go) => gates.push(go));
      if (github.fail) throw new Error("gh timed out after 30 s.");
    }
    if (params.query.endsWith("body")) return { items: github.issues.filter((s) => bodies.includes(s.number)), total: bodies.length };
    const conn = createFakeConnection({ ...githubFixtures, github: { pages: { issue: github.issues } } });
    const page = await conn.request(method as "github.list", params);
    if (page.cursor !== undefined && Number(page.cursor) >= 1000) delete page.cursor;
    return page;
  };
  const lists = createRoot((done) => {
    dispose = done;
    return createLists({ request } as unknown as Connection, () => {});
  });
  const change = (number: number, part: Partial<GithubSummary>) => {
    github.issues = github.issues.map((s) => (s.number === number ? { ...s, updated_ms: Date.now(), ...part } : s));
  };
  return {
    github,
    lists,
    change,
    release() {
      github.holding = false;
      for (const go of gates.splice(0)) go();
    },
    filter: (part: Partial<ListFilter>) => lists.setFilter("p", "issue", { ...PLAIN, ...part }),
    list: () => lists.list("p", "issue")!,
    numbers: () => lists.list("p", "issue")!.items.map((s) => s.number),
    async open() {
      lists.open("p", "issue");
      await quiet(calls);
    },
  };
}

/** Until every page a read asks for has come. */
async function quiet(calls: unknown[]) {
  let before: number;
  do {
    before = calls.length;
    await settle();
  } while (calls.length > before);
}

describe("lists of a project with many issues", () => {
  it("labels_priority_and_titles_show_at_once_from_what_is_known", async () => {
    const page = setup(manyIssues(130));
    await page.open();
    expect(page.github.calls.map((c) => c.cursor)).toEqual([undefined, "30", "60", "90", "120"]);
    page.github.calls.length = 0;
    page.github.holding = true;

    page.filter({ labels: ["bug"] });
    expect(page.list()).toMatchObject({ state: "ready", known: true });
    expect(page.numbers()).toEqual([125, 100, 75, 50, 25]);
    page.filter({ priorityFirst: true });
    expect(page.list().state).toBe("ready");
    expect(page.numbers().slice(0, 5)).toEqual([120, 80, 40, 130, 129]);
    page.filter({});
    expect(page.numbers().slice(0, 2)).toEqual([130, 129]);
    expect(page.github.calls).toEqual([]);

    // GitHub is asked for the bodies, behind the titles that match already.
    page.filter({ query: "Number 12" });
    expect(page.numbers()).toEqual([129, 128, 127, 126, 125, 124, 123, 122, 121, 120, 112, 12]);
    expect(page.github.calls.map((c) => c.query)).toEqual(["Number 12"]);
  });

  it("more_rows_come_from_what_is_known", async () => {
    const page = setup(manyIssues(130));
    await page.open();
    const asked = page.github.calls.length;
    expect(page.numbers()).toHaveLength(30);
    for (const rows of [60, 90, 120, 130, 130]) {
      page.lists.more("p", "issue");
      expect(page.numbers()).toHaveLength(rows);
    }
    expect(page.list().more).toBeUndefined();
    expect(page.github.calls).toHaveLength(asked);
  });

  it("low_issues_fold_under_the_others_until_opened", async () => {
    const low = { name: "priority: low", color: "8e8e8e" };
    const page = setup(manyIssues(70).map((s) => (s.number % 2 === 0 ? { ...s, labels: [...s.labels, low] } : s)));
    await page.open();
    expect(page.numbers()).toHaveLength(30);
    expect(page.numbers().every((number) => number % 2 === 1)).toBe(true);
    expect(page.list().folded).toBeUndefined();
    page.lists.more("p", "issue");
    expect(page.numbers()).toHaveLength(35);
    expect(page.list().folded).toEqual({ count: 35, atLeast: false, open: false, items: [] });

    page.lists.fold("p", "issue", false);
    expect(page.numbers()).toHaveLength(35);
    expect(page.list().folded!.items.map((s) => s.number)).toEqual(Array.from({ length: 35 }, (_, i) => 70 - 2 * i));
    page.lists.fold("p", "issue", true);
    expect(page.list().folded).toEqual({ count: 35, atLeast: false, open: false, items: [] });

    // 50 is the only bug among the even ones.
    page.filter({ labels: ["bug"] });
    expect([page.numbers(), page.list().folded?.count]).toEqual([[25], 1]);
    page.filter({ labels: ["priority: low"] });
    expect([page.numbers()[0], page.list().folded]).toEqual([70, undefined]);
    page.filter({ query: "number 70" });
    expect([page.numbers(), page.list().folded]).toEqual([[70], undefined]);
  });

  it("low_issues_wait_for_the_first_whole_read_and_a_count_cut_short_says_so", async () => {
    const low = { name: "priority: low", color: "8e8e8e" };
    const page = setup(manyIssues(100).map((s) => (s.number > 70 ? { ...s, labels: [low] } : s)));
    page.github.holding = true;
    page.lists.open("p", "issue");
    await settle();
    page.release();
    page.github.holding = true;
    await settle();
    // The first page is in and holds only low ones; the second is on its way.
    expect(page.list()).toMatchObject({ state: "ready", items: [], more: { state: "loading" } });
    expect(page.list().folded).toBeUndefined();

    page.github.fail = true;
    page.release();
    await quiet(page.github.calls);
    expect(page.list()).toMatchObject({ items: [], more: { state: "failed" }, folded: { count: 30, atLeast: true } });

    page.github.fail = false;
    page.lists.more("p", "issue");
    await quiet(page.github.calls);
    for (let i = 0; i < 2; i++) page.lists.more("p", "issue");
    expect(page.numbers()).toHaveLength(70);
    expect(page.list().folded).toMatchObject({ count: 30, atLeast: false });
  });

  it("a_filter_picked_before_everything_is_read_still_finds_all_of_it", async () => {
    const page = setup(manyIssues(130));
    page.lists.open("p", "issue");
    await Promise.resolve();
    page.github.holding = true;
    await settle();
    expect(page.numbers()).toHaveLength(30);

    page.filter({ labels: ["bug"] });
    expect(page.numbers()).toEqual([125]);
    expect(page.list().state).toBe("loading");
    expect(page.github.calls.at(-1)).toMatchObject({ query: 'label:"bug"' });
    page.release();
    await quiet(page.github.calls);
    expect(page.list().state).toBe("ready");
    expect(page.numbers()).toEqual([125, 100, 75, 50, 25]);
  });

  it("matches_in_bodies_join_the_titles_and_the_search_language_is_githubs_alone", async () => {
    const page = setup(manyIssues(130), [7, 90]);
    page.github.issues[0] = { ...page.github.issues[0]!, title: "The body of a list" };
    await page.open();
    page.github.holding = true;
    page.filter({ query: "body" });
    expect(page.numbers()).toEqual([130]);
    page.release();
    await settle();
    expect(page.numbers()).toEqual([130, 90, 7]);

    page.github.holding = true;
    page.filter({ query: "label:bug" });
    expect(page.list()).toMatchObject({ state: "loading", known: false, items: [] });
    page.release();
    await settle();
    expect(page.numbers()).toEqual([125, 100, 75, 50, 25]);
  });

  it("opening_again_reads_only_what_changed", async () => {
    const page = setup(manyIssues(130));
    await page.open();
    page.github.calls.length = 0;
    vi.setSystemTime(START + 60 * MINUTE);
    page.change(20, { title: "Renamed on GitHub" });
    page.change(50, { state: "completed" });
    page.change(100, { labels: [] });
    page.github.issues.unshift({ ...manyIssues(131)[0]!, created_ms: Date.now(), updated_ms: Date.now() });

    await page.open();
    expect(page.github.calls.map((c) => [c.closed, c.query])).toEqual([
      [false, ""],
      [false, "updated:>=2026-01-09T23:50:00Z"],
      [true, "updated:>=2026-01-09T23:50:00Z"],
    ]);
    expect(page.numbers()[0]).toBe(131);
    page.filter({ labels: ["bug"] });
    expect(page.numbers()).toEqual([125, 75, 25]);
    page.filter({ query: "renamed" });
    expect(page.numbers()).toEqual([20]);
  });

  it("a_deleted_issue_goes_once_the_count_differs", async () => {
    const page = setup(manyIssues(130));
    await page.open();
    page.github.issues = page.github.issues.filter((s) => s.number !== 25);
    await page.open();
    page.filter({ labels: ["bug"] });
    expect(page.numbers()).toEqual([125, 100, 75, 50]);
  });

  it("an_item_skipped_as_pages_shift_during_the_read_is_still_found", async () => {
    const page = setup(manyIssues(130));
    page.lists.open("p", "issue");
    await Promise.resolve();
    page.github.holding = true;
    await settle();
    // Closed in the app: every later item moves up one, so page two starts after #100.
    page.change(125, { state: "completed" });
    page.lists.change("p", "issue", 125, (s) => ({ ...s, state: "completed", updated_ms: Date.now() }));
    page.release();
    await quiet(page.github.calls);
    page.filter({ labels: ["bug"] });
    expect(page.numbers()).toEqual([100, 75, 50, 25]);
  });

  it("an_item_closed_in_the_app_stays_in_closed_while_githubs_search_runs_behind", async () => {
    const page = setup(manyIssues(130));
    await page.open();
    page.lists.change("p", "issue", 125, (s) => ({ ...s, state: "completed", updated_ms: Date.now() }));
    page.filter({ closed: true });
    expect(page.numbers()).toEqual([125]);
    await quiet(page.github.calls);
    expect(page.numbers()).toEqual([125]);
  });

  it("an_item_made_in_the_app_stays_while_githubs_search_runs_behind_and_githubs_own_replaces_it", async () => {
    const page = setup(manyIssues(130));
    await page.open();
    const made: GithubSummary = { ...manyIssues(131)[0]!, title: "As sent", created_ms: START, updated_ms: 0 };
    page.lists.add("p", made);
    expect(page.numbers()[0]).toBe(131);

    vi.setSystemTime(START + MINUTE);
    await page.open();
    expect(page.numbers().slice(0, 2)).toEqual([131, 130]);
    page.lists.refresh("p", "issue");
    await quiet(page.github.calls);
    expect(page.numbers().slice(0, 2)).toEqual([131, 130]);

    // GitHub's clock is behind this PC's.
    page.github.issues = [{ ...made, title: "As GitHub has it", created_ms: START - MINUTE, updated_ms: START - MINUTE }, ...page.github.issues];
    await page.open();
    expect(page.list().items[0]!.title).toBe("As GitHub has it");
    expect(page.numbers().slice(0, 2)).toEqual([131, 130]);
  });

  it("a_change_of_filter_reads_again_after_a_failure_and_asks_nothing_twice", async () => {
    const page = setup(manyIssues(130));
    await page.open();
    page.github.fail = true;
    await page.open();
    expect(page.list().state).toBe("failed");
    page.github.fail = false;
    page.filter({ priorityFirst: true });
    await quiet(page.github.calls);
    expect(page.list().state).toBe("ready");

    page.github.holding = true;
    page.github.calls.length = 0;
    for (const query of ["issue", "", "issue", "", "issue"]) page.filter({ query });
    expect(page.github.calls.map((c) => c.query)).toEqual(["issue"]);
  });

  it("refresh_reads_every_item_behind_the_rows", async () => {
    const page = setup(manyIssues(130));
    await page.open();
    // A label renamed on GitHub leaves its issues' own times as they were.
    page.github.issues = page.github.issues.map((s) => ({ ...s, labels: s.labels.map((l) => ({ ...l, name: l.name.replace("bug", "defect") })) }));
    page.github.holding = true;
    page.lists.refresh("p", "issue");
    expect(page.numbers()).toHaveLength(30);
    page.release();
    await quiet(page.github.calls);
    page.filter({ labels: ["defect"] });
    expect(page.numbers()).toEqual([125, 100, 75, 50, 25]);
  });

  it("a_change_of_filter_brings_in_changes_once_the_last_read_is_old", async () => {
    const page = setup(manyIssues(130));
    await page.open();
    page.change(25, { state: "closed" });
    vi.setSystemTime(START + MINUTE);
    page.filter({ labels: ["bug"] });
    expect(page.numbers()).toEqual([125, 100, 75, 50, 25]);
    await quiet(page.github.calls);
    expect(page.numbers()).toEqual([125, 100, 75, 50]);
  });

  it("a_read_that_stops_says_why_at_the_end_and_goes_on_from_there", async () => {
    const page = setup(manyIssues(130));
    page.lists.open("p", "issue");
    await Promise.resolve();
    page.github.holding = true;
    await settle();
    page.github.fail = true;
    page.release();
    await settle();
    expect(page.list()).toMatchObject({ state: "ready", more: { state: "failed", message: "gh timed out after 30 s." } });

    page.github.fail = false;
    page.github.calls.length = 0;
    page.lists.more("p", "issue");
    expect(page.list().more).toEqual({ state: "loading" });
    await quiet(page.github.calls);
    expect(page.github.calls.map((c) => c.cursor).slice(0, 4)).toEqual(["30", "60", "90", "120"]);
    expect(page.numbers()).toHaveLength(60);
    page.filter({ labels: ["bug"] });
    expect(page.list().state).toBe("ready");
    expect(page.numbers()).toEqual([125, 100, 75, 50, 25]);
  });

  it("past_what_a_search_can_list_github_answers_the_filters", async () => {
    const page = setup(manyIssues(1040));
    await page.open();
    expect(page.github.calls).toHaveLength(34);
    page.github.calls.length = 0;

    page.filter({ labels: ["bug"] });
    expect(page.list().state).toBe("loading");
    expect(page.numbers()).toHaveLength(30);
    await settle();
    page.lists.more("p", "issue");
    page.lists.more("p", "issue");
    await settle();
    expect(page.github.calls.map((c) => [c.query, c.cursor])).toEqual([['label:"bug"', undefined], ['label:"bug"', "30"]]);
    expect(page.numbers().slice(-2)).toEqual([50, 25]);

    // It is not read from the start each time it opens.
    page.filter({});
    page.github.calls.length = 0;
    await page.open();
    expect(page.github.calls).toHaveLength(3);
  });
});

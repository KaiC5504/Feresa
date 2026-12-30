import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FakeConnection } from "../client/fake";
import { githubFixtures } from "../dev/githubFixtures";
import { callsOf, renderPage, settle } from "./testing";

beforeEach(() => localStorage.clear());
afterEach(() => cleanup());

const rows = (container: HTMLElement) => [...container.querySelectorAll(".gh-rows > li")];
const rowOf = (container: HTMLElement, number: number) =>
  rows(container).find((li) => li.querySelector(".gh-mono")?.textContent === `#${number}`)!;

describe("GitHub page", () => {
  it("project_menu_lists_every_project_and_remembers_the_pick", async () => {
    const first = renderPage();
    fireEvent.click(await first.findByRole("button", { name: "Feresa" }));

    const menu = within(first.getByRole("menu", { name: "Projects" }));
    const items = menu.getAllByRole("menuitemradio");
    expect(items.map((i) => [i.textContent, i.getAttribute("aria-checked")])).toEqual([
      ["FeresaKaiC5504/Feresa", "true"],
      ["KazumiKaiC5504/Kazumi", "false"],
      ["NotesOnly on this PC", "false"],
    ]);
    // The tick has a box of its own in every row, so the names line up whether ticked or not.
    expect(items.map((i) => i.querySelector(".menu-check") !== null)).toEqual([true, true, true]);
    expect(items[0]!.querySelector(".menu-check svg")).not.toBeNull();
    expect(items[1]!.querySelector(".menu-check svg")).toBeNull();

    fireEvent.click(menu.getByRole("menuitemradio", { name: /Kazumi/ }));
    first.getByRole("button", { name: "Kazumi" });
    expect(JSON.parse(localStorage.getItem("feresa.github")!)).toEqual({ projectId: "kazumi", kind: "issue" });
    await settle();
    expect(callsOf(first.conn, "github.list").at(-1)).toMatchObject({ project_id: "kazumi", kind: "issue" });
    cleanup();

    const again = renderPage();
    await again.findByRole("button", { name: "Kazumi" });
  });

  it("project_menu_follows_the_sidebars_order_at_once", async () => {
    const seed = structuredClone(githubFixtures);
    seed.projects = seed.projects!.map((p, index, all) => ({ ...p, position: all.length - index }));
    const page = renderPage({ seed });
    fireEvent.click(await page.findByRole("button", { name: "Feresa" }));
    const names = () =>
      within(page.getByRole("menu", { name: "Projects" }))
        .getAllByRole("menuitemradio")
        .map((i) => /^(Feresa|Kazumi|Notes)/.exec(i.textContent!)![0]);
    expect(names()).toEqual(["Notes", "Kazumi", "Feresa"]);

    // Read before the core has answered: the menu must not wait for it, as the sidebar does not.
    const moving = page.state().reorderProjects(["kazumi", "feresa", "notes"]);
    expect(names()).toEqual(["Kazumi", "Feresa", "Notes"]);
    await moving;
  });

  it("counts_show_on_the_kind_pills", async () => {
    const page = renderPage();
    const issues = await page.findByRole("button", { name: "Issues 44" });
    expect(issues.getAttribute("aria-pressed")).toBe("true");
    const pulls = page.getByRole("button", { name: "Pull requests 2" });
    expect(pulls.getAttribute("aria-pressed")).toBe("false");

    fireEvent.click(pulls);
    expect(page.getByRole("button", { name: "Pull requests 2" }).getAttribute("aria-pressed")).toBe("true");
    page.getByRole("button", { name: /New pull request/ });
    expect(JSON.parse(localStorage.getItem("feresa.github")!)).toEqual({ projectId: "feresa", kind: "pull" });
  });

  it("list_loads_30_then_more_on_scroll", async () => {
    const page = renderPage();
    await page.findByRole("list", { name: "Issues" });
    expect(rows(page.container)).toHaveLength(30);
    await settle();
    // The core's kept copy is asked beside GitHub's; this fake core kept none. The rest is read ahead.
    const asked = [
      { project_id: "feresa", kind: "issue", closed: false, query: "", cached: true },
      { project_id: "feresa", kind: "issue", closed: false, query: "" },
      { project_id: "feresa", kind: "issue", closed: false, query: "", cursor: "30" },
    ];
    expect(callsOf(page.conn, "github.list")).toEqual(asked);
    expect(rows(page.container)).toHaveLength(30);

    fireEvent.scroll(page.container.querySelector(".gh-items")!);
    expect(page.container.querySelector(".gh-skeleton-row")).toBeNull();
    expect(rows(page.container)).toHaveLength(44);
    fireEvent.scroll(page.container.querySelector(".gh-items")!);
    await settle();
    expect(callsOf(page.conn, "github.list")).toEqual(asked);
  });

  it("search_and_closed_go_to_github_list", async () => {
    const page = renderPage();
    await page.findByRole("list", { name: "Issues" });
    const search = page.getByRole("searchbox", { name: "Search issues" });
    fireEvent.input(search, { target: { value: "label:bug scrollback" } });
    fireEvent.submit(search.closest("form")!);
    await settle();
    expect(callsOf(page.conn, "github.list").at(-1)).toEqual({
      project_id: "feresa",
      kind: "issue",
      closed: false,
      query: "label:bug scrollback",
    });
    expect(rows(page.container).map((li) => li.querySelector(".gh-mono")?.textContent)).toEqual(["#58"]);

    fireEvent.input(search, { target: { value: "" } });
    fireEvent.click(page.getByRole("button", { name: "Closed" }));
    expect(page.getByRole("button", { name: "Closed" }).getAttribute("aria-pressed")).toBe("true");
    await settle();
    expect(callsOf(page.conn, "github.list").at(-1)).toEqual({ project_id: "feresa", kind: "issue", closed: true, query: "" });
    expect(rows(page.container).map((li) => li.querySelector(".gh-mono")?.textContent)).toEqual(["#51", "#50"]);
  });

  it("labels_narrow_the_list_with_the_words_and_the_state_and_clear", async () => {
    const page = renderPage();
    await page.findByRole("list", { name: "Issues" });
    const shown = () => rows(page.container).map((li) => li.querySelector(".gh-mono")?.textContent);
    const asked = () => callsOf(page.conn, "github.list").at(-1);
    const pick = (name: string) => {
      fireEvent.click(page.getByRole("button", { name: "Filter by label" }));
      fireEvent.click(within(page.getByRole("menu", { name: "Labels" })).getByRole("menuitemcheckbox", { name }));
    };

    fireEvent.click(page.getByRole("button", { name: "Filter by label" }));
    const offered = within(page.getByRole("menu", { name: "Labels" })).getAllByRole("menuitemcheckbox");
    expect(offered.map((item) => item.textContent)).toEqual(githubFixtures.github.meta!.labels.map((label) => label.name));
    fireEvent.click(offered[0]!);
    await settle();
    const scroller = page.container.querySelector(".gh-items")!;
    scroller.scrollTop = 400;
    pick("terminal");
    expect(scroller.scrollTop).toBe(0);
    pick("terminal");

    // Every issue has been read, so labels show their rows on the click and GitHub is not asked.
    const before = callsOf(page.conn, "github.list").length;
    expect(shown()).toEqual(["#58"]);

    pick("ui");
    page.getByText("Nothing matches.");

    fireEvent.click(page.getByRole("button", { name: "Clear bug" }));
    expect(callsOf(page.conn, "github.list")).toHaveLength(before);
    expect(shown()).toContain("#57");
    expect(shown()).not.toContain("#58");

    const search = page.getByRole("searchbox", { name: "Search issues" });
    fireEvent.input(search, { target: { value: "PDF" } });
    fireEvent.submit(search.closest("form")!);
    await settle();
    expect(asked()).toMatchObject({ closed: false, query: 'label:"ui" PDF' });
    expect(shown()).toEqual(["#57"]);

    fireEvent.click(page.getByRole("button", { name: "Closed" }));
    await settle();
    expect(asked()).toMatchObject({ closed: true, query: 'label:"ui" PDF' });

    // Picking it again in the menu clears it too, and the pull requests have picks of their own.
    fireEvent.click(page.getByRole("button", { name: /^Pull requests/ }));
    await page.findByRole("list", { name: "Pull requests" });
    expect(asked()).toMatchObject({ kind: "pull", query: "" });
    fireEvent.click(page.getByRole("button", { name: /^Issues/ }));
    page.getByRole("button", { name: "Clear ui" });
    pick("ui");
    await settle();
    expect(asked()).toMatchObject({ kind: "issue", closed: true, query: "PDF" });
    expect(page.queryByRole("button", { name: "Clear ui" })).toBeNull();
  });

  it("priority_first_puts_the_high_ones_on_top_and_keeps_the_filter", async () => {
    const seed = structuredClone(githubFixtures);
    const labels = ["low", "medium", "high"].map((word) => ({ name: `priority: ${word}`, color: "d93f0b" }));
    seed.github.meta!.labels.push(...labels);
    [57, 55, 54].forEach((number, i) => seed.github.pages!.issue!.find((s) => s.number === number)!.labels.push(labels[i]!));
    const page = renderPage({ seed });
    await page.findByRole("list", { name: "Issues" });
    await settle();
    const top = () => rows(page.container).slice(0, 4).map((li) => li.querySelector(".gh-mono")?.textContent);
    expect(top()).toEqual(["#58", "#57", "#55", "#54"]);

    const sort = page.getByRole("button", { name: "Priority first" });
    expect(sort.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(sort);
    await settle();
    expect(sort.getAttribute("aria-pressed")).toBe("true");
    expect(top()).toEqual(["#54", "#55", "#57", "#58"]);

    fireEvent.click(page.getByRole("button", { name: "Closed" }));
    await settle();
    expect(callsOf(page.conn, "github.list").at(-1)).toMatchObject({ closed: true, priority_first: true });

    fireEvent.click(page.getByRole("button", { name: "Open" }));
    fireEvent.click(sort);
    await settle();
    expect(top()).toEqual(["#58", "#57", "#55", "#54"]);
    fireEvent.click(page.getByRole("button", { name: /^Pull requests/ }));
    await page.findByRole("list", { name: "Pull requests" });
    expect(page.queryByRole("button", { name: "Priority first" })).toBeNull();
  });

  it("rare_issues_open_in_place_and_stay_open_and_ones_that_wait_do_not_fold", async () => {
    const seed = structuredClone(githubFixtures);
    const rare = { name: "rare", color: "8e8e8e" };
    seed.github!.pages!.issue = seed.github!.pages!.issue!.filter((s) => s.state === "open").slice(0, 5).map((s, i) => (i < 2 ? { ...s, labels: [{ ...rare, name: i === 0 ? "Rare" : "rare" }] } : i === 2 ? { ...s, labels: [{ ...rare, name: "priority: low" }] } : s));
    const page = renderPage({ seed });
    const line = await page.findByRole("button", { name: "2 rare" });
    expect(rows(page.container)).toHaveLength(3);
    expect(line.getAttribute("aria-expanded")).toBe("false");

    fireEvent.click(line);
    const opened = () => [...page.getByRole("list", { name: "Rare" }).querySelectorAll<HTMLElement>(".gh-row")];
    expect(opened()).toHaveLength(2);
    fireEvent.click(opened()[0]!);
    fireEvent.click(await page.findByRole("button", { name: "Issues" }));
    expect(opened()).toHaveLength(2);
    fireEvent.click(page.getByRole("button", { name: "2 rare" }));
    expect(rows(page.container)).toHaveLength(3);
  });

  it("only_rare_issues_are_not_called_none", async () => {
    const seed = structuredClone(githubFixtures);
    const rare = { name: "rare", color: "8e8e8e" };
    seed.github!.pages!.issue = seed.github!.pages!.issue!.slice(0, 2).map((s) => ({ ...s, labels: [rare] }));
    const page = renderPage({ seed });
    await page.findByRole("button", { name: "2 rare" });
    expect(page.queryByText("No open issues.")).toBeNull();
    expect(page.container.querySelector(".gh-skeleton-row")).toBeNull();
  });

  it("a_short_list_whose_next_page_fails_asks_again_only_on_retry", async () => {
    const tall = vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(1000);
    try {
      const page = renderPage();
      const real = page.conn.request;
      let asked = 0;
      page.conn.request = ((method: string, params: { cursor?: string }) => {
        if (method !== "github.list" || params.cursor === undefined) return real(method as never, params as never);
        asked += 1;
        // An endless round would hang the test rather than fail it.
        return asked > 5 ? new Promise(() => {}) : Promise.reject(new Error("gh timed out after 30 s."));
      }) as typeof real;
      await settle();
      for (let i = 0; i < 20; i++) await settle();
      expect(asked).toBe(1);
      fireEvent.click(page.getByRole("button", { name: /Try again|Retry/ }));
      for (let i = 0; i < 20; i++) await settle();
      expect(asked).toBe(2);
    } finally {
      tall.mockRestore();
    }
  });

  it("priority_first_waits_for_a_project_with_priority_labels", async () => {
    const page = renderPage();
    await page.findByRole("list", { name: "Issues" });
    await settle();
    const sort = page.getByRole<HTMLButtonElement>("button", { name: "Priority first" });
    expect([sort.disabled, sort.title]).toEqual([true, "This project has no priority labels"]);
  });

  it("labels_that_did_not_load_say_so_and_retry_opens_them", async () => {
    const page = renderPage();
    const ask = page.conn.request.bind(page.conn);
    let failing = true;
    page.conn.request = ((method: string, params: never) =>
      method === "github.meta" && failing ? Promise.reject(new Error("GitHub did not answer.")) : ask(method as never, params)) as typeof ask;
    await page.findByRole("list", { name: "Issues" });
    await settle();
    expect(page.queryByRole("alert")).toBeNull();

    fireEvent.click(page.getByRole("button", { name: "Filter by label" }));
    expect((await page.findByRole("alert")).textContent).toContain("GitHub did not answer.");
    failing = false;
    fireEvent.click(page.getByRole("button", { name: "Retry" }));
    await page.findByRole("menu", { name: "Labels" });
    expect(page.queryByRole("alert")).toBeNull();
  });

  it("labels_that_come_late_do_not_take_the_focus_from_where_it_went", async () => {
    const page = renderPage();
    const ask = page.conn.request.bind(page.conn);
    let answer = () => {};
    page.conn.request = ((method: string, params: never) =>
      method === "github.meta"
        ? new Promise((resolve) => (answer = () => resolve(ask(method as never, params) as never)))
        : ask(method as never, params)) as typeof ask;
    await page.findByRole("list", { name: "Issues" });
    const button = page.getByRole("button", { name: "Filter by label" });
    button.focus();
    fireEvent.click(button);
    expect(button.getAttribute("aria-busy")).toBe("true");
    const search = page.getByRole("searchbox", { name: "Search issues" });
    search.focus();
    answer();
    await settle();
    expect(page.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(search);

    fireEvent.click(button);
    page.getByRole("menu", { name: "Labels" });
  });

  it("a_refresh_of_the_same_labels_leaves_the_open_menu_its_focus", async () => {
    const page = renderPage();
    await page.findByRole("list", { name: "Issues" });
    await settle();
    fireEvent.click(page.getByRole("button", { name: "Refresh" }));
    fireEvent.click(page.getByRole("button", { name: "Filter by label" }));
    const first = page.getByRole("menuitemcheckbox", { name: "bug" });
    expect(document.activeElement).toBe(first);
    await settle();
    expect(callsOf(page.conn, "github.meta")).toHaveLength(2);
    expect(document.activeElement).toBe(first);
  });

  it("pull_requests_filter_by_a_label_with_spaces", async () => {
    const seed = structuredClone(githubFixtures);
    const high = { name: "priority: high", color: "B60205" };
    seed.github.meta!.labels.push(high);
    seed.github.pages!.pull!.find((pull) => pull.number === 60)!.labels.push(high);
    const page = renderPage({ seed, view: { kind: "pull" } });
    await page.findByRole("list", { name: "Pull requests" });
    await settle();
    fireEvent.click(page.getByRole("button", { name: "Filter by label" }));
    fireEvent.click(page.getByRole("menuitemcheckbox", { name: "priority: high" }));
    await settle();
    expect(rows(page.container).map((li) => li.querySelector(".gh-mono")?.textContent)).toEqual(["#60"]);
  });

  it("row_shows_labels_comments_and_in_a_session", async () => {
    const page = renderPage();
    await page.findByRole("list", { name: "Issues" });
    const linked = within(rowOf(page.container, 58) as HTMLElement);
    linked.getByText("Terminal loses its scrollback after a core update");
    linked.getByText("bug");
    linked.getByText("terminal");
    linked.getByLabelText("2 comments");
    linked.getByText("In a session");
    expect(within(rowOf(page.container, 57) as HTMLElement).queryByText("In a session")).toBeNull();

    fireEvent.click(page.getByRole("button", { name: /^Pull requests/ }));
    await page.findByRole("list", { name: "Pull requests" });
    within(rowOf(page.container, 59) as HTMLElement).getByText("1 check running");
    within(rowOf(page.container, 60) as HTMLElement).getByText("3 of 3 checks passed");
  });

  it("row_shows_the_category_then_the_priority_whatever_order_github_gives", async () => {
    const seed = structuredClone(githubFixtures);
    const given: Record<number, string[]> = {
      58: ["bug", "priority: medium"],
      57: ["priority: medium", "design"],
      55: ["ui", "priority: low", "performance"],
    };
    for (const summary of seed.github!.pages!.issue!) {
      const names = given[summary.number];
      if (names) summary.labels = names.map((name) => ({ name, color: "d93f0b" }));
    }
    const page = renderPage({ seed });
    await page.findByRole("list", { name: "Issues" });
    const shown = (number: number) => [...rowOf(page.container, number)!.querySelectorAll(".gh-label")].map((label) => label.textContent);
    expect(shown(58)).toEqual(["bug", "priority: medium"]);
    expect(shown(57)).toEqual(["design", "priority: medium"]);
    expect(shown(55)).toEqual(["performance", "priority: low", "ui"]);
  });

  it("issue_opens_in_place_and_back_returns_to_the_list_scroll", async () => {
    const page = renderPage();
    await page.findByRole("list", { name: "Issues" });
    const scroller = page.container.querySelector<HTMLElement>(".gh-items")!;
    scroller.scrollTop = 400;
    fireEvent.scroll(scroller);
    await settle();
    const asked = callsOf(page.conn, "github.list").length;

    fireEvent.click(within(rowOf(page.container, 58) as HTMLElement).getByRole("button"));
    // The title shows from the list's row on the same frame, before the issue loads.
    page.getByRole("heading", { name: /Terminal loses its scrollback after a core update #58/ });
    expect(page.queryByRole("list", { name: "Issues" })).toBeNull();
    expect(page.state().github()?.open).toEqual({ kind: "issue", number: 58 });

    fireEvent.click(page.getByRole("button", { name: "Issues" }));
    page.getByRole("list", { name: "Issues" });
    expect(page.container.querySelector<HTMLElement>(".gh-items")!.scrollTop).toBe(400);
    expect(callsOf(page.conn, "github.list")).toHaveLength(asked);
  });

  it("timeline_shows_comments_and_events_in_order", async () => {
    const page = renderPage({ view: { open: { kind: "issue", number: 58 } } });
    await page.findByRole("article", { name: "reviewer-bot commented" });
    const timeline = page.container.querySelector(".gh-timeline")!;
    const words = (el: Element) => {
      const copy = el.cloneNode(true) as Element;
      for (const avatar of copy.querySelectorAll(".gh-avatar")) avatar.remove();
      return copy.textContent!.replace(/\s+/g, " ").trim();
    };
    const order = [...timeline.children].map((el) =>
      el.classList.contains("gh-event") ? `event: ${words(el)}` : el.getAttribute("aria-label") ?? el.className,
    );
    expect(order.map((line) => line.replace(/ \d+ (minutes|hours?) ago$| just now$/, ""))).toEqual([
      "KaiC5504 opened this",
      "Sub-issues",
      "event: KaiC5504 added bug",
      "reviewer-bot commented",
      "event: KaiC5504 assigned themselves",
      "KaiC5504 commented",
      "gh-reply",
    ]);
    within(page.getByRole("article", { name: "reviewer-bot commented" })).getByText("Contributor");
    // The body's task list reads as boxes that cannot be ticked here.
    const boxes = within(page.getByRole("article", { name: "KaiC5504 opened this" })).getAllByRole("checkbox");
    expect(boxes.map((b) => b.getAttribute("aria-checked"))).toEqual(["true", "false"]);
    // Each event's actor has a small picture frame before the name, showing the initial until a picture comes.
    expect([...timeline.querySelectorAll(".gh-event .gh-avatar-small")].map((a) => a.textContent)).toEqual(["K", "K"]);
    expect(within(page.getByRole("region", { name: "Assignees" })).getByText("KaiC5504")).toBeTruthy();
    page.getByRole("button", { name: /#59 Fix #58/ });
  });

  it("start_session_opens_the_start_page_with_the_issue", async () => {
    const page = renderPage();
    await page.findByRole("list", { name: "Issues" });
    fireEvent.click(within(rowOf(page.container, 57) as HTMLElement).getByRole("button"));
    fireEvent.click(page.getByRole("button", { name: "Start session" }));
    expect(page.onStart).toHaveBeenCalledWith("feresa", {
      kind: "issue",
      number: 57,
      title: "Show the PDF mark for dropped PDFs in sent messages",
      url: "https://github.com/KaiC5504/Feresa/issues/57",
    });
  });

  it("go_to_session_when_linked", async () => {
    const page = renderPage({ view: { open: { kind: "issue", number: 58 } } });
    await page.findByRole("article", { name: "reviewer-bot commented" });
    expect(page.queryByRole("button", { name: "Start session" })).toBeNull();
    fireEvent.click(page.getByRole("button", { name: "Go to session" }));
    expect(page.onGoToSession).toHaveBeenCalledWith("scrollback");
  });

  it("comment_posts_and_appears", async () => {
    const page = renderPage({ view: { open: { kind: "issue", number: 58 } } });
    await page.findByRole("article", { name: "reviewer-bot commented" });
    const box = page.getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement;
    expect(page.getByRole("button", { name: "Comment" })).toHaveProperty("disabled", true);

    fireEvent.input(box, { target: { value: "Fixed on the branch." } });
    fireEvent.click(page.getByRole("button", { name: "Comment" }));
    expect(page.getByRole("button", { name: "Commenting…" })).toHaveProperty("disabled", true);
    await settle();

    expect(callsOf(page.conn, "github.comment")).toEqual([{ project_id: "feresa", number: 58, body: "Fixed on the branch." }]);
    const comments = page.getAllByRole("article", { name: "KaiC5504 commented" });
    expect(comments.at(-1)!.textContent).toContain("Fixed on the branch.");
    expect((page.getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement).value).toBe("");
    page.getByText(/3 comments/);
  });

  it("close_issue_changes_the_state", async () => {
    const page = renderPage({ view: { open: { kind: "issue", number: 58 } } });
    await page.findByRole("article", { name: "reviewer-bot commented" });
    expect(page.container.querySelector(".gh-state")!.textContent).toBe("Open");

    fireEvent.click(page.getByRole("button", { name: "Close issue" }));
    page.getByRole("button", { name: "Closing…" });
    await settle();
    expect(callsOf(page.conn, "github.set_state")).toEqual([{ project_id: "feresa", kind: "issue", number: 58, open: false }]);
    expect(page.container.querySelector(".gh-state")!.textContent).toBe("Closed");
    expect(page.container.querySelector(".gh-state")!.classList.contains("gh-tone-done")).toBe(true);

    fireEvent.click(page.getByRole("button", { name: "Reopen issue" }));
    await settle();
    expect(page.container.querySelector(".gh-state")!.textContent).toBe("Open");
  });

  it("gh_missing_shows_the_install_command", async () => {
    const page = renderPage({ seed: { ...githubFixtures, github: { ...githubFixtures.github, status: { state: "missing" } } } });
    await page.findByText("GitHub CLI is not installed");
    page.getByText("winget install GitHub.cli");
    expect(page.queryByRole("list", { name: "Issues" })).toBeNull();
    page.getByRole("button", { name: "Try again" });
  });

  it("signed_out_shows_gh_auth_login", async () => {
    const page = renderPage({ seed: { ...githubFixtures, github: { ...githubFixtures.github, status: { state: "signed_out" } } } });
    await page.findByText("Sign in to GitHub");
    page.getByText("gh auth login");
  });

  it("no_project_shows_the_empty_state", async () => {
    const page = renderPage({ seed: { ...githubFixtures, projects: [], sessions: [], threads: [] } });
    await page.findByText("No project yet");
    expect(page.queryByRole("button", { name: /Issues/ })).toBeNull();
    page.getByRole("heading", { name: "GitHub" });
  });

  it("a_list_that_fails_says_why_in_place_and_retries", async () => {
    const page = renderPage();
    const request = page.conn.request.bind(page.conn);
    let fail = true;
    page.conn.request = async (method, params) => {
      if (method === "github.list" && fail) throw new Error("gh timed out after 30 s.");
      return request(method, params);
    };
    fireEvent.click(await page.findByRole("button", { name: /^Pull requests/ }));
    await page.findByText("gh timed out after 30 s.");
    fail = false;
    fireEvent.click(page.getByRole("button", { name: "Retry" }));
    await page.findByRole("list", { name: "Pull requests" });
  });
});

/** Holds GitHub's fresh answers to `method` until the returned function lets them through; kept copies pass at once. */
function holdFresh(conn: FakeConnection, method: string) {
  const request = conn.request.bind(conn);
  const gates: (() => void)[] = [];
  let holding = true;
  conn.request = async (m, params) => {
    if (holding && m === method && (params as { cached?: boolean }).cached !== true) await new Promise<void>((go) => gates.push(go));
    return request(m, params);
  };
  return () => {
    holding = false;
    for (const go of gates.splice(0)) go();
  };
}

describe("kept copies and fetching ahead", () => {
  it("a_kept_list_shows_at_once_and_the_fresh_one_replaces_it_in_place", async () => {
    const seed = structuredClone(githubFixtures);
    const open = seed.github.pages!.issue!.filter((s) => s.state === "open").slice(0, 30);
    seed.github.kept = { pages: { issue: { items: [{ ...open[0]!, title: "An older title" }, ...open.slice(1)], total: 44, cursor: "30" } } };
    const page = renderPage({ seed });
    const release = holdFresh(page.conn, "github.list");

    await page.findByText("An older title");
    const scroller = page.container.querySelector(".gh-items")!;
    expect(scroller.getAttribute("aria-busy")).toBe("true");
    const unchanged = rowOf(page.container, 57);

    release();
    await page.findByText("Terminal loses its scrollback after a core update");
    expect(page.queryByText("An older title")).toBeNull();
    expect(rowOf(page.container, 57)).toBe(unchanged);
    expect(rows(page.container)).toHaveLength(30);
    expect(scroller.getAttribute("aria-busy")).toBe("false");
  });

  it("a_kept_empty_list_says_none_at_once_while_github_answers", async () => {
    const seed = structuredClone(githubFixtures);
    seed.github.counts = { issues: 44, pulls: 3 };
    seed.github.kept = { pages: { pull: { items: [], total: 0 } } };
    const page = renderPage({ seed });
    const release = holdFresh(page.conn, "github.list");
    fireEvent.click(await page.findByRole("button", { name: /Pull requests/ }));

    await page.findByText("No open pull requests.");
    expect(page.container.querySelector(".gh-skeleton-row")).toBeNull();
    expect(page.container.querySelector(".gh-items")!.getAttribute("aria-busy")).toBe("true");
    release();
  });

  it("counts_of_none_open_say_so_before_the_list_comes", async () => {
    const seed = structuredClone(githubFixtures);
    seed.github.counts = { issues: 44, pulls: 0 };
    const page = renderPage({ seed });
    const release = holdFresh(page.conn, "github.list");
    await page.findByRole("button", { name: "Issues 44" });
    fireEvent.click(page.getByRole("button", { name: /Pull requests/ }));

    await page.findByText("No open pull requests.");
    expect(page.container.querySelector(".gh-skeleton-row")).toBeNull();
    fireEvent.click(page.getByRole("button", { name: "Closed" }));
    await settle();
    expect(page.container.querySelector(".gh-skeleton-row")).not.toBeNull();
    release();
  });

  it("a_kept_issue_shows_at_once_and_what_is_typed_survives_the_fresh_one", async () => {
    const seed = structuredClone(githubFixtures);
    const fresh = seed.github.issues![58]!;
    seed.github.kept = { issues: { 58: { ...fresh, body_html: "<p>The body as it was.</p>" } } };
    const page = renderPage({ seed, view: { open: { kind: "issue", number: 58 } } });
    const release = holdFresh(page.conn, "github.issue");

    await page.findByText("The body as it was.");
    const scroll = page.container.querySelector(".gh-scroll")!;
    expect(scroll.getAttribute("aria-busy")).toBe("true");
    const comment = page.getByRole("article", { name: "reviewer-bot commented" });
    fireEvent.input(page.getByRole("textbox", { name: "Comment" }), { target: { value: "Half a reply" } });

    release();
    await page.findByText(/After an update that restarts the core/);
    expect(page.queryByText("The body as it was.")).toBeNull();
    expect(page.getByRole("article", { name: "reviewer-bot commented" })).toBe(comment);
    expect((page.getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement).value).toBe("Half a reply");
    expect(scroll.getAttribute("aria-busy")).toBe("false");
  });

  it("top_rows_are_fetched_ahead_two_at_a_time_and_a_resting_pointer_goes_first", async () => {
    const page = renderPage();
    const request = page.conn.request.bind(page.conn);
    const gates: (() => void)[] = [];
    const asked: number[] = [];
    page.conn.request = async (method, params) => {
      if (method === "github.issue") {
        asked.push((params as { number: number }).number);
        await new Promise<void>((go) => gates.push(go));
      }
      return request(method, params);
    };
    await page.findByRole("list", { name: "Issues" });
    await settle();
    expect(asked).toEqual([58, 57]);

    const rest = (number: number) => fireEvent.pointerEnter(within(rowOf(page.container, number) as HTMLElement).getByRole("button"));
    rest(43);
    fireEvent.pointerLeave(within(rowOf(page.container, 43) as HTMLElement).getByRole("button"));
    rest(40);
    await new Promise((resolve) => setTimeout(resolve, 150));
    gates.shift()!();
    await settle();
    expect(asked).toEqual([58, 57, 40]);

    while (gates.length > 0) {
      gates.shift()!();
      await settle();
    }
    expect(asked).toEqual([58, 57, 40, 55, 54, 44]);

    // An item fetched just now opens as it is, without asking GitHub again.
    fireEvent.click(within(rowOf(page.container, 58) as HTMLElement).getByRole("button"));
    page.getByRole("article", { name: "reviewer-bot commented" });
    expect(asked.filter((n) => n === 58)).toHaveLength(1);
  });

  it("a_kept_pull_request_shows_its_kept_files_until_the_fresh_ones_come", async () => {
    const seed = structuredClone(githubFixtures);
    const fresh = seed.github.files![59]!;
    seed.github.kept = { pulls: { 59: seed.github.pulls![59]! }, files: { 59: [{ ...fresh[0]!, path: "src/kept_before.rs" }] } };
    const page = renderPage({ seed, view: { kind: "pull", open: { kind: "pull", number: 59 } } });
    const release = holdFresh(page.conn, "github.pull_files");

    fireEvent.click(await page.findByRole("tab", { name: /^Files changed/ }));
    const files = within(await page.findByRole("tablist", { name: "Files" }));
    expect(files.getAllByRole("tab").map((f) => f.getAttribute("title"))).toEqual(["src/kept_before.rs"]);

    release();
    await settle();
    expect(files.getAllByRole("tab").map((f) => f.getAttribute("title"))).toEqual(fresh.map((f) => f.path));
  });

  it("pull_requests_fetched_ahead_fetch_their_files_only_when_they_change_few", async () => {
    const seed = structuredClone(githubFixtures);
    const page = renderPage({ seed, view: { kind: "pull" } });
    await page.findByRole("list", { name: "Pull requests" });
    for (let i = 0; i < 5; i++) await settle();
    expect(callsOf(page.conn, "github.pull").map((p) => p.number)).toContain(59);
    expect(callsOf(page.conn, "github.pull_files")).toEqual([{ project_id: "feresa", number: 59 }]);

    seed.github.pulls![59]!.changed_files = 223;
    const big = renderPage({ seed, view: { kind: "pull" } });
    await big.findAllByRole("list", { name: "Pull requests" });
    for (let i = 0; i < 5; i++) await settle();
    expect(callsOf(big.conn, "github.pull").map((p) => p.number)).toContain(59);
    expect(callsOf(big.conn, "github.pull_files")).toEqual([]);
  });
});

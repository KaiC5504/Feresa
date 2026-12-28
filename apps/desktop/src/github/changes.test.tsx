import { cleanup, fireEvent, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RpcFailure } from "../client/connection";
import type { FakeConnection } from "../client/fake";
import { githubFixtures } from "../dev/githubFixtures";
import { localIssues } from "../dev/issueFixtures";
import type { GithubIssue } from "../protocol/GithubIssue";
import { forgetNewIssuePages } from "./NewIssue";
import { callsOf, renderPage, type Seed, settle } from "./testing";

const open = vi.hoisted(() => vi.fn());
vi.mock("../chat/links", async (original) => ({ ...(await original<typeof import("../chat/links")>()), openLink: open }));

beforeEach(() => {
  localStorage.clear();
  open.mockClear();
});
afterEach(() => {
  cleanup();
  forgetNewIssuePages();
});

type Page = ReturnType<typeof renderPage>;
const issue58 = githubFixtures.github!.issues![58]!;
const withIssue = (change: (issue: GithubIssue) => GithubIssue): Seed => ({
  ...githubFixtures,
  github: { ...githubFixtures.github, issues: { 58: change(structuredClone(issue58)) } },
});

async function openIssue(seed?: Seed) {
  const page = renderPage({ seed, view: { open: { kind: "issue", number: 58 } } });
  await page.findByRole("complementary", { name: "Details" });
  await settle();
  return page;
}
const changes = (page: Page, method = "github.change") => callsOf(page.conn, method).map((params) => params.change);
const click = (page: Page, name: string | RegExp) => fireEvent.click(page.getByRole("button", { name }));
const labels = (page: Page) => [...page.getByRole("region", { name: "Labels" }).querySelectorAll(".gh-label")].map((label) => label.textContent);
const comment = (page: Page, author: string) => within(page.getByRole("article", { name: `${author} commented` }));
const pick = (page: Page, name: string | RegExp) => {
  const menu = within(page.getByRole("menu"));
  const roles = ["menuitem", "menuitemcheckbox", "menuitemradio"] as const;
  fireEvent.click(roles.flatMap((role) => menu.queryAllByRole(role, { name }))[0] ?? menu.getByRole("menuitem", { name }));
};

/** Holds every answer to `method` until it is let go or refused. */
function hold(conn: FakeConnection, method: string, number = 58) {
  const request = conn.request.bind(conn);
  const waiting: { go(): void; refuse(error: Error): void }[] = [];
  conn.request = ((name: never, params: never) =>
    name === method && ((params as { number?: number }).number ?? number) === number
      ? new Promise((resolve, reject) => waiting.push({ go: () => request(name, params).then(resolve as never, reject), refuse: reject }))
      : request(name, params)) as typeof conn.request;
  return waiting;
}

describe("changing an issue", () => {
  it("labels_change_at_once_one_after_another_and_the_menu_stays_open", async () => {
    const page = await openIssue();
    const waiting = hold(page.conn, "github.change");
    click(page, "Change labels");
    const item = (name: string) => within(page.getByRole("menu")).getByRole("menuitemcheckbox", { name });
    const ui = item("ui");
    ui.focus();
    fireEvent.click(ui);
    expect(labels(page)).toEqual(["bug", "terminal", "ui"]);
    expect([document.activeElement, ui.getAttribute("aria-checked")]).toEqual([ui, "true"]);
    fireEvent.click(item("core"));
    await settle();
    expect(waiting).toHaveLength(1);
    waiting[0]!.go();
    await settle();
    expect(waiting).toHaveLength(2);
    expect(labels(page)).toEqual(["bug", "terminal", "ui", "core"]);
    waiting[1]!.go();
    await settle();
    expect(labels(page)).toEqual(["bug", "terminal", "ui", "core"]);
  });

  it("a_refused_change_goes_back_alone_and_says_why_where_it_was_made", async () => {
    const page = await openIssue();
    const waiting = hold(page.conn, "github.change");
    click(page, "Change labels");
    const item = (name: string) => within(page.getByRole("menu")).getByRole("menuitemcheckbox", { name });
    fireEvent.click(item("ui"));
    fireEvent.click(item("core"));
    await settle();
    waiting[0]!.refuse(new RpcFailure("unavailable", "You may not label here."));
    await settle();
    expect(labels(page)).toEqual(["bug", "terminal", "core"]);
    within(page.getByRole("menu")).getByText("You may not label here.");
    fireEvent.keyDown(page.getByRole("menu"), { key: "Escape" });
    within(page.getByRole("region", { name: "Labels" })).getByText("You may not label here.");
    waiting[1]!.go();
    await settle();
    expect(labels(page)).toEqual(["bug", "terminal", "core"]);
  });

  it("an_answer_asked_for_before_a_change_does_not_bring_the_old_state_back", async () => {
    const page = await openIssue();
    const reads = hold(page.conn, "github.issue");
    page.state().showGithub({ projectId: "feresa", kind: "issue" });
    await settle();
    // Past the time an item counts as fresh, so opening it again asks.
    const now = Date.now();
    vi.spyOn(Date, "now").mockReturnValue(now + 60_000);
    page.state().showGithub({ projectId: "feresa", open: { kind: "issue", number: 58 } });
    await settle();
    expect(reads).toHaveLength(1);
    const waiting = hold(page.conn, "github.change");
    click(page, "Pin to the top");
    reads[0]!.go();
    await settle();
    page.getByText("Pinned");
    waiting[0]!.go();
    await settle();
    expect(reads).toHaveLength(2);
    reads[1]!.go();
    await settle();
    page.getByText("Pinned");
    vi.restoreAllMocks();
  });

  it("the_list_follows_a_change", async () => {
    const page = await openIssue();
    click(page, "Edit the title");
    const field = page.getByRole("textbox", { name: "Title" });
    expect(document.activeElement).toBe(field);
    fireEvent.input(field, { target: { value: "Scrollback is gone" } });
    click(page, "Save");
    await settle();
    fireEvent.click(page.getByRole("button", { name: "Issues" }));
    await page.findByRole("button", { name: /Scrollback is gone/ });
    expect(page.queryByRole("button", { name: /Terminal loses its scrollback/ })).toBeNull();
  });

  it("assignees_and_the_milestone_change", async () => {
    const page = await openIssue();
    click(page, "Change assignees");
    pick(page, "reviewer-bot");
    fireEvent.keyDown(page.getByRole("menu"), { key: "Escape" });
    click(page, "Set a milestone");
    pick(page, /iPhone app/);
    expect(page.queryByRole("menu")).toBeNull();
    await settle();
    expect(changes(page)).toEqual([
      { type: "assignee", login: "reviewer-bot", on: true },
      { type: "milestone", number: 2 },
    ]);
    within(page.getByRole("region", { name: "Assignees" })).getByText("KaiC5504, reviewer-bot");
    within(page.getByRole("region", { name: "Milestone" })).getByText("iPhone app");
  });

  it("without_the_right_to_manage_the_values_show_and_only_subscribe_is_offered", async () => {
    const page = await openIssue(
      withIssue((issue) => ({ ...issue, details: { ...issue.details, can_manage: false }, around: { ...issue.around, can_edit: false, can_react: false } })),
    );
    expect(labels(page)).toEqual(["bug", "terminal"]);
    for (const name of ["Change labels", "Change assignees", "Set a milestone", "Pin to the top", "Lock the conversation", "Edit the title", "Add a sub-issue"])
      expect(page.queryByRole("button", { name })).toBeNull();
    page.getByRole("button", { name: "Unsubscribe" });
    const body = within(page.getByRole("article", { name: "KaiC5504 opened this" }));
    expect(body.queryByRole("button", { name: "Add a reaction" })).toBeNull();
    expect((body.getByRole("button", { name: "Thumbs up, 2" }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("the texts of an issue", () => {
  it("a_reaction_is_given_from_the_keyboard_and_taken_back_by_its_chip", async () => {
    const page = await openIssue();
    const smile = comment(page, "KaiC5504").getByRole("button", { name: "Add a reaction" });
    smile.focus();
    fireEvent.click(smile);
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(document.activeElement!.getAttribute("aria-label")).toBe("Thumbs down");
    fireEvent.click(document.activeElement!);
    expect(document.activeElement).toBe(smile);
    await settle();
    fireEvent.click(comment(page, "KaiC5504").getByRole("button", { name: "Thumbs down, 1" }));
    await settle();
    expect(changes(page)).toEqual([
      { type: "reaction", id: "c2", kind: "thumbs_down", on: true },
      { type: "reaction", id: "c2", kind: "thumbs_down", on: false },
    ]);
    expect(comment(page, "KaiC5504").queryByRole("button", { name: /Thumbs down/ })).toBeNull();
  });

  it("only_ones_own_texts_can_be_edited_and_deleted", async () => {
    const page = await openIssue();
    const offered = () => [...page.getByRole("menu").querySelectorAll("button")].map((button) => button.textContent);
    fireEvent.click(comment(page, "reviewer-bot").getByRole("button", { name: /^More/ }));
    expect(offered()).toEqual(["Quote in a reply", "Copy link"]);
    fireEvent.keyDown(page.getByRole("menu"), { key: "Escape" });
    fireEvent.click(comment(page, "KaiC5504").getByRole("button", { name: /^More/ }));
    expect(offered()).toEqual(["Quote in a reply", "Copy link", "Edit", "Delete"]);
  });

  const editComment = (page: Page) => {
    fireEvent.click(comment(page, "KaiC5504").getByRole("button", { name: /^More/ }));
    pick(page, "Edit");
    return page.getByRole("textbox", { name: "Edit the comment" }) as HTMLTextAreaElement;
  };

  it("an_edit_stays_open_with_its_text_while_the_issue_is_read_again_and_the_page_is_left", async () => {
    const page = await openIssue();
    const field = editComment(page);
    expect(field.value).toBe("The store keeps it; the new core does not read it back.");
    expect((page.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.input(field, { target: { value: "Half a sentence" } });
    // Somebody reacts to that very comment; a change of the owner's then reads the issue again.
    await page.conn.request("github.change", { project_id: "feresa", kind: "issue", number: 58, change: { type: "reaction", id: "c2", kind: "eyes", on: true } });
    click(page, "Pin to the top");
    await settle();
    expect(page.getByRole("textbox", { name: "Edit the comment" })).toBe(field);
    expect(field.value).toBe("Half a sentence");
    fireEvent.keyDown(field, { key: "Escape" });
    click(page, "Issues");
    fireEvent.click(await page.findByRole("button", { name: /Terminal loses its scrollback/ }));
    expect((page.getByRole("textbox", { name: "Edit the comment" }) as HTMLTextAreaElement).value).toBe("Half a sentence");
  });

  it("a_text_changed_meanwhile_keeps_the_edit_and_a_second_save_goes_over_it", async () => {
    const page = await openIssue();
    const field = editComment(page);
    fireEvent.input(field, { target: { value: "Mine" } });
    const was = "The store keeps it; the new core does not read it back.";
    await page.conn.request("github.change", { project_id: "feresa", kind: "issue", number: 58, change: { type: "edit_comment", id: "c2", was, body: "Theirs" } });
    click(page, "Save");
    await page.findByText(/changed meanwhile/);
    expect(field.value).toBe("Mine");
    // What it says now shows under the editor.
    await waitFor(() => comment(page, "KaiC5504").getByText("Theirs"));
    click(page, "Save over it");
    await waitFor(() => expect(page.queryByRole("textbox", { name: "Edit the comment" })).toBeNull());
    expect(changes(page).at(-1)).toEqual({ type: "edit_comment", id: "c2", was: "Theirs", body: "Mine" });
    comment(page, "KaiC5504").getByText("Mine");
  });

  it("choosing_edit_again_keeps_what_is_typed_and_goes_back_to_it", async () => {
    const page = await openIssue();
    const field = editComment(page);
    fireEvent.input(field, { target: { value: "Half a sentence" } });
    page.getByRole("textbox", { name: "Comment" }).focus();
    expect(editComment(page)).toBe(field);
    expect(field.value).toBe("Half a sentence");
    expect(document.activeElement).toBe(field);
  });

  it("after_a_save_the_focus_goes_to_the_texts_menu_unless_the_owner_went_elsewhere", async () => {
    const page = await openIssue();
    const waiting = hold(page.conn, "github.change");
    const box = page.getByRole("textbox", { name: "Comment" });
    const saved = async (then: () => void) => {
      fireEvent.input(editComment(page), { target: { value: `Edit ${waiting.length}` } });
      click(page, "Save");
      then();
      await settle();
      waiting.at(-1)!.go();
      await waitFor(() => expect(page.queryByRole("textbox", { name: "Edit the comment" })).toBeNull());
      return document.activeElement;
    };
    expect(await saved(() => box.focus())).toBe(box);
    expect(await saved(() => {})).toBe(comment(page, "KaiC5504").getByRole("button", { name: /^More/ }));
    click(page, "Edit the title");
    fireEvent.input(page.getByRole("textbox", { name: "Title" }), { target: { value: "Another" } });
    click(page, "Save");
    box.focus();
    await settle();
    waiting.at(-1)!.go();
    await waitFor(() => expect(page.queryByRole("textbox", { name: "Title" })).toBeNull());
    expect(document.activeElement).toBe(box);
  });

  it("a_title_changed_meanwhile_by_a_category_keeps_the_typed_one_and_a_second_save_goes_over_it", async () => {
    const seed = withIssue((issue) => ({ ...issue, summary: { ...issue.summary, title: "[BUG] It is lost" } }));
    const meta = githubFixtures.github!.meta!;
    const page = await openIssue({ ...seed, github: { ...seed!.github, meta: { ...meta, labels: [...meta.labels, { name: "feature", color: "2da44e" }] } } });
    click(page, "Edit the title");
    const field = page.getByRole("textbox", { name: "Title" }) as HTMLInputElement;
    fireEvent.input(field, { target: { value: "[BUG] It is gone" } });
    click(page, "Change labels");
    fireEvent.click(within(page.getByRole("menu")).getByRole("menuitemcheckbox", { name: "Feature" }));
    fireEvent.keyDown(page.getByRole("menu"), { key: "Escape" });
    await settle();
    click(page, "Save");
    await page.findByText(/changed meanwhile/);
    expect(field.value).toBe("[BUG] It is gone");
    await waitFor(() => expect(page.getByText(/^It says now/).textContent).toBe("It says now: [FEATURE] It is lost"));
    click(page, "Save over it");
    await waitFor(() => expect(page.queryByRole("textbox", { name: "Title" })).toBeNull());
    expect(changes(page).slice(1)).toEqual([
      { type: "title", was: "[BUG] It is lost", title: "[BUG] It is gone" },
      { type: "title", was: "[FEATURE] It is lost", title: "[BUG] It is gone" },
    ]);
    page.getByRole("heading", { name: /\[BUG\] It is gone/ });
  });

  it("a_comment_on_its_way_is_not_posted_twice_and_only_its_own_words_leave_the_box", async () => {
    const page = await openIssue();
    const waiting = hold(page.conn, "github.comment");
    const box = () => page.getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement;
    const back = async () => {
      click(page, "Issues");
      fireEvent.click(await page.findByRole("button", { name: /Terminal loses its scrollback/ }));
    };
    fireEvent.input(box(), { target: { value: "Once" } });
    click(page, "Comment");
    await back();
    expect((page.getByRole("button", { name: "Commenting…" }) as HTMLButtonElement).disabled).toBe(true);
    await settle();
    waiting[0]!.go();
    await waitFor(() => expect(box().value).toBe(""));
    expect(waiting).toHaveLength(1);
    fireEvent.input(box(), { target: { value: "Twice" } });
    click(page, "Comment");
    fireEvent.input(box(), { target: { value: "Another one" } });
    await settle();
    waiting[1]!.go();
    await page.findByText("Twice");
    expect(box().value).toBe("Another one");
    fireEvent.click(await page.findByRole("button", { name: "Comment" }));
    await back();
    await settle();
    waiting[2]!.refuse(new RpcFailure("unavailable", "GitHub did not answer."));
    await page.findByText("GitHub did not answer.");
    expect(box().value).toBe("Another one");
  });

  it("an_edit_outlives_its_deleted_comment", async () => {
    const page = await openIssue();
    fireEvent.input(editComment(page), { target: { value: "Still mine" } });
    await page.conn.request("github.change", { project_id: "feresa", kind: "issue", number: 58, change: { type: "delete_comment", id: "c2" } });
    click(page, "Pin to the top");
    await page.findByText(/This comment is gone/);
    expect((page.getByRole("textbox", { name: "Edit the comment" }) as HTMLTextAreaElement).value).toBe("Still mine");
    expect((page.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(true);
    click(page, "Cancel");
    expect(page.queryByText(/This comment is gone/)).toBeNull();
  });

  it("deleting_asks_first_and_a_refusal_shows_in_the_question", async () => {
    const page = await openIssue();
    const waiting = hold(page.conn, "github.change");
    const ask = () => {
      fireEvent.click(comment(page, "KaiC5504").getByRole("button", { name: /^More/ }));
      pick(page, "Delete");
      return within(page.getByRole("dialog", { name: "Delete this comment?" }));
    };
    const dialog = ask();
    expect(document.activeElement).toBe(dialog.getByRole("button", { name: "Cancel" }));
    fireEvent.click(document.activeElement!);
    await settle();
    expect(waiting).toHaveLength(0);
    fireEvent.click(ask().getByRole("button", { name: "Delete" }));
    await settle();
    expect(page.queryByRole("article", { name: "KaiC5504 commented" })).toBeNull();
    waiting[0]!.refuse(new RpcFailure("unavailable", "GitHub did not answer."));
    await settle();
    within(page.getByRole("dialog")).getByText("GitHub did not answer.");
    comment(page, "KaiC5504");
    fireEvent.click(within(page.getByRole("dialog")).getByRole("button", { name: "Delete" }));
    await settle();
    waiting[1]!.go();
    await waitFor(() => expect(page.queryByRole("dialog")).toBeNull());
    expect(page.queryByRole("article", { name: "KaiC5504 commented" })).toBeNull();
  });

  it("a_quote_goes_after_what_is_typed_and_takes_the_focus", async () => {
    const page = await openIssue(withIssue((issue) => ({ ...issue, markdown: "One\n\nTwo" })));
    const box = page.getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement;
    fireEvent.input(box, { target: { value: "Hello" } });
    fireEvent.click(within(page.getByRole("article", { name: "KaiC5504 opened this" })).getByRole("button", { name: /^More/ }));
    pick(page, "Quote in a reply");
    expect(box.value).toBe("Hello\n\n> One\n>\n> Two\n\n");
    expect(document.activeElement).toBe(box);
  });

  it("the_link_of_a_comment_is_copied", async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { clipboard: { writeText } }));
    const page = await openIssue();
    fireEvent.click(comment(page, "reviewer-bot").getByRole("button", { name: /^More/ }));
    pick(page, "Copy link");
    await page.findByText("Link copied");
    expect(writeText).toHaveBeenCalledWith("https://github.com/KaiC5504/Feresa/issues/58#issuecomment-1");
    vi.unstubAllGlobals();
  });
});

describe("closing and sub-issues", () => {
  it("closes_as_a_duplicate_of_an_issue_found_by_number", async () => {
    const page = await openIssue();
    click(page, "Close as");
    pick(page, /Duplicate of/);
    fireEvent.input(page.getByRole("textbox", { name: "Number or words of an issue" }), { target: { value: "#54" } });
    await waitFor(() => pick(page, /Ctrl\+Tab should cycle/));
    await settle();
    expect(callsOf(page.conn, "github.set_state")).toEqual([
      { project_id: "feresa", kind: "issue", number: 58, open: false, closed_as: "duplicate", duplicate_of: 54 },
    ]);
    const state = page.container.querySelector(".gh-state")!;
    expect([state.textContent, state.classList.contains("gh-tone-closed")]).toEqual(["Duplicate", true]);
    page.getByText(/closed this as a duplicate of #54/);
    click(page, "#54");
    expect(page.state().github()?.open).toEqual({ kind: "issue", number: 54 });
  });

  it("a_number_means_that_very_issue_also_when_others_begin_with_it", async () => {
    const third = { ...issue58.summary, number: 3, title: "The third", state: "completed" as const, url: "https://github.com/KaiC5504/Feresa/issues/3" };
    const pages = githubFixtures.github!.pages!;
    const page = await openIssue({ ...githubFixtures, github: { ...githubFixtures.github, pages: { ...pages, issue: [...pages.issue!, third] } } });
    click(page, "Close as");
    pick(page, /Duplicate of/);
    await within(page.getByRole("menu")).findByRole("menuitem", { name: /Ctrl\+Tab/ });
    const field = page.getByRole("textbox", { name: "Number or words of an issue" });
    fireEvent.input(field, { target: { value: "#3" } });
    const found = () => within(page.getByRole("menu")).getAllByRole("menuitem").map((item) => item.textContent);
    expect(found()).toContain("Smaller fix number 6#39");
    fireEvent.keyDown(field, { key: "Enter" });
    await settle();
    expect(callsOf(page.conn, "github.set_state")).toEqual([]);
    await waitFor(() => expect(found()[0]).toBe("The third#3"));
    fireEvent.keyDown(field, { key: "Enter" });
    await settle();
    expect(callsOf(page.conn, "github.set_state").map((call) => call.duplicate_of)).toEqual([3]);
  });

  it("asks_github_only_for_words_no_known_issue_has", async () => {
    const page = await openIssue();
    click(page, "Close as");
    pick(page, /Duplicate of/);
    await within(page.getByRole("menu")).findByRole("menuitem", { name: /Ctrl\+Tab/ });
    const lists = () => callsOf(page.conn, "github.list").filter((call) => call.query !== "" && !String(call.query).startsWith("updated:"));
    const field = page.getByRole("textbox", { name: "Number or words of an issue" });
    fireEvent.input(field, { target: { value: "ctrl+tab" } });
    expect(within(page.getByRole("menu")).getAllByRole("menuitem")).toHaveLength(1);
    fireEvent.input(field, { target: { value: "elsewhere said" } });
    page.getByText("Searching…");
    await page.findByText("No issue found.");
    expect(lists().map((call) => [call.query, call.closed])).toEqual([
      ["elsewhere said", false],
      ["elsewhere said", true],
    ]);
  });

  it("sub_issues_are_added_taken_out_and_opened_and_another_repositorys_only_opens", async () => {
    const page = await openIssue();
    const card = within(page.getByRole("region", { name: "Sub-issues" }));
    card.getByText(/1 of 3 done/);
    expect(card.queryByRole("button", { name: "Take out #7" })).toBeNull();
    fireEvent.click(card.getByRole("button", { name: /xtermjs\/xterm.js#7/ }));
    expect(open).toHaveBeenCalledWith("https://github.com/xtermjs/xterm.js/issues/7");
    fireEvent.click(card.getByRole("button", { name: "Take out #57" }));
    fireEvent.click(card.getByRole("button", { name: "Add a sub-issue" }));
    await within(page.getByRole("menu")).findByRole("menuitem", { name: /Ctrl\+Tab/ });
    const entries = () => within(page.getByRole("menu")).getAllByRole("menuitem").map((item) => item.textContent);
    expect(entries().some((text) => /#58$|#51$/.test(text!))).toBe(false);
    await waitFor(() => pick(page, /Ctrl\+Tab should cycle/));
    await settle();
    expect(changes(page)).toEqual([
      { type: "sub_issue", number: 57, on: false },
      { type: "sub_issue", number: 54, on: true },
    ]);
    fireEvent.click(within(page.getByRole("region", { name: "Sub-issues" })).getByRole("button", { name: /Ctrl\+Tab should cycle/ }));
    expect(page.state().github()?.open).toEqual({ kind: "issue", number: 54 });
  });

  it("enter_in_the_field_picks_an_issue_and_never_the_new_one", async () => {
    const page = await openIssue();
    fireEvent.click(within(page.getByRole("region", { name: "Sub-issues" })).getByRole("button", { name: "Add a sub-issue" }));
    await within(page.getByRole("menu")).findByRole("menuitem", { name: /Ctrl\+Tab/ });
    const field = page.getByRole("textbox", { name: "Number or words of an issue" });
    fireEvent.input(field, { target: { value: "nothing says this" } });
    fireEvent.keyDown(field, { key: "Enter" });
    expect(page.queryByRole("heading", { name: "New sub-issue" })).toBeNull();
    fireEvent.input(field, { target: { value: "ctrl+tab" } });
    fireEvent.keyDown(field, { key: "Enter" });
    await settle();
    expect(changes(page)).toEqual([{ type: "sub_issue", number: 54, on: true }]);
  });

  it("a_new_issue_does_not_take_the_owner_away_from_where_they_went_meanwhile", async () => {
    const page = await openIssue(withIssue((issue) => ({ ...issue, sub_issues: [] })));
    const creating = hold(page.conn, "github.create_issue");
    const putting = hold(page.conn, "github.change");
    const create = (title: string) => {
      fireEvent.input(page.getByRole("textbox", { name: "Title" }), { target: { value: title } });
      click(page, "Create issue");
    };
    click(page, "Add a sub-issue");
    pick(page, "New sub-issue");
    create("A part of it");
    await settle();
    creating[0]!.go();
    await settle();
    page.state().showGithub({ projectId: "feresa", kind: "pull" });
    await settle();
    putting[0]!.go();
    await settle();
    expect(page.state().github()).toMatchObject({ kind: "pull" });
    expect(page.state().github()?.open).toBeUndefined();

    page.state().showGithub({ projectId: "feresa", kind: "issue", form: "new_issue" });
    create("On its own");
    page.state().showGithub({ projectId: "feresa", kind: "pull" });
    page.state().showGithub({ projectId: "feresa", kind: "issue", form: "new_issue" });
    expect((page.getByRole("button", { name: "Creating…" }) as HTMLButtonElement).disabled).toBe(true);
    page.state().showGithub({ projectId: "feresa", kind: "pull" });
    await settle();
    creating[1]!.go();
    await settle();
    expect(page.state().github()).toMatchObject({ kind: "pull" });
    expect(page.state().github()?.open).toBeUndefined();
  });

  it("a_new_sub_issue_that_could_not_be_put_under_its_parent_is_not_made_twice", async () => {
    const page = await openIssue(withIssue((issue) => ({ ...issue, sub_issues: [] })));
    click(page, "Add a sub-issue");
    pick(page, "New sub-issue");
    page.getByRole("heading", { name: "New sub-issue" });
    const waiting = hold(page.conn, "github.change");
    fireEvent.input(page.getByRole("textbox", { name: "Title" }), { target: { value: "A part of it" } });
    click(page, "Create issue");
    await settle();
    waiting[0]!.refuse(new RpcFailure("unavailable", "GitHub did not answer."));
    await page.findByText("#61 is created, but it is not under #58: GitHub did not answer.");
    click(page, "Try again");
    await settle();
    waiting[1]!.go();
    await page.findByRole("article", { name: "KaiC5504 opened this" });
    expect(page.state().github()?.open).toEqual({ kind: "issue", number: 61 });
    page.getByRole("button", { name: "#58 Terminal loses its scrollback after a core update" });
    expect(callsOf(page.conn, "github.create_issue")).toHaveLength(1);
  });
});

describe("what is not offered", () => {
  it("a_pull_request_has_no_pin_sub_issues_or_reasons_to_close", async () => {
    const page = renderPage({ view: { kind: "pull", open: { kind: "pull", number: 59 } } });
    await page.findByRole("complementary", { name: "Details" });
    for (const name of ["Change labels", "Change assignees", "Set a milestone", "Unsubscribe", "Lock the conversation", "Close pull request"]) page.getByRole("button", { name });
    for (const name of ["Pin to the top", "Add a sub-issue", "Close as"]) expect(page.queryByRole("button", { name })).toBeNull();
    const review = within(page.getByRole("article", { name: "reviewer-bot reviewed" }));
    fireEvent.click(review.getByRole("button", { name: "Eyes, 1" }));
    await settle();
    expect(changes(page)).toEqual([{ type: "reaction", id: "rc1", kind: "eyes", on: false }]);
  });

  it("an_issue_feresa_keeps_has_labels_edits_and_reasons_and_nothing_only_github_has", async () => {
    const page = renderPage({ seed: { ...githubFixtures, localIssues: { notes: localIssues.lockbox! } }, view: { projectId: "notes" } });
    fireEvent.click(await page.findByRole("button", { name: /Copying a password/ }));
    await page.findByRole("complementary", { name: "Details" });
    await settle();
    for (const name of ["Change assignees", "Set a milestone", "Unsubscribe", "Subscribe", "Pin to the top", "Lock the conversation", "Add a sub-issue", "Add a reaction"])
      expect(page.queryByRole("button", { name })).toBeNull();
    fireEvent.click(comment(page, "You").getByRole("button", { name: /^More/ }));
    expect([...page.getByRole("menu").querySelectorAll("button")].map((button) => button.textContent)).toEqual(["Quote in a reply", "Edit", "Delete"]);
    fireEvent.keyDown(page.getByRole("menu"), { key: "Escape" });
    click(page, "Change labels");
    fireEvent.click(within(page.getByRole("menu")).getByRole("menuitemcheckbox", { name: "Low" }));
    fireEvent.keyDown(page.getByRole("menu"), { key: "Escape" });
    await settle();
    expect(changes(page, "local_issues.change")).toEqual([{ type: "label", name: "priority: low", on: true }]);
    expect(labels(page)).toEqual(["bug", "priority: low"]);
    click(page, "Close as");
    pick(page, /Not planned/);
    await settle();
    expect(page.container.querySelector(".gh-state")!.textContent).toBe("Not planned");
    expect(page.conn.calls.filter((call) => call.method === "github.change" || call.method === "github.set_state")).toEqual([]);
  });
});

import { cleanup, fireEvent, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { RpcFailure } from "../client/connection";
import { githubFixtures } from "../dev/githubFixtures";
import type { GithubPage } from "../protocol/GithubPage";
import type { PrPreview } from "../protocol/PrPreview";
import type { WrittenIssue } from "../protocol/WrittenIssue";
import { forgetNewIssuePages } from "./NewIssue";
import { callsOf, renderPage, settle } from "./testing";

beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  forgetNewIssuePages();
});

const NEW_ISSUE = 59 + 2;

describe("new issue", () => {
  it("new_issue_needs_a_title_then_creates_and_opens_it", async () => {
    const page = renderPage();
    fireEvent.click(await page.findByRole("button", { name: "New issue" }));
    page.getByRole("heading", { name: "New issue" });
    const create = page.getByRole("button", { name: "Create issue" });
    expect(create).toHaveProperty("disabled", true);

    fireEvent.input(page.getByRole("textbox", { name: "Title" }), { target: { value: "   " } });
    expect(create).toHaveProperty("disabled", true);
    fireEvent.input(page.getByRole("textbox", { name: "Title" }), { target: { value: "Ctrl+Tab should skip closed chats" } });
    fireEvent.input(page.getByRole("textbox", { name: "Description" }), { target: { value: "It lands on a closed one." } });
    fireEvent.click(create);
    page.getByRole("button", { name: "Creating…" });
    await settle();

    expect(callsOf(page.conn, "github.create_issue")).toEqual([
      { project_id: "feresa", title: "Ctrl+Tab should skip closed chats", body: "It lands on a closed one.", labels: [], assignees: [] },
    ]);
    expect(page.state().github()).toEqual({ projectId: "feresa", kind: "issue", open: { kind: "issue", number: NEW_ISSUE } });
    page.getByRole("heading", { name: `Ctrl+Tab should skip closed chats #${NEW_ISSUE}` });
    await page.findByText("It lands on a closed one.");

    // A created issue leaves no draft behind.
    fireEvent.click(page.getByRole("button", { name: "Issues" }));
    fireEvent.click(await page.findByRole("button", { name: "New issue" }));
    expect((page.getByRole("textbox", { name: "Title" }) as HTMLInputElement).value).toBe("");
  });

  it("new_issue_preview_renders_markdown", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    const body = await page.findByRole("textbox", { name: "Description" });
    fireEvent.input(body, { target: { value: "**Steps**\n\n- open three chats\n- `Ctrl+Tab`" } });
    fireEvent.click(page.getByRole("tab", { name: "Preview" }));
    expect(page.queryByRole("textbox", { name: "Description" })).toBeNull();
    expect(page.container.querySelector(".gh-preview strong")?.textContent).toBe("Steps");
    expect(page.container.querySelector(".gh-preview code")?.textContent).toBe("Ctrl+Tab");

    fireEvent.click(page.getByRole("tab", { name: "Write" }));
    expect((page.getByRole("textbox", { name: "Description" }) as HTMLTextAreaElement).value).toContain("**Steps**");
  });

  it("a_description_dragged_to_a_height_keeps_it_through_the_preview", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    const body = (await page.findByRole("textbox", { name: "Description" })) as HTMLTextAreaElement;
    // As the browser does for a drag of the corner.
    body.style.height = "420px";
    fireEvent.click(page.getByRole("tab", { name: "Preview" }));
    fireEvent.click(page.getByRole("tab", { name: "Preview" }));
    fireEvent.click(page.getByRole("tab", { name: "Write" }));
    expect(page.getByRole("textbox", { name: "Description" }).style.height).toBe("420px");
  });

  it("labels_and_assignees_come_from_meta", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    fireEvent.input(await page.findByRole("textbox", { name: "Title" }), { target: { value: "Keys" } });
    await settle();

    fireEvent.click(page.getByRole("button", { name: "Add label" }));
    const labels = within(page.getByRole("menu", { name: "Labels" }));
    expect(labels.getAllByRole("menuitemcheckbox").map((i) => i.textContent)).toEqual(["bug", "terminal", "ui", "core", "keys"]);
    fireEvent.click(labels.getByRole("menuitemcheckbox", { name: "keys" }));
    fireEvent.click(page.getByRole("button", { name: "Add label" }));
    expect(within(page.getByRole("menu", { name: "Labels" })).getByRole("menuitemcheckbox", { name: "keys" }).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(within(page.getByRole("menu", { name: "Labels" })).getByRole("menuitemcheckbox", { name: "bug" }));

    fireEvent.click(page.getByRole("button", { name: "Add assignee" }));
    fireEvent.click(within(page.getByRole("menu", { name: "Assignees" })).getByRole("menuitemcheckbox", { name: "reviewer-bot" }));

    const picked = within(page.getByRole("group", { name: "Labels" }));
    picked.getByText("keys");
    picked.getByText("bug");
    fireEvent.click(picked.getByRole("button", { name: "Remove keys" }));
    expect(picked.queryByText("keys")).toBeNull();

    fireEvent.click(page.getByRole("button", { name: "Create issue" }));
    await settle();
    expect(callsOf(page.conn, "github.create_issue")[0]).toMatchObject({ labels: ["bug"], assignees: ["reviewer-bot"] });
    expect(callsOf(page.conn, "github.meta")).toEqual([{ project_id: "feresa" }]);
  });

  it("new_issue_form_survives_leaving_the_page_and_cancel_clears_it", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    fireEvent.input(await page.findByRole("textbox", { name: "Title" }), { target: { value: "Half a thought" } });
    fireEvent.click(page.getByRole("button", { name: "Issues" }));
    await page.findByRole("list", { name: "Issues" });
    cleanup();

    const again = renderPage({ view: { form: "new_issue" } });
    const title = (await again.findByRole("textbox", { name: "Title" })) as HTMLInputElement;
    expect(title.value).toBe("Half a thought");
    fireEvent.click(again.getByRole("button", { name: "Cancel" }));
    expect(again.state().github()?.form).toBeUndefined();
    fireEvent.click(await again.findByRole("button", { name: "New issue" }));
    expect((again.getByRole("textbox", { name: "Title" }) as HTMLInputElement).value).toBe("");
  });
});

type Page = ReturnType<typeof renderPage>;

/** Holds every `github.write_issue` until the test answers it; the fake core still records the call. */
function holdWrites(page: Page) {
  const writes: { resolve(written: WrittenIssue): void; reject(error: unknown): void }[] = [];
  const request = page.conn.request.bind(page.conn);
  page.conn.request = ((method: string, params: unknown) => {
    const answer = request(method as "hello", params as never);
    if (method !== "github.write_issue") return answer;
    return new Promise((resolve, reject) => writes.push({ resolve, reject }));
  }) as typeof page.conn.request;
  return writes;
}

const describeBox = (page: Page) => page.findByRole("textbox", { name: "Describe the problem" }) as Promise<HTMLTextAreaElement>;
const valueOf = (page: Page, name: string) => (page.getByRole("textbox", { name }) as HTMLInputElement).value;
const askStatus = (page: Page) => page.container.querySelector(".gh-ask-status[aria-live=polite]")!.textContent;
const runOf = (page: Page, at = 0) => callsOf(page.conn, "github.write_issue")[at]!.run;

describe("a created issue", () => {
  it("is_in_the_list_on_going_back_while_githubs_search_leaves_it_out", async () => {
    const page = renderPage();
    await page.findByRole("list", { name: "Issues" });
    await settle();
    const request = page.conn.request.bind(page.conn);
    page.conn.request = (async (method: string, params: unknown) => {
      const answer = await request(method as "hello", params as never);
      if (method !== "github.list") return answer;
      const list = answer as unknown as GithubPage;
      return { ...list, items: list.items.filter((s) => s.number !== NEW_ISSUE), total: list.total - 1 };
    }) as typeof page.conn.request;

    fireEvent.click(page.getByRole("button", { name: "New issue" }));
    fireEvent.input(page.getByRole("textbox", { name: "Title" }), { target: { value: "Keys stick" } });
    fireEvent.click(page.getByRole("button", { name: "Create issue" }));
    await settle();
    fireEvent.click(page.getByRole("button", { name: "Issues" }));
    within(await page.findByRole("list", { name: "Issues" })).getByText("Keys stick");
    await settle();
    await settle();
    within(page.getByRole("list", { name: "Issues" })).getByText("Keys stick");
  });
});

describe("claude writes the issue", () => {
  it("write_fills_the_form_and_nothing_is_posted_until_create_issue", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    const box = await describeBox(page);
    const write = page.getByRole("button", { name: "Write" });
    expect(write).toHaveProperty("disabled", true);
    expect(write.querySelector(".claude-mark")).not.toBeNull();
    expect(askStatus(page)).toBe("");
    page.getByText("or write it yourself");

    fireEvent.input(box, { target: { value: "  The model menu widens when I point at Default  " } });
    fireEvent.click(write);
    await settle();

    expect(callsOf(page.conn, "github.write_issue")).toEqual([
      { project_id: "feresa", run: expect.any(String), text: "The model menu widens when I point at Default", files: [] },
    ]);
    expect(valueOf(page, "Title")).toBe("[BUG] Fake issue from a description");
    expect(valueOf(page, "Description")).toBe("Written by the fake claude from: The model menu widens when I point at Default");
    const picked = within(page.getByRole("group", { name: "Labels" }));
    picked.getByText("bug");
    expect(picked.queryByText("made-up-label")).toBeNull();
    expect(box.value).toBe("");
    expect(callsOf(page.conn, "github.create_issue")).toEqual([]);

    fireEvent.click(page.getByRole("button", { name: "Create issue" }));
    await settle();
    expect(callsOf(page.conn, "github.create_issue")).toEqual([
      {
        project_id: "feresa",
        title: "[BUG] Fake issue from a description",
        body: "Written by the fake claude from: The model menu widens when I point at Default",
        labels: ["bug", "priority: medium"],
        assignees: [],
      },
    ]);
  });

  it("pasted_pictures_and_files_go_to_claude_and_can_be_taken_out", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    const writes = holdWrites(page);
    const box = await describeBox(page);
    const paste = (...files: File[]) => fireEvent.paste(box, { clipboardData: { files } });
    const write = page.getByRole("button", { name: "Write" });

    // Words alone are left to the box itself.
    expect(paste()).toBe(true);
    expect(paste(new File(["shot"], "image.png", { type: "image/png" }), new File(["one"], "core.log"), new File(["two"], "old.txt"))).toBe(false);
    const picture = (await page.findByRole("button", { name: "Remove image.png" })).parentElement!;
    expect(picture.querySelector("img")!.getAttribute("src")).toBe(`data:image/png;base64,${btoa("shot")}`);
    fireEvent.click(page.getByRole("button", { name: "Remove old.txt" }));
    expect(page.queryByText("old.txt")).toBeNull();

    // They say enough without a word.
    expect(write).toHaveProperty("disabled", false);
    fireEvent.click(write);
    expect(callsOf(page.conn, "github.write_issue")[0]).toMatchObject({
      text: "",
      files: [
        { name: "image.png", data_base64: btoa("shot") },
        { name: "core.log", data_base64: btoa("one") },
      ],
    });
    expect(page.queryByRole("button", { name: "Remove core.log" })).toBeNull();
    writes[0]!.reject(new RpcFailure("unavailable", "Claude did not finish within 5 minutes."));
    await settle();
    page.getByRole("button", { name: "Remove core.log" });

    fireEvent.click(write);
    writes[1]!.resolve({ title: "Crash", body: "It crashes.", labels: ["priority: low"] });
    await settle();
    expect(page.queryByText("core.log")).toBeNull();
    expect(page.queryByText("image.png")).toBeNull();
  });

  it("files_too_large_to_send_are_refused_before_they_are_read", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    const box = await describeBox(page);
    const huge = new File(["x"], "video.mp4");
    Object.defineProperty(huge, "size", { value: 30_000_000 });
    fireEvent.paste(box, { clipboardData: { files: [huge] } });
    expect(page.getByRole("alert").textContent).toBe("That is too large to send: the files for one issue must stay under 24 MB in all.");
    expect(page.queryByText("video.mp4")).toBeNull();
  });

  it("a_priority_the_project_has_no_label_for_lands_and_can_be_changed", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    fireEvent.input(await describeBox(page), { target: { value: "The panel flickers" } });
    await settle();
    fireEvent.click(page.getByRole("button", { name: "Write" }));
    await settle();
    const picked = within(page.getByRole("group", { name: "Labels" }));
    picked.getByText("priority: medium");
    fireEvent.click(picked.getByRole("button", { name: "Remove priority: medium" }));
    fireEvent.click(page.getByRole("button", { name: "Add label" }));
    fireEvent.click(within(page.getByRole("menu", { name: "Labels" })).getByRole("menuitemcheckbox", { name: "priority: high" }));
    fireEvent.click(page.getByRole("button", { name: "Create issue" }));
    await settle();
    expect(callsOf(page.conn, "github.create_issue")[0]).toMatchObject({ labels: ["bug", "priority: high"] });
  });

  it("while_claude_writes_stop_shows_and_only_the_projects_labels_land", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    const writes = holdWrites(page);
    const box = await describeBox(page);
    fireEvent.input(page.getByRole("textbox", { name: "Title" }), { target: { value: "My own title" } });
    fireEvent.input(box, { target: { value: "Ctrl+Tab lands on closed chats" } });
    const write = page.getByRole("button", { name: "Write" });
    fireEvent.keyDown(box, { key: "Enter", ctrlKey: true });

    expect(page.getByRole("button", { name: "Stop writing" })).toBe(write);
    expect(write.textContent).toBe("Stop");
    expect(page.queryByRole("button", { name: "Write" })).toBeNull();
    expect(askStatus(page)).toBe("Claude is writing the issue…");
    expect(box.readOnly).toBe(true);
    expect(box.value).toBe("Ctrl+Tab lands on closed chats");
    expect(page.getByRole("button", { name: "Create issue" })).toHaveProperty("disabled", true);

    writes[0]!.resolve({ title: "Ctrl+Tab lands on closed chats", body: "**Steps**", labels: ["keys", "made-up", "ui"] });
    await settle();
    expect(valueOf(page, "Title")).toBe("Ctrl+Tab lands on closed chats");
    expect(valueOf(page, "Description")).toBe("**Steps**");
    const picked = within(page.getByRole("group", { name: "Labels" }));
    picked.getByText("keys");
    picked.getByText("ui");
    expect(picked.queryByText("made-up")).toBeNull();
    expect(askStatus(page)).toBe("");
    expect(page.getByRole("button", { name: "Create issue" })).toHaveProperty("disabled", false);
    expect(callsOf(page.conn, "github.create_issue")).toEqual([]);
  });

  it("the_form_fills_in_as_claude_writes_and_is_as_before_when_that_is_stopped_or_fails", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    const writes = holdWrites(page);
    fireEvent.input(await describeBox(page), { target: { value: "The panel flickers" } });
    fireEvent.input(page.getByRole("textbox", { name: "Title" }), { target: { value: "My own title" } });
    const button = page.getByRole("button", { name: "Write" });
    const title = page.getByRole("textbox", { name: "Title" }) as HTMLInputElement;
    const body = page.getByRole("textbox", { name: "Description" }) as HTMLTextAreaElement;
    const wrote = async (at: number, title: string, body: string) => {
      page.conn.emit("github.issue_so_far", { run: runOf(page, at) as string, title, body });
      await settle();
    };

    fireEvent.click(button);
    expect(title.value).toBe("My own title");
    // What Claude writes would take the place of anything typed now.
    expect([title.readOnly, body.readOnly]).toEqual([true, true]);
    await wrote(0, "Panel fl", "");
    expect(title.value).toBe("Panel fl");
    await wrote(0, "Panel flickers", "It fli");
    expect([title.value, body.value]).toEqual(["Panel flickers", "It fli"]);
    page.conn.emit("github.issue_so_far", { run: "another window's", title: "Not this", body: "" });
    await settle();
    expect(title.value).toBe("Panel flickers");
    expect(page.getByRole("button", { name: "Create issue" })).toHaveProperty("disabled", true);

    fireEvent.click(button);
    expect([title.value, body.value]).toEqual(["My own title", ""]);
    await wrote(0, "Panel flickers late", "It flickers");
    expect(title.value).toBe("My own title");
    expect([title.readOnly, body.readOnly]).toEqual([false, false]);

    fireEvent.click(button);
    await wrote(1, "Panel", "It");
    writes[1]!.reject(new RpcFailure("unavailable", "Claude did not finish within 5 minutes."));
    await settle();
    expect([title.value, body.value]).toEqual(["My own title", ""]);

    fireEvent.click(button);
    await wrote(2, "Panel", "It");
    writes[2]!.resolve({ title: "Panel flickers", body: "It flickers.", labels: ["priority: low"] });
    await settle();
    expect([title.value, body.value]).toEqual(["Panel flickers", "It flickers."]);
  });

  it("stop_ends_the_run_and_its_answer_is_dropped", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    const writes = holdWrites(page);
    const box = await describeBox(page);
    fireEvent.input(box, { target: { value: "The panel flickers" } });
    const button = page.getByRole("button", { name: "Write" });
    button.focus();
    fireEvent.click(button);
    expect(document.activeElement).toBe(page.getByRole("button", { name: "Stop writing" }));
    fireEvent.click(button);
    await settle();

    expect(callsOf(page.conn, "github.write_issue_stop")).toEqual([{ project_id: "feresa", run: runOf(page) }]);
    expect(document.activeElement).toBe(page.getByRole("button", { name: "Write" }));
    expect(box.readOnly).toBe(false);
    expect(box.value).toBe("The panel flickers");

    writes[0]!.reject(new RpcFailure("conflict", "Stopped before Claude finished."));
    await settle();
    expect(page.queryByText("Stopped before Claude finished.")).toBeNull();
    expect(valueOf(page, "Title")).toBe("");

    // The next run has a name of its own, so the stop above can never reach it.
    fireEvent.click(button);
    expect(runOf(page, 1)).not.toBe(runOf(page));
  });

  it("a_failed_write_says_why_and_keeps_the_words", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    const writes = holdWrites(page);
    const box = await describeBox(page);
    fireEvent.input(box, { target: { value: "The panel flickers" } });
    fireEvent.click(page.getByRole("button", { name: "Write" }));
    writes[0]!.reject(new RpcFailure("unavailable", "Claude Code said: Not logged in · Please run /login"));
    await settle();

    expect(page.getByRole("alert").textContent).toBe("Claude Code said: Not logged in · Please run /login");
    expect(box.value).toBe("The panel flickers");
    expect(page.getByRole("button", { name: "Write" })).toHaveProperty("disabled", false);
    expect(valueOf(page, "Title")).toBe("");
  });

  it("claudes_answer_lands_after_leaving_the_page_and_coming_back", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    const writes = holdWrites(page);
    fireEvent.input(await describeBox(page), { target: { value: "The panel flickers" } });
    fireEvent.click(page.getByRole("button", { name: "Write" }));
    fireEvent.click(page.getByRole("button", { name: "Issues" }));
    await page.findByRole("list", { name: "Issues" });
    fireEvent.click(page.getByRole("button", { name: "New issue" }));
    await describeBox(page);
    expect(askStatus(page)).toBe("Claude is writing the issue…");

    writes[0]!.resolve({ title: "Panel flickers", body: "It flickers.", labels: [] });
    await settle();
    expect(valueOf(page, "Title")).toBe("Panel flickers");
  });

  it("an_answer_lands_in_its_own_projects_form_after_switching_project", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    const writes = holdWrites(page);
    fireEvent.input(await describeBox(page), { target: { value: "The panel flickers" } });
    fireEvent.click(page.getByRole("button", { name: "Write" }));

    page.state().showGithub({ projectId: "kazumi", form: "new_issue" });
    await settle();
    expect((await describeBox(page)).value).toBe("");
    expect(askStatus(page)).toBe("");
    writes[0]!.resolve({ title: "Panel flickers", body: "It flickers.", labels: [] });
    await settle();
    expect(valueOf(page, "Title")).toBe("");
    expect(valueOf(page, "Description")).toBe("");

    page.state().showGithub({ projectId: "feresa", form: "new_issue" });
    await settle();
    expect(valueOf(page, "Title")).toBe("Panel flickers");
    expect(valueOf(page, "Description")).toBe("It flickers.");
  });

  it("cancel_while_claude_writes_stops_the_run_and_its_answer_is_dropped", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    const writes = holdWrites(page);
    fireEvent.input(await describeBox(page), { target: { value: "The panel flickers" } });
    fireEvent.click(page.getByRole("button", { name: "Write" }));
    fireEvent.click(page.getByRole("button", { name: "Cancel" }));
    await settle();

    expect(callsOf(page.conn, "github.write_issue_stop")).toEqual([{ project_id: "feresa", run: runOf(page) }]);
    expect(page.state().github()?.form).toBeUndefined();
    writes[0]!.resolve({ title: "Panel flickers", body: "It flickers.", labels: [] });
    await settle();

    fireEvent.click(await page.findByRole("button", { name: "New issue" }));
    expect((await describeBox(page)).value).toBe("");
    expect(valueOf(page, "Title")).toBe("");
    expect(askStatus(page)).toBe("");
  });

  it("write_waits_while_the_issue_is_being_created", async () => {
    const page = renderPage({ view: { form: "new_issue" } });
    fireEvent.input(await describeBox(page), { target: { value: "The panel flickers" } });
    fireEvent.input(page.getByRole("textbox", { name: "Title" }), { target: { value: "Panel flickers" } });
    fireEvent.click(page.getByRole("button", { name: "Create issue" }));

    page.getByRole("button", { name: "Creating…" });
    expect(page.getByRole("button", { name: "Write" })).toHaveProperty("disabled", true);
    fireEvent.keyDown(page.getByRole("textbox", { name: "Describe the problem" }), { key: "Enter", ctrlKey: true });
    await settle();
    expect(callsOf(page.conn, "github.write_issue")).toEqual([]);
  });
});

const withPreview = (preview: Partial<PrPreview>) => ({
  ...githubFixtures,
  github: {
    ...githubFixtures.github,
    previews: { scrollback: { ...githubFixtures.github.previews!.scrollback!, ...preview } },
  },
});

describe("new pull request", () => {
  it("new_pull_shows_commits_to_push_and_uncommitted_warning", async () => {
    const page = renderPage({ view: { kind: "pull", form: { newPull: "scrollback" } } });
    await page.findByRole("heading", { name: "New pull request" });
    await page.findByText("Pushed to GitHub first");
    const branches = page.container.querySelector(".gh-branches")!;
    expect(branches.textContent).toBe("issue-58intomainfrom the session Scrollback after update");
    page.getByText("Terminals read their scrollback from the store first");
    page.getByText("a41c9e2");
    page.getByText("Test: a clean update keeps the history");
    page.getByText("2 files are changed but not committed. They are not part of the pull request.");
    expect((page.getByRole("textbox", { name: "Title" }) as HTMLInputElement).value).toBe(
      "Fix #58: Terminal loses its scrollback after a core update",
    );
    expect((page.getByRole("textbox", { name: "Description" }) as HTMLTextAreaElement).value).toBe("Fixes #58.");
    expect(page.getByRole("button", { name: "Push and create" })).toHaveProperty("disabled", false);
  });

  it("existing_pull_request_goes_to_it", async () => {
    const existing = {
      kind: "pull" as const,
      number: 59,
      title: "Fix #58: keep terminal scrollback through a swap",
      url: "https://github.com/KaiC5504/Feresa/pull/59",
    };
    const page = renderPage({ seed: withPreview({ existing }), view: { kind: "pull", form: { newPull: "scrollback" } } });
    await waitFor(() => expect(page.state().github()).toEqual({ projectId: "feresa", kind: "pull", open: { kind: "pull", number: 59 } }));
    await page.findByRole("tablist", { name: "Pull request" });
    expect(callsOf(page.conn, "github.create_pr")).toEqual([]);
  });

  it("nothing_ahead_says_so_and_cannot_create", async () => {
    const page = renderPage({ seed: withPreview({ ahead: 0, to_push: [] }), view: { kind: "pull", form: { newPull: "scrollback" } } });
    await page.findByText("This branch has nothing that main does not.");
    expect(page.getByRole("button", { name: "Push and create" })).toHaveProperty("disabled", true);
  });

  it("push_and_create_opens_the_new_pull_request", async () => {
    const page = renderPage({ view: { kind: "pull", form: { newPull: "scrollback" } } });
    await page.findByText("Pushed to GitHub first");
    fireEvent.input(page.getByRole("textbox", { name: "Title" }), { target: { value: "Fix #58: keep scrollback" } });
    fireEvent.click(page.getByRole("checkbox", { name: "Draft" }));
    fireEvent.click(page.getByRole("button", { name: "Push and create" }));
    page.getByRole("button", { name: "Pushing…" });
    await settle();

    expect(callsOf(page.conn, "github.create_pr")).toEqual([
      { session_id: "scrollback", base: "main", title: "Fix #58: keep scrollback", body: "Fixes #58.", draft: true },
    ]);
    expect(page.state().github()).toEqual({ projectId: "feresa", kind: "pull", open: { kind: "pull", number: NEW_ISSUE } });
    page.getByRole("heading", { name: `Fix #58: keep scrollback #${NEW_ISSUE}` });
    await page.findByRole("tablist", { name: "Pull request" });
    // The session now holds its pull request, so the page offers to go to it.
    await page.findByRole("button", { name: "Go to session" });
  });

  it("a_refused_push_shows_gits_reason", async () => {
    const page = renderPage({ view: { kind: "pull", form: { newPull: "scrollback" } } });
    const request = page.conn.request.bind(page.conn);
    page.conn.request = ((method: string, params: unknown) =>
      method === "github.create_pr"
        ? Promise.reject(new RpcFailure("unavailable", "git push failed: ! [rejected] issue-58 -> issue-58 (fetch first)"))
        : request(method as "hello", params as never)) as typeof page.conn.request;
    await page.findByText("Pushed to GitHub first");
    fireEvent.click(page.getByRole("button", { name: "Push and create" }));
    await page.findByText("git push failed: ! [rejected] issue-58 -> issue-58 (fetch first)");
    expect(page.queryByText(/not answering/)).toBeNull();
  });

  it("new_pull_from_page_asks_for_the_session", async () => {
    const pr59 = { kind: "pull" as const, number: 59, title: "Keep scrollback", url: "https://github.com/KaiC5504/Feresa/pull/59" };
    const withPull = { ...githubFixtures.sessions[1]!, id: "pr-59", title: "Review 59", branch: "pr-59", pull: pr59 };
    const away = {
      ...githubFixtures.sessions[1]!,
      id: "away",
      title: "On the laptop",
      branch: "away",
      place: { type: "moved" as const, device_id: "d1", device: "Laptop" },
    };
    const all = [...githubFixtures.sessions, withPull, away];
    const page = renderPage({ seed: { ...githubFixtures, sessions: all }, view: { kind: "pull" } });
    fireEvent.click(await page.findByRole("button", { name: "New pull request" }));
    page.getByRole("heading", { name: "New pull request" });
    const sessions = within(page.getByRole("list", { name: "Sessions" }));
    expect(sessions.getAllByRole("button").map((b) => b.textContent)).toEqual([
      "Scrollback after updateissue-58",
      "Agent helperagent-helper",
    ]);
    fireEvent.click(sessions.getByRole("button", { name: /Scrollback after update/ }));
    expect(page.state().github()?.form).toEqual({ newPull: "scrollback" });
    await page.findByText("Pushed to GitHub first");
  });
});

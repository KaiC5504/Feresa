import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import type { JSX } from "solid-js";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { makeItem, renderChat, settle, stubLayout } from "../chat/testing";
import { rowsOf, summarise } from "../chat/runs";
import { CHAT_THREAD_ID } from "../dev/chatFixtures";
import { fixtures } from "../dev/fixtures";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { IssueDraft } from "../protocol/IssueDraft";
import type { Project } from "../protocol/Project";
import { DraftsContext, type DraftsEnv } from "./context";
import { DraftCard } from "./DraftCard";
import { DraftList } from "./DraftList";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  localStorage.clear();
});

const project: Project = {
  id: "feresa",
  name: "Feresa",
  path: "D:\\Repos\\Apps\\Feresa",
  is_git: true,
  github: { owner: "KaiC5504", repo: "Feresa" },
  created_ms: 0,
  position: 0,
  collapsed: false,
};

const notes: Project = { ...project, id: "notes", name: "Notes", github: undefined };

const draft = (id: string, extra: Partial<IssueDraft> = {}): IssueDraft => ({
  id,
  project_id: "feresa",
  thread_id: "t1",
  title: "Ctrl+Tab lands on a chat that was just closed",
  body: "After closing a chat, `Ctrl+Tab` still stops on it.\n\n### Steps\n\n- Open three chats",
  labels: ["bug", "keys"],
  assignees: [],
  state: "draft",
  created_ms: 1,
  updated_ms: 1,
  ...extra,
});

// The fake numbers a new issue after every one it knows.
const issue60: GithubSummary = {
  kind: "issue",
  number: 60,
  title: "Older issue",
  state: "open",
  draft: false,
  author: "KaiC5504",
  created_ms: 0,
  updated_ms: 0,
  comments: 0,
  labels: [],
  url: "https://github.com/KaiC5504/Feresa/issues/60",
};

function show(ui: () => JSX.Element, drafts: IssueDraft[] = [draft("d1")], before?: (conn: FakeConnection) => void) {
  const conn = createFakeConnection({
    projects: [project, notes],
    sessions: [],
    threads: [],
    snapshots: {},
    drafts,
    github: { pages: { issue: [issue60] } },
  });
  before?.(conn);
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <DraftsContext.Provider
        value={{
          repoOf: (id) => (id === "feresa" ? "KaiC5504/Feresa" : undefined),
          keepsIssues: (id) => id === "notes",
          openIssue: () => {},
          sessions: () => [],
          leftover: () => false,
          startingIn: () => false,
          showSession: () => {},
        }}
      >
        {ui()}
      </DraftsContext.Provider>
    </ConnectionContext.Provider>
  ));
  return { conn, view };
}

/** Makes the fake core hold its answers to `method` until `release` is called. */
function hold(conn: FakeConnection, method: string) {
  const request = conn.request.bind(conn);
  const waiting: (() => void)[] = [];
  conn.request = async (name, params) => {
    if (name === method) await new Promise<void>((resolve) => waiting.push(resolve));
    return request(name, params);
  };
  return () => waiting.splice(0).forEach((resolve) => resolve());
}

const called = (conn: FakeConnection, method: string) => conn.calls.filter((c) => c.method === method);

const card =
  (id = "d1", onOpenIssue: (link: GithubLink) => void = () => {}) =>
  () => <DraftCard draftId={id} title="Ctrl+Tab lands on a chat that was just closed" status="done" onOpenIssue={onOpenIssue} />;

describe("draft issue cards", () => {
  it("drafting_card_shows_title_then_the_draft", async () => {
    const view = renderChat({
      items: [makeItem("x", { type: "issue_draft", title: "Remember the right panel width", status: "running" })],
    });
    await settle();
    const row = within(view.container.querySelector<HTMLElement>('[data-item-id="x"]')!);
    row.getByText("Remember the right panel width");
    row.getByText("Drafting…");
    expect(row.queryByRole("button", { name: "Post" })).toBeNull();

    const made = await view.conn.request("draft.create", {
      thread_id: CHAT_THREAD_ID,
      title: "Remember the right panel width per session",
      body: "The width is one setting for the whole window.",
      labels: ["panel"],
      assignees: [],
    });
    view.emit({
      type: "upsert",
      item: makeItem("x", { type: "issue_draft", draft_id: made.id, title: "Remember the right panel width", status: "done" }),
    });
    await settle();
    await settle();
    row.getByText("Remember the right panel width per session");
    row.getByText("Draft issue");
    row.getByText("panel");
    expect(row.queryByText("Drafting…")).toBeNull();
    row.getByRole("button", { name: "Post" });
  });

  it("card_expands_with_body_discard_edit_post", async () => {
    const { view } = show(card());
    await settle();
    view.getByText("Ctrl+Tab lands on a chat that was just closed");
    view.getByText("Draft issue");
    view.getByText("bug");
    view.getByText("keys");
    expect(view.queryByRole("heading", { name: "Steps" })).toBeNull();

    fireEvent.click(view.getByRole("button", { name: "Show draft" }));
    view.getByRole("heading", { name: "Steps" });
    view.getByText("Draft · goes to KaiC5504/Feresa");
    view.getByRole("button", { name: "Discard" });
    view.getByRole("button", { name: "Edit" });
    expect(view.getAllByRole("button", { name: "Post" })).toHaveLength(2);

    fireEvent.click(view.getByRole("button", { name: "Hide draft" }));
    expect(view.queryByRole("heading", { name: "Steps" })).toBeNull();
    // The title opens it too.
    fireEvent.click(view.getByText("Ctrl+Tab lands on a chat that was just closed"));
    view.getByRole("heading", { name: "Steps" });
  });

  it("post_calls_draft_post_and_shows_number", async () => {
    const opened: GithubLink[] = [];
    const { conn, view } = show(card("d1", (link) => void opened.push(link)));
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Post" }));
    // Answered on the same frame, before the core replies.
    const posting = view.getByRole("button", { name: "Posting…" }) as HTMLButtonElement;
    expect(posting.disabled).toBe(true);
    expect(called(conn, "draft.post").map((c) => c.params)).toEqual([{ draft_id: "d1" }]);
    await settle();

    view.getByText("#61");
    view.getByText("Posted");
    expect(view.queryByRole("button", { name: /^Post/ })).toBeNull();
    expect(view.queryByText("Draft issue")).toBeNull();

    fireEvent.click(view.getByRole("button", { name: "Show draft" }));
    view.getByText("Posted to KaiC5504/Feresa as #61");
    view.getByRole("button", { name: "GitHub" });
    expect(view.queryByRole("button", { name: "Edit" })).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Open" }));
    expect(opened).toEqual([
      {
        kind: "issue",
        number: 61,
        title: "Ctrl+Tab lands on a chat that was just closed",
        url: "https://github.com/KaiC5504/Feresa/issues/61",
      },
    ]);
  });

  it("a_draft_of_a_project_without_github_stays_on_this_pc", async () => {
    const { view } = show(card(), [draft("d1", { project_id: "notes" })]);
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Show draft" }));
    view.getByText("Draft · stays on this PC");
    fireEvent.click(view.getAllByRole("button", { name: "Post" })[0]!);
    await settle();
    view.getByText("Saved on this PC as #1");
    expect(view.queryByRole("button", { name: "GitHub" })).toBeNull();
  });

  describe("a posted draft Feresa keeps", () => {
    const link: GithubLink = { kind: "issue", number: 3, title: "Kept here", url: "" };
    const kept = draft("d1", { project_id: "notes", thread_id: CHAT_THREAD_ID, state: "posted", posted: link });
    const laptop = { id: "5f0c", name: "Laptop", kind: "laptop" as const };

    async function showInChat(there: { onlyOn?: DraftsEnv["onlyOn"]; afar?: boolean } = {}) {
      const openIssue = vi.fn();
      const view = renderChat({
        items: [makeItem("x", { type: "issue_draft", draft_id: "d1", title: "Kept here", status: "done" })],
        issueDrafts: [kept],
        drafts: {
          repoOf: () => undefined,
          keepsIssues: () => true,
          onlyOn: there.onlyOn,
          openIssue,
          sessions: () => [],
          leftover: () => false,
          startingIn: () => false,
          showSession: () => {},
        },
        ...(there.afar === true ? { moves: { afar: () => laptop } } : {}),
      });
      await settle();
      const row = within(view.container.querySelector<HTMLElement>('[data-item-id="x"]')!);
      fireEvent.click(row.getByRole("button", { name: "Show draft" }));
      return { row, openIssue };
    }

    it("opens_in_its_own_project", async () => {
      const { row, openIssue } = await showInChat();
      row.getByText("Saved on this PC as #3");
      fireEvent.click(row.getByRole("button", { name: "Open" }));
      expect(openIssue).toHaveBeenCalledWith(link, "notes");
    });

    it("names_the_device_its_project_is_only_on", async () => {
      const { row } = await showInChat({ onlyOn: () => laptop, afar: true });
      row.getByText("Saved on Laptop as #3");
      row.getByRole("button", { name: "Open" });
    });

    it("does_not_open_this_pcs_issue_for_one_on_another_device", async () => {
      const { row } = await showInChat({ afar: true });
      row.getByText("Saved on Laptop as #3");
      expect(row.queryByRole("button", { name: "Open" })).toBeNull();
    });
  });

  it("edit_saves_title_and_body", async () => {
    const { conn, view } = show(card());
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Show draft" }));
    fireEvent.click(view.getByRole("button", { name: "Edit" }));
    const title = view.getByRole("textbox", { name: "Title" }) as HTMLInputElement;
    const body = view.getByRole("textbox", { name: "Description" }) as HTMLTextAreaElement;
    expect(title.value).toBe("Ctrl+Tab lands on a chat that was just closed");
    expect(body.value).toBe(draft("d1").body);

    fireEvent.input(title, { target: { value: "Ctrl+Tab skips closed chats" } });
    fireEvent.input(body, { target: { value: "It should go straight to the next chat." } });
    fireEvent.click(view.getByRole("button", { name: "Save" }));
    // The new text shows at once, before the core replies.
    view.getByText("Ctrl+Tab skips closed chats");
    view.getByText("It should go straight to the next chat.");
    expect(view.queryByRole("textbox", { name: "Title" })).toBeNull();
    expect(called(conn, "draft.update").map((c) => c.params)).toEqual([
      { draft_id: "d1", title: "Ctrl+Tab skips closed chats", body: "It should go straight to the next chat." },
    ]);
    await settle();
    view.getByText("Ctrl+Tab skips closed chats");

    // Cancel leaves the draft as it was.
    fireEvent.click(view.getByRole("button", { name: "Edit" }));
    fireEvent.input(view.getByRole("textbox", { name: "Title" }), { target: { value: "Thrown away" } });
    fireEvent.click(view.getByRole("button", { name: "Cancel" }));
    view.getByText("Ctrl+Tab skips closed chats");
    expect(called(conn, "draft.update")).toHaveLength(1);
  });

  it("post_waits_while_the_draft_is_edited_or_saving", async () => {
    const { conn, view } = show(card());
    await settle();
    const posts = () => view.getAllByRole("button", { name: "Post" }) as HTMLButtonElement[];
    fireEvent.click(view.getByRole("button", { name: "Show draft" }));
    fireEvent.click(view.getByRole("button", { name: "Edit" }));
    // Only the header's Post shows while editing; it would send the stored text, not the fields.
    expect(posts().map((b) => b.disabled)).toEqual([true]);

    const release = hold(conn, "draft.update");
    fireEvent.input(view.getByRole("textbox", { name: "Title" }), { target: { value: "Ctrl+Tab skips closed chats" } });
    fireEvent.click(view.getByRole("button", { name: "Save" }));
    expect(posts().map((b) => b.disabled)).toEqual([true, true]);
    fireEvent.click(posts()[0]!);
    expect(called(conn, "draft.post")).toHaveLength(0);

    release();
    await settle();
    expect(posts().map((b) => b.disabled)).toEqual([false, false]);
  });

  it("discard_shows_discarded", async () => {
    const { conn, view } = show(card());
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Show draft" }));
    fireEvent.click(view.getByRole("button", { name: "Discard" }));
    view.getByText("Discarded");
    expect(view.queryByRole("button", { name: "Post" })).toBeNull();
    expect(view.queryByRole("button", { name: "Show draft" })).toBeNull();
    expect(view.queryByRole("heading", { name: "Steps" })).toBeNull();
    expect(called(conn, "draft.discard").map((c) => c.params)).toEqual([{ draft_id: "d1" }]);
    await settle();
    view.getByText("Discarded");
  });

  it("card_follows_draft_changed", async () => {
    let release = () => {};
    const { conn, view } = show(card(), [draft("d1")], (fake) => (release = hold(fake, "draft.get")));
    await settle();
    // A change that lands while the card's own read is still on its way wins over that read.
    conn.emit("draft.changed", draft("d1", { title: "Claude's better title", updated_ms: 5 }));
    await settle();
    release();
    await settle();
    view.getByText("Claude's better title");
    expect(view.queryByText("Ctrl+Tab lands on a chat that was just closed")).toBeNull();

    // Posted by Claude.
    const link: GithubLink = {
      kind: "issue",
      number: 62,
      title: "Claude's better title",
      url: "https://github.com/KaiC5504/Feresa/issues/62",
    };
    conn.emit("draft.changed", draft("d1", { title: "Claude's better title", state: "posted", posted: link, updated_ms: 6 }));
    await settle();
    view.getByText("#62");
    view.getByText("Posted");
    expect(view.queryByRole("button", { name: "Post" })).toBeNull();

    // An older version arriving late changes nothing.
    conn.emit("draft.changed", draft("d1", { title: "Stale", updated_ms: 2 }));
    await settle();
    view.getByText("#62");
    expect(view.queryByText("Stale")).toBeNull();

    // Events sent while the core was away are lost, so the draft is read again once it is back.
    expect(called(conn, "draft.get")).toHaveLength(1);
    conn.setState("closed");
    conn.setState("open");
    release();
    await settle();
    expect(called(conn, "draft.get")).toHaveLength(2);
  });

  it("unknown_draft_shows_gone", async () => {
    const { view } = show(card("d-missing"));
    await settle();
    view.getByText("This draft is gone");
    expect(view.queryByRole("button", { name: "Post" })).toBeNull();
    expect(view.queryByRole("button", { name: "Show draft" })).toBeNull();
  });

  it("failed_draft_tool_shows_could_not_draft", async () => {
    const { conn, view } = show(() => (
      <DraftCard title="Terminal copy keeps the wrap breaks" status="failed" onOpenIssue={() => {}} />
    ));
    await settle();
    view.getByText("Terminal copy keeps the wrap breaks");
    view.getByText("Couldn't draft this issue");
    expect(view.queryByRole("button", { name: "Post" })).toBeNull();
    expect(called(conn, "draft.get")).toHaveLength(0);
  });

  it("post_issue_step_reads_posted_issue", async () => {
    const step = (id: string, title: string, detail?: string) =>
      makeItem(id, {
        type: "tool_step",
        kind: "mcp",
        title,
        ...(detail === undefined ? {} : { detail }),
        status: "done",
        input: {},
        result: { type: "text", text: "Posted #61.", truncated: false },
      });
    const view = renderChat({ items: [step("x", "Posted issue", "#61")] });
    await settle();
    const row = view.container.querySelector<HTMLElement>('[data-item-id="x"]')!;
    expect(row.querySelector(".fold-label")?.textContent).toBe("Posted issue #61");

    // A run of them reads as what Claude did with the drafts.
    expect(summarise([step("a", "Posted issue", "#61"), step("b", "Posted issue", "#62")]).text).toBe("Posted 2 issues");
    expect(summarise([step("a", "Changed a draft")]).text).toBe("Changed 1 draft");
    // A draft's card ends a run of steps.
    const kinds: Record<string, "tool_step" | "issue_draft"> = { a: "tool_step", b: "tool_step", c: "issue_draft", d: "tool_step" };
    expect(rowsOf(Object.keys(kinds), (id) => kinds[id]).keys).toEqual(["a", "c", "d"]);
  });

  it("draft_list_shows_open_drafts", async () => {
    const { conn, view } = show(
      () => <DraftList projectId="feresa" onOpenIssue={() => {}} />,
      [
        draft("d2", { title: "Remember the right panel width per session", created_ms: 2 }),
        draft("d1", { title: "Ctrl+Tab lands on a chat that was just closed", created_ms: 1 }),
        draft("d3", {
          title: "Already posted",
          state: "posted",
          posted: { kind: "issue", number: 59, title: "Already posted", url: "https://github.com/KaiC5504/Feresa/issues/59" },
        }),
        draft("d4", { title: "Another project's draft", project_id: "kazumi" }),
      ],
    );
    await settle();
    const list = within(view.getByRole("region", { name: "Drafts" }));
    list.getByRole("heading", { name: /Drafts/ });
    const titles = () => [...view.container.querySelectorAll(".draft-title")].map((t) => t.textContent);
    expect(titles()).toEqual(["Ctrl+Tab lands on a chat that was just closed", "Remember the right panel width per session"]);
    expect(called(conn, "draft.list").map((c) => c.params)).toEqual([{ project_id: "feresa" }]);

    // Claude drafts another: it joins the list.
    conn.emit("draft.changed", draft("d5", { title: "Terminal copy keeps the wrap breaks", created_ms: 5, updated_ms: 5 }));
    await settle();
    expect(titles()).toEqual([
      "Ctrl+Tab lands on a chat that was just closed",
      "Remember the right panel width per session",
      "Terminal copy keeps the wrap breaks",
    ]);

    // Posted from the list, it stays in place with its number.
    fireEvent.click(within(view.container.querySelectorAll<HTMLElement>(".draft-card")[0]!).getByRole("button", { name: "Post" }));
    await settle();
    list.getByText("#61");
    expect(titles()).toHaveLength(3);
  });

  it("drafts_leave_and_come_back_with_their_session", async () => {
    const { conn, view } = show(
      () => <DraftList projectId="feresa" onOpenIssue={() => {}} />,
      [draft("d1", { title: "Stays", created_ms: 1 }), draft("d2", { title: "Goes along", created_ms: 2 })],
    );
    await settle();
    const titles = () => [...view.container.querySelectorAll(".draft-title")].map((t) => t.textContent);
    expect(titles()).toEqual(["Stays", "Goes along"]);

    // The core leaves out the drafts of a session that is on another device.
    const request = conn.request.bind(conn);
    let gone = true;
    conn.request = async (method, params) => {
      const reply = await request(method, params);
      return method === "draft.list" && gone ? ((reply as IssueDraft[]).filter((d) => d.id !== "d2") as typeof reply) : reply;
    };
    const session = { ...fixtures.sessions[0]!, id: "s1", project_id: "feresa" };
    const lists = () => called(conn, "draft.list").length;
    conn.emit("session.changed", { ...session, place: { type: "moved", device_id: "5f0c", device: "Laptop" } });
    await settle();
    expect(titles()).toEqual(["Stays"]);
    const asked = lists();
    // Any other change of the session asks nothing.
    conn.emit("session.changed", { ...session, title: "Renamed", place: { type: "moved", device_id: "5f0c", device: "Laptop" } });
    await settle();
    expect(lists()).toBe(asked);

    gone = false;
    conn.emit("session.changed", session);
    await settle();
    expect(titles()).toEqual(["Stays", "Goes along"]);
  });
});

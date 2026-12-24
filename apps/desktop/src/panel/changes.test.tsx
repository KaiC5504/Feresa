import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { createSignal, Show } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createFakeConnection } from "../client/fake";
import { ConnectionContext } from "../client/connection";
import type { Changes } from "../protocol/Changes";
import type { FileDiff } from "../protocol/FileDiff";
import type { Thread } from "../protocol/Thread";
import { DiffTab } from "../diff/DiffTab";
import { SessionMarks } from "../shell/SessionMarks";
import type { Session } from "../protocol/Session";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

const changes: Changes = {
  is_git: true,
  base: "main",
  files: [
    { path: "src/github/issues.rs", change: "modified", added: 12, removed: 3, binary: false, uncommitted: true },
    { path: "docs/notes.md", change: "added", added: 4, removed: 0, binary: false, uncommitted: true },
  ],
};

const diff = (path: string): FileDiff => ({
  path,
  change: "modified",
  added: 1,
  removed: 1,
  truncated: false,
  hunks: [{ old_start: 1, old_lines: 1, new_start: 1, new_lines: 1, lines: [{ kind: "del", text: "old" }, { kind: "add", text: "new" }] }],
});

function setup(extra: Partial<Changes> = {}) {
  const conn = createFakeConnection({ projects: [], sessions: [], threads: [], snapshots: {}, changes: { s1: { ...changes, ...extra } }, diffs: { "src/github/issues.rs": diff("src/github/issues.rs"), "docs/notes.md": diff("docs/notes.md") } });
  return conn;
}

const session: Session = {
  id: "s1",
  project_id: "p1",
  title: "x",
  workdir: "D:\\x",
  position: 0,
  pinned: false,
  archived: false,
  status: "idle",
  unread: false,
  created_ms: 0,
  updated_ms: 0,
};
const Marks = (props: { onReview?(): void }) => (
  <SessionMarks session={session} onOpen={() => {}} onReview={() => props.onReview?.()} onMenu={() => {}} />
);

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const calls = (conn: ReturnType<typeof setup>, method: string) => conn.calls.filter((c) => c.method === method);

describe("changes mark", () => {
  it("reads the changes again once the core is back", async () => {
    const conn = setup();
    render(() => (
      <ConnectionContext.Provider value={conn}>
        <Marks />
      </ConnectionContext.Provider>
    ));
    await settle();
    conn.setState("closed");
    await settle();
    expect(calls(conn, "changes.list")).toHaveLength(1);
    conn.setState("open");
    await settle();
    expect(calls(conn, "changes.list")).toHaveLength(2);
  });

  it("the_changes_refresh_when_an_agent_finishes", async () => {
    const conn = setup();
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <Marks />
      </ConnectionContext.Provider>
    ));
    await settle();
    view.getByRole("button", { name: "Review changes, +16 −3" });
    expect(calls(conn, "changes.list")).toHaveLength(1);

    const thread: Thread = { id: "t1", session_id: "s1", agent: "claude", title: "x", status: "running", unread: false, created_ms: 0, updated_ms: 0 };
    conn.emit("thread.changed", thread);
    await settle();
    expect(calls(conn, "changes.list")).toHaveLength(1);
    conn.emit("thread.changed", { ...thread, status: "idle" });
    await settle();
    expect(calls(conn, "changes.list")).toHaveLength(2);

    fireEvent(window, new Event("focus"));
    await settle();
    expect(calls(conn, "changes.list")).toHaveLength(3);
  });


  it("the_mark_shows_totals_and_a_file_tab_still_opens", async () => {
    const conn = setup();
    const onReview = vi.fn();
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <Marks onReview={onReview} />
      </ConnectionContext.Provider>
    ));
    await settle();
    // Only the totals: no file rows and no discard buttons.
    expect(view.getAllByRole("button").map((button) => button.textContent)).toEqual(["+16−3"]);

    cleanup();
    const tab = render(() => (
      <ConnectionContext.Provider value={conn}>
        <DiffTab sessionId="s1" path="src/github/issues.rs" />
      </ConnectionContext.Provider>
    ));
    await settle();
    expect(tab.container.querySelector(".diff-tab-path")?.textContent).toBe("src/github/issues.rs");
    const switcher = tab.getByRole("button", { name: "Side by side" });
    fireEvent.click(switcher);
    expect(switcher.getAttribute("aria-pressed")).toBe("true");
    expect(localStorage.getItem("feresa.diff.layout")).toBe("split");
    expect(tab.container.querySelector(".diff-split")).not.toBeNull();
  });

  it("review_changes_opens_every_file_in_one_tab", async () => {
    const conn = setup();
    const onReview = vi.fn();
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <Marks onReview={onReview} />
      </ConnectionContext.Provider>
    ));
    await settle();
    fireEvent.click(view.getByRole("button", { name: /^Review changes/ }));
    expect(onReview).toHaveBeenCalledTimes(1);

    cleanup();
    const tab = render(() => (
      <ConnectionContext.Provider value={conn}>
        <DiffTab sessionId="s1" path="*" />
      </ConnectionContext.Provider>
    ));
    await settle();
    await settle();
    expect(calls(conn, "changes.diff").map((c) => (c.params as { path: string }).path)).toEqual([
      "src/github/issues.rs",
      "docs/notes.md",
    ]);
    expect(tab.container.querySelectorAll(".diff-file")).toHaveLength(2);
  });

  it("an_empty_or_unversioned_folder_has_no_mark", async () => {
    const conn = setup({ files: [] });
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <Marks />
      </ConnectionContext.Provider>
    ));
    await settle();
    expect(calls(conn, "changes.list")).toHaveLength(1);
    expect(view.queryAllByRole("button")).toHaveLength(0);
    cleanup();
    const plain = setup({ is_git: false, files: [] });
    const other = render(() => (
      <ConnectionContext.Provider value={plain}>
        <Marks />
      </ConnectionContext.Provider>
    ));
    await settle();
    expect(calls(plain, "changes.list")).toHaveLength(1);
    expect(other.queryAllByRole("button")).toHaveLength(0);
  });

  it("a_session_seen_before_shows_its_totals_at_once", async () => {
    const conn = setup();
    const [open, setOpen] = createSignal(true);
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <Show when={open()}>
          <Marks />
        </Show>
      </ConnectionContext.Provider>
    ));
    expect(view.queryAllByRole("button")).toHaveLength(0);
    await settle();
    setOpen(false);
    setOpen(true);
    view.getByRole("button", { name: "Review changes, +16 −3" });
  });
});

describe("diff tab and changes, after review", () => {
  it("the_all_changes_tab_never_asks_for_star_and_says_no_changes_when_nothing_is_left", async () => {
    const conn = setup({ files: [] });
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <DiffTab sessionId="s1" path="*" />
      </ConnectionContext.Provider>
    ));
    await settle();
    view.getByText("No changes");
    expect(calls(conn, "changes.diff")).toEqual([]);
  });

  it("a_tab_for_a_file_with_no_changes_left_says_so_and_a_failed_list_says_why", async () => {
    const conn = setup();
    let view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <DiffTab sessionId="s1" path="src/committed.rs" />
      </ConnectionContext.Provider>
    ));
    await settle();
    view.getByText("No changes");
    expect(calls(conn, "changes.diff")).toEqual([]);
    cleanup();

    const broken = setup();
    broken.request = (async () => {
      throw new Error("The folder is gone.");
    }) as typeof broken.request;
    view = render(() => (
      <ConnectionContext.Provider value={broken}>
        <DiffTab sessionId="s1" path="*" />
      </ConnectionContext.Provider>
    ));
    await settle();
    view.getByText("The folder is gone.");
  });

  it("review_changes_asks_for_every_file_at_once_and_shows_each_as_it_arrives", async () => {
    const conn = setup();
    const answers = new Map<string, (diff: FileDiff) => void>();
    const request = conn.request.bind(conn);
    conn.request = ((method: string, params: { path?: string }) => {
      if (method !== "changes.diff") return request(method as "changes.list", params as never);
      conn.calls.push({ method, params });
      return new Promise<FileDiff>((resolve) => answers.set(params.path!, resolve));
    }) as typeof conn.request;
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <DiffTab sessionId="s1" path="*" />
      </ConnectionContext.Provider>
    ));
    await settle();
    expect([...answers.keys()]).toEqual(["src/github/issues.rs", "docs/notes.md"]);
    answers.get("docs/notes.md")!(diff("docs/notes.md"));
    await settle();
    expect(view.container.querySelectorAll(".diff-file")).toHaveLength(1);
    answers.get("src/github/issues.rs")!(diff("src/github/issues.rs"));
    await settle();
    expect(view.container.querySelectorAll(".diff-file")).toHaveLength(2);
  });

  it("an_agent_that_finished_before_the_mark_heard_of_it_still_refreshes_the_list", async () => {
    const conn = setup();
    render(() => (
      <ConnectionContext.Provider value={conn}>
        <Marks />
      </ConnectionContext.Provider>
    ));
    await settle();
    const thread: Thread = { id: "t9", session_id: "s1", agent: "claude", title: "x", status: "idle", unread: false, created_ms: 0, updated_ms: 0 };
    conn.emit("thread.changed", thread);
    await settle();
    expect(calls(conn, "changes.list")).toHaveLength(2);
  });

});

describe("diff highlighting", () => {
  it("the_diff_tab_colours_code_by_the_file_extension", async () => {
    const conn = setup();
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <DiffTab sessionId="s1" path="src/github/issues.rs" />
      </ConnectionContext.Provider>
    ));
    for (let i = 0; i < 50 && view.container.querySelector(".diff-text.hljs") === null; i++)
      await new Promise((resolve) => setTimeout(resolve, 20));
    expect(view.container.querySelectorAll(".diff-text.hljs")).toHaveLength(2);
  });
});

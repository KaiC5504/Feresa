import "fake-indexeddb/auto";
import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { makeItem, stubLayout } from "../chat/testing";
import { ConnectionContext, NotConnected } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { createFakeUpdates } from "../dev/fakeUpdates";
import { fixtures } from "../dev/fixtures";
import type { ItemBody } from "../protocol/ItemBody";
import { somethingOpen } from "../state/idle";
import { dropDraft, keptDrafts } from "./drafts";
import { fileAddress, fileAt, namedFile } from "./names";

const SESSION = "issue-view";
const CHAT = `${SESSION}-claude`;
const FILTER = "ui/issues/filter.ts";

beforeAll(async () => {
  // Loaded with the first file otherwise, which a busy machine takes longer over than a test waits.
  await Promise.all([import("./TextEditor"), import("./FilePreview")]);
  stubLayout();
  // CodeMirror measures text, which jsdom has no boxes for.
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
});
beforeEach(() => {
  localStorage.clear();
  localStorage.setItem("feresa.session", SESSION);
  vi.stubGlobal("innerWidth", 1400);
});
afterEach(async () => {
  cleanup();
  for (const { sessionId, path } of await keptDrafts()) await dropDraft(`${sessionId}\n${path}`);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

type Seed = Parameters<typeof createFakeConnection>[0];

async function show(change: (seed: Seed) => void = () => {}, conn?: ReturnType<typeof createFakeConnection>, props: Parameters<typeof App>[0] = {}) {
  const seed = structuredClone(fixtures) as Seed;
  change(seed);
  const core = conn ?? createFakeConnection(seed);
  const view = render(() => (
    <ConnectionContext.Provider value={core}>
      <App {...props} />
    </ConnectionContext.Provider>
  ));
  await view.findAllByRole("tab");
  const tab = (name: string) => view.getAllByRole("tab").find((one) => one.textContent === name);
  return {
    ...view,
    conn: core,
    tab,
    front: () => view.getAllByRole("tab").find((one) => one.getAttribute("aria-selected") === "true")?.textContent,
    saved: () => core.calls.filter(({ method }) => method === "files.write").map(({ params }) => params),
    sent: () => core.calls.filter(({ method }) => method === "thread.send").map(({ params }) => params),
    /** The text in the editor, once it is there. */
    text: () => [...view.container.querySelectorAll(".cm-line")].map((line) => line.textContent).join("\n"),
    async openTree() {
      if (view.queryByRole("tree") === null) fireEvent.click(view.getAllByRole("button", { name: "Files" }).at(-1)!);
      return within(await view.findByRole("tree"));
    },
    async open(path: string) {
      const tree = await this.openTree();
      const parts = path.split("/");
      for (const [i] of parts.entries()) {
        const own = parts.slice(0, i + 1).join("/");
        const row = await waitFor(() => {
          const found = view.container.querySelector<HTMLElement>(`[data-path="${own}"]`);
          expect(found, own).not.toBeNull();
          return found!;
        });
        if (row.getAttribute("aria-expanded") !== "true") fireEvent.click(row);
      }
      await waitFor(() => expect(view.container.querySelector(".cm-content")).not.toBeNull());
      return tree;
    },
    async type(text: string) {
      const { EditorView } = await import("@codemirror/view");
      const editor = EditorView.findFromDOM(view.container.querySelector<HTMLElement>(".cm-editor")!)!;
      editor.dispatch({ changes: { from: 0, insert: text } });
    },
    /** Types `text` over the whole line `number`, its end included. */
    async retype(number: number, text: string) {
      const { EditorView } = await import("@codemirror/view");
      const editor = EditorView.findFromDOM(view.container.querySelector<HTMLElement>(".cm-editor")!)!;
      const { from, to } = editor.state.doc.line(number);
      editor.dispatch({ changes: { from, to: to + 1, insert: `${text}\n` } });
    },
    async undo() {
      const { EditorView } = await import("@codemirror/view");
      const { undo } = await import("@codemirror/commands");
      undo(EditorView.findFromDOM(view.container.querySelector<HTMLElement>(".cm-editor")!)!);
    },
  };
}

const ask = (over: object = {}) => ({
  session_id: SESSION,
  thread_id: CHAT,
  path: ".env",
  line: 3,
  message: "Paste your key here.",
  ...over,
});

describe("the tree", () => {
  it("shows_the_folder_with_what_changed_and_what_git_ignores", async () => {
    const app = await show((seed) => {
      const file = { added: 1, removed: 0, binary: false, uncommitted: true };
      seed.changes = {
        [SESSION]: {
          is_git: true,
          base: "main",
          files: [
            { path: FILTER, change: "modified", ...file },
            { path: "README.md", change: "added", ...file },
          ],
        },
      };
    });
    const tree = await app.openTree();
    const readme = await tree.findByRole("treeitem", { name: /README/ });
    await waitFor(() => within(readme).getByText("A"));
    const ui = tree.getByRole("treeitem", { name: /^ui/ });
    within(ui).getByLabelText("has changes");
    expect(tree.getByRole("treeitem", { name: ".env" }).className).toContain("tree-row-ignored");
    await app.open(FILTER);
    within(tree.getByRole("treeitem", { name: /filter\.ts/ })).getByText("M");
    expect(within(ui).queryByLabelText("has changes")).toBeNull();
  });

  it("finds_a_file_by_name", async () => {
    const app = await show();
    const tree = await app.openTree();
    const find = app.getByRole("textbox", { name: "Find a file" });
    fireEvent.input(find, { target: { value: "label" } });
    await waitFor(() => expect(tree.getAllByRole("treeitem").map((row) => row.title)).toEqual(["src/github/labels.rs"]));
    expect(app.conn.calls.findLast(({ method }) => method === "files.search")?.params).toMatchObject({ works_in: true });
    fireEvent.keyDown(find, { key: "Enter" });
    await waitFor(() => expect(app.front()).toBe("labels.rs"));
  });
});

describe("the tree without a connection", () => {
  it("keeps_its_folders_open", async () => {
    localStorage.setItem("feresa.tree", JSON.stringify([[SESSION, ["ui"]]]));
    const conn = createFakeConnection(structuredClone(fixtures) as Seed);
    const { request } = conn;
    let refused = 0;
    conn.request = ((method: string, params: { folder?: string }) => {
      if (method !== "files.folder" || params.folder !== "ui") return request(method as never, params as never);
      refused += 1;
      return Promise.reject(new NotConnected("Not connected."));
    }) as typeof request;
    const app = await show(undefined, conn);
    const tree = await app.openTree();
    const folder = await tree.findByRole("treeitem", { name: /^ui/ });
    expect(refused).toBeGreaterThan(0);
    expect(folder.getAttribute("aria-expanded")).toBe("true");
    expect(localStorage.getItem("feresa.tree")).toContain('"ui"');
  });
});

describe("running a file", () => {
  const withScript = (seed: Seed) => {
    seed.fileTexts = { ...seed.fileTexts, "tools/build.cmd": "echo one\n" };
    seed.files = [...(seed.files ?? []), "tools/build.cmd"];
  };
  const runs = (app: Awaited<ReturnType<typeof show>>) =>
    app.conn.calls.filter(({ method }) => method === "terminal.create").map(({ params }) => params);
  const tabsNamed = (app: Awaited<ReturnType<typeof show>>, name: string) =>
    app.getAllByRole("tab").filter((one) => one.textContent === name);

  it("is_its_own_press_and_shows_the_files_terminal", async () => {
    const app = await show(withScript);
    const tree = await app.open("tools/build.cmd");
    const [file] = tabsNamed(app, "build.cmd");
    expect(runs(app)).toEqual([]);
    expect(tree.queryByRole("button", { name: "Run tools" })).toBeNull();

    fireEvent.click(tree.getByRole("button", { name: "Run build.cmd" }), { detail: 1 });
    fireEvent.click(tree.getByRole("button", { name: "Run build.cmd" }), { detail: 2 });
    await waitFor(() => expect(tabsNamed(app, "build.cmd")).toHaveLength(2));
    expect(app.front()).toBe("build.cmd");
    expect(file!.getAttribute("aria-selected")).toBe("false");
    expect(runs(app)).toEqual([{ session_id: SESSION, run: "tools/build.cmd" }]);
  });

  it("saves_what_is_typed_first", async () => {
    const app = await show(withScript);
    await app.open("tools/build.cmd");
    await app.type("echo zero\n");
    fireEvent.click(app.getByRole("button", { name: "Run" }));
    await waitFor(() => expect(runs(app)).toHaveLength(1));
    const order = app.conn.calls.map(({ method }) => method).filter((m) => m === "files.write" || m === "terminal.create");
    expect(order).toEqual(["files.write", "terminal.create"]);
    expect(app.saved()).toMatchObject([{ path: "tools/build.cmd", text: "echo zero\necho one\n" }]);
  });

  it("does_not_run_what_could_not_be_saved", async () => {
    const app = await show(withScript);
    await app.open("tools/build.cmd");
    await app.type("echo zero\n");
    app.conn.changeFile("tools/build.cmd", "echo other\n");
    fireEvent.click(app.getByRole("button", { name: "Run" }));
    await app.findByText(/Could not run build\.cmd\. .*changed meanwhile/);
    expect(runs(app)).toEqual([]);
  });

  it("says_that_a_file_with_unsaved_text_was_deleted", async () => {
    const app = await show(withScript);
    await app.open("tools/build.cmd");
    await app.type("echo zero\n");
    app.conn.changeFile("tools/build.cmd", undefined);
    fireEvent.click(app.getByRole("button", { name: "Run" }));
    await app.findByText("Could not run build.cmd. Your edits in it are not saved. It was deleted meanwhile.");
    expect(runs(app)).toEqual([]);
  });

  it("starts_a_script_that_does_not_open_as_text_from_its_tab", async () => {
    const app = await show((seed) => {
      withScript(seed);
      seed.fileTexts!["tools/build.cmd"] = "echo one\0";
    });
    const tree = await app.openTree();
    fireEvent.click(await tree.findByRole("treeitem", { name: "tools" }));
    fireEvent.click(await tree.findByRole("treeitem", { name: "build.cmd" }));
    await app.findByText("This file is not text.");
    fireEvent.click(app.getByRole("button", { name: "Run" }));
    await waitFor(() => expect(runs(app)).toEqual([{ session_id: SESSION, run: "tools/build.cmd" }]));
  });

  it("starts_a_program_once_for_a_double_click", async () => {
    const app = await show();
    const tree = await app.openTree();
    fireEvent.click(await tree.findByRole("treeitem", { name: "target" }));
    fireEvent.click(await tree.findByRole("treeitem", { name: "debug" }));
    fireEvent.click(await tree.findByRole("treeitem", { name: "feresa.exe" }));
    const run = await app.findByRole("button", { name: "Run" });
    fireEvent.click(run, { detail: 1 });
    fireEvent.click(run, { detail: 2 });
    await waitFor(() => expect(tabsNamed(app, "feresa.exe")).toHaveLength(2));
    expect(runs(app)).toEqual([{ session_id: SESSION, run: "target/debug/feresa.exe" }]);
  });

  it("says_why_a_file_did_not_start", async () => {
    const app = await show();
    const { request } = app.conn;
    app.conn.request = ((method: string, params: never) =>
      method === "terminal.create"
        ? Promise.reject(new Error("That file is no longer there."))
        : request(method as never, params)) as typeof request;
    const tree = await app.openTree();
    fireEvent.click(await tree.findByRole("treeitem", { name: "target" }));
    fireEvent.click(await tree.findByRole("treeitem", { name: "debug" }));
    fireEvent.click(await tree.findByRole("treeitem", { name: "feresa.exe" }));
    fireEvent.click(await app.findByRole("button", { name: "Run" }));
    await app.findByText("Could not run feresa.exe. That file is no longer there.");
  });
});

describe("a file in a tab", () => {
  it("is_edited_and_saved", async () => {
    const app = await show();
    await app.open(FILTER);
    expect(app.front()).toBe("filter.ts");
    app.getByText("Saved");
    await app.type("// mine\n");
    await app.findByText("Not saved · Ctrl+S");
    app.getByRole("button", { name: "Close filter.ts, not saved" });
    fireEvent.keyDown(window, { code: "KeyS", key: "s", ctrlKey: true });
    await app.findByText("Saved");
    const text = fixtures.fileTexts[FILTER]!;
    expect(app.saved()).toEqual([{ session_id: SESSION, path: FILTER, text: `// mine\n${text}`, version: `v:${text}` }]);
  });

  it("asks_before_it_closes_with_unsaved_text", async () => {
    const app = await show();
    await app.open(FILTER);
    await app.type("// mine\n");
    const close = () => fireEvent.click(app.getByRole("button", { name: /^Close filter\.ts/ }));
    close();
    fireEvent.click(within(await app.findByRole("dialog")).getByRole("button", { name: "Cancel" }));
    expect(app.front()).toBe("filter.ts");
    expect(app.text()).toContain("// mine");
    close();
    fireEvent.click(within(await app.findByRole("dialog")).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(app.tab("filter.ts")).toBeUndefined());
    expect(app.saved()).toHaveLength(1);
  });

  it("says_what_is_no_text_and_what_is_gone", async () => {
    const app = await show();
    const tree = await app.openTree();
    fireEvent.click(await tree.findByRole("treeitem", { name: "target" }));
    fireEvent.click(await tree.findByRole("treeitem", { name: "debug" }));
    fireEvent.click(await tree.findByRole("treeitem", { name: "feresa.exe" }));
    await app.findByText("This file is a program.");
    fireEvent.click(tree.getByRole("treeitem", { name: "docs" }));
    fireEvent.click(await tree.findByRole("treeitem", { name: "window.png" }));
    await app.findByRole("img", { name: "window.png" });
    app.conn.changeFile("docs/window.png", undefined);
    fireEvent.focus(window);
    await app.findByText("This file is no longer there.");
  });

  it("follows_a_change_from_outside", async () => {
    const app = await show();
    await app.open(FILTER);
    app.conn.changeFile(FILTER, "const other = 1;\n");
    fireEvent.focus(window);
    await waitFor(() => expect(app.text()).toBe("const other = 1;\n"));
    app.getByText("Saved");
    expect(app.queryByRole("alert")).toBeNull();
  });

  it.each([
    ["Take the new version", "const other = 1;\n", "// mine\n"],
    ["Keep mine", "// mine\n", "const other = 1;\n"],
  ])("leaves_the_choice_when_both_changed_it_%s", async (pick, first, back) => {
    const app = await show();
    await app.open(FILTER);
    await app.type("// mine\n");
    app.conn.changeFile(FILTER, "const other = 1;\n");
    // Saving goes over nothing it has not seen.
    fireEvent.keyDown(window, { code: "KeyS", key: "s", ctrlKey: true });
    const bar = within(await app.findByRole("alert"));
    expect(app.text()).toContain("// mine");
    fireEvent.click(bar.getByRole("button", { name: pick }));
    await waitFor(() => expect(app.text().startsWith(first)).toBe(true));
    expect(app.queryByRole("alert")).toBeNull();
    await app.undo();
    expect(app.text().startsWith(back)).toBe(true);
  });

  it("follows_the_file_again_once_the_edits_are_undone", async () => {
    const app = await show();
    await app.open(FILTER);
    await app.type("// mine\n");
    app.conn.changeFile(FILTER, "const other = 1;\n");
    fireEvent.focus(window);
    await app.findByRole("alert");
    await app.undo();
    fireEvent.focus(window);
    await waitFor(() => expect(app.queryByRole("alert")).toBeNull());
    expect(app.text()).toBe("const other = 1;\n");
  });

  it("closes_in_its_own_session_after_another_was_picked", async () => {
    const app = await show();
    await app.open(FILTER);
    await app.type("// mine\n");
    fireEvent.click(app.getByRole("button", { name: /^Close filter\.ts/ }));
    const dialog = within(await app.findByRole("dialog"));
    const own = () => app.getByRole("option", { name: /Issue view for GitHub/ });
    fireEvent.click(app.getAllByRole("option").find((row) => row !== own())!);
    await waitFor(() => expect(app.tab("filter.ts")).toBeUndefined());
    fireEvent.click(dialog.getByRole("button", { name: "Don’t save" }));
    fireEvent.click(own());
    await waitFor(() => expect(app.tab("Claude Code")).toBeDefined());
    expect(app.tab("filter.ts")).toBeUndefined();
  });

  it("keeps_its_text_when_opened_again_right_after_it_was_closed", async () => {
    const app = await show();
    await app.open(FILTER);
    await app.type("// dropped\n");
    fireEvent.click(app.getByRole("button", { name: /^Close filter\.ts/ }));
    fireEvent.click(within(await app.findByRole("dialog")).getByRole("button", { name: "Don’t save" }));
    await waitFor(() => expect(app.tab("filter.ts")).toBeUndefined());
    await app.open(FILTER);
    await app.type("// mine\n");
    window.dispatchEvent(new Event("pagehide"));
    // Longer than either tab waits before it keeps its text.
    await new Promise((resolve) => setTimeout(resolve, 600));
    expect((await keptDrafts()).map(({ text }) => text.split("\n")[0])).toEqual(["// mine"]);
  });

  it("is_named_before_a_quit_that_would_lose_its_text", async () => {
    let quit = () => {};
    const shell = {
      notify: async () => {},
      onToast: () => () => {},
      onQuit: (ask: () => void) => ((quit = ask), () => {}),
      exit: async () => {},
    };
    const app = await show((seed) => seed.sessions.forEach((one) => (one.status = "idle")), undefined, { shell: shell as never });
    await app.open(FILTER);
    const put = vi.spyOn(IDBObjectStore.prototype, "put").mockImplementation(() => {
      throw new DOMException("full", "QuotaExceededError");
    });
    vi.spyOn(console, "warn").mockImplementation(() => {});
    await app.type("// mine\n");
    quit();
    const dialog = within(await app.findByRole("dialog", { name: "Quit Feresa?" }));
    dialog.getByText(FILTER);
    expect(app.conn.calls.some(({ method }) => method === "core.shutdown")).toBe(false);
    fireEvent.click(dialog.getByRole("button", { name: "Cancel" }));
    put.mockRestore();
    quit();
    await waitFor(() => expect(app.conn.calls.some(({ method }) => method === "core.shutdown")).toBe(true));
    expect((await keptDrafts()).map(({ path }) => path)).toEqual([FILTER]);
  });

  it.each([true, false])("holds_an_update_until_its_text_is_kept_in_place_%s", async (in_place) => {
    const updates = createFakeUpdates();
    const swap = vi.spyOn(updates, "swapUpdate");
    const app = await show((seed) => seed.sessions.forEach((one) => (one.status = "idle")), undefined, { updates });
    await app.open(FILTER);
    const put = vi.spyOn(IDBObjectStore.prototype, "put").mockImplementation(() => {
      throw new DOMException("full", "QuotaExceededError");
    });
    vi.spyOn(console, "warn").mockImplementation(() => {});
    await app.type("// mine\n");
    updates.stage({ app_version: "0.2.0", helper_changed: false, built_ms: 1, with_core: true, seamless: true, in_place });
    const pill = within(document.body);
    fireEvent.click(await pill.findByRole("button", { name: "Update" }));
    await pill.findByText(`Update waits until “${FILTER}” is saved`);
    expect(app.queryByRole("dialog")).toBeNull();
    expect(swap).not.toHaveBeenCalled();
    put.mockRestore();
    fireEvent.keyDown(window, { code: "KeyS", key: "s", ctrlKey: true });
    await waitFor(() => expect(swap).toHaveBeenCalled(), { timeout: 15_000 });
  });

  it("keeps_text_typed_in_a_file_that_was_deleted", async () => {
    const app = await show();
    await app.open(FILTER);
    await app.type("// mine\n");
    app.conn.changeFile(FILTER, undefined);
    fireEvent.focus(window);
    const bar = within(await app.findByRole("alert"));
    fireEvent.click(bar.getByRole("button", { name: "Keep mine" }));
    expect(app.text()).toContain("// mine");
    fireEvent.keyDown(window, { code: "KeyS", key: "s", ctrlKey: true });
    await app.findByText("Saved");
    expect(app.saved().at(-1)).not.toHaveProperty("version");
  });

  it("has_its_unsaved_text_after_a_restart_even_without_its_tab", async () => {
    const app = await show();
    await app.open(FILTER);
    await app.type("// mine\n");
    await waitFor(async () => expect((await keptDrafts()).map(({ path }) => path)).toEqual([FILTER]));
    app.unmount();
    localStorage.removeItem("feresa.tabs");

    const again = await show();
    await waitFor(() => expect(again.tab("filter.ts")).toBeDefined());
    again.getByRole("button", { name: "Close filter.ts, not saved" });
    fireEvent.click(again.tab("filter.ts")!);
    await waitFor(() => expect(again.text()).toContain("// mine"));
  });

  it("is_named_before_its_session_is_deleted", async () => {
    const app = await show();
    await app.open(FILTER);
    await app.type("// mine\n");
    const row = app.getByRole("option", { name: /Issue view for GitHub/ });
    fireEvent.contextMenu(row);
    fireEvent.click(await app.findByRole("menuitem", { name: "Delete session" }));
    const dialog = within(await app.findByRole("dialog"));
    dialog.getByText(FILTER);
    await waitFor(() => expect(dialog.getByRole("button", { name: "Delete anyway" })).toHaveProperty("disabled", false));
  });
});

describe("a file Claude opens", () => {
  it("comes_to_the_front_with_its_line_and_goes_back_with_done", async () => {
    const app = await show();
    app.conn.emit("files.asked", ask());
    const note = within(await app.findByRole("note"));
    expect(app.front()).toBe(".env");
    note.getByText("Paste your key here.");
    await waitFor(() => expect(app.container.querySelector(".ed-asked")?.textContent).toBe("REPORTS_KEY="));
    expect(app.container.querySelector(".cm-content")!.contains(document.activeElement)).toBe(false);
    await app.type("KEY\n");
    fireEvent.click(note.getByRole("button", { name: "Done" }));
    await waitFor(() => expect(app.sent()).toEqual([{ thread_id: CHAT, text: "Done in .env, line 3.", images: [], mentions: [] }]));
    expect(app.saved()).toHaveLength(1);
    await waitFor(() => expect(app.front()).toBe("Claude Code"));
    fireEvent.click(app.tab(".env")!);
    await waitFor(() => expect(app.text()).toContain("KEY"));
    expect(app.queryByRole("note")).toBeNull();
  });

  it("keeps_its_words_when_the_line_is_typed_over", async () => {
    const app = await show();
    app.conn.emit("files.asked", ask());
    await waitFor(() => expect(app.container.querySelector(".ed-asked")).not.toBeNull());
    await app.retype(3, "REPORTS_KEY=abc");
    expect(app.container.querySelector(".ed-asked")?.textContent).toBe("REPORTS_KEY=abc");
    within(app.container.querySelector<HTMLElement>(".cm-content")!).getByText("Paste your key here.");
  });

  it("waits_as_a_tab_while_the_owner_types", async () => {
    const app = await show();
    const box = await app.findByRole("textbox", { name: "Message" });
    box.focus();
    fireEvent.input(box, { target: { value: "half a sentence" } });
    app.conn.emit("files.asked", ask());
    await waitFor(() => expect(app.getAllByRole("tab").some((tab) => tab.textContent?.includes(".env"))).toBe(true));
    expect(app.front()).toBe("Claude Code");
    expect(document.activeElement).toBe(box);
    const tab = app.getAllByRole("tab").find((one) => one.textContent?.includes(".env"))!;
    expect(tab.querySelector(".status-mark-needs_you")).not.toBeNull();
  });
});

describe("a Markdown file", () => {
  const GUIDE = [
    "---",
    "title: Guide",
    "---",
    "# The guide",
    "",
    "One  ",
    "two. Wrapped by",
    "hand, see [the keys](keys.md#L2), [the list](../ui/issues/filter.ts), [out](../../x.md) and [steps](#the-steps-1).",
    "",
    "![A window](window.png) ![Badge](http://example.com/badge) ![Lost](https://example.com/lost.png)",
    "",
    "## The steps",
    "",
    "- [x] one",
    "- [ ] two",
    "",
    "<details>",
    "<summary>More</summary>",
    "",
    "## The steps",
    "",
    '<img src="x" onerror="window.bad = 1"><script>window.bad = 1</script>',
    "",
    "</details>",
    "",
  ].join("\n");
  const withGuide = (seed: Seed) => {
    seed.files!.push("docs/guide.md");
    seed.fileTexts!["docs/guide.md"] = GUIDE;
    seed.images = { ...seed.images, "https://example.com/badge": { media_type: "image/png", data_base64: "QkFER0U=" } };
  };
  const preview = (app: { container: HTMLElement }) => app.container.querySelector<HTMLElement>(".file-preview-text");
  const drawn = async (app: { container: HTMLElement }) => {
    await waitFor(() => expect(preview(app)?.textContent).not.toBe(""));
    await waitFor(() => expect(preview(app)).not.toBeNull());
    return preview(app)!;
  };
  const highlights = new Map<string, Set<Range>>();
  beforeEach(() => {
    vi.stubGlobal("CSS", { ...globalThis.CSS, highlights });
    vi.stubGlobal("Highlight", class extends Set<Range> {
      priority = 0;
      constructor(...ranges: Range[]) {
        super(ranges);
      }
    });
  });

  it("opens_as_it_reads_and_turns_to_its_text_and_back_with_its_edits", async () => {
    const app = await show();
    await app.open("README.md");
    expect((await drawn(app)).querySelector("h1")?.textContent).toBe("Issues");
    fireEvent.click(app.getByRole("button", { name: "Edit the text" }));
    expect(preview(app)).toBeNull();
    await app.type("# Mine\n\n");
    fireEvent.click(app.getByRole("button", { name: "Preview" }));
    expect((await drawn(app)).querySelector("h1")?.textContent).toBe("Mine");
    app.getByText("Not saved · Ctrl+S");
    fireEvent.click(app.getByRole("button", { name: "Edit the text" }));
    expect(app.text()).toContain("# Mine");
    await app.undo();
    expect(app.text().startsWith("# Issues")).toBe(true);
    expect(app.saved()).toEqual([]);
  });

  /** Far more than is drawn in one turn, with `last` as its last heading. */
  const long = (last = "The end") => `${Array.from({ length: 100 }, (_, i) => `## Part ${i}\n\n${"word ".repeat(400)}\n\n`).join("")}## ${last}\n`;
  const withLong = (seed: Seed) => {
    seed.files!.push("long.md");
    seed.fileTexts!["long.md"] = long();
  };
  /** For all of a long file to be drawn, which takes a busy machine seconds. */
  const ALL_DRAWN = { timeout: 15_000 };
  const headings = (page: HTMLElement) => [...page.querySelectorAll("h2")].map((heading) => heading.textContent);

  it("shows_the_start_of_a_very_large_file_before_the_rest_is_made", async () => {
    const app = await show(withLong);
    await app.open("long.md");
    const page = await drawn(app);
    expect(headings(page)[0]).toBe("Part 0");
    expect(headings(page)).not.toContain("The end");
    await waitFor(() => expect(headings(page)).toEqual([...Array.from({ length: 100 }, (_, i) => `Part ${i}`), "The end"]), ALL_DRAWN);
  });

  it("keeps_a_preview_while_its_tab_is_behind_and_goes_on_with_it_after", async () => {
    const app = await show(withLong);
    await app.open("README.md");
    await app.open("long.md");
    const first = (await drawn(app)).querySelector("h2")!;
    fireEvent.click(app.tab("README.md")!);
    await waitFor(() => expect(preview(app)?.querySelector("h1")?.textContent).toBe("Issues"));
    fireEvent.click(app.tab("long.md")!);
    const page = await drawn(app);
    expect(page.querySelector("h2")).toBe(first);
    await waitFor(() => expect(headings(page)).toHaveLength(101), ALL_DRAWN);
  });

  it("opens_as_text_with_a_huge_table_in_it", async () => {
    const app = await show((seed) => {
      seed.files!.push("table.md");
      seed.fileTexts!["table.md"] = `# Rows\n\n| a | b |\n|---|---|\n${"| 1 | 2 |\n".repeat(31_000)}`;
    });
    await app.open("table.md");
    await app.findByRole("button", { name: "Preview" });
    expect(preview(app)).toBeNull();
  });

  it("asks_for_its_pictures_and_links_again_when_it_comes_back", async () => {
    const app = await show((seed) => {
      seed.files!.push("a.md", "one.png");
      seed.fileTexts!["one.png"] = "data:image/png;base64,T05F";
      seed.fileTexts!["a.md"] = "![One](one.png) ![Two](two.png) [new](new.ts)\n";
    });
    await app.open("README.md");
    await app.open("a.md");
    const page = await drawn(app);
    const picture = (name: string) => page.querySelector<HTMLImageElement>(`img[alt="${name}"]`);
    await waitFor(() => expect(picture("One")?.src).toBe("data:image/png;base64,T05F"));
    await waitFor(() => expect(picture("Two")).toBeNull());
    expect(page.textContent).toContain("Two");
    expect(within(page).queryByRole("link", { name: "new" })).toBeNull();
    fireEvent.click(app.tab("README.md")!);
    await waitFor(() => expect(preview(app)?.querySelector("h1")?.textContent).toBe("Issues"));
    const write = async (path: string, text: string) => app.conn.request("files.write", { session_id: SESSION, path, text });
    await write("two.png", "data:image/png;base64,VFdP");
    await write("new.ts", "new");
    fireEvent.click(app.tab("a.md")!);
    await waitFor(() => expect(picture("Two")?.src).toBe("data:image/png;base64,VFdP"));
    expect(page.textContent).not.toContain("Two");
    await waitFor(() => expect(within(page).getByRole("link", { name: "new" })).toBeTruthy());
  });

  it("makes_only_what_changed_anew", async () => {
    const { createDrawing } = await import("./previewDrawing");
    const drawing = createDrawing();
    const whole = async (text: string) => {
      const made: Element[] = [];
      drawing.show(text, (pieces) => made.push(...pieces));
      await waitFor(() => expect(drawing.growing()).toBe(false), ALL_DRAWN);
      return made;
    };
    const all = await whole(long());
    expect(all).toEqual([...drawing.root.children]);
    expect(await whole(long().replace("## Part 50", "New words.\n\n## Part 50"))).toHaveLength(1);
    expect(drawing.root.textContent!.split("New words.")).toHaveLength(2);
    expect(headings(drawing.root)).toHaveLength(101);
    expect(await whole(long())).toHaveLength(0);
    expect(drawing.root.textContent).not.toContain("New words.");
    expect(await whole("# Short\n")).toHaveLength(1);
    expect(drawing.root.textContent!.trim()).toBe("Short");
    // One blank line makes every item of a list a paragraph.
    const items = Array.from({ length: 900 }, (_, i) => `- Item ${i} of the list\n`);
    await whole(items.join(""));
    expect(drawing.root.querySelectorAll("li > p")).toHaveLength(0);
    await whole(items.join("").replace("- Item 890", "\n- Item 890"));
    expect(drawing.root.querySelectorAll("li > p")).toHaveLength(900);
    await whole("\n\n");
    expect(drawing.root.childNodes).toHaveLength(0);
  });

  it("makes_nothing_anew_that_a_change_only_moves", async () => {
    const { previewPieces } = await import("./previewHtml");
    const text = Array.from({ length: 200 }, (_, i) => `## Part ${i}\n\n${"word ".repeat(100 + (i % 7) * 40)}\n\n`).join("");
    const { pieces } = previewPieces(text);
    const anew = (changed: string) => {
      const shown = pieces.map(({ key }) => key);
      const now = previewPieces(changed, shown).pieces;
      const page = (some: typeof pieces) => some.map(({ html }) => html()).join("");
      expect(page(now)).toBe(page(previewPieces(changed).pieces));
      return now.filter(({ key }) => !shown.includes(key)).length;
    };
    expect(anew(text.replace("## Part 3\n", `## Part 3\n\n${"New words. ".repeat(300)}\n`))).toBeLessThan(4);
    expect(anew(text.replace(/## Part 3\n[^]*?(?=## Part 4\n)/, ""))).toBeLessThan(4);
    expect(anew(text.replace("## Part 3\n", "<details>\n\n## Part 3\n").replace("## Part 190\n", "</details>\n\n## Part 190\n"))).toBeLessThan(4);
  });

  it("finds_what_was_read_in_a_piece_that_is_made_anew", async () => {
    const { marksIn, sameMark } = await import("./previewPlace");
    const was = ["One", "Same", "Two", "Same", "Three", "Same"];
    expect(sameMark(was, ["New", ...was, "New"], [3])).toEqual([3, 4]);
    expect(sameMark(was, ["New", "Same", "New", "Two", "Same", "Three"], [3])).toEqual([3, 4]);
    expect(sameMark(was, ["New", "One", "Same", "Other", "Same", "Three", "Same"], [2, 3])).toEqual([3, 4]);
    // Words that are there alone may be others that read the same.
    expect(sameMark(was, ["New", "Same", "New", "Three", "Same"], [3, 4])).toEqual([4, 3]);
    expect(sameMark(was, ["New", "New", "Two"], [4, 2])).toEqual([2, 2]);
    expect(sameMark(was, ["New"], [2, 3])).toBeUndefined();

    const piece = document.createElement("div");
    piece.innerHTML =
      "<pre>one <b>1</b>\n\n<i>two\nthr</i>ee</pre><blockquote><p>Quoted</p></blockquote><details><summary>Fold</summary><p>Hidden</p></details>";
    const texts = marksIn([piece]).map(({ text }) => text);
    expect(texts).toEqual(["one 1\n\ntwo\nthree", "one 1", "two", "three", "Quoted", "Quoted", "FoldHidden", "Fold"]);
  });

  it("leaves_open_what_was_unfolded_when_the_file_changes", async () => {
    const { createDrawing } = await import("./previewDrawing");
    const drawing = createDrawing();
    const fold = (summary: string) => `<details>\n<summary>${summary}</summary>\n\nWords\n\n</details>\n\n`;
    const text = fold("First") + fold("Second") + fold("Twice") + fold("Twice");
    drawing.show(text, () => {});
    const folds = () => [...drawing.root.querySelectorAll("details")];
    folds()[1]!.open = folds()[2]!.open = true;
    drawing.show(`New words.\n\n${text}`, () => {});
    await waitFor(() => expect(drawing.growing()).toBe(false));
    expect(folds().map(({ open }) => open)).toEqual([false, true, false, false]);
  });

  it("goes_to_a_heading_that_is_still_to_be_made", async () => {
    const scrolled = vi.fn();
    Element.prototype.scrollIntoView = function () {
      if (this.tagName === "H2") scrolled(this.textContent);
    };
    const app = await show((seed) => {
      withLong(seed);
      seed.fileTexts!["README.md"] = "[end](long.md#the-end)\n";
    });
    await app.open("README.md");
    fireEvent.click(await within(await drawn(app)).findByRole("link", { name: "end" }));
    await waitFor(() => expect(scrolled.mock.calls).toEqual([["The end"]]), ALL_DRAWN);
  });

  it("counts_what_find_looks_for_once_all_is_made", async () => {
    const app = await show(withLong);
    await app.open("long.md");
    await drawn(app);
    fireEvent.keyDown(window, { code: "KeyF", key: "f", ctrlKey: true });
    fireEvent.input(await app.findByRole("textbox", { name: "Find in file" }), { target: { value: "part 9" } });
    await app.findByText("1 of 11", {}, ALL_DRAWN);
  });

  it("reads_the_same_in_pieces_as_whole", async () => {
    const { previewPieces } = await import("./previewHtml");
    const { Marked } = await import("marked");
    const filler = `${"Some more words. ".repeat(600)}\n\n`;
    const text = [
      `See [far] and ![x](a.png).\n\n${filler}`,
      `<details>\n<summary>More</summary>\n\n${filler}<details>\n\n${filler}</details>\n\n## Inside\n\n${filler}</details>\n\n`,
      `<div>\n\n${filler}${filler}`,
      `| a | b |\n|---|---|\n${"| 1 | **2** |\n".repeat(900)}\n`,
      `## [Two][far]\n\n${filler}> quoted\n\n[far]: https://example.com/far\n`,
    ].join("");
    const { pieces } = previewPieces(text);
    expect(pieces.length).toBeGreaterThan(5);
    const page = document.createElement("div");
    page.innerHTML = pieces.map(({ html }) => `<section>${html()}</section>`).join("");
    const whole = document.createElement("div");
    whole.innerHTML = new Marked({ gfm: true }).parse(text) as string;
    const shape = (root: Element) =>
      [...root.querySelectorAll("h2, p, details, summary, td, th, a, strong, blockquote")].map((one) => `${one.tagName} ${one.closest("details") !== null} ${one.textContent!.trim()}`);
    expect(shape(page)).toEqual(shape(whole));
    expect(page.querySelector("h2 a")!.getAttribute("href")).toBe("https://example.com/far");
    expect(page.querySelectorAll("section > details > details")).toHaveLength(1);
  });

  it("goes_on_with_the_numbers_of_a_long_list", async () => {
    const { previewPieces } = await import("./previewHtml");
    const { pieces } = previewPieces(Array.from({ length: 900 }, (_, i) => `${i + 5}. Item ${i + 5} with some words`).join("\n"));
    const lists = pieces.map(({ html }) => {
      const root = document.createElement("div");
      root.innerHTML = html();
      return root.querySelector("ol")!;
    });
    expect(lists.length).toBeGreaterThan(2);
    let next = 5;
    for (const list of lists) {
      expect(list.start).toBe(next);
      expect(list.children[0]!.textContent).toContain(`Item ${next} `);
      next += list.children.length;
    }
    expect(next).toBe(905);
    expect(pieces.map(({ goesOn }) => goesOn)).toEqual(pieces.map((_, i) => i < pieces.length - 1));
  });

  it("is_the_only_kind_with_a_preview", async () => {
    const app = await show();
    await app.open(FILTER);
    expect(app.queryByRole("button", { name: "Preview" })).toBeNull();
    expect(app.queryByRole("button", { name: "Edit the text" })).toBeNull();
    expect(preview(app)).toBeNull();
  });

  it("shows_its_links_and_pictures_from_its_own_folder", async () => {
    const app = await show(withGuide);
    await app.open("docs/guide.md");
    const page = await drawn(app);
    await waitFor(() => expect(within(page).getByRole("link", { name: "the keys" }).getAttribute("href")).toBe(fileAddress({ path: "docs/keys.md", line: 2 })));
    expect(within(page).getByRole("link", { name: "the list" }).getAttribute("href")).toBe(fileAddress({ path: FILTER }));
    expect(within(page).queryByRole("link", { name: "out" })).toBeNull();
    await waitFor(() => expect(page.querySelector<HTMLImageElement>('img[alt="A window"]')?.src).toMatch(/^data:image\/png;base64,iVBOR/));
    await waitFor(() => expect(page.querySelector<HTMLImageElement>('img[alt="Badge"]')?.src).toBe("data:image/png;base64,QkFER0U="));
    await waitFor(() => expect(within(page).getByRole("link", { name: "Lost" }).getAttribute("href")).toBe("https://example.com/lost.png"));
    expect(page.querySelectorAll("br")).toHaveLength(1);
    expect(page.querySelector("pre")?.textContent).toBe("title: Guide");
    expect(within(page).getAllByRole("img", { name: /one|Done/ }).map((box) => box.getAttribute("aria-label"))).toEqual(["Done", "Not done"]);
    // What stands between the tags of the file's own stays inside them.
    expect(page.querySelector("details h2")?.textContent).toBe("The steps");
    expect((window as { bad?: number }).bad).toBeUndefined();
    const scrolled = vi.fn();
    page.querySelector("details h2")!.scrollIntoView = scrolled;
    fireEvent.click(within(page).getByRole("link", { name: "steps" }));
    expect(scrolled).toHaveBeenCalledOnce();
    fireEvent.click(within(page).getByRole("link", { name: "the list" }));
    await waitFor(() => expect(app.front()).toBe("filter.ts"));
  });

  it("leads_to_a_heading_or_a_line_of_another_file", async () => {
    const scrolled = vi.fn();
    Element.prototype.scrollIntoView = function () {
      if (/^H\d$/.test(this.tagName)) scrolled(this.textContent);
    };
    const app = await show((seed) => {
      seed.files!.push("docs/setup.md");
      seed.fileTexts!["docs/setup.md"] = "# Start\n\n## Über uns\n\n[back](guide.md#more) [here](setup.md#start)\n";
      seed.files!.push("docs/guide.md");
      seed.fileTexts!["docs/guide.md"] = "# Guide\n\n[about](setup.md?plain=1#%C3%BCber-uns) [third](setup.md:3) [none](setup.md#)\n\n## More\n";
    });
    await app.open("docs/guide.md");
    const follow = async (name: string) => fireEvent.click(await within(await drawn(app)).findByRole("link", { name }));
    expect((await within(await drawn(app)).findByRole("link", { name: "none" })).getAttribute("href")).toBe(fileAddress({ path: "docs/setup.md" }));
    await follow("about");
    await waitFor(() => expect(scrolled.mock.calls).toEqual([["Über uns"]]));
    expect(app.front()).toBe("setup.md");
    await follow("here");
    await waitFor(() => expect(scrolled.mock.calls.at(-1)).toEqual(["Start"]));
    await follow("back");
    await waitFor(() => expect(scrolled.mock.calls.at(-1)).toEqual(["More"]));
    expect(app.front()).toBe("guide.md");
    await follow("third");
    await waitFor(() => expect(app.front()).toBe("setup.md"));
    await waitFor(() => expect(app.getByRole("button", { name: "Preview" })).toBeTruthy());
    const { EditorView } = await import("@codemirror/view");
    const editor = EditorView.findFromDOM(app.container.querySelector<HTMLElement>(".cm-editor")!)!;
    await waitFor(() => expect(editor.state.doc.lineAt(editor.state.selection.main.head).number).toBe(3));
  });

  it("cannot_pass_for_a_part_of_the_app", async () => {
    const html = '<div class="viewer code-block" role="dialog" data-drag-region data-copy tabindex="0" popover style="position:fixed">x</div><dialog open>y</dialog>';
    const app = await show((seed) => (seed.fileTexts!["README.md"] = `${html}\n\n---\n\n**end**\n`));
    await app.open("README.md");
    const box = (await drawn(app)).querySelector(".file-preview-piece > div")!;
    expect(box.getAttributeNames()).toEqual(["class"]);
    expect(box.className).toBe("code-block");
    expect(app.queryByRole("dialog")).toBeNull();
  });

  it("starts_with_a_line_across_or_with_settings", async () => {
    const { previewPieces } = await import("./previewHtml");
    const previewHtml = (text: string) => previewPieces(text).pieces.map(({ html }) => html()).join("");
    expect(previewHtml("---\n\n# Title\n\n---\n")).toMatch(/^<hr>\s*<h1>Title<\/h1>/);
    expect(previewHtml("---\nname: a\n---\n# Title\n")).toContain("name: a</code>");
  });

  it("leads_to_an_anchor_written_by_hand", async () => {
    const { placeNamed, previewPieces } = await import("./previewHtml");
    const root = document.createElement("div");
    root.innerHTML = previewPieces('<a id="far"></a>\n\n# Near\n').pieces.map(({ html }) => html()).join("");
    expect(placeNamed(root, "far")?.tagName).toBe("A");
    expect(placeNamed(root, "near")?.tagName).toBe("H1");
    expect(placeNamed(root, "none")).toBeUndefined();
  });

  it("turns_to_its_text_for_a_note_that_comes_while_it_is_read", async () => {
    const app = await show();
    await app.open("README.md");
    await drawn(app);
    app.conn.emit("files.asked", ask({ path: "README.md" }));
    await waitFor(() => expect(app.container.querySelector(".ed-asked")).not.toBeNull());
    await waitFor(() => expect(preview(app)).toBeNull());
  });

  it("is_searched_as_it_reads", async () => {
    const app = await show(withGuide);
    await app.open("docs/guide.md");
    const page = await drawn(app);
    fireEvent.keyDown(window, { code: "KeyF", key: "f", ctrlKey: true });
    const box = await app.findByRole("textbox", { name: "Find in file" });
    expect(document.activeElement).toBe(box);
    const found = () => [...(highlights.get("file-found") ?? [])].map(String);
    // Said only once all of the text is drawn, which can take more than one turn.
    fireEvent.input(box, { target: { value: "nowhere" } });
    await app.findByText("No match");
    fireEvent.input(box, { target: { value: "BY hand" } });
    expect(found()).toEqual(["by\nhand"]);
    fireEvent.input(box, { target: { value: "one two" } });
    expect(found()).toEqual(["Onetwo"]);
    fireEvent.input(box, { target: { value: "steps" } });
    expect(found()).toHaveLength(3);
    app.getByText("1 of 3");
    fireEvent.keyDown(box, { key: "Enter", shiftKey: true });
    app.getByText("3 of 3");
    expect(page.querySelector("details")!.open).toBe(true);
    // An update of the window need not wait for it.
    expect(somethingOpen()).toBe(false);
    fireEvent.input(box, { target: { value: "nowhere" } });
    app.getByText("No match");
    fireEvent.keyDown(box, { key: "Escape" });
    expect(app.queryByRole("search")).toBeNull();
    expect(highlights.size).toBe(0);
  });

  it("opens_as_text_where_there_is_something_to_do_at_a_line", async () => {
    const app = await show();
    app.conn.emit("files.asked", ask({ path: "README.md" }));
    await waitFor(() => expect(app.container.querySelector(".ed-asked")).not.toBeNull());
    expect(preview(app)).toBeNull();
    fireEvent.click(app.getByRole("button", { name: "Preview" }));
    await drawn(app);
    expect(app.container.querySelector(".file-note-top")?.textContent).toContain("Paste your key here.");
  });

  it("follows_a_change_from_outside_and_compares_in_the_text", async () => {
    const app = await show();
    await app.open("README.md");
    await drawn(app);
    await app.conn.request("files.write", { session_id: SESSION, path: "README.md", text: "# Theirs\n", version: (await app.conn.request("files.read", { session_id: SESSION, path: "README.md" })).version });
    fireEvent.focus(window);
    await waitFor(() => expect(preview(app)!.querySelector("h1")?.textContent).toBe("Theirs"));
    await app.type("Mine\n\n");
    await app.conn.request("files.write", { session_id: SESSION, path: "README.md", text: "# Again\n", version: (await app.conn.request("files.read", { session_id: SESSION, path: "README.md" })).version });
    fireEvent.focus(window);
    fireEvent.click(await app.findByRole("button", { name: "Compare" }));
    expect(preview(app)).toBeNull();
    app.getByText("Red is in the file now, green is yours.");
  });
});

describe("files a chat names", () => {
  it("open_at_their_line", async () => {
    const said: ItemBody = { type: "assistant_text", text: "See `src/github/issues.rs:12`, `npm.cmd` and [the filter](ui/issues/filter.ts).", streaming: false };
    const app = await show((seed) => {
      seed.snapshots[CHAT]!.items = [makeItem("a", said)];
    });
    const link = await app.findByRole("link", { name: "src/github/issues.rs:12" });
    await app.findByRole("link", { name: "the filter" });
    expect(app.queryByRole("link", { name: "npm.cmd" })).toBeNull();
    expect(app.conn.calls.filter(({ method }) => method === "files.named")).toHaveLength(1);
    fireEvent.click(link);
    await waitFor(() => expect(app.front()).toBe("issues.rs"));
  });

  it("are_told_from_other_words", () => {
    const rows: [string, ReturnType<typeof namedFile>][] = [
      ["src/a.ts", { path: "src/a.ts" }],
      ["a.ts:12", { path: "a.ts", line: 12 }],
      ["src/a.ts:12:4", { path: "src/a.ts", line: 12 }],
      ["src/a.ts:12-40", { path: "src/a.ts", line: 12 }],
      ["src/a.ts#L7-L9", { path: "src/a.ts", line: 7 }],
      ["D:\\x\\a.ts:3", { path: "D:\\x\\a.ts", line: 3 }],
      ["file:///D:/x/a%20b.ts", { path: "D:/x/a b.ts" }],
      [".env", { path: ".env" }],
      ["https://example.com/a.ts", undefined],
      ["\\\\server\\a.ts", undefined],
      ["npm run dev", undefined],
      ["list.map()", undefined],
      ["localhost:3000", undefined],
      ["docs/a.md#set-up", { path: "docs/a.md", heading: "set-up" }],
      ["a.md#L7", { path: "a.md", line: 7 }],
      ["a.md#l7", { path: "a.md", heading: "l7" }],
      ["https://example.com/a.md#set-up", undefined],
    ];
    for (const [text, file] of rows) expect(namedFile(text), text).toEqual(file);
  });

  it("have_an_address_only_the_app_follows", () => {
    const file = { path: "a b/#1.ts", line: 4 };
    expect(fileAt(fileAddress(file))).toEqual(file);
    const place = { path: "a#b.md", heading: "4 #ü:" };
    expect(fileAt(fileAddress(place))).toEqual(place);
    expect(fileAt("https://example.com")).toBeUndefined();
  });
});

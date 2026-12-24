import "fake-indexeddb/auto";
import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { makeItem, stubLayout } from "../chat/testing";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { ItemBody } from "../protocol/ItemBody";
import { dropDraft, keptDrafts } from "./drafts";
import { fileAddress, fileAt, namedFile } from "./names";

const SESSION = "issue-view";
const CHAT = `${SESSION}-claude`;
const FILTER = "ui/issues/filter.ts";

beforeAll(() => {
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

async function show(change: (seed: Seed) => void = () => {}, conn?: ReturnType<typeof createFakeConnection>) {
  const seed = structuredClone(fixtures) as Seed;
  change(seed);
  const core = conn ?? createFakeConnection(seed);
  const view = render(() => (
    <ConnectionContext.Provider value={core}>
      <App />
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
    await app.findByText("This file is not text.");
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
    ];
    for (const [text, file] of rows) expect(namedFile(text), text).toEqual(file);
  });

  it("have_an_address_only_the_app_follows", () => {
    const file = { path: "a b/#1.ts", line: 4 };
    expect(fileAt(fileAddress(file))).toEqual(file);
    expect(fileAt("https://example.com")).toBeUndefined();
  });
});

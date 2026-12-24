import { afterEach, describe, expect, it, vi } from "vitest";
import type { Terminal } from "../protocol/Terminal";
import type { Thread } from "../protocol/Thread";
import { createTabMemory, nextFront, orderTabs, type PageEntry, parseTabKey, readTabMemory, type TabRef, tabKey } from "./tabs";

const chat = (id: string, created_ms: number): Thread => ({
  id,
  session_id: "s",
  agent: "claude",
  title: id,
  status: "idle",
  unread: false,
  created_ms,
  updated_ms: created_ms,
});

const terminal = (id: string, created_ms: number): Terminal => ({
  id,
  session_id: "s",
  title: id,
  shell: "pwsh.exe",
  status: "running",
  created_ms,
});

const page = (id: string, after?: string): PageEntry => ({
  id,
  url: `https://example.com/${id}`,
  title: `Page ${id}`,
  ...(after === undefined ? {} : { after }),
});

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
});

describe("tabs", () => {
  it("old_tab_memory_reads_as_chat_tabs", () => {
    localStorage.setItem("feresa.tabs", JSON.stringify({ s: { front: "t2", closed: ["t1"] } }));
    expect(readTabMemory()).toEqual({ s: { front: "chat:t2", closed: ["chat:t1"], diffs: [], files: [], pages: [] } });

    localStorage.setItem(
      "feresa.tabs",
      JSON.stringify({ s: { front: "terminal:x", closed: ["chat:t1"], diffs: ["src/a.ts"] } }),
    );
    expect(readTabMemory()).toEqual({
      s: { front: "terminal:x", closed: ["chat:t1"], diffs: ["src/a.ts"], files: [], pages: [] },
    });
  });

  it("chats_and_terminals_are_ordered_by_creation_then_diffs", () => {
    const tabs = orderTabs("s", [chat("c1", 10), chat("c2", 30), chat("gone", 5)], [terminal("x", 20), terminal("y", 40)], {
      closed: ["chat:gone"],
      diffs: ["b.ts", "a.ts"],
      files: [{ path: "a.ts" }],
      pages: [],
    });
    expect(tabs.map(tabKey)).toEqual(["chat:c1", "terminal:x", "chat:c2", "terminal:y", "diff:b.ts", "diff:a.ts", "file:a.ts"]);
  });

  it("an_agent_stands_after_its_chat_until_closed_and_is_remembered", () => {
    const memory = createTabMemory();
    const map = { thread: "c1", id: "toolu_1", name: "Map the code" };
    memory.showAgent("s", map);
    memory.showAgent("s", { thread: "c1", id: "toolu_2", name: "Read the tests" });
    memory.showAgent("s", map);
    memory.addPage("s", page("p", "agent:c1:toolu_1"), false);
    const keys = (chats: Thread[]) => orderTabs("s", chats, [], readTabMemory().s).map(tabKey);
    expect(readTabMemory().s!.front).toBe("agent:c1:toolu_1");
    expect(keys([chat("c1", 10), chat("c2", 20)])).toEqual([
      "chat:c1",
      "agent:c1:toolu_1",
      "page:p",
      "agent:c1:toolu_2",
      "chat:c2",
    ]);
    // Its chat was deleted.
    expect(keys([chat("c2", 20)])).toEqual(["chat:c2", "page:p"]);

    const ref = parseTabKey("agent:c1:toolu_1")!;
    expect(ref).toEqual({ kind: "agent", thread: "c1", id: "toolu_1" });
    memory.hide("s", ref, { kind: "chat", id: "c1" }, { kind: "chat", id: "c1" });
    expect(keys([chat("c1", 10)])).toEqual(["chat:c1", "agent:c1:toolu_2", "page:p"]);
    expect(parseTabKey("agent:c1")).toBeUndefined();
  });

  it("closing_the_front_tab_selects_the_next", () => {
    const tabs: TabRef[] = [
      { kind: "chat", id: "a" },
      { kind: "terminal", id: "b" },
      { kind: "diff", path: "c.ts" },
    ];
    expect(nextFront(tabs, tabs[1]!, tabs[1])).toEqual(tabs[2]);
    expect(nextFront(tabs, tabs[2]!, tabs[2])).toEqual(tabs[1]);
    // Closing a tab behind the front one leaves the front alone.
    expect(nextFront(tabs, tabs[0]!, tabs[2])).toEqual(tabs[2]);
    expect(nextFront([tabs[0]!], tabs[0]!, tabs[0])).toBeUndefined();
  });

  it("a_page_tab_is_remembered_in_its_place", () => {
    const pages = [page("p1", "chat:c1"), page("p2", "diff:a.ts"), page("p3", "page:p1"), page("p4", "chat:c1")];
    const memory = createTabMemory();
    memory.show("s", { kind: "diff", path: "a.ts" });
    for (const each of pages) memory.addPage("s", each, each.id === "p3");
    const strip = (chats = [chat("c1", 10), chat("c2", 30)]) => orderTabs("s", chats, [], readTabMemory().s).map(tabKey);

    const [p1, p2, p3, p4] = pages;
    expect(readTabMemory().s).toEqual({ front: "page:p3", closed: [], diffs: ["a.ts"], files: [], pages: [p1, p4, p2, p3] });
    expect(strip()).toEqual(["chat:c1", "page:p1", "page:p3", "page:p4", "chat:c2", "diff:a.ts", "page:p2"]);

    // What stood behind a tab that closes stays where it is.
    memory.hide("s", { kind: "page", id: "p1" }, undefined, { kind: "chat", id: "c1" });
    expect(strip()).toEqual(["chat:c1", "page:p3", "page:p4", "chat:c2", "diff:a.ts", "page:p2"]);
    memory.hide("s", { kind: "diff", path: "a.ts" }, undefined, { kind: "chat", id: "c2" });
    expect(strip()).toEqual(["chat:c1", "page:p3", "page:p4", "chat:c2", "page:p2"]);
    memory.hide("s", { kind: "chat", id: "c1" }, undefined, undefined);
    expect(strip()).toEqual(["page:p3", "page:p4", "chat:c2", "page:p2"]);
    memory.show("s", { kind: "chat", id: "c1" });
    expect(strip()).toEqual(["chat:c1", "page:p3", "page:p4", "chat:c2", "page:p2"]);
    // Behind a tab that is gone they come last, and pages behind each other are still all there.
    expect(strip([chat("c2", 30)])).toEqual(["chat:c2", "page:p2", "page:p3", "page:p4"]);
    const ring = { closed: [], diffs: [], files: [], pages: [page("a", "page:b"), page("b", "page:a")] };
    expect(orderTabs("s", [chat("c1", 10)], [], ring).map(tabKey)).toEqual(["chat:c1", "page:a", "page:b"]);
  });

  it("a_page_opened_from_a_tab_stands_right_after_it", () => {
    const memory = createTabMemory();
    memory.addPage("s", page("a", "chat:c1"), true);
    memory.addPage("s", page("b", "page:a"), true);
    memory.addPage("s", page("c", "page:b"), true);
    memory.addPage("s", page("pop", "page:a"), true);
    const strip = () => orderTabs("s", [chat("c1", 10)], [], memory.entry("s")).map(tabKey);
    expect(strip()).toEqual(["chat:c1", "page:a", "page:pop", "page:b", "page:c"]);
    memory.hide("s", { kind: "page", id: "a" }, undefined, { kind: "chat", id: "c1" });
    expect(strip()).toEqual(["chat:c1", "page:pop", "page:b", "page:c"]);
  });

  it("pages_opened_behind_keep_their_order_and_one_in_front_goes_right_after_its_opener", () => {
    const memory = createTabMemory();
    const strip = () => orderTabs("s", [chat("c1", 10)], [], memory.entry("s")).map(tabKey);
    memory.addPage("s", page("a", "chat:c1"), true);
    memory.addPage("s", page("next", "page:a"), true);
    for (const id of ["one", "two"]) memory.addPage("s", page(id, "page:a"), false);
    expect(strip()).toEqual(["chat:c1", "page:a", "page:one", "page:two", "page:next"]);

    memory.addPage("s", page("front", "page:a"), true);
    memory.addPage("s", page("three", "page:a"), false);
    expect(strip()).toEqual(["chat:c1", "page:a", "page:front", "page:one", "page:two", "page:three", "page:next"]);

    // The last one opened behind closing does not send the next to the front of them.
    memory.hide("s", { kind: "page", id: "three" }, undefined, { kind: "page", id: "two" });
    memory.addPage("s", page("four", "page:a"), false);
    expect(strip()).toEqual(["chat:c1", "page:a", "page:front", "page:one", "page:two", "page:four", "page:next"]);
  });

  it("a_pages_own_words_are_kept_within_the_cores_limits", () => {
    const memory = createTabMemory();
    const wide = "\u00e9".repeat(2_100);
    memory.addPage("s", { id: "a", url: "https://example.com/", title: "" }, true);
    memory.setPage("s", "a", { title: "\u{1f600}".repeat(400) });
    memory.addPage("s", { id: "b", url: `https://example.com/${wide}`, title: "Long", after: "page:a" }, true);
    expect(memory.page("b")?.url).toContain(wide);
    expect(readTabMemory().s!.pages).toEqual([
      { id: "a", url: "https://example.com/", title: "\u{1f600}".repeat(300) },
      { id: "b", url: "", title: "", after: "page:a" },
    ]);
  });

  it("a_full_storage_only_forgets_the_tabs_for_the_next_start", () => {
    const memory = createTabMemory();
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("full", "QuotaExceededError");
    });
    memory.show("s", { kind: "diff", path: "a.ts" });
    memory.addPage("s", page("a"), true);
    expect(memory.entry("s")).toMatchObject({ front: "page:a", diffs: ["a.ts"] });
    memory.dropSession("s");
    expect(memory.entry("s")).toBeUndefined();
  });

  it("memory_from_before_pages_still_reads", () => {
    localStorage.setItem("feresa.tabs", JSON.stringify({ s: { front: "chat:t2", closed: [], diffs: ["a.ts"] } }));
    expect(readTabMemory()).toEqual({ s: { front: "chat:t2", closed: [], diffs: ["a.ts"], files: [], pages: [] } });
    expect(orderTabs("s", [chat("t2", 1)], [], readTabMemory().s).map(tabKey)).toEqual(["chat:t2", "diff:a.ts"]);
  });

  it("a_damaged_page_entry_is_dropped_alone", () => {
    const damaged = [null, "p", {}, { id: "", url: "", title: "" }, { id: "x", url: 1, title: "" }, { ...page("y"), after: 3 }];
    const saved = { front: "page:p1", closed: ["chat:t1"], diffs: ["a.ts"] };
    localStorage.setItem(
      "feresa.tabs",
      JSON.stringify({ s: { ...saved, pages: [...damaged, page("p1", "chat:t2")] }, t: { closed: [], pages: "p" } }),
    );
    expect(readTabMemory()).toEqual({
      s: { ...saved, files: [], pages: [page("p1", "chat:t2")] },
      t: { closed: [], diffs: [], files: [], pages: [] },
    });
  });
});

describe("the Simulator tab", () => {
  it("stands_after_the_diffs_is_remembered_and_goes_when_closed", () => {
    localStorage.clear();
    const memory = createTabMemory();
    memory.show("s", { kind: "diff", path: "a.ts" });
    memory.show("s", { kind: "simulator", id: "s" });
    const strip = () => orderTabs("s", [chat("c1", 10)], [], readTabMemory().s).map(tabKey);
    expect(strip()).toEqual(["chat:c1", "diff:a.ts", "simulator:s"]);
    expect(readTabMemory().s?.front).toBe("simulator:s");
    memory.hide("s", { kind: "simulator", id: "s" }, undefined, undefined);
    expect(strip()).toEqual(["chat:c1", "diff:a.ts"]);
  });
});

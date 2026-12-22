import { afterEach, describe, expect, it } from "vitest";
import type { Terminal } from "../protocol/Terminal";
import type { Thread } from "../protocol/Thread";
import { createTabMemory, nextFront, orderTabs, type PageEntry, readTabMemory, type TabRef, tabKey } from "./tabs";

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

afterEach(() => localStorage.clear());

describe("tabs", () => {
  it("old_tab_memory_reads_as_chat_tabs", () => {
    localStorage.setItem("feresa.tabs", JSON.stringify({ s: { front: "t2", closed: ["t1"] } }));
    expect(readTabMemory()).toEqual({ s: { front: "chat:t2", closed: ["chat:t1"], diffs: [], pages: [] } });

    localStorage.setItem(
      "feresa.tabs",
      JSON.stringify({ s: { front: "terminal:x", closed: ["chat:t1"], diffs: ["src/a.ts"] } }),
    );
    expect(readTabMemory()).toEqual({
      s: { front: "terminal:x", closed: ["chat:t1"], diffs: ["src/a.ts"], pages: [] },
    });
  });

  it("chats_and_terminals_are_ordered_by_creation_then_diffs", () => {
    const tabs = orderTabs([chat("c1", 10), chat("c2", 30), chat("gone", 5)], [terminal("x", 20), terminal("y", 40)], {
      closed: ["chat:gone"],
      diffs: ["b.ts", "a.ts"],
      pages: [],
    });
    expect(tabs.map(tabKey)).toEqual(["chat:c1", "terminal:x", "chat:c2", "terminal:y", "diff:b.ts", "diff:a.ts"]);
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
    const strip = (chats = [chat("c1", 10), chat("c2", 30)]) => orderTabs(chats, [], readTabMemory().s).map(tabKey);

    expect(readTabMemory().s).toEqual({ front: "page:p3", closed: [], diffs: ["a.ts"], pages });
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
    const ring = { closed: [], diffs: [], pages: [page("a", "page:b"), page("b", "page:a")] };
    expect(orderTabs([chat("c1", 10)], [], ring).map(tabKey)).toEqual(["chat:c1", "page:a", "page:b"]);
  });

  it("memory_from_before_pages_still_reads", () => {
    localStorage.setItem("feresa.tabs", JSON.stringify({ s: { front: "chat:t2", closed: [], diffs: ["a.ts"] } }));
    expect(readTabMemory()).toEqual({ s: { front: "chat:t2", closed: [], diffs: ["a.ts"], pages: [] } });
    expect(orderTabs([chat("t2", 1)], [], readTabMemory().s).map(tabKey)).toEqual(["chat:t2", "diff:a.ts"]);
  });

  it("a_damaged_page_entry_is_dropped_alone", () => {
    const damaged = [null, "p", {}, { id: "", url: "", title: "" }, { id: "x", url: 1, title: "" }, { ...page("y"), after: 3 }];
    const saved = { front: "page:p1", closed: ["chat:t1"], diffs: ["a.ts"] };
    localStorage.setItem(
      "feresa.tabs",
      JSON.stringify({ s: { ...saved, pages: [...damaged, page("p1", "chat:t2")] }, t: { closed: [], pages: "p" } }),
    );
    expect(readTabMemory()).toEqual({
      s: { ...saved, pages: [page("p1", "chat:t2")] },
      t: { closed: [], diffs: [], pages: [] },
    });
  });
});

import { afterEach, describe, expect, it } from "vitest";
import type { Terminal } from "../protocol/Terminal";
import type { Thread } from "../protocol/Thread";
import { nextFront, orderTabs, readTabMemory, type TabRef, tabKey } from "./tabs";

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

afterEach(() => localStorage.clear());

describe("tabs", () => {
  it("old_tab_memory_reads_as_chat_tabs", () => {
    localStorage.setItem("feresa.tabs", JSON.stringify({ s: { front: "t2", closed: ["t1"] } }));
    expect(readTabMemory()).toEqual({ s: { front: "chat:t2", closed: ["chat:t1"], diffs: [] } });

    localStorage.setItem(
      "feresa.tabs",
      JSON.stringify({ s: { front: "terminal:x", closed: ["chat:t1"], diffs: ["src/a.ts"] } }),
    );
    expect(readTabMemory()).toEqual({ s: { front: "terminal:x", closed: ["chat:t1"], diffs: ["src/a.ts"] } });
  });

  it("chats_and_terminals_are_ordered_by_creation_then_diffs", () => {
    const tabs = orderTabs([chat("c1", 10), chat("c2", 30), chat("gone", 5)], [terminal("x", 20), terminal("y", 40)], {
      closed: ["chat:gone"],
      diffs: ["b.ts", "a.ts"],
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
});

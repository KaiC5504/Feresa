import { describe, expect, it } from "vitest";
import { createFakeConnection } from "../client/fake";
import { CHAT_THREAD_ID, chatFixtures } from "../dev/chatFixtures";
import { contextUse, createContextStore, rows, shortTokens } from "./contextStore";

describe("context", () => {
  it("context_shows_used_over_compact_point", () => {
    expect(contextUse({ context: { used_tokens: 100_000, max_tokens: 1_000_000 }, compact_at: 400_000 })).toEqual({
      used: "100k",
      limit: "400k",
      percent: 25,
    });
    // Without a compact point the window is the limit.
    expect(contextUse({ context: { used_tokens: 44_293, max_tokens: 1_000_000 } })).toMatchObject({ used: "44k", limit: "1M" });
    expect(contextUse({ context: { used_tokens: 500_000, max_tokens: 1_000_000 }, compact_at: 400_000 })?.percent).toBe(100);
    expect(contextUse({})).toBeUndefined();
    expect([950, 12_400, 1_200_000].map(shortTokens)).toEqual(["950", "12k", "1.2M"]);
  });

  it("categories_list_largest_first_with_a_bar_share", () => {
    const listed = rows([
      { name: "Skills", tokens: 2_000 },
      { name: "Messages", tokens: 8_000 },
      { name: "System prompt", tokens: 4_000 },
    ]);
    expect(listed.map((r) => [r.name, r.share])).toEqual([
      ["Messages", 1],
      ["System prompt", 0.5],
      ["Skills", 0.25],
    ]);
  });

  it("refresh_asks_the_core_for_the_report", async () => {
    const conn = createFakeConnection(chatFixtures({ count: 1 }));
    const store = createContextStore(conn, CHAT_THREAD_ID);
    await store.refresh();
    expect(conn.calls.filter((c) => c.method === "thread.context").map((c) => c.params)).toEqual([
      { thread_id: CHAT_THREAD_ID },
    ]);
    expect(store.report()).toEqual({ used: 0, categories: [], breakdown: [] });
    expect(store.loading()).toBe(false);
  });
});

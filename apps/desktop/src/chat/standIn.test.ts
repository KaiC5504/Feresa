import { describe, expect, it } from "vitest";
import { createFakeConnection } from "../client/fake";
import { emptyMeta } from "./metaCache";
import { createStandInStore, firstTitle } from "./standIn";
import { createThreadStore, seedFirstMessage } from "./threadStore";

const thread = {
  id: "starting-1-chat",
  session_id: "starting-1",
  agent: "claude" as const,
  title: "Fix it",
  status: "starting" as const,
  unread: false,
  created_ms: 0,
  updated_ms: 0,
};

describe("a stand-in chat", () => {
  it("is_titled_as_the_core_will_name_it", () => {
    const words = (text: string, attachments?: { path: string }[]) =>
      firstTitle({ text, images: [], mentions: [], ...(attachments ? { attachments } : {}) });
    expect(words("  Fix   the\nlogin  ")).toBe("Fix the login");
    // Whole words until 60 characters are reached, then cut at 60, as the core does.
    expect(words("word ".repeat(20))).toBe("word ".repeat(12));
    expect(words("a".repeat(70))).toBe("a".repeat(60));
    expect(words("Look at this\n\n@docs/logo.svg", [{ path: "docs/logo.svg" }])).toBe("Look at this");
    // With nothing typed, the attachments are all there is.
    expect(words("@docs/logo.svg", [{ path: "docs/logo.svg" }])).toBe("@docs/logo.svg");
    expect(words("   ")).toBeUndefined();
  });

  it("shows_the_message_and_its_pictures_with_no_core_and_sends_what_follows_to_the_made_chat", async () => {
    const conn = createFakeConnection({ projects: [], sessions: [], threads: [], snapshots: {} });
    let handOver!: (id: string) => void;
    const real = new Promise<string>((resolve) => (handOver = resolve));
    const picture = { media_type: "image/png", data_base64: "AAAA" };
    const store = createStandInStore(conn, {
      thread,
      message: { text: "Fix it", images: [picture], mentions: [] },
      meta: emptyMeta,
      workdir: "D:/Repos/Apps/Feresa",
      sentAt: 42,
      real,
      onGone() {},
      onUnsent() {},
    });
    expect(store.phase()).toBe("ready");
    expect(store.status()).toBe("starting");
    const [id] = store.ids();
    expect(store.item(id!)()).toMatchObject({
      at_ms: 42,
      body: { type: "user_message", text: "Fix it", images: [{ id: "0", media_type: "image/png" }], queued: false },
    });
    await expect(store.image("0")).resolves.toEqual(picture);

    const sending = store.send("And the tests", [], []);
    await Promise.resolve();
    expect(conn.calls).toEqual([]);
    handOver("fake-thread-9");
    await sending.catch(() => {});
    expect(conn.calls.map((c) => [c.method, c.params])).toEqual([
      ["thread.send", { thread_id: "fake-thread-9", text: "And the tests", images: [], mentions: [] }],
    ]);
  });

  it("hands_the_made_chat_its_pictures_and_the_moment_send_was_pressed", async () => {
    const picture = { media_type: "image/png", data_base64: "AAAA" };
    const message = {
      id: "m1",
      at_ms: 5_000,
      body: {
        type: "user_message" as const,
        text: "Fix it",
        images: [{ id: "core-1.png", media_type: "image/png" }],
        mentions: [],
        queued: false,
      },
    };
    const made = { ...thread, id: "t1", session_id: "s1" };
    const conn = createFakeConnection({
      projects: [],
      sessions: [],
      threads: [made],
      snapshots: { t1: { thread: made, seq: 1, total_items: 1, first_index: 0, items: [message], meta: emptyMeta } },
    });
    seedFirstMessage("t1", { images: [picture], sentAt: 4_200 });
    const store = createThreadStore(conn, "t1");
    await new Promise((resolve) => setTimeout(resolve, 0));
    // The seconds count from Send, not from when the core, making the session first, stamped it.
    expect(store.item("m1")().at_ms).toBe(4_200);
    await expect(store.image("core-1.png")).resolves.toEqual(picture);
    expect(conn.calls.map((c) => c.method)).toEqual(["thread.open"]);
    store.dispose();
  });
});

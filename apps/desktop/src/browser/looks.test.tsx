import { cleanup, render, waitFor } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { BrowserLookedParams } from "../protocol/BrowserLookedParams";
import type { OwnerDeed } from "../protocol/OwnerDeed";
import type { PageAnswer } from "../protocol/PageAnswer";
import { createFakeBrowser } from "./fake";

vi.mock("../chat/ChatView", () => ({
  ChatView: () => document.createElement("section"),
}));

const SESSION = "issue-view";
const THREAD = "issue-view-claude";
const VIEW = { width: 393, height: 700, scale: 3 };
const A = { id: "page-aaaa", url: "https://a.example/", title: "A" };
const B = { id: "page-bbbb", url: "https://b.example/", title: "B" };
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

async function show(front = `chat:${THREAD}`) {
  localStorage.setItem("feresa.session", SESSION);
  localStorage.setItem("feresa.tabs", JSON.stringify({ [SESSION]: { front, closed: [], diffs: [], pages: [A, B] } }));
  const conn = createFakeConnection(structuredClone(fixtures));
  const asked = vi.spyOn(conn, "request");
  const browser = createFakeBrowser();
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App browser={browser} />
    </ConnectionContext.Provider>
  ));
  await view.findByRole("tablist");
  await settle();
  const told = <T,>(method: string) => asked.mock.calls.filter(([name]) => name === method).map(([, params]) => params as T);
  let id = 100;
  return {
    ...view,
    conn,
    browser,
    told,
    calls: (method: string) => browser.calls.filter(([name]) => name === method),
    look: (page?: string, look = 1) => conn.emit("browser.look", { id: look, session_id: SESSION, ...VIEW, ...(page === undefined ? {} : { page }) }),
    looked: () => told<BrowserLookedParams>("browser.looked").at(-1),
    does: async (page: string | undefined, deed: OwnerDeed, session = SESSION) => {
      const mine = ++id;
      conn.emit("browser.owner_asked", { id: mine, session_id: session, ...(page === undefined ? {} : { page }), deed });
      return waitFor(() => {
        const found = told<{ id: number; answer: PageAnswer }>("browser.answer").find((answer) => answer.id === mine);
        if (found === undefined) throw new Error("no answer");
        return found.answer;
      });
    },
  };
}

beforeEach(() => {
  localStorage.clear();
  window.innerWidth = 1440;
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("the pages on the owner's phone", () => {
  it("shows_a_page_of_the_session_live_until_the_phone_looks_away", async () => {
    const app = await show();
    app.look(B.id);
    await waitFor(() => expect(app.calls("live")).toEqual([["live", B.id, VIEW]]));
    expect(app.calls("place").filter(([, id]) => id !== null)).toEqual([]);
    expect(app.calls("focus")).toEqual([]);
    expect(app.looked()).toMatchObject({ id: 1, shown: B.id, pages: [{ id: A.id }, { id: B.id, url: B.url }] });

    app.browser.emit.live({ id: B.id, width: 393, height: 700, data: "/9j/" });
    app.browser.emit.live({ id: A.id, width: 393, height: 700, data: "/9j/" });
    expect(app.told("browser.picture")).toEqual([{ id: 1, page: B.id, width: 393, height: 700, data: "/9j/" }]);
    app.conn.emit("browser.seen", { id: 9, page: B.id });
    expect(app.calls("liveSeen")).toEqual([]);
    app.conn.emit("browser.seen", { id: 1, page: B.id });
    await waitFor(() => expect(app.calls("liveSeen")).toEqual([["liveSeen", B.id]]));

    app.browser.emit.liveTold({ id: B.id, field: "email" });
    await waitFor(() => expect(app.looked()!.pages[1]!.field).toBe("email"));

    app.conn.emit("browser.look_over", { id: 1 });
    await waitFor(() => expect(app.calls("live").at(-1)).toEqual(["live", B.id, null]));
  });

  it("gives_the_page_its_size_back_when_the_core_goes", async () => {
    const app = await show(`page:${A.id}`);
    app.look();
    await waitFor(() => expect(app.calls("live")).toEqual([["live", A.id, VIEW]]));
    expect(app.getByText("On your iPhone")).toBeTruthy();
    app.conn.setState("connecting");
    await waitFor(() => expect(app.calls("live").at(-1)).toEqual(["live", A.id, null]));
    expect(app.queryByText("On your iPhone")).toBeNull();
  });

  it("begins_again_after_an_update_ended_it", async () => {
    const app = await show();
    app.look(A.id);
    await waitFor(() => expect(app.calls("live")).toHaveLength(1));
    app.browser.emit.liveOver();
    expect(app.calls("live")).toEqual([
      ["live", A.id, VIEW],
      ["live", A.id, VIEW],
    ]);
  });

  it("without_a_page_it_shows_the_one_in_front_or_used_last_or_none", async () => {
    const app = await show();
    app.look();
    await waitFor(() => expect(app.looked()?.pages).toHaveLength(2));
    expect(app.looked()!.shown).toBeUndefined();
    expect(app.calls("live")).toEqual([]);
    await app.does(A.id, { deed: "reload" });
    await waitFor(() => expect(app.looked()!.shown).toBe(A.id));
  });

  it("does_what_the_owner_does_in_order", async () => {
    const app = await show();
    app.look(A.id);
    await waitFor(() => expect(app.calls("live")).toHaveLength(1));
    const answers = await Promise.all([
      app.does(A.id, { deed: "tap", x: 5, y: 6 }),
      app.does(A.id, { deed: "type", text: "hi" }),
      app.does(A.id, { deed: "press", key: "enter" }),
    ]);
    expect(answers).toEqual([{ text: "" }, { text: "" }, { text: "" }]);
    expect(app.calls("touch").map(([, , touch]) => (touch as OwnerDeed).deed)).toEqual(["tap", "type", "press"]);
    await app.does(A.id, { deed: "go", url: "https://c.example/" });
    expect(app.calls("open").at(-1)).toEqual(["open", A.id, "https://c.example/"]);
    await app.does(A.id, { deed: "back" });
    expect(app.calls("act").at(-1)).toEqual(["act", A.id, "back"]);
    await app.does(A.id, { deed: "close" });
    expect(app.calls("close").at(-1)).toEqual(["close", A.id]);
    expect(await app.does(A.id, { deed: "reload" })).toEqual({ text: "This page is closed.", failed: true });
  });

  it("opens_a_page_behind_what_is_in_front", async () => {
    const app = await show();
    const { text } = await app.does(undefined, { deed: "open", url: "https://new.example/" });
    await waitFor(() => expect(app.calls("open")).toEqual([["open", text, "https://new.example/"]]));
    expect(app.getAllByRole("tab").find((tab) => tab.getAttribute("aria-selected") === "true")?.textContent).not.toContain("new.example");
    expect(app.calls("focus")).toEqual([]);
  });

  it("a_page_of_another_session_is_refused", async () => {
    const app = await show();
    expect(await app.does(A.id, { deed: "tap", x: 1, y: 1 }, "another")).toEqual({ text: "This page is closed.", failed: true });
    expect(app.calls("touch")).toEqual([]);
  });

  it("is_refused_while_claude_has_the_page_until_it_is_taken_over", async () => {
    const app = await show();
    app.look(A.id);
    app.conn.emit("browser.asked", { id: 1, thread_id: THREAD, session_id: SESSION, task: { tool: "read", page: "aaaa" } });
    await waitFor(() => expect(app.looked()!.pages[0]).toMatchObject({ claude: "Reading the page", taken: false }));
    for (const deed of [{ deed: "tap", x: 1, y: 1 }, { deed: "close" }, { deed: "go", url: "x" }] as OwnerDeed[])
      expect(await app.does(A.id, deed)).toEqual({ text: "Claude is using this page. Take it over first.", failed: true });
    expect(app.calls("touch")).toEqual([]);

    await app.does(A.id, { deed: "take_over" });
    await waitFor(() => expect(app.looked()!.pages[0]).toMatchObject({ taken: true }));
    expect(app.calls("focus")).toEqual([]);
    expect(await app.does(A.id, { deed: "tap", x: 1, y: 1 })).toEqual({ text: "" });
    await app.does(A.id, { deed: "give_back" });
    await waitFor(() => expect(app.looked()!.pages[0]).toMatchObject({ taken: false }));
  });

  it("what_a_page_asks_goes_along_until_claude_has_it", async () => {
    const app = await show();
    const ask = { id: "box-1", what: { kind: "words" as const, title: "a.example says", text: "Sure?", yes: "OK", no: "Cancel" } };
    app.look(A.id);
    await waitFor(() => expect(app.calls("live")).toHaveLength(1));
    app.browser.emit.liveTold({ id: A.id, ask });
    await waitFor(() => expect(app.looked()!.pages[0]!.ask).toEqual(ask));
    app.conn.emit("browser.asked", { id: 1, thread_id: THREAD, session_id: SESSION, task: { tool: "read", page: "aaaa" } });
    await waitFor(() => expect(app.looked()!.pages[0]).toMatchObject({ taken: false, claude: "Reading the page" }));
    expect(app.looked()!.pages[0]!.ask).toBeUndefined();
    const answer: OwnerDeed = { deed: "answer", ask: "box-1", reply: { reply: "yes" } };
    expect(await app.does(A.id, answer)).toEqual({ text: "Claude is using this page. Take it over first.", failed: true });
    expect(app.calls("touch")).toEqual([]);
  });

  it("an_answer_does_not_wait_for_the_tap_that_led_to_the_question", async () => {
    const app = await show();
    app.look(A.id);
    await waitFor(() => expect(app.calls("live")).toHaveLength(1));
    let released = () => {};
    const touch = app.browser.touch;
    app.browser.touch = async (id, deed) => {
      await touch(id, deed);
      if (deed.deed === "tap") await new Promise<void>((resolve) => (released = resolve));
      else released();
    };
    const tapped = app.does(A.id, { deed: "tap", x: 1, y: 1 });
    await waitFor(() => expect(app.calls("touch")).toHaveLength(1));
    expect(await app.does(A.id, { deed: "answer", ask: "box-1", reply: { reply: "no" } })).toEqual({ text: "" });
    expect(await tapped).toEqual({ text: "" });
  });

  it("follows_a_window_the_page_opened_and_comes_back_once_it_closes", async () => {
    const app = await show();
    app.look(A.id);
    await waitFor(() => expect(app.calls("live")).toHaveLength(1));
    await app.does(A.id, { deed: "tap", x: 1, y: 1 });
    app.browser.emit.opened({ id: "pop", opener: A.id, url: "https://sign-in.test/", behind: false, native: true });
    await waitFor(() => expect(app.looked()!.shown).toBe("pop"));
    expect(app.calls("live").at(-1)).toEqual(["live", "pop", VIEW]);
    // As the phone does once it hears of the page that is shown.
    app.conn.emit("browser.look_over", { id: 1 });
    app.look("pop", 2);
    await waitFor(() => expect(app.looked()).toMatchObject({ id: 2, shown: "pop" }));
    await app.does(B.id, { deed: "reload" });
    app.browser.emit.closed("pop");
    await waitFor(() => expect(app.looked()!.shown).toBe(A.id));
    expect(app.calls("live").at(-1)).toEqual(["live", A.id, VIEW]);
  });
});

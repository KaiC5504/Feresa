import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { PageAnswer } from "../protocol/PageAnswer";
import type { PageTask } from "../protocol/PageTask";
import type { Thread } from "../protocol/Thread";
import { createFakeBrowser } from "./fake";

vi.mock("../chat/ChatView", () => ({
  ChatView: () => document.createElement("section"),
}));

const SESSION = "issue-view";
const THREAD = "issue-view-claude";
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

async function show(pages: { id: string; url: string; title: string; after?: string }[] = [], front = `chat:${THREAD}`) {
  localStorage.setItem("feresa.session", SESSION);
  localStorage.setItem("feresa.tabs", JSON.stringify({ [SESSION]: { front, closed: [], diffs: [], pages } }));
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
  let id = 0;
  const answers = () =>
    new Map(asked.mock.calls.flatMap(([method, params]) => {
      if (method !== "browser.answer") return [];
      const { id, answer } = params as { id: number; answer: PageAnswer };
      return [[id, answer] as const];
    }));
  const start = (task: PageTask) => {
    conn.emit("browser.asked", { id: ++id, thread_id: THREAD, session_id: SESSION, task });
    return id;
  };
  const answer = (of: number) => waitFor(() => answers().get(of) ?? Promise.reject(new Error("no answer")));
  return {
    ...view,
    conn,
    browser,
    asked,
    calls: (method: string) => browser.calls.filter(([name]) => name === method),
    start,
    answer,
    use: (task: PageTask) => answer(start(task)),
    tabs: () => view.getAllByRole("tab").map((tab) => tab.textContent),
    front: () => view.getAllByRole("tab").find((tab) => tab.getAttribute("aria-selected") === "true")?.textContent,
    ends: async (change: Partial<Thread> = {}) => {
      const thread = (await conn.request("thread.list", { session_id: SESSION })).find(({ id }) => id === THREAD)!;
      conn.emit("thread.changed", { ...thread, status: "idle", ...change });
    },
    preview: () => view.queryByRole("region", { name: "Claude's page" }),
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

describe("Claude's pages", () => {
  it("nothing_of_the_browser_runs_until_claude_opens_a_page", async () => {
    const app = await show();
    expect(app.asked).toHaveBeenCalledWith("browser.serve", {});
    expect(app.browser.calls).toEqual([]);
    expect(app.preview()).toBeNull();
  });

  it("a_page_opens_behind_the_chat_and_shows_small_until_the_turn_ends", async () => {
    const app = await show();
    const front = app.front();
    const answer = await app.use({ tool: "open", url: "http://localhost:5173/" });
    expect(answer).toEqual({ text: expect.stringContaining("Did open.") });
    const [, page, task] = app.calls("use")[0]!;
    expect(task).toEqual({ tool: "open", url: "http://localhost:5173/" });
    expect(app.front()).toBe(front);
    expect(app.calls("place").filter(([, id]) => id === page)).toEqual([]);
    expect(app.calls("focus")).toEqual([]);
    const tab = app.getByRole("tab", { name: "http://localhost:5173/" });
    expect(tab.querySelector(".claude-mark")).not.toBeNull();

    const preview = app.preview()!;
    expect(within(preview).getByText("localhost:5173")).toBeTruthy();
    expect(app.calls("picture").at(-1)).toEqual(["picture", page]);
    app.browser.emit.picture({ id: page as string, data: "/9j/" });
    expect(preview.querySelector("img")?.src).toBe("data:image/jpeg;base64,/9j/");

    // Its background agents still count as at work.
    await app.ends({ background_agents: 2, background_commands: 1 });
    expect(app.preview()).not.toBeNull();
    // A command it waits for does not use the page.
    await app.ends({ background_agents: 1, background_commands: 1 });
    expect(app.preview()).toBeNull();
    expect(app.calls("rest")).toEqual([["rest", page]]);
    expect(app.calls("picture").at(-1)).toEqual(["picture", null]);
    expect(app.getByRole("tab", { name: "http://localhost:5173/" }).querySelector(".claude-mark")).toBeNull();
  });

  it("a_click_on_the_preview_opens_the_page_with_take_over_and_stop_on_it", async () => {
    const app = await show();
    await app.use({ tool: "open", url: "http://localhost:5173/" });
    const page = app.calls("use")[0]![1];
    fireEvent.click(within(app.preview()!).getByRole("button", { name: "Open the page" }));
    expect(app.front()).toBe("http://localhost:5173/");
    const card = () => within(app.getByRole("group", { name: "Claude on this page" }));

    vi.spyOn(performance, "now").mockReturnValue(1e6);
    fireEvent.click(card().getByRole("button", { name: "Take over" }));
    expect(app.calls("rest")).toEqual([["rest", page]]);
    const refused = await app.use({ tool: "act", action: "click", at: "e1" });
    expect(refused).toMatchObject({ failed: true, text: expect.stringContaining("took this page over") });
    expect(app.calls("use")).toHaveLength(1);
    // Another page is still Claude's to use.
    expect((await app.use({ tool: "open", url: "http://localhost:4000/" })).failed).toBeUndefined();

    fireEvent.click(card().getByRole("button", { name: "Give back" }));
    const name = (page as string).slice(-4);
    expect((await app.use({ tool: "read", page: name })).failed).toBeUndefined();

    fireEvent.click(card().getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(app.asked).toHaveBeenCalledWith("thread.stop", { thread_id: THREAD }));
  });

  it("the_shortened_card_is_a_logo_beside_the_address_until_it_is_opened_again", async () => {
    const app = await show();
    await app.use({ tool: "open", url: "http://localhost:5173/" });
    fireEvent.click(within(app.preview()!).getByRole("button", { name: "Open the page" }));
    let now = 1e6;
    vi.spyOn(performance, "now").mockImplementation(() => (now += 1000));
    const card = () => app.queryByRole("group", { name: "Claude on this page" });
    const logo = () => app.queryByRole("button", { name: "Show Claude's card" });
    expect(logo()).toBeNull();

    fireEvent.click(within(card()!).getByRole("button", { name: "Shorten" }));
    expect(card()).toBeNull();
    expect(logo()!.closest(".page-row")).not.toBeNull();
    expect(app.calls("rest")).toEqual([]);
    expect(app.asked).not.toHaveBeenCalledWith("thread.stop", expect.anything());

    const before = logo()!.title;
    expect((await app.use({ tool: "read" })).failed).toBeUndefined();
    expect(card()).toBeNull();
    expect(logo()!.title).not.toBe(before);

    await app.ends();
    expect(logo()).toBeNull();
    await app.use({ tool: "read" });
    expect(card()).toBeNull();

    fireEvent.click(logo()!);
    expect(logo()).toBeNull();
    fireEvent.click(within(card()!).getByRole("button", { name: "Take over" }));
    fireEvent.click(within(card()!).getByRole("button", { name: "Shorten" }));
    expect(logo()!.classList).toContain("is-taken");
    await app.ends();
    fireEvent.click(logo()!);
    fireEvent.click(within(card()!).getByRole("button", { name: "Give back" }));
    expect(card()).toBeNull();
    expect(logo()).toBeNull();
  });

  it("the_card_stays_shortened_in_the_next_start", async () => {
    localStorage.setItem("feresa.claude.card", "short");
    const app = await show();
    await app.use({ tool: "open", url: "http://localhost:5173/" });
    fireEvent.click(within(app.preview()!).getByRole("button", { name: "Open the page" }));
    expect(app.queryByRole("group", { name: "Claude on this page" })).toBeNull();
    fireEvent.click(app.getByRole("button", { name: "Show Claude's card" }));
    expect(app.getByRole("group", { name: "Claude on this page" })).toBeTruthy();
    expect(localStorage.getItem("feresa.claude.card")).toBe("open");
  });

  it("taking_over_answers_what_is_under_way_at_once", async () => {
    const app = await show();
    await app.use({ tool: "open", url: "http://localhost:5173/" });
    fireEvent.click(within(app.preview()!).getByRole("button", { name: "Open the page" }));
    vi.spyOn(app.browser, "use").mockReturnValue(new Promise(() => {}));
    const first = app.start({ tool: "act", action: "wait", text: "never" });
    const second = app.start({ tool: "read" });
    await settle();
    vi.spyOn(performance, "now").mockReturnValue(1e6);
    fireEvent.click(app.getByRole("button", { name: "Take over" }));
    expect(await app.answer(first)).toMatchObject({ failed: true, text: expect.stringContaining("may have been done") });
    expect(await app.answer(second)).toMatchObject({ failed: true, text: expect.stringContaining("Nothing was done") });
  });

  it("a_page_the_owner_took_stays_theirs_after_the_turn_until_they_give_it_back", async () => {
    const app = await show();
    await app.use({ tool: "open", url: "http://localhost:5173/" });
    fireEvent.click(within(app.preview()!).getByRole("button", { name: "Open the page" }));
    vi.spyOn(performance, "now").mockReturnValue(1e6);
    fireEvent.click(app.getByRole("button", { name: "Take over" }));
    await app.ends();
    app.conn.setState("closed");
    app.conn.setState("open");
    const card = within(app.getByRole("group", { name: "Claude on this page" }));
    expect(card.queryByRole("button", { name: "Stop" })).toBeNull();
    expect(await app.use({ tool: "read" })).toMatchObject({ failed: true });
    fireEvent.click(card.getByRole("button", { name: "Give back" }));
    expect(app.queryByRole("group", { name: "Claude on this page" })).toBeNull();
    expect((await app.use({ tool: "read" })).failed).toBeUndefined();
  });

  it("what_waits_when_the_chat_stops_is_never_done", async () => {
    const app = await show();
    let loaded = () => {};
    vi.spyOn(app.browser, "open").mockReturnValue(new Promise<void>((resolve) => (loaded = resolve)));
    const opening = app.start({ tool: "open", url: "http://localhost:5173/" });
    await waitFor(() => expect(app.browser.open).toHaveBeenCalled());
    const next = app.start({ tool: "act", action: "click", at: "e1" });
    await settle();
    await app.ends();
    loaded();
    for (const id of [opening, next]) {
      expect(await app.answer(id)).toMatchObject({ failed: true, text: expect.stringContaining("Nothing was done") });
    }
    await settle();
    expect(app.calls("use")).toEqual([]);
    expect(app.preview()).toBeNull();
  });

  it("only_pages_of_its_own_session_can_be_named_and_a_remembered_one_loads_first", async () => {
    const app = await show([{ id: "0000-abcd", url: "https://example.com/a", title: "A" }]);
    const lost = await app.use({ tool: "read" });
    expect(lost).toMatchObject({ failed: true, text: expect.stringContaining("abcd https://example.com/a") });
    expect(await app.use({ tool: "read", page: "zzzz" })).toMatchObject({ failed: true });
    expect(app.browser.calls).toEqual([]);

    expect((await app.use({ tool: "read", page: "ABCD" })).failed).toBeUndefined();
    expect(app.calls("open")).toEqual([["open", "0000-abcd", "https://example.com/a"]]);
    // The last one used needs no name.
    expect((await app.use({ tool: "log" })).failed).toBeUndefined();
  });

  it("what_the_shell_refuses_reaches_claude_in_its_words", async () => {
    const app = await show();
    vi.spyOn(app.browser, "address").mockRejectedValue(new Error("ftp://x is not the address of a page."));
    const answer = await app.use({ tool: "open", url: "ftp://x" });
    expect(answer).toEqual({ failed: true, text: "ftp://x is not the address of a page." });
    expect(app.tabs().join()).not.toContain("ftp");
  });

  it("a_page_that_claudes_page_opens_stays_behind_the_one_the_owner_looks_at", async () => {
    const app = await show([{ id: "a", url: "https://example.com/a", title: "A" }], "page:a");
    await settle();
    app.browser.emit.state({
      id: "a", url: "https://example.com/a", title: "A", loading: false, can_go_back: false, can_go_forward: false,
      zoom: 1, full_screen: false, gone: false, holds: "claude",
    });
    app.browser.emit.opened({ id: "b", opener: "a", url: "https://example.com/b", behind: false });
    expect(app.front()).toBe("A");
  });

  it("a_connection_that_comes_back_is_served_again_and_starts_afresh", async () => {
    const app = await show();
    await app.use({ tool: "open", url: "http://localhost:5173/" });
    const served = () => app.asked.mock.calls.filter(([method]) => method === "browser.serve").length;
    app.conn.setState("closed");
    expect(app.preview()).toBeNull();
    app.conn.setState("open");
    expect(served()).toBe(2);
  });
});

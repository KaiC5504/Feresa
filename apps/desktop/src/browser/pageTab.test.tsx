import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import { createFakeBrowser, type FakeBrowser } from "./fake";
import type { PageKey, PageState } from "./shell";

// The chat has its own tests; here it only has to show which chat is in front and hold its message box.
vi.mock("../chat/ChatView", () => ({
  ChatView(props: { threadId: string }) {
    const el = document.createElement("section");
    el.setAttribute("aria-label", "Chat");
    el.dataset.thread = props.threadId;
    el.innerHTML = '<textarea class="composer-input"></textarea>';
    return el;
  },
}));

const SESSION = "issue-view";
const AREA = { x: 288, y: 108, width: 900, height: 600 };
const pageState = (id: string, change: Partial<PageState> = {}): PageState => ({
  id,
  url: `https://example.com/${id}`,
  title: `Page ${id}`,
  loading: false,
  can_go_back: false,
  can_go_forward: false,
  zoom: 1,
  full_screen: false,
  gone: false,
  ...change,
});
const remembered = (id: string, after?: string) => ({ id, url: `https://example.com/${id}`, title: `Page ${id}`, after });

function remember(front: string, ...pages: ReturnType<typeof remembered>[]) {
  localStorage.setItem("feresa.session", SESSION);
  localStorage.setItem("feresa.tabs", JSON.stringify({ [SESSION]: { front, closed: [], diffs: [], pages } }));
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

async function show(browser: FakeBrowser = createFakeBrowser()) {
  const conn = createFakeConnection(structuredClone(fixtures));
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App browser={browser} />
    </ConnectionContext.Provider>
  ));
  await view.findByRole("tablist");
  await settle();
  const key = (code: string, more: Partial<PageKey> = {}) => ({ code, ctrl: true, shift: false, alt: false, ...more });
  return {
    ...view,
    conn,
    browser,
    calls: (method: string) => browser.calls.filter(([name]) => name === method),
    lastCall: (method: string) => browser.calls.findLast(([name]) => name === method),
    tabs: () => view.getAllByRole("tab").map((tab) => tab.textContent),
    front: () => view.getAllByRole("tab").find((tab) => tab.getAttribute("aria-selected") === "true")?.textContent,
    address: () => view.getByRole("textbox", { name: "Address" }) as HTMLInputElement,
    /** Pressed in the interface. */
    press: (code: string, more: Partial<PageKey> = {}) => {
      const { ctrl, shift, alt } = key(code, more);
      return fireEvent.keyDown(document.body, { code, ctrlKey: ctrl, shiftKey: shift, altKey: alt });
    },
    /** Pressed in the page, and handed on by the shell. */
    pressInPage: (page: string, code: string, more: Partial<PageKey> = {}) => browser.emit.key({ page, ...key(code, more) }),
    menu: (entry: string) => {
      fireEvent.click(view.getByRole("button", { name: "New tab" }));
      fireEvent.click(view.getByRole("menuitem", { name: entry }));
    },
    type: (text: string) => {
      const box = view.getByRole("textbox", { name: "Address" }) as HTMLInputElement;
      fireEvent.input(box, { target: { value: text } });
      return box;
    },
  };
}

let areas: { x: number; y: number; width: number; height: number };

beforeEach(() => {
  localStorage.clear();
  window.innerWidth = 1440;
  window.innerHeight = 900;
  areas = AREA;
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  const measured = Element.prototype.getBoundingClientRect;
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return this.classList.contains("page-area") ? (areas as DOMRect) : measured.call(this);
  });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("page tabs", () => {
  it("no_page_means_no_call_to_the_shell", async () => {
    const app = await show();
    app.press("Tab");
    fireEvent.click(app.getByRole("button", { name: "GitHub" }));
    fireEvent.click(app.getByRole("option", { name: /Issue view for GitHub/ }));
    expect(app.browser.calls).toEqual([]);

    // A new page has nothing to show either: the address row alone, with the keyboard in it.
    app.menu("Browser page");
    expect(document.activeElement).toBe(app.address());
    expect(app.front()).toBe("New page");
    await settle();
    expect(app.browser.calls).toEqual([]);

    fireEvent.submit(app.type("localhost:5173").form!);
    await settle();
    const id = app.calls("go")[0]![1];
    expect(app.browser.calls).toEqual([
      ["go", id, "localhost:5173"],
      ["place", id, AREA],
      ["focus", id],
    ]);
    expect(app.front()).toBe("localhost:5173");
  });

  it("only_the_page_in_front_loads_after_a_restart", async () => {
    remember("page:b", remembered("a", "chat:issue-view-claude"), remembered("b", "page:a"));
    const app = await show();
    // The fake names a page by its address once it has loaded.
    expect(app.tabs()).toEqual(["Claude Code", "Page a", "https://example.com/b", "Codex"]);
    expect(app.calls("open")).toEqual([["open", "b", "https://example.com/b"]]);
    expect(app.calls("place")).toEqual([["place", "b", AREA]]);
    expect(app.calls("focus")).toEqual([]);

    fireEvent.click(app.getByRole("tab", { name: "Page a" }));
    await settle();
    expect(app.calls("open").at(-1)).toEqual(["open", "a", "https://example.com/a"]);
    expect(app.lastCall("place")).toEqual(["place", "a", AREA]);
    expect(app.lastCall("focus")).toEqual(["focus", "a"]);
  });

  it("a_chat_in_front_loads_no_page_while_the_chats_are_read", async () => {
    remember("chat:issue-view-claude", remembered("a"));
    const app = await show();
    expect(app.front()).toBe("Claude Code");
    expect(app.browser.calls).toEqual([]);
  });

  it("a_popup_opens_after_its_opener_and_closing_it_returns_there", async () => {
    remember("page:a", remembered("a", "chat:issue-view-claude"), remembered("b", "page:a"));
    const app = await show();
    app.browser.emit.opened({ id: "pop", opener: "a", url: "https://example.com/pop", behind: false });
    app.browser.emit.state(pageState("pop"));
    expect(app.tabs()).toEqual(["Claude Code", "https://example.com/a", "Page b", "Page pop", "Codex"]);
    expect(app.front()).toBe("Page pop");
    expect(app.lastCall("place")).toEqual(["place", "pop", AREA]);
    // The shell made it, and it closes itself: neither is asked of the shell again.
    app.browser.emit.closed("pop");
    expect(app.front()).toBe("https://example.com/a");
    expect(app.lastCall("place")).toEqual(["place", "a", AREA]);
    expect(app.calls("open")).toHaveLength(1);
    expect(app.calls("close")).toEqual([]);

    app.browser.emit.opened({ id: "behind", opener: "a", url: "https://example.com/behind", behind: true });
    expect(app.front()).toBe("https://example.com/a");
    fireEvent.click(app.getByRole("tab", { name: "https://example.com/behind" }));
    app.pressInPage("behind", "KeyW");
    expect(app.front()).toBe("https://example.com/a");
    expect(app.calls("close")).toEqual([["close", "behind"]]);
    expect(app.lastCall("focus")).toEqual(["focus", "a"]);
  });

  it("a_popup_of_a_page_that_is_gone_is_closed", async () => {
    const app = await show();
    app.browser.emit.opened({ id: "pop", opener: "gone", url: "https://example.com/", behind: false });
    expect(app.browser.calls).toEqual([["close", "pop"]]);
    expect(app.tabs()).toEqual(["Claude Code", "Codex"]);
  });

  it("ctrl_t_makes_a_page_beside_a_page_and_a_chat_beside_a_chat", async () => {
    remember("page:a", remembered("a", "chat:issue-view-claude"));
    const app = await show();
    app.pressInPage("a", "KeyT");
    expect(app.tabs()).toEqual(["Claude Code", "https://example.com/a", "New page", "Codex"]);
    expect(app.front()).toBe("New page");
    expect(app.lastCall("focus")).toEqual(["focus", null]);
    expect(document.activeElement).toBe(app.address());
    expect(app.conn.calls.some((c) => c.method === "thread.create")).toBe(false);

    fireEvent.click(app.getByRole("tab", { name: "Codex" }));
    app.press("KeyT");
    await waitFor(() => expect(app.tabs()).toHaveLength(5));
    expect(app.conn.calls.filter((c) => c.method === "thread.create")).toHaveLength(1);
    expect(app.queryByRole("textbox", { name: "Address" })).toBeNull();
  });

  it("the_keyboard_follows_the_tab_that_a_key_brings_to_the_front", async () => {
    remember("page:a", remembered("a", "chat:issue-view-claude"));
    const app = await show();
    app.pressInPage("a", "Tab");
    expect(app.front()).toBe("Codex");
    await settle();
    expect(app.browser.calls.slice(-2)).toEqual([
      ["place", null],
      ["focus", null],
    ]);
    expect(document.activeElement?.className).toBe("composer-input");

    app.press("Tab", { shift: true });
    expect(app.browser.calls.slice(-2)).toEqual([
      ["place", "a", AREA],
      ["focus", "a"],
    ]);
  });

  it("ctrl_l_selects_the_address", async () => {
    remember("page:a", remembered("a"));
    const app = await show();
    app.pressInPage("a", "KeyL");
    const box = app.address();
    expect(app.lastCall("focus")).toEqual(["focus", null]);
    expect(document.activeElement).toBe(box);
    expect(box.value.slice(box.selectionStart!, box.selectionEnd!)).toBe("https://example.com/a");
  });

  it("the_pages_own_keys_reach_it_from_the_interface", async () => {
    remember("page:a", remembered("a"));
    const app = await show();
    // False: the window's own reload is stopped.
    expect(app.press("F5", { ctrl: false })).toBe(false);
    app.press("KeyR");
    app.press("ArrowLeft", { ctrl: false, alt: true });
    app.press("F12", { ctrl: false });
    await settle();
    expect(app.calls("act").map((call) => call[2])).toEqual(["reload", "reload", "back", "devtools"]);

    fireEvent.click(app.getByRole("tab", { name: "Codex" }));
    app.press("F5", { ctrl: false });
    await settle();
    expect(app.calls("act")).toHaveLength(4);
  });

  it("typing_an_address_is_not_overwritten_while_the_page_loads", async () => {
    remember("page:a", remembered("a"));
    const app = await show();
    app.type("github.c");
    app.browser.emit.state(pageState("a", { loading: true, url: "https://example.com/next" }));
    app.browser.emit.state(pageState("a", { url: "https://example.com/next" }));
    expect(app.address().value).toBe("github.c");

    // Sent, it stays until the page has somewhere new to show.
    fireEvent.submit(app.type("github.com").form!);
    app.browser.emit.state(pageState("a", { loading: true, url: "https://example.com/next" }));
    expect(app.address().value).toBe("github.com");
    await settle();
    expect(app.calls("go")).toEqual([["go", "a", "github.com"]]);
    expect(app.lastCall("focus")).toEqual(["focus", "a"]);
    app.browser.emit.state(pageState("a", { loading: true, url: "https://github.com/" }));
    expect(app.address().value).toBe("https://github.com/");

    app.type("never mind");
    fireEvent.keyDown(app.address(), { key: "Escape" });
    expect(app.address().value).toBe("https://github.com/");
  });

  it("the_row_goes_back_forward_reloads_and_stops", async () => {
    remember("page:a", remembered("a"));
    const app = await show();
    const button = (name: string) => app.getByRole("button", { name }) as HTMLButtonElement;
    expect([button("Back").disabled, button("Forward").disabled]).toEqual([true, true]);
    app.browser.emit.state(pageState("a", { can_go_back: true, can_go_forward: true, icon: "data:image/png;base64,AA" }));
    for (const name of ["Back", "Forward", "Reload"]) fireEvent.click(button(name));
    app.browser.emit.state(pageState("a", { loading: true }));
    fireEvent.click(button("Stop"));
    await settle();
    expect(app.calls("act").map((call) => call[2])).toEqual(["back", "forward", "reload", "stop"]);
  });

  it("the_right_panel_is_not_shown_with_a_page_in_front", async () => {
    const app = await show();
    app.getByRole("complementary", { name: "Session details" });
    app.menu("Browser page");
    expect(app.queryByRole("complementary", { name: "Session details" })).toBeNull();
    fireEvent.click(app.getByRole("tab", { name: "Codex" }));
    app.getByRole("complementary", { name: "Session details" });
  });

  it("a_page_that_died_offers_reload", async () => {
    remember("page:a", remembered("a"));
    const app = await show();
    app.browser.emit.state(pageState("a", { gone: true }));
    expect(app.lastCall("place")).toEqual(["place", null]);
    const area = app.getByRole("heading", { name: "This page stopped working" }).closest<HTMLElement>(".page-area")!;
    fireEvent.click(within(area).getByRole("button", { name: "Reload" }));
    await settle();
    expect(app.calls("act")).toEqual([["act", "a", "reload"]]);
    app.browser.emit.state(pageState("a"));
    expect(app.queryByRole("heading", { name: "This page stopped working" })).toBeNull();
    expect(app.lastCall("place")).toEqual(["place", "a", AREA]);
  });

  it("a_page_that_could_not_open_offers_reload", async () => {
    remember("page:a", remembered("a"));
    const browser = createFakeBrowser();
    const open = vi.spyOn(browser, "open").mockRejectedValueOnce(new Error("no browser"));
    const app = await show(browser);
    app.getByRole("heading", { name: "This page stopped working" });
    expect(app.browser.calls).toEqual([]);
    fireEvent.click(app.getAllByRole("button", { name: "Reload" }).at(-1)!);
    await settle();
    expect(open).toHaveBeenCalledTimes(2);
    expect(app.lastCall("place")).toEqual(["place", "a", AREA]);
  });

  it("a_new_page_that_could_not_open_asks_for_what_was_typed_again", async () => {
    const browser = createFakeBrowser();
    const go = vi.spyOn(browser, "go").mockRejectedValueOnce(new Error("no browser"));
    const app = await show(browser);
    app.menu("Browser page");
    fireEvent.submit(app.type("how to fly a kite").form!);
    expect(app.front()).toBe("how to fly a kite");
    await settle();
    // Words are not an address: a restart before the page has one brings back a new page.
    expect(JSON.parse(localStorage.getItem("feresa.tabs")!)[SESSION].pages[0].url).toBe("");
    fireEvent.click(app.getAllByRole("button", { name: "Reload" }).at(-1)!);
    await settle();
    expect(go.mock.calls.map((call) => call[1])).toEqual(["how to fly a kite", "how to fly a kite"]);
    expect(app.calls("open")).toEqual([]);
    expect(app.lastCall("place")).toEqual(["place", expect.any(String), AREA]);
  });

  it("the_page_stays_in_view_until_the_next_sessions_chats_are_in", async () => {
    remember("page:a", remembered("a"));
    const app = await show();
    fireEvent.click(app.getByRole("option", { name: /Worktree cleanup on delete/ }));
    expect(app.lastCall("place")).toEqual(["place", "a", AREA]);
    app.getByRole("textbox", { name: "Address" });
    await settle();
    expect(app.lastCall("place")).toEqual(["place", null]);
    expect(app.calls("close")).toEqual([]);
    app.getByRole("region", { name: "Chat" });
  });

  it("deleting_a_session_closes_its_pages", async () => {
    remember("page:b", remembered("a", "chat:issue-view-claude"), remembered("b", "page:a"), remembered("c"));
    const app = await show();
    fireEvent.click(app.getByRole("tab", { name: "Page a" }));
    await settle();
    await app.conn.request("session.delete", { session_id: SESSION });
    await settle();
    expect(app.calls("close").map((call) => call[1]).sort()).toEqual(["a", "b"]);
    expect(app.lastCall("place")).toEqual(["place", null]);
    expect(JSON.parse(localStorage.getItem("feresa.tabs")!)[SESSION]).toBeUndefined();
  });

  it("archiving_a_session_closes_its_pages_and_keeps_their_tabs", async () => {
    remember("page:a", remembered("a"));
    const app = await show();
    await app.conn.request("session.update", { session_id: SESSION, archived: true });
    await settle();
    expect(app.calls("close")).toEqual([["close", "a"]]);
    expect(JSON.parse(localStorage.getItem("feresa.tabs")!)[SESSION].pages).toHaveLength(1);
  });

  it("a_page_closed_while_it_opens_is_closed_once_it_has", async () => {
    remember("page:a", remembered("a"));
    const browser = createFakeBrowser();
    let done = () => {};
    vi.spyOn(browser, "open").mockReturnValue(new Promise((resolve) => (done = resolve)));
    const app = await show(browser);
    app.press("KeyW");
    await settle();
    expect(app.browser.calls).toEqual([]);
    done();
    await settle();
    expect(app.browser.calls).toEqual([["close", "a"]]);
  });

  it("going_to_the_start_page_or_github_hides_the_page", async () => {
    remember("page:a", remembered("a"));
    const app = await show();
    const back = () => fireEvent.click(app.getByRole("option", { name: /Issue view for GitHub/ }));
    fireEvent.click(app.getByRole("button", { name: "GitHub" }));
    expect(app.lastCall("place")).toEqual(["place", null]);
    back();
    expect(app.lastCall("place")).toEqual(["place", "a", AREA]);
    app.pressInPage("a", "KeyN");
    app.getByRole("region", { name: "New session" });
    expect(app.lastCall("place")).toEqual(["place", null]);
    expect(app.lastCall("focus")).toEqual(["focus", null]);
    back();
    expect(app.lastCall("place")).toEqual(["place", "a", AREA]);
    expect(app.calls("open")).toHaveLength(1);
  });

  it("a_full_screen_page_takes_the_whole_window_until_it_ends", async () => {
    remember("page:a", remembered("a"));
    const app = await show();
    app.browser.emit.state(pageState("a", { full_screen: true }));
    expect(app.lastCall("place")).toEqual(["place", "a", { x: 0, y: 0, width: 1440, height: 900 }]);
    window.innerWidth = 1600;
    fireEvent(window, new Event("resize"));
    expect(app.lastCall("place")).toEqual(["place", "a", { x: 0, y: 0, width: 1600, height: 900 }]);
    app.browser.emit.state(pageState("a"));
    expect(app.lastCall("place")).toEqual(["place", "a", AREA]);
  });

  it("the_page_follows_the_sidebar_on_every_frame_while_it_moves", async () => {
    remember("page:a", remembered("a"));
    const app = await show();
    const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
    app.pressInPage("a", "KeyB");
    for (const x of [200, 100]) {
      areas = { ...AREA, x };
      await frame();
      await frame();
      expect(app.lastCall("place")).toEqual(["place", "a", areas]);
    }
    const placed = app.calls("place").length;
    await frame();
    expect(app.calls("place")).toHaveLength(placed);
  });
});

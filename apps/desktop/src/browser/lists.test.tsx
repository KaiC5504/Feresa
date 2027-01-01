import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { type Connection, ConnectionContext, RpcFailure } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import { pickRequest } from "../picker/request";
import { createFakeBrowser, type FakeBrowser } from "./fake";
import type { Download, PageAsk, PageSound, PageState } from "./shell";

vi.mock("../chat/ChatView", () => ({
  ChatView: () => document.createElement("section"),
}));

const SESSION = "issue-view";
const MINUTE = 60_000;
const NOW = Date.now();
const visit = (url: string, title: string, minutes: number) => ({ url, title, visited_ms: NOW - minutes * MINUTE });
const kept = {
  history: [
    visit("http://localhost:5173/checkout", "Kite Shop", 1),
    visit("http://localhost:5173/checkout#cart", "Kite Shop, cart", 2),
    visit("https://docs.test/grid", "Grid layout", 3),
    visit("https://docs.test/flex", "Flex layout", 4),
    visit("file:///D:/kites/report%201.html", "", 5),
    visit("https://news.test/", "News", 6),
    visit("http://127.0.0.1:8080/", "Admin", 7),
    visit("http://[::1]:3000/", "Fourth", 8),
  ],
  bookmarks: [
    { url: "https://old.test/", title: "Old one", created_ms: 1 },
    { url: "https://docs.test/grid", title: "Grid layout", created_ms: 2 },
  ],
  downloads: [
    { id: "d-old", url: "https://a.test/old.pdf", path: "D:\\Downloads\\old.pdf", started_ms: NOW - 60 * MINUTE, state: "done" as const },
  ],
};
const pageState = (change: Partial<PageState> = {}): PageState => ({
  id: "a",
  url: "https://example.com/a",
  title: "Page a",
  loading: false,
  can_go_back: false,
  can_go_forward: false,
  zoom: 1,
  full_screen: false,
  gone: false,
  ...change,
});
const download = (change: Partial<Download> = {}): Download => ({
  id: "d1",
  page: "a",
  url: "https://example.com/photos.zip",
  path: "D:\\Downloads\\photos.zip",
  received: 18.4 * 1024 * 1024,
  total: 29.6 * 1024 * 1024,
  speed: 12.1 * 1024 * 1024,
  state: "running",
  ...change,
});

type PermissionAsk = Extract<PageAsk, { kind: "permission" }>;
const ask = (id: number, change: Partial<PermissionAsk> = {}): PageAsk => ({
  id,
  page: "a",
  kind: "permission",
  site: `https://site${id}.test`,
  permission: "camera",
  ...change,
});

const observers = new Set<() => void>();
/** What a frame does once the layout has changed. */
const frame = () => observers.forEach((look) => look());

/** Lays the cards under each other, which jsdom does not. */
function stackCards() {
  const measured = Element.prototype.getBoundingClientRect;
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    if (!this.matches(".page-note")) return measured.call(this);
    return { x: 0, y: 60 * stacked().indexOf(this), width: 440, height: 50 } as DOMRect;
  });
}
const stacked = () => {
  const order = (card: HTMLElement) => Number(card.style.order || 0);
  return [...document.querySelectorAll<HTMLElement>(".page-note")].sort((a, b) => order(a) - order(b)) as Element[];
};

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

/** The app with a page at example.com in front, or with a new page. */
async function show(opts: { fresh?: boolean; browser?: FakeBrowser; sound?: PageSound; wrap?(conn: Connection): Connection } = {}) {
  const page = { id: "a", url: opts.fresh ? "" : "https://example.com/a", title: "Page a", after: "chat:issue-view-claude", sound: opts.sound };
  localStorage.setItem("feresa.session", SESSION);
  localStorage.setItem("feresa.tabs", JSON.stringify({ [SESSION]: { front: "page:a", closed: [], diffs: [], pages: [page] } }));
  const browser = opts.browser ?? createFakeBrowser();
  const conn = createFakeConnection({ ...structuredClone(fixtures), browser: structuredClone(kept) });
  const view = render(() => (
    <ConnectionContext.Provider value={opts.wrap?.(conn) ?? conn}>
      <App browser={browser} />
    </ConnectionContext.Provider>
  ));
  await view.findByRole("combobox", { name: "Address" });
  await settle();
  const click = (name: string | RegExp, role = "button") => fireEvent.click(view.getByRole(role, { name }));
  const menu = (item: string) => {
    click("Browser menu");
    click(item, "menuitem");
  };
  return {
    ...view,
    browser,
    click,
    menu,
    async open(list: string) {
      menu(list);
      await settle();
      return within(view.getAllByRole("region", { name: list }).find((el) => el.matches(".page-pop"))!);
    },
    address: () => view.getByRole("combobox", { name: "Address" }) as HTMLInputElement,
    calls: (method: string) => browser.calls.filter(([name]) => name === method),
    lastCall: (method: string) => browser.calls.findLast(([name]) => name === method),
    asked: (method: string) => conn.calls.filter((call) => call.method === method).map((call) => call.params),
  };
}

/** Long enough for a question to take an answer. */
const seen = () => new Promise((resolve) => setTimeout(resolve, 550));

const rows = (list: ReturnType<typeof within>) =>
  (list.queryAllByRole("button") as HTMLElement[]).filter((el) => el.matches(".entry-page")).map((el) => el.querySelector(".entry-title")?.textContent);

beforeEach(() => {
  localStorage.clear();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(private look: () => void) {}
      observe() {
        observers.add(this.look);
      }
      unobserve() {}
      disconnect() {
        observers.delete(this.look);
      }
    },
  );
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("the new page", () => {
  it("own_pages_come_first_and_stand_in_no_other_list", async () => {
    const app = await show({ fresh: true });
    const local = within(app.getByRole("region", { name: "On this PC" }));
    // One page at two places in it is one page, a file without a title goes by its name, and only three show.
    expect(local.getAllByRole("button").map((el) => el.textContent)).toEqual(["Kite Shop", "report 1.html", "Admin"].map((name) => expect.stringContaining(name)));
    expect(rows(within(app.getByRole("region", { name: "Recent sites" })))).toEqual(["Grid layout", "News"]);
    expect(rows(within(app.getByRole("region", { name: "Bookmarks" })))).toEqual(["Grid layout", "Old one"]);
    expect(document.activeElement).toBe(app.address());

    app.click(/News/);
    await settle();
    expect(app.calls("go")).toEqual([["go", "a", "https://news.test/"]]);
    expect(app.queryByRole("region", { name: "Recent sites" })).toBeNull();
  });

  it("what_is_taken_out_of_the_history_leaves_the_new_page", async () => {
    const app = await show({ fresh: true });
    const list = await app.open("History");
    fireEvent.click(list.getByRole("button", { name: "Remove from history: News" }));
    await settle();
    const sites = () => rows(within(app.getByRole("region", { name: "Recent sites" })));
    expect(sites()).toEqual(["Grid layout"]);
    fireEvent.click(list.getByRole("button", { name: "Clear" }));
    fireEvent.click(within(app.getByRole("dialog")).getByRole("button", { name: "Clear" }));
    await settle();
    expect(sites()).toEqual([]);
    expect(app.queryByRole("region", { name: "On this PC" })).toBeNull();
  });

  it("with_no_own_page_the_first_section_is_left_out", async () => {
    const app = await show({ fresh: true, wrap: (conn) => refusing(conn, (method) => method === "browser.history") });
    expect(app.queryByRole("region", { name: "On this PC" })).toBeNull();
    app.getByRole("region", { name: "Recent sites" });
  });
});

const refusing = (conn: Connection, refused: (method: string) => boolean): Connection => ({
  ...conn,
  request: (method, params) =>
    refused(method) ? Promise.reject(new RpcFailure("bad_request", `unknown method ${method}`)) : conn.request(method, params),
});

describe("the address row", () => {
  it("suggestions_follow_what_is_typed_and_enter_goes_to_the_typed_text", async () => {
    const app = await show();
    const type = async (text: string) => {
      app.address().focus();
      fireEvent.input(app.address(), { target: { value: text } });
      await settle();
    };
    const options = () => app.queryAllByRole("option", { name: /test/ }).map((el) => el.querySelector(".entry-title")?.textContent);
    await type("layout");
    expect(options()).toEqual(["Grid layout", "Flex layout"]);
    await type("news");
    expect(options()).toEqual(["News"]);
    fireEvent.submit(app.address().form!);
    await settle();
    expect(app.lastCall("go")).toEqual(["go", "a", "news"]);
    expect(options()).toEqual([]);

    await type("layout");
    fireEvent.keyDown(app.address(), { key: "ArrowDown" });
    fireEvent.keyDown(app.address(), { key: "ArrowDown" });
    expect(app.getByRole("option", { selected: true, name: /test/ }).id).toBe(app.address().getAttribute("aria-activedescendant"));
    fireEvent.submit(app.address().form!);
    await settle();
    expect(app.lastCall("go")).toEqual(["go", "a", "https://docs.test/flex"]);

    await type("layout");
    fireEvent.keyDown(app.address(), { key: "Escape" });
    expect(options()).toEqual([]);
  });

  it("an_answer_for_an_older_text_shows_nothing", async () => {
    const waiting: (() => void)[] = [];
    const app = await show({
      wrap: (conn) => ({
        ...conn,
        request: async (method, params) => {
          if (method === "browser.suggest") await new Promise<void>((resolve) => waiting.push(resolve));
          return conn.request(method, params);
        },
      }),
    });
    app.address().focus();
    fireEvent.input(app.address(), { target: { value: "layout" } });
    fireEvent.input(app.address(), { target: { value: "" } });
    waiting[0]!();
    await settle();
    expect(app.queryByRole("listbox", { name: "Suggestions" })).toBeNull();
  });

  it("new_suggestions_forget_which_one_was_picked", async () => {
    const waiting: (() => void)[] = [];
    const app = await show({
      wrap: (conn) => ({
        ...conn,
        request: async (method, params) => {
          if (method === "browser.suggest") await new Promise<void>((resolve) => waiting.push(resolve));
          return conn.request(method, params);
        },
      }),
    });
    const box = app.address();
    box.focus();
    fireEvent.input(box, { target: { value: "layout" } });
    waiting[0]!();
    await settle();
    expect(box.getAttribute("aria-expanded")).toBe("true");
    fireEvent.input(box, { target: { value: "news" } });
    fireEvent.keyDown(box, { key: "ArrowDown" });
    waiting[1]!();
    await settle();
    fireEvent.submit(box.form!);
    await settle();
    expect(app.lastCall("go")).toEqual(["go", "a", "news"]);
    expect(box.getAttribute("aria-expanded")).toBe("false");
  });

  it("the_star_adds_and_removes_the_page", async () => {
    const app = await show();
    const star = () => app.getByRole("button", { name: "Bookmark" }).getAttribute("aria-pressed");
    expect(star()).toBe("false");
    app.click("Bookmark");
    await settle();
    expect(star()).toBe("true");
    expect(rows(await app.open("Bookmarks"))[0]).toBe("https://example.com/a");
    app.click("Bookmark");
    await settle();
    expect(star()).toBe("false");
    expect(app.asked("browser.set_bookmark").map((params) => (params as { on: boolean }).on)).toEqual([true, false]);
  });

  it("the_star_stays_empty_for_an_address_the_core_refuses", async () => {
    const app = await show();
    app.browser.emit.state(pageState({ url: "about:blank" }));
    app.click("Bookmark");
    await settle();
    expect(app.getByRole("button", { name: "Bookmark" }).getAttribute("aria-pressed")).toBe("false");
    expect(app.getByRole("alert").textContent).toContain("The page was not bookmarked.");
  });

  it("a_blocked_permission_is_changed_from_the_site_icon", async () => {
    const browser = createFakeBrowser();
    vi.spyOn(browser, "permissions").mockResolvedValue([{ permission: "camera", allowed: false }]);
    const app = await show({ browser });
    app.click("Site permissions");
    await settle();
    expect(browser.permissions).toHaveBeenCalledWith("https://example.com");
    const camera = within(app.getByRole("group", { name: "Camera" }));
    expect(camera.getByRole("button", { pressed: true }).textContent).toBe("Block");
    fireEvent.click(camera.getByRole("button", { name: "Allow" }));
    await settle();
    expect(camera.getByRole("button", { pressed: true }).textContent).toBe("Allow");
    fireEvent.click(camera.getByRole("button", { name: "Ask" }));
    await settle();
    expect(app.calls("setPermission")).toEqual([
      ["setPermission", "https://example.com", "camera", true],
      ["setPermission", "https://example.com", "camera", null],
    ]);
  });

  it("ads_are_shown_again_from_the_site_icon_and_the_page_reloads", async () => {
    const app = await show();
    app.click("Site permissions");
    await settle();
    const ads = within(app.getByRole("group", { name: "Block ads" }));
    const chosen = () => ads.getByRole("button", { pressed: true }).textContent;
    expect(chosen()).toBe("On");
    fireEvent.click(ads.getByRole("button", { name: "On" }));
    await settle();
    expect(app.calls("setBlocksAds")).toEqual([]);
    fireEvent.click(ads.getByRole("button", { name: "Off" }));
    await settle();
    expect(chosen()).toBe("Off");
    expect(app.calls("setBlocksAds")).toEqual([["setBlocksAds", "https://example.com", false]]);
    expect(app.calls("act").at(-1)).toEqual(["act", expect.any(String), "reload"]);
  });

  it("the_owners_own_pages_have_no_switch_for_ads", async () => {
    const app = await show();
    app.browser.emit.state(pageState({ url: "http://localhost:5173/" }));
    app.click("Site permissions");
    await settle();
    app.getByText("This site has asked for nothing yet.");
    expect(app.queryByRole("group", { name: "Block ads" })).toBeNull();
  });

  it("permissions_that_cannot_be_read_are_not_called_none", async () => {
    const browser = createFakeBrowser();
    vi.spyOn(browser, "permissions").mockRejectedValue(new Error("no browser"));
    const app = await show({ browser });
    app.click("Site permissions");
    await settle();
    app.getByText("The permissions could not be read.");
    expect(app.queryByText("This site has asked for nothing yet.")).toBeNull();
  });

  it("the_site_pop_up_follows_an_answer_given_on_a_card", async () => {
    const browser = createFakeBrowser();
    const permissions = vi.spyOn(browser, "permissions").mockResolvedValue([]);
    const app = await show({ browser });
    browser.emit.ask(ask(1, { site: "https://example.com" }));
    app.click("Site permissions");
    await seen();
    app.getByText("This site has asked for nothing yet.");
    permissions.mockResolvedValue([{ permission: "camera", allowed: true }]);
    app.getAllByRole("button", { name: "Allow" }).at(-1)!.click();
    await settle();
    expect(within(app.getByRole("group", { name: "Camera" })).getByRole("button", { pressed: true }).textContent).toBe("Allow");
  });

  it("a_file_has_no_site_to_ask_about", async () => {
    const app = await show();
    app.browser.emit.state(pageState({ url: "file:///D:/a.html" }));
    expect((app.getByRole("button", { name: "Site permissions" }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("the menu and its lists", () => {
  it("a_pop_up_takes_the_keyboard_and_gives_it_back_when_it_closes", async () => {
    const app = await show();
    app.click("Browser menu");
    expect(app.lastCall("focus")).toEqual(["focus", null]);
    expect(document.activeElement?.textContent).toContain("Find");
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(app.queryByRole("menu")).toBeNull();
    expect(app.lastCall("focus")).toEqual(["focus", "a"]);

    // A press elsewhere in the interface keeps the keyboard there.
    await app.open("History");
    expect(document.activeElement).toBe(app.getByRole("textbox", { name: "Search history" }));
    fireEvent.pointerDown(app.getByRole("button", { name: "Reload" }));
    expect(app.queryByRole("region", { name: "History" })).toBeNull();
    expect(app.lastCall("focus")).toEqual(["focus", null]);
  });

  it("the_volume_is_changed_in_the_menu_and_kept_for_the_tab", async () => {
    const app = await show();
    app.click("Browser menu");
    const slider = app.getByRole("slider", { name: "Volume" });
    fireEvent.input(slider, { target: { value: "40" } });
    await settle();
    expect(app.lastCall("sound")).toEqual(["sound", "a", { muted: false, volume: 40 }]);
    fireEvent.keyDown(app.getByRole("menuitem", { name: "Mute" }), { key: "ArrowRight" });
    await settle();
    expect(app.lastCall("sound")![2]).toEqual({ muted: false, volume: 45 });
    app.click("Mute", "menuitem");
    await settle();
    expect(app.lastCall("sound")![2]).toEqual({ muted: true, volume: 45 });

    app.browser.emit.state(pageState({ url: "https://other.test/", title: "Other" }));
    expect(JSON.parse(localStorage.getItem("feresa.tabs")!)[SESSION].pages[0]).toMatchObject({ url: "https://other.test/", sound: { muted: true, volume: 45 } });
  });

  it("a_tab_opens_with_its_sound_before_its_page", async () => {
    const app = await show({ sound: { muted: true, volume: 30 } });
    await settle();
    expect(app.browser.calls.filter(([name]) => name === "sound" || name === "open").map(([name]) => name)).toEqual(["sound", "open"]);
    expect(app.lastCall("sound")![2]).toEqual({ muted: true, volume: 30 });
  });

  it("the_tab_has_a_speaker_only_while_its_page_plays_or_is_muted", async () => {
    const app = await show();
    const speaker = () => app.queryByRole("button", { name: /^(Mute|Unmute) Page a$/ });
    expect(speaker()).toBeNull();
    app.browser.emit.state(pageState({ audible: true }));
    expect(speaker()!.getAttribute("aria-label")).toBe("Mute Page a");
    fireEvent.click(speaker()!);
    await settle();
    expect(app.lastCall("sound")![2]).toEqual({ muted: true, volume: 100 });
    app.browser.emit.state(pageState());
    expect(speaker()!.getAttribute("aria-label")).toBe("Unmute Page a");
    fireEvent.click(speaker()!);
    await settle();
    expect(speaker()).toBeNull();
  });

  it("the_volume_on_a_tab_shows_under_the_pointer_and_goes_with_it", async () => {
    const app = await show();
    app.browser.emit.state(pageState({ audible: true }));
    const speaker = app.getByRole("button", { name: "Mute Page a" });
    const card = () => document.querySelector<HTMLElement>(".volume-card");
    fireEvent.pointerEnter(speaker);
    await waitFor(() => expect(card()).not.toBeNull());
    fireEvent.pointerLeave(speaker);
    fireEvent.pointerEnter(card()!);
    await new Promise((resolve) => setTimeout(resolve, 350));
    expect(card()).not.toBeNull();
    fireEvent.pointerDown(card()!);
    fireEvent.pointerLeave(card()!);
    await new Promise((resolve) => setTimeout(resolve, 350));
    expect(card()).not.toBeNull();
    fireEvent.pointerUp(document.body, { clientX: 500, clientY: 500 });
    await waitFor(() => expect(card()).toBeNull());
  });

  it("the_volume_on_a_tab_stays_while_it_is_dragged_on_a_page_that_is_quiet", async () => {
    const app = await show({ sound: { muted: true, volume: 50 } });
    fireEvent.pointerEnter(app.getByRole("button", { name: /^Unmute / }));
    await waitFor(() => expect(document.querySelector(".volume-card")).not.toBeNull());
    const slider = within(document.querySelector<HTMLElement>(".volume-card")!).getByRole("slider");
    fireEvent.input(slider, { target: { value: "55" } });
    fireEvent.input(slider, { target: { value: "60" } });
    await settle();
    expect(slider.isConnected).toBe(true);
    expect(app.lastCall("sound")![2]).toEqual({ muted: false, volume: 60 });
    const escape = vi.fn();
    window.addEventListener("keydown", escape);
    fireEvent.keyDown(document.body, { key: "Escape" });
    window.removeEventListener("keydown", escape);
    expect(document.querySelector(".volume-card")).toBeNull();
    expect(escape).not.toHaveBeenCalled();
  });

  it("a_sound_that_could_not_be_set_is_not_shown_as_set", async () => {
    const browser = createFakeBrowser();
    const app = await show({ browser });
    app.browser.emit.state(pageState({ audible: true }));
    browser.sound = () => Promise.reject(new Error("no sound"));
    app.click("Mute Page a");
    await settle();
    expect(app.getByRole("button", { name: "Mute Page a" })).toBeTruthy();
    expect(app.getByText(/The sound of the page did not change/)).toBeTruthy();
  });

  it("a_page_that_cannot_be_made_quieter_opens_muted", async () => {
    const browser = createFakeBrowser();
    browser.sound = (_id, { muted }) => (muted ? Promise.resolve() : Promise.reject(new Error("no sound")));
    const app = await show({ browser, sound: { muted: false, volume: 30 } });
    await settle();
    expect(app.lastCall("open")![1]).toBe("a");
    expect(app.getByRole("button", { name: /^Unmute / })).toBeTruthy();
  });

  it("a_quieter_page_is_heard_again_when_the_sound_process_ended", async () => {
    const browser = createFakeBrowser();
    const app = await show({ browser, sound: { muted: false, volume: 30 } });
    await settle();
    const before = app.calls("sound").length;
    browser.emit.soundLost();
    await settle();
    expect(app.calls("sound").slice(before)).toEqual([["sound", "a", { muted: false, volume: 30 }]]);
    browser.sound = (_id, { muted }) => (muted ? Promise.resolve() : Promise.reject(new Error("no sound")));
    browser.emit.soundLost();
    await settle();
    expect(app.getByRole("button", { name: /^Unmute / })).toBeTruthy();
  });

  it("a_page_with_its_own_or_no_sound_is_left_alone_when_the_sound_process_ended", async () => {
    for (const sound of [undefined, { muted: true, volume: 30 }]) {
      const app = await show({ sound });
      await settle();
      const before = app.calls("sound").length;
      app.browser.emit.soundLost();
      await settle();
      expect(app.calls("sound").length).toBe(before);
      cleanup();
    }
  });

  it("zoom_is_changed_in_the_menu_which_stays_open", async () => {
    const app = await show();
    app.click("Browser menu");
    app.click("Zoom in", "menuitem");
    app.browser.emit.state(pageState({ zoom: 1.1 }));
    app.click("Reset zoom, now 110 %", "menuitem");
    await settle();
    expect(app.calls("act").map((call) => call[2])).toEqual(["zoom_in", "zoom_reset"]);
    app.getByRole("menu", { name: "Browser menu" });
  });

  it("history_is_searched_and_one_page_is_removed_without_clearing_the_rest", async () => {
    const app = await show();
    const list = await app.open("History");
    expect(rows(list)).toHaveLength(8);
    fireEvent.input(list.getByRole("textbox"), { target: { value: "docs.test" } });
    await settle();
    expect(rows(list)).toEqual(["Grid layout", "Flex layout"]);
    fireEvent.click(list.getByRole("button", { name: "Remove from history: Grid layout" }));
    await settle();
    expect(rows(list)).toEqual(["Flex layout"]);
    expect(app.asked("browser.forget")).toEqual([{ url: "https://docs.test/grid" }]);
  });

  it("more_history_comes_in_as_the_list_is_scrolled", async () => {
    const many = Array.from({ length: 70 }, (_, i) => visit(`https://many.test/${i}`, `Page ${i}`, i));
    const app = await show({
      wrap: (conn) => ({
        ...conn,
        request: ((method: string, params: { before_ms?: number; limit: number }) =>
          method === "browser.history"
            ? Promise.resolve(many.filter((v) => v.visited_ms < (params.before_ms ?? Infinity)).slice(0, params.limit))
            : conn.request(method as "browser.bookmarks", params as never)) as Connection["request"],
      }),
    });
    const list = await app.open("History");
    expect(rows(list)).toHaveLength(50);
    fireEvent.scroll(document.querySelector(".page-pop-list")!);
    await settle();
    expect(rows(list)).toHaveLength(70);
  });

  it("clearing_history_asks_first", async () => {
    const app = await show();
    const list = await app.open("History");
    fireEvent.click(list.getByRole("button", { name: "Clear" }));
    const dialog = within(app.getByRole("dialog", { name: "Clear history and downloads?" }));
    expect(app.asked("browser.forget")).toEqual([]);
    // The shortcuts wait for the answer.
    fireEvent.keyDown(document.body, { code: "KeyW", ctrlKey: true });
    app.getByRole("dialog");
    fireEvent.click(dialog.getByRole("button", { name: "Clear" }));
    await settle();
    expect(app.asked("browser.forget")).toEqual([{}]);
    expect(app.queryByRole("dialog")).toBeNull();
    expect(rows(await app.open("History"))).toEqual([]);
    expect(rows(await app.open("Bookmarks"))).toHaveLength(2);
  });

  it("clearing_says_so_when_the_shell_could_not_forget_the_downloads", async () => {
    const browser = createFakeBrowser();
    const forget = browser.forgetDownloads;
    browser.forgetDownloads = () => Promise.reject(new Error("The list of downloads could not be cleared."));
    const app = await show({ browser });
    const downloads = async () =>
      (await app.open("Downloads")).queryAllByRole("group").map((el) => el.getAttribute("aria-label"));
    expect(await downloads()).toEqual(["old.pdf"]);
    const list = await app.open("History");
    fireEvent.click(list.getByRole("button", { name: "Clear" }));
    const dialog = within(app.getByRole("dialog"));
    fireEvent.click(dialog.getByRole("button", { name: "Clear" }));
    await settle();
    expect(dialog.getByRole("alert").textContent).toBe("The list of downloads could not be cleared.");
    expect(app.asked("browser.forget")).toEqual([]);

    browser.forgetDownloads = forget;
    fireEvent.click(dialog.getByRole("button", { name: "Clear" }));
    await settle();
    expect(app.queryByRole("dialog")).toBeNull();
    expect(app.calls("forgetDownloads")).toEqual([["forgetDownloads"]]);
    expect(app.asked("browser.forget")).toEqual([{}]);
    expect(await downloads()).toEqual([]);
  });

  it("clearing_all_cookies_asks_first", async () => {
    const app = await show();
    app.menu("Clear cookies");
    const dialog = within(app.getByRole("dialog", { name: "Clear cookies?" }));
    dialog.getByText(
      "The site will most likely ask you to sign in again. Clear them for example.com only, or for all sites?",
    );
    expect(app.calls("clearCookies")).toEqual([]);
    fireEvent.click(dialog.getByRole("button", { name: "All sites" }));
    await settle();
    expect(app.calls("clearCookies")).toEqual([["clearCookies", null]]);

    app.menu("Clear cookies");
    app.click("Only this site");
    await settle();
    expect(app.lastCall("clearCookies")).toEqual(["clearCookies", "https://example.com"]);
    expect(app.queryByRole("dialog")).toBeNull();
  });

  it("cookies_from_chrome_shows_the_steps_with_the_folder_to_load", async () => {
    const app = await show();
    app.menu("Cookies from Chrome");
    await settle();
    expect(app.calls("fromChrome")).toEqual([["fromChrome"]]);
    const dialog = within(app.getByRole("dialog", { name: "Cookies from Chrome" }));
    dialog.getByText("C:\\Feresa\\chrome-extension");
    dialog.getByText("Signing out of a site in one browser can sign you out in the other.");
    fireEvent.click(dialog.getByRole("button", { name: "Done" }));
    expect(app.queryByRole("dialog")).toBeNull();
  });

  it("a_window_chrome_cannot_reach_says_so_and_shows_no_steps", async () => {
    const app = await show();
    app.browser.fromChrome = async () => {
      throw new Error("Only an installed Feresa can be reached from Chrome.");
    };
    app.menu("Cookies from Chrome");
    await settle();
    expect(app.queryByRole("dialog")).toBeNull();
    app.getByText("Chrome's cookies cannot be copied. Only an installed Feresa can be reached from Chrome.");
  });

  it("a_core_without_these_methods_shows_empty_lists", async () => {
    const app = await show({ fresh: true, wrap: (conn) => refusing(conn, (method) => method.startsWith("browser.")) });
    app.getByText("Sites you open show here.");
    for (const [list, says] of [
      ["History", "Pages you open show here."],
      ["Bookmarks", "The star beside the address keeps a page here."],
      ["Downloads", "Files you download show here."],
    ] as const) {
      const shown = await app.open(list);
      shown.getByText(says);
    }
    expect(app.queryByRole("alert")).toBeNull();
  });

  it("open_file_takes_an_html_file_from_the_picker", async () => {
    const app = await show();
    app.menu("Open file");
    expect(pickRequest()?.kind).toBe("files");
    pickRequest()!.answer(["D:\\kites\\report 1.html"]);
    await settle();
    expect(app.calls("go")).toEqual([["go", "a", "D:\\kites\\report 1.html"]]);

    app.menu("Open file");
    pickRequest()!.answer([]);
    await settle();
    expect(app.calls("go")).toHaveLength(1);
    expect(app.lastCall("focus")).toEqual(["focus", "a"]);
  });
});

describe("the cards over a page", () => {
  it("allow_and_block_answer_the_ask_for_its_site", async () => {
    const app = await show();
    const before = app.browser.calls.length;
    app.browser.emit.ask({ id: 1, page: "a", kind: "permission", site: "http://localhost:5173", permission: "camera" });
    app.browser.emit.ask({ id: 2, page: "a", kind: "program", site: "https://other.test", scheme: "vscode" });
    app.browser.emit.ask({ id: 3, page: "elsewhere", kind: "permission", site: "https://hidden.test", permission: "location" });
    const cards = () => app.queryAllByRole("group", { name: "Question from the page" });
    expect(cards().map((card) => card.querySelector("p")!.textContent)).toEqual([
      "localhost:5173 wants to use your camera",
      "other.test wants to open another program (vscode:)",
    ]);
    // Neither takes the keyboard from the page.
    expect(app.browser.calls.slice(before)).toEqual([]);
    await seen();
    fireEvent.click(within(cards()[0]!).getByRole("button", { name: "Allow" }));
    await seen();
    fireEvent.click(within(cards()[0]!).getByRole("button", { name: "Block" }));
    await settle();
    expect(app.calls("answer")).toEqual([
      ["answer", 1, true],
      ["answer", 2, false],
    ]);
    expect(cards()).toEqual([]);

    const file = { page: "a", kind: "file", site: "https://draw.test" } as const;
    app.browser.emit.ask({ ...file, id: 5, path: "D:\\kites\\red\u202e.txt", folder: false, writes: false });
    app.browser.emit.ask({ ...file, id: 6, path: "D:\\kites", folder: true, writes: true });
    expect(cards().map((card) => card.querySelector("p")!.textContent)).toEqual([
      "draw.test wants to read red.txt",
      "draw.test wants to save changes in the folder kites",
    ]);
    for (const id of [5, 6]) app.browser.emit.askGone(id);

    app.browser.emit.ask({ id: 4, page: "a", kind: "permission", site: "https://other.test", permission: "clipboard" });
    app.browser.emit.askGone(4);
    expect(cards()).toEqual([]);
  });

  it("a_double_click_answers_only_the_question_it_was_aimed_at", async () => {
    const app = await show();
    stackCards();
    vi.useFakeTimers();
    for (const id of [1, 2, 3, 4]) app.browser.emit.ask(ask(id));
    const allow = () => fireEvent.click(app.getAllByRole("button", { name: "Allow" })[0]!);
    const answered = () => app.calls("answer").map((call) => call[1]);
    allow();
    expect(answered()).toEqual([]);
    vi.advanceTimersByTime(600);
    allow();
    vi.advanceTimersByTime(150);
    allow();
    expect(answered()).toEqual([1]);
    vi.advanceTimersByTime(500);
    allow();
    expect(answered()).toEqual([1, 2]);
  });

  it("what_came_from_chrome_shows_both_counts_and_goes_by_itself", async () => {
    const app = await show();
    vi.useFakeTimers();
    app.browser.emit.copied({ came: 1284, missed: 3 });
    const card = () => app.queryByText("1,284 cookies came from Chrome")?.closest<HTMLElement>(".page-note");
    expect(card()!.textContent).toContain("3 did not. Reload a page to be signed in there.");
    fireEvent.pointerEnter(card()!);
    vi.advanceTimersByTime(7_000);
    expect(card()).toBeTruthy();
    fireEvent.pointerLeave(card()!);
    vi.advanceTimersByTime(5_900);
    expect(card()).toBeTruthy();
    vi.advanceTimersByTime(200);
    expect(card()).toBeFalsy();

    app.browser.emit.copied({ came: 1, missed: 0 });
    expect(app.getByText("1 cookie came from Chrome").parentElement!.textContent).not.toContain("did not");
  });

  it("a_question_that_moves_or_is_uncovered_takes_no_answer_at_first", async () => {
    const app = await show();
    stackCards();
    vi.useFakeTimers();
    for (const id of [1, 2]) app.browser.emit.ask(ask(id));
    const press = (name: string) => {
      const buttons = app.getAllByRole("button", { name });
      fireEvent.click(buttons[buttons.length - 1]!);
    };
    vi.advanceTimersByTime(600);
    app.browser.emit.askGone(1);
    press("Allow");
    expect(app.calls("answer")).toEqual([]);

    vi.advanceTimersByTime(600);
    app.click("Browser menu");
    vi.advanceTimersByTime(600);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    press("Block");
    expect(app.calls("answer")).toEqual([]);

    // Whatever a click closes could have stood over the card: a suggestion, a dialog.
    vi.advanceTimersByTime(600);
    fireEvent.pointerDown(app.address());
    vi.advanceTimersByTime(100);
    const block = app.getByRole("button", { name: "Block" });
    fireEvent.pointerDown(block);
    fireEvent.click(block);
    expect(app.calls("answer")).toEqual([]);
    vi.advanceTimersByTime(600);
    fireEvent.pointerDown(block);
    fireEvent.click(block);
    expect(app.calls("answer")).toEqual([["answer", 2, false]]);
  });

  it("fast_clicking_never_answers_a_question", async () => {
    const app = await show();
    stackCards();
    vi.useFakeTimers();
    const clickFast = () => {
      for (let time = 0; time < 3_000; time += 200) {
        const allow = app.getAllByRole("button", { name: "Allow" })[0]!;
        fireEvent.pointerDown(allow);
        fireEvent.click(allow);
        vi.advanceTimersByTime(200);
      }
    };
    app.browser.emit.ask(ask(1));
    clickFast();
    expect(app.calls("answer")).toEqual([]);
    for (const id of [2, 3]) app.browser.emit.ask(ask(id));
    clickFast();
    expect(app.calls("answer")).toEqual([]);
    vi.advanceTimersByTime(300);
    fireEvent.click(app.getAllByRole("button", { name: "Allow" })[0]!);
    clickFast();
    expect(app.calls("answer")).toEqual([["answer", 1, true]]);
  });

  it("a_question_that_came_under_a_download_stays_there_until_it_is_answered", async () => {
    const app = await show();
    app.browser.emit.ask(ask(1));
    app.browser.emit.download(download());
    const says = () => stacked().map((card) => /site\d|photos/.exec(card.textContent!)![0]);
    const downloads = () => document.querySelector(".page-notes-downloads")!;
    fireEvent.pointerEnter(downloads());
    app.browser.emit.ask(ask(2));
    expect(says()).toEqual(["site1", "photos", "site2"]);
    fireEvent.pointerLeave(downloads());
    expect(says()).toEqual(["site1", "photos", "site2"]);
    // One above would push the download onto the pointer that is on its way to the question.
    app.browser.emit.ask(ask(3));
    expect(says()).toEqual(["site1", "photos", "site2", "site3"]);
    app.click("Browser menu");
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(says()).toEqual(["site1", "photos", "site2", "site3"]);
    for (const id of [2, 3]) app.browser.emit.askGone(id);
    app.browser.emit.ask(ask(4));
    expect(says()).toEqual(["site1", "site4", "photos"]);
  });

  it("a_press_counts_from_when_it_began", async () => {
    const app = await show();
    stackCards();
    vi.useFakeTimers();
    const hold = (name: string, ms: number) => {
      const button = app.getByRole("button", { name });
      fireEvent.pointerDown(button);
      vi.advanceTimersByTime(ms);
      fireEvent.click(button);
    };
    const reached = () => [...app.calls("answer"), ...app.calls("downloadAct")];
    app.browser.emit.ask(ask(1));
    vi.advanceTimersByTime(430);
    hold("Allow", 110);
    expect(reached()).toEqual([]);
    app.browser.emit.askGone(1);
    app.browser.emit.ask(ask(2));
    vi.advanceTimersByTime(100);
    hold("Allow", 900);
    expect(reached()).toEqual([]);
    app.browser.emit.askGone(2);

    app.browser.emit.download(download());
    vi.advanceTimersByTime(430);
    hold("Cancel", 110);
    expect(reached()).toEqual([]);
    hold("Cancel", 110);
    expect(reached()).toEqual([["downloadAct", "d1", "cancel"]]);
  });

  it("a_held_key_presses_once_and_counts_from_when_it_went_down", async () => {
    const app = await show();
    stackCards();
    vi.useFakeTimers();
    app.browser.emit.ask(ask(1));
    const allow = app.getByRole("button", { name: "Allow" });
    vi.advanceTimersByTime(100);
    fireEvent.keyDown(allow, { key: " " });
    for (let time = 0; time < 900; time += 300) {
      vi.advanceTimersByTime(300);
      fireEvent.keyDown(allow, { key: " ", repeat: true });
    }
    fireEvent.click(allow);
    expect(app.calls("answer")).toEqual([]);
    // Its repeats would each click the button.
    expect(fireEvent.keyDown(allow, { key: "Enter", repeat: true })).toBe(false);
    vi.advanceTimersByTime(600);
    expect(fireEvent.keyDown(allow, { key: "Enter" })).toBe(true);
    fireEvent.click(allow);
    expect(app.calls("answer")).toEqual([["answer", 1, true]]);
  });

  it("a_double_click_on_a_question_does_not_reach_the_download_that_moves_up", async () => {
    const app = await show();
    stackCards();
    vi.useFakeTimers();
    app.browser.emit.ask(ask(1));
    app.browser.emit.download(download());
    vi.advanceTimersByTime(600);
    app.click("Block");
    frame();
    vi.advanceTimersByTime(150);
    app.click("Cancel");
    app.click("Hide");
    expect(app.calls("answer")).toEqual([["answer", 1, false]]);
    expect(app.calls("downloadAct")).toEqual([]);
    // A refused press on a download makes nobody wait longer.
    vi.advanceTimersByTime(300);
    app.click("Cancel");
    expect(app.calls("downloadAct")).toEqual([]);
    vi.advanceTimersByTime(60);
    app.click("Cancel");
    expect(app.calls("downloadAct")).toEqual([["downloadAct", "d1", "cancel"]]);
  });

  it("a_download_that_stands_still_answers_every_press_at_once", async () => {
    const app = await show();
    let height = 70;
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(() => new DOMRect(0, 100, 440, height));
    vi.useFakeTimers();
    app.browser.emit.download(download());
    vi.advanceTimersByTime(600);
    fireEvent.pointerDown(app.address(), { clientX: 200, clientY: 20 });
    app.click("Pause");
    height = 74;
    app.browser.emit.download(download({ state: "paused", speed: undefined }));
    frame();
    app.click("Resume");
    height = 70;
    app.browser.emit.download(download({ received: 20 * 1024 * 1024 }));
    frame();
    app.click("Cancel");
    expect(app.calls("downloadAct").map((call) => call[2])).toEqual(["pause", "resume", "cancel"]);
  });

  it("a_press_on_what_lies_over_a_card_does_not_go_on_to_the_card", async () => {
    const app = await show();
    stackCards();
    vi.useFakeTimers();
    app.browser.emit.download(download());
    vi.advanceTimersByTime(600);
    // On a suggestion, which closes the list.
    fireEvent.pointerDown(app.address(), { clientX: 200, clientY: 20 });
    vi.advanceTimersByTime(150);
    app.click("Cancel");
    expect(app.calls("downloadAct")).toEqual([]);
    vi.advanceTimersByTime(400);
    app.click("Cancel");
    expect(app.calls("downloadAct")).toHaveLength(1);
  });

  it("a_new_download_above_a_held_question_gets_no_press_meant_for_it", async () => {
    const app = await show();
    stackCards();
    vi.useFakeTimers();
    app.browser.emit.download(download());
    const downloads = document.querySelector(".page-notes-downloads")!;
    fireEvent.pointerEnter(downloads);
    app.browser.emit.ask(ask(1));
    fireEvent.pointerLeave(downloads);
    vi.advanceTimersByTime(600);
    app.browser.emit.download(download({ id: "d2", path: "D:\\Downloads\\new.zip" }));
    frame();
    const allow = () => app.click("Allow");
    const cancels = () => app.getAllByRole("button", { name: "Cancel" }).forEach((button) => fireEvent.click(button));
    allow();
    cancels();
    vi.advanceTimersByTime(450);
    allow();
    cancels();
    expect([...app.calls("answer"), ...app.calls("downloadAct")]).toEqual([]);
    vi.advanceTimersByTime(500);
    allow();
    expect(app.calls("answer")).toEqual([["answer", 1, true]]);
  });

  it("a_question_shows_its_whole_site", async () => {
    const app = await show();
    const long = "secure-login-for-the-customers-of-wellsfargo.com";
    for (const [id, site] of [`https://${long}`, "http://plain.test", "http://localhost:3000", "file://"].entries())
      app.browser.emit.ask(ask(id, { site }));
    const sites = () => app.getAllByRole("group", { name: "Question from the page" }).map((card) => card.querySelector("b")!);
    expect(sites().map((site) => site.textContent)).toEqual([long, "http://plain.test", "localhost:3000"]);
    expect(sites()[0]!.querySelector(".middle, .host")).toBeNull();
    app.browser.emit.askGone(0);
    expect(sites().at(-1)!.textContent).toBe("A local page");
  });

  it("a_running_download_can_be_cancelled_and_a_finished_one_opened", async () => {
    const app = await show();
    app.browser.emit.download(download());
    const card = () => within(app.getByRole("group", { name: "photos.zip" }));
    await seen();
    card().getByText("18.4 of 29.6 MB · 12.1 MB/s");
    fireEvent.click(card().getByRole("button", { name: "Pause" }));
    app.browser.emit.download(download({ state: "paused", speed: undefined }));
    card().getByText("Paused · 18.4 of 29.6 MB");
    fireEvent.click(card().getByRole("button", { name: "Resume" }));
    app.browser.emit.download(download());
    fireEvent.click(card().getByRole("button", { name: "Cancel" }));
    app.browser.emit.download(download({ state: "cancelled" }));
    expect(app.queryByRole("group", { name: "photos.zip" })).toBeNull();

    app.browser.emit.download(download({ id: "d2", state: "done" }));
    await seen();
    fireEvent.click(card().getByRole("button", { name: "Open" }));
    fireEvent.click(card().getByRole("button", { name: "Show in folder" }));
    await settle();
    expect(app.calls("downloadAct")).toEqual([
      ["downloadAct", "d1", "pause"],
      ["downloadAct", "d1", "resume"],
      ["downloadAct", "d1", "cancel"],
      ["downloadAct", "d2", "open"],
      ["downloadAct", "d2", "show"],
    ]);
  });

  it("a_finished_card_goes_by_itself_but_not_under_the_pointer_and_a_failed_one_stays", async () => {
    const app = await show();
    vi.useFakeTimers();
    app.browser.emit.download(download({ state: "done" }));
    app.browser.emit.download(download({ id: "d2", path: "D:\\Downloads\\bad.zip", state: "failed" }));
    const card = app.getByRole("group", { name: "photos.zip" }).closest(".page-note")!;
    fireEvent.pointerEnter(card);
    vi.advanceTimersByTime(20_000);
    app.getByRole("group", { name: "photos.zip" });
    fireEvent.pointerLeave(card);
    vi.advanceTimersByTime(5_900);
    app.getByRole("group", { name: "photos.zip" });
    vi.advanceTimersByTime(200);
    expect(app.queryByRole("group", { name: "photos.zip" })).toBeNull();
    app.getByText("Failed");
    app.click("Close");
    expect(app.queryByText("Failed")).toBeNull();
  });

  it("three_downloads_show_and_the_rest_are_in_the_list_each_once", async () => {
    const browser = createFakeBrowser();
    vi.spyOn(browser, "downloads").mockResolvedValue([
      download({ id: "before", page: "closed", path: "D:\\Downloads\\before.iso", state: "paused", speed: undefined }),
      download({ id: "n1", path: "D:\\Downloads\\stale.zip" }),
    ]);
    const app = await show({ browser });
    for (const n of [1, 2, 3, 4, 5]) app.browser.emit.download(download({ id: `n${n}`, path: `D:\\Downloads\\n${n}.zip` }));
    expect(app.getAllByRole("group", { name: /zip/ })).toHaveLength(3);
    app.click("and 2 more");
    expect(app.queryByRole("region", { name: "Downloads" })).toBeNull();
    await seen();
    app.click("and 2 more");
    await settle();
    const list = within(app.getByRole("region", { name: "Downloads" }));
    const names = list.getAllByRole("group").map((el) => el.getAttribute("aria-label"));
    expect([...names].sort()).toEqual(["before.iso", "n1.zip", "n2.zip", "n3.zip", "n4.zip", "n5.zip", "old.pdf"]);
    expect(names.at(-1)).toBe("old.pdf");
  });

  it("a_download_from_before_a_restart_has_no_time_until_it_ends", async () => {
    const browser = createFakeBrowser();
    const paused = download({ id: "before", state: "paused", speed: undefined });
    vi.spyOn(browser, "downloads").mockResolvedValue([paused]);
    const app = await show({ browser });
    app.browser.emit.download(download({ id: "now", path: "D:\\Downloads\\now.zip" }));
    const names = (await app.open("Downloads")).getAllByRole("group").map((el) => el.getAttribute("aria-label"));
    expect(names).toEqual(["now.zip", "photos.zip", "old.pdf"]);
    const ended = Date.now();
    app.browser.emit.download({ ...paused, state: "done" });
    const [record] = app.asked("browser.add_download") as { id: string; started_ms: number }[];
    expect(record!.id).toBe("before");
    expect(record!.started_ms).toBeGreaterThanOrEqual(ended);
  });

  it("a_download_is_kept_once_it_ends", async () => {
    const app = await show();
    app.browser.emit.download(download());
    expect(app.asked("browser.add_download")).toEqual([]);
    app.browser.emit.download(download({ state: "done" }));
    app.browser.emit.download(download({ state: "done" }));
    const { id, url, path } = download();
    expect(app.asked("browser.add_download")).toEqual([{ id, url, path, state: "done", started_ms: expect.any(Number) }]);
  });

  it("find_shows_which_match_of_how_many", async () => {
    const browser = createFakeBrowser();
    const find = vi.spyOn(browser, "find").mockImplementation(async (_id, text, back) => (text === "kite" ? { at: back ? 1 : 2, of: 3 } : { at: 0, of: 0 }));
    const app = await show({ browser });
    app.browser.emit.key({ page: "a", code: "KeyF", ctrl: true, shift: false, alt: false });
    expect(app.lastCall("focus")).toEqual(["focus", null]);
    const box = app.getByRole("textbox", { name: "Find in page" });
    expect(document.activeElement).toBe(box);
    fireEvent.input(box, { target: { value: "kite" } });
    await app.findByText("2 of 3");
    fireEvent.keyDown(box, { key: "Enter", shiftKey: true });
    await app.findByText("1 of 3");
    await seen();
    app.click("Next");
    await app.findByText("2 of 3");
    expect(find.mock.calls).toEqual([
      ["a", "kite", false],
      ["a", "kite", true],
      ["a", "kite", false],
    ]);
    fireEvent.input(box, { target: { value: "boat" } });
    await app.findByText("No match");
    fireEvent.keyDown(box, { key: "Escape" });
    expect(app.queryByRole("search")).toBeNull();
    expect(app.calls("endFind")).toEqual([["endFind", "a"]]);
    expect(app.lastCall("focus")).toEqual(["focus", "a"]);
  });

  it("find_says_that_it_failed", async () => {
    const browser = createFakeBrowser();
    vi.spyOn(browser, "find").mockRejectedValue(new Error("no page"));
    const app = await show({ browser });
    app.menu("Find");
    fireEvent.input(app.getByRole("textbox", { name: "Find in page" }), { target: { value: "kite" } });
    await app.findByText("Find failed");
  });

  it("find_ends_when_its_page_goes_elsewhere", async () => {
    const app = await show();
    app.menu("Find");
    app.browser.emit.state(pageState({ url: "https://example.com/a#part" }));
    app.browser.emit.state(pageState({ url: "https://example.com/b" }));
    expect(app.queryByRole("search")).toBeNull();
    expect(app.calls("endFind")).toHaveLength(1);
  });

  it("names_from_outside_cannot_turn_their_ending_around", async () => {
    const app = await show();
    app.browser.emit.download(download({ path: "D:\\Downloads\\photo\u202Egpj.exe" }));
    app.getByRole("group", { name: "photogpj.exe" });
  });
});

describe("what is kept of a page", () => {
  it("a_page_is_kept_in_history_once_it_has_loaded_with_its_title", async () => {
    const app = await show({ fresh: true });
    fireEvent.input(app.address(), { target: { value: "example.com" } });
    fireEvent.submit(app.address().form!);
    await settle();
    app.browser.emit.state(pageState({ loading: true, title: "" }));
    app.browser.emit.state(pageState({ title: "" }));
    app.browser.emit.state(pageState({ title: "Page a" }));
    expect(app.asked("browser.visit")).toEqual([]);
    await waitFor(() => expect(app.asked("browser.visit")).toEqual([{ url: "https://example.com/a", title: "Page a" }]));
  });

  it("a_title_that_comes_late_is_kept_without_another_visit", async () => {
    const app = await show();
    const visits = () => app.asked("browser.visit");
    vi.useFakeTimers();
    app.browser.emit.state(pageState({ loading: true }));
    app.browser.emit.state(pageState({ title: "Loading" }));
    await vi.advanceTimersByTimeAsync(600);
    expect(visits()).toEqual([{ url: "https://example.com/a", title: "Loading" }]);
    app.browser.emit.state(pageState({ title: "Page a" }));
    await vi.advanceTimersByTimeAsync(2_000);
    expect(visits().slice(1)).toEqual([{ url: "https://example.com/a", title: "Page a", retitles: true }]);

    for (let i = 0; i < 100; i++) {
      app.browser.emit.state(pageState({ title: `(${i}) Page a` }));
      await vi.advanceTimersByTimeAsync(200);
    }
    expect(visits()).toHaveLength(3);
    expect((visits() as { retitles?: boolean }[]).filter((it) => it.retitles !== true)).toHaveLength(1);
  });

  it("a_page_that_was_left_keeps_its_own_title", async () => {
    const app = await show();
    vi.useFakeTimers();
    app.browser.emit.state(pageState({ loading: true }));
    app.browser.emit.state(pageState({ title: "Page a" }));
    await vi.advanceTimersByTimeAsync(600);
    app.browser.emit.state(pageState({ url: "https://example.com/b", title: "Page b" }));
    await vi.advanceTimersByTimeAsync(20_000);
    expect(app.asked("browser.visit")).toEqual([
      { url: "https://example.com/a", title: "Page a" },
      { url: "https://example.com/b", title: "Page b" },
    ]);
  });

  it("an_error_page_is_neither_kept_nor_pictured", async () => {
    const app = await show();
    vi.useFakeTimers();
    app.browser.emit.state(pageState({ url: "http://localhost:9999/", title: "localhost refused to connect", failed: true }));
    await vi.advanceTimersByTimeAsync(5_000);
    expect(app.asked("browser.visit")).toEqual([]);
    expect(app.calls("still")).toEqual([]);
  });

  it("a_notice_a_page_causes_again_and_again_is_said_once", async () => {
    const app = await show();
    for (let i = 0; i < 3; i++) app.browser.emit.notice("https://ads.test tried to open a page.");
    expect(app.getByRole("alert").textContent).toBe("https://ads.test tried to open a page.");
  });

  it("a_notice_from_the_shell_shows_as_the_apps_own", async () => {
    const app = await show();
    app.browser.emit.notice("Your sign-ins were put back from their backup.");
    expect(app.getByRole("alert").textContent).toContain("Your sign-ins were put back");
  });

  it("only_an_own_page_in_front_is_pictured", async () => {
    const app = await show();
    vi.useFakeTimers();
    app.browser.emit.state(pageState());
    await vi.advanceTimersByTimeAsync(5_000);
    expect(app.calls("still")).toEqual([]);

    app.browser.emit.state(pageState({ url: "http://localhost:5173/" }));
    await vi.advanceTimersByTimeAsync(1_000);
    fireEvent.click(app.getByRole("tab", { name: "Codex" }));
    await vi.advanceTimersByTimeAsync(5_000);
    expect(app.calls("still")).toEqual([]);

    fireEvent.click(app.getByRole("tab", { name: "Page a" }));
    await vi.advanceTimersByTimeAsync(5_000);
    expect(app.calls("still")).toEqual([["still", "a"]]);
  });
});

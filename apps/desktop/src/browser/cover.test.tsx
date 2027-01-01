import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { AppShell } from "../shell/host";
import { createFakeBrowser, type FakeBrowser } from "./fake";
import type { PageState } from "./shell";

vi.mock("../chat/ChatView", () => ({
  ChatView() {
    const el = document.createElement("section");
    el.innerHTML = '<textarea class="composer-input"></textarea>';
    return el;
  },
}));

const SESSION = "issue-view";
const AREA = { x: 288, y: 108, width: 900, height: 600 };
const PLACED = { ...AREA, radius: 13 };
const PICTURE = "data:image/jpeg;base64,cGFnZQ==";
const page = (id: string, change: Partial<PageState> = {}): PageState => ({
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

type Box = { x: number; y: number; width: number; height: number };
/** Where each selector's elements are laid out, which jsdom does not work out. */
let boxes: Record<string, Box>;
/** The picture in the interface has reached the screen. */
let present: () => void;
const style = document.createElement("style");

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));

function surface(attributes: Record<string, string>) {
  const el = document.createElement("div");
  for (const [name, value] of Object.entries(attributes)) el.setAttribute(name, value);
  document.body.append(el);
  return el;
}

async function show(front = "page:a", browser: FakeBrowser = createFakeBrowser()) {
  const pages = ["a", "b"].map((id) => ({ id, url: `https://example.com/${id}`, title: `Page ${id}` }));
  localStorage.setItem("feresa.session", SESSION);
  localStorage.setItem("feresa.tabs", JSON.stringify({ [SESSION]: { front, closed: [], diffs: [], pages } }));
  let quit = () => {};
  const shell: AppShell = {
    notify: async () => {},
    onQuit(handler) {
      quit = handler;
      return () => {};
    },
    exit: async () => {},
    toFront: () => Promise.resolve(),
    onToast: () => () => {},
  };
  const conn = createFakeConnection(structuredClone(fixtures));
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App browser={browser} shell={shell} />
    </ConnectionContext.Provider>
  ));
  await view.findByRole("tablist");
  await settle();
  return {
    ...view,
    browser,
    /** From the tray, so nothing in the interface was pressed for it. */
    askToQuit: async () => {
      quit();
      await view.findByRole("dialog");
      // Quit's own question for the shell, which has nothing to do with what lies over the page.
      browser.calls.splice(browser.calls.findLastIndex(([name]) => name === "downloads"), 1);
    },
    cancel: async () => {
      fireEvent.click(view.getByRole("button", { name: "Cancel" }));
      await settle();
    },
    calls: (method: string) => browser.calls.filter(([name]) => name === method),
    lastCall: (method: string) => browser.calls.findLast(([name]) => name === method),
    since: () => {
      const from = browser.calls.length;
      return () => browser.calls.slice(from);
    },
    picture: () => document.querySelector<HTMLImageElement>(".page-still"),
  };
}

beforeEach(() => {
  localStorage.clear();
  window.innerWidth = 1440;
  window.innerHeight = 900;
  boxes = { ".page-area": AREA };
  style.textContent = `
    .page-area { border-radius: 0 0 13px 13px; }
    .menu { border-radius: 16px; }
    .tooltip { border-radius: 8px; }
    .banner { border-radius: 999px; }
    .dialog { border-radius: 16px; }`;
  document.head.append(style);
  HTMLImageElement.prototype.decode = () => Promise.resolve();
  const observers = new Set<() => void>();
  present = () => {
    if (document.querySelector("[elementtiming]") !== null) for (const seen of [...observers]) seen();
  };
  vi.stubGlobal(
    "PerformanceObserver",
    class {
      constructor(private seen: () => void) {}
      observe() {
        observers.add(this.seen);
      }
      disconnect() {
        observers.delete(this.seen);
      }
    },
  );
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
    const found = Object.entries(boxes).find(([selector]) => this.matches(selector));
    return found === undefined ? measured.call(this) : (found[1] as DOMRect);
  });
});
afterEach(() => {
  cleanup();
  document.body.replaceChildren();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("Feresa's interface over a page", () => {
  it("a_menu_over_the_page_cuts_a_hole_its_own_shape_and_closing_it_fills_it", async () => {
    boxes[".menu"] = { x: 500, y: 60, width: 220, height: 180 };
    const app = await show();
    fireEvent.click(app.getByRole("button", { name: "New tab" }));
    await settle();
    expect(app.calls("holes")).toEqual([["holes", [{ x: 500, y: 60, width: 220, height: 180, radius: 16 }]]]);
    fireEvent.keyDown(app.getByRole("menu"), { key: "Escape" });
    await settle();
    expect(app.calls("holes").slice(1)).toEqual([["holes", []]]);
  });

  it("a_menu_beside_the_page_cuts_nothing", async () => {
    // Its right edge is the page's left one.
    boxes[".menu"] = { x: 68, y: 300, width: 220, height: 180 };
    // The sidebar keeps its width while it folds, so its lists reach under the island.
    boxes[".sidebar-rows"] = { x: 100, y: 200, width: 260, height: 300 };
    const app = await show();
    fireEvent.click(app.getByRole("button", { name: "New tab" }));
    await settle();
    await frame();
    app.getByRole("menu");
    expect(app.calls("holes")).toEqual([]);
  });

  it("a_hole_follows_its_element_while_it_moves_and_grows", async () => {
    boxes[".menu"] = { x: 500, y: 200, width: 220, height: 100 };
    const app = await show();
    fireEvent.click(app.getByRole("button", { name: "New tab" }));
    await settle();
    for (const height of [140, 180]) {
      boxes[".menu"] = { x: 500, y: 200 - height, width: 220, height };
      await frame();
      await frame();
      expect(app.lastCall("holes")).toEqual(["holes", [{ x: 500, y: 200 - height, width: 220, height, radius: 16 }]]);
    }
    const cut = app.calls("holes").length;
    await frame();
    await frame();
    expect(app.calls("holes")).toHaveLength(cut);
  });

  it("a_hint_and_a_notice_each_get_a_hole_and_a_pill_is_no_rounder_than_it_is_high", async () => {
    boxes[".tooltip:not([hidden])"] = { x: 300, y: 110, width: 80, height: 28 };
    boxes[".banner"] = { x: 600, y: 120, width: 300, height: 32 };
    const app = await show();
    const hint = surface({ role: "tooltip", class: "tooltip", hidden: "" });
    await settle();
    expect(app.calls("holes")).toEqual([]);
    hint.hidden = false;
    surface({ class: "banner" });
    await settle();
    expect(app.lastCall("holes")).toEqual([
      "holes",
      [
        { x: 300, y: 110, width: 80, height: 28, radius: 8 },
        { x: 600, y: 120, width: 300, height: 32, radius: 16 },
      ],
    ]);
    hint.hidden = true;
    await settle();
    expect(app.lastCall("holes")).toEqual(["holes", [{ x: 600, y: 120, width: 300, height: 32, radius: 16 }]]);
  });

  it("nothing_is_watched_or_asked_while_no_page_is_in_front", async () => {
    boxes[".menu"] = { x: 500, y: 200, width: 220, height: 100 };
    const watching = vi.spyOn(MutationObserver.prototype, "observe");
    const app = await show("chat:issue-view-claude");
    const watchingBody = () => watching.mock.calls.filter(([target]) => target === document.body).length;
    fireEvent.click(app.getByRole("button", { name: "New tab" }));
    await settle();
    fireEvent.keyDown(app.getByRole("menu"), { key: "Escape" });
    await app.askToQuit();
    await settle();
    expect(app.browser.calls).toEqual([]);
    expect(watchingBody()).toBe(0);
  });

  it("a_hole_does_not_outlive_its_page", async () => {
    boxes[".menu"] = { x: 500, y: 200, width: 220, height: 100 };
    const app = await show();
    surface({ role: "menu", class: "menu" });
    await settle();
    const calls = app.since();
    fireEvent.click(app.getByRole("tab", { name: "Codex" }));
    expect(calls().slice(0, 2)).toEqual([
      ["holes", []],
      ["place", null],
    ]);
    await frame();
    await frame();
    expect(calls().filter(([name]) => name === "holes")).toHaveLength(1);
  });

  it("a_dialog_swaps_the_page_for_its_picture_and_brings_it_back", async () => {
    const app = await show();
    let answer!: (picture: string) => void;
    vi.spyOn(app.browser, "still").mockImplementation((id) => {
      app.browser.calls.push(["still", id]);
      return new Promise((resolve) => (answer = resolve));
    });
    const calls = app.since();
    await app.askToQuit();
    await settle();
    expect(calls()).toEqual([
      ["focus", null],
      ["still", "a"],
    ]);
    answer(PICTURE);
    await settle();
    expect(app.picture()?.src).toBe(PICTURE);
    // Still in view until the picture under it has reached the screen, which takes more than a frame.
    for (let n = 0; n < 4; n++) await frame();
    expect(app.calls("place")).toHaveLength(1);
    expect(app.picture()!.style.left).toBe("288px");
    expect(app.picture()!.style.width).toBe("900px");
    present();
    await settle();
    expect(app.lastCall("place")).toEqual(["place", null]);

    let shown!: () => void;
    vi.spyOn(app.browser, "place").mockImplementation((...args) => {
      app.browser.calls.push(["place", ...args]);
      return new Promise((resolve) => (shown = resolve));
    });
    await app.cancel();
    expect(app.lastCall("place")).toEqual(["place", "a", PLACED]);
    expect(app.picture()).not.toBeNull();
    shown();
    await settle();
    expect(app.picture()).toBeNull();
    expect(app.calls("still")).toHaveLength(1);
  });

  it("a_dialog_opens_at_once_when_no_picture_comes", async () => {
    const app = await show();
    const still = vi.spyOn(app.browser, "still").mockReturnValue(new Promise(() => {}));
    await app.askToQuit();
    expect(app.calls("place")).toHaveLength(1);
    await waitFor(() => expect(app.lastCall("place")).toEqual(["place", null]));
    expect(app.picture()).toBeNull();
    await app.cancel();
    expect(app.lastCall("place")).toEqual(["place", "a", PLACED]);

    // The shell's own word that there is none ends the wait.
    still.mockResolvedValue(undefined);
    await app.askToQuit();
    await settle();
    expect(app.lastCall("place")).toEqual(["place", null]);
  });

  it("a_dialog_closed_before_its_picture_came_leaves_the_page_alone", async () => {
    const app = await show();
    let answer!: (picture: string) => void;
    vi.spyOn(app.browser, "still").mockReturnValue(new Promise((resolve) => (answer = resolve)));
    await app.askToQuit();
    await settle();
    await app.cancel();
    answer(PICTURE);
    await frame();
    await frame();
    await frame();
    expect(app.picture()).toBeNull();
    expect(app.calls("place")).toHaveLength(1);

    // The same with the picture in and the page about to go.
    await app.askToQuit();
    await settle();
    answer(PICTURE);
    await settle();
    expect(app.picture()).not.toBeNull();
    await app.cancel();
    expect(app.picture()).toBeNull();
    expect(app.calls("place")).toHaveLength(1);
  });

  it("a_dialog_over_another_changes_nothing_until_the_last_one_closes", async () => {
    const app = await show();
    const first = surface({ role: "dialog" });
    await waitFor(() => expect(app.lastCall("place")).toEqual(["place", null]));
    const calls = app.since();
    const second = surface({ role: "dialog" });
    await settle();
    first.remove();
    await settle();
    expect(calls()).toEqual([]);
    second.remove();
    await settle();
    expect(calls()).toEqual([["place", "a", PLACED]]);
  });

  it("a_page_that_comes_to_the_front_under_a_dialog_stays_out_of_view_and_is_asked_for_nothing", async () => {
    const app = await show();
    const dialog = surface({ role: "dialog" });
    await waitFor(() => expect(app.lastCall("place")).toEqual(["place", null]));
    const calls = app.since();
    app.browser.emit.opened({ id: "pop", opener: "a", url: "https://example.com/pop", behind: false });
    await frame();
    await frame();
    expect(calls()).toEqual([]);
    expect(app.picture()).toBeNull();
    dialog.remove();
    await settle();
    expect(app.lastCall("place")).toEqual(["place", "pop", PLACED]);
  });

  describe.each([0, 1, 2])("with a menu open, after %i dialogs", (dialogs) => {
    async function withMenu() {
      boxes[".menu"] = { x: 500, y: 200, width: 220, height: 100 };
      const app = await show();
      for (let i = 0; i < dialogs; i++) {
        await app.askToQuit();
        await waitFor(() => expect(app.lastCall("place")).toEqual(["place", null]));
        await app.cancel();
      }
      fireEvent.click(app.getByRole("button", { name: "New tab" }));
      await settle();
      expect(app.lastCall("holes")).toEqual(["holes", [{ ...boxes[".menu"], radius: 16 }]]);
      return { ...app, calls: app.since() };
    }

    it("switching_to_a_chat_fills_the_hole_before_the_page_goes", async () => {
      const app = await withMenu();
      fireEvent.click(app.getByRole("tab", { name: "Codex" }));
      expect(app.calls().slice(0, 2)).toEqual([
        ["holes", []],
        ["place", null],
      ]);
    });

    it("a_page_that_closes_itself_fills_its_hole_before_it_goes", async () => {
      const app = await withMenu();
      app.browser.emit.closed("a");
      // The next page is asked to open as well.
      expect(app.calls().filter(([name]) => name !== "open").slice(0, 2)).toEqual([
        ["holes", []],
        ["place", null],
      ]);
    });

    it("another_page_is_placed_whole_and_cut_after", async () => {
      const app = await withMenu();
      app.browser.emit.opened({ id: "pop", opener: "a", url: "https://example.com/pop", behind: false });
      await frame();
      await frame();
      expect(app.calls().filter(([name]) => name !== "focus")).toEqual([
        ["holes", []],
        ["place", "pop", PLACED],
        ["holes", [{ ...boxes[".menu"], radius: 16 }]],
      ]);
    });
  });

  it("a_page_switched_to_under_a_dialog_is_never_placed_also_after_another_dialog", async () => {
    boxes[".dialog"] = { x: 500, y: 300, width: 440, height: 200 };
    const app = await show();
    await app.askToQuit();
    await waitFor(() => expect(app.lastCall("place")).toEqual(["place", null]));
    await app.cancel();

    vi.spyOn(app.browser, "still").mockReturnValue(new Promise(() => {}));
    await app.askToQuit();
    await settle();
    const calls = app.since();
    app.browser.emit.opened({ id: "pop", opener: "a", url: "https://example.com/pop", behind: false });
    expect(calls().slice(0, 2)).toEqual([
      ["holes", []],
      ["place", null],
    ]);
    app.browser.emit.closed("pop");
    await frame();
    await frame();
    expect(calls().filter(([name]) => name === "place")).toHaveLength(1);
    await app.cancel();
    expect(app.lastCall("place")).toEqual(["place", "a", PLACED]);
  });

  it("a_dialogs_own_box_shows_through_the_page_until_the_page_goes", async () => {
    boxes[".dialog"] = { x: 500, y: 300, width: 440, height: 200 };
    boxes[".menu"] = { x: 500, y: 60, width: 220, height: 180 };
    const app = await show();
    let answer!: (picture: string) => void;
    vi.spyOn(app.browser, "still").mockReturnValue(new Promise((resolve) => (answer = resolve)));
    const calls = app.since();
    await app.askToQuit();
    await settle();
    expect(app.calls("holes")).toEqual([["holes", [{ ...boxes[".dialog"], radius: 16 }]]]);
    answer(PICTURE);
    await waitFor(() => expect(app.lastCall("holes")).toEqual(["holes", []]));
    await frame();
    await frame();
    // The page goes first, or it would cover the box again for a moment.
    expect(calls().filter(([name]) => name !== "focus").slice(1)).toEqual([
      ["place", null],
      ["holes", []],
    ]);
    await app.cancel();
    expect(app.calls("holes")).toHaveLength(2);

    // One closed before its picture came takes its hole with it.
    await app.askToQuit();
    await settle();
    expect(app.calls("holes")).toHaveLength(3);
    await app.cancel();
    expect(app.lastCall("holes")).toEqual(["holes", []]);
  });

  it("the_image_viewer_fills_the_window_so_it_cuts_no_hole", async () => {
    boxes[".viewer"] = { x: 0, y: 0, width: 1440, height: 900 };
    const app = await show();
    vi.spyOn(app.browser, "still").mockReturnValue(new Promise(() => {}));
    surface({ role: "dialog", class: "viewer" });
    await settle();
    expect(app.calls("holes")).toEqual([]);
  });

  it("the_picture_stays_until_the_last_place_under_way_has_answered", async () => {
    const app = await show();
    const still = vi.spyOn(app.browser, "still").mockResolvedValue(PICTURE);
    const placed: (() => void)[] = [];
    vi.spyOn(app.browser, "place").mockImplementation((...args) => {
      app.browser.calls.push(["place", ...args]);
      return args[0] === null ? Promise.resolve() : new Promise((resolve) => placed.push(resolve));
    });
    await app.askToQuit();
    await waitFor(() => expect(app.lastCall("place")).toEqual(["place", null]));
    await app.cancel();
    // Opened and closed again before the page is back and before a new picture comes.
    still.mockReturnValue(new Promise(() => {}));
    await app.askToQuit();
    await settle();
    await app.cancel();
    expect(app.picture()).not.toBeNull();

    // Opened for long enough to hide the page a second time: the first place no longer counts.
    still.mockResolvedValue(PICTURE);
    await app.askToQuit();
    await waitFor(() => expect(app.lastCall("place")).toEqual(["place", null]));
    await app.cancel();
    expect(placed).toHaveLength(2);
    placed[0]!();
    await settle();
    expect(app.picture()).not.toBeNull();
    placed[1]!();
    await settle();
    expect(app.picture()).toBeNull();
  });

  it("a_notice_gets_its_hole_in_a_full_screen_page_too", async () => {
    // Where the tab's row is, outside the area the page has when it is not in full screen.
    boxes[".banner"] = { x: 600, y: 66, width: 300, height: 32 };
    const app = await show();
    surface({ class: "banner" });
    await settle();
    expect(app.calls("holes")).toEqual([]);
    app.browser.emit.state(page("a", { full_screen: true }));
    await frame();
    await frame();
    expect(app.lastCall("holes")).toEqual(["holes", [{ x: 600, y: 66, width: 300, height: 32, radius: 16 }]]);
    app.browser.emit.state(page("a"));
    await frame();
    await frame();
    expect(app.lastCall("holes")).toEqual(["holes", []]);
  });

  it("a_dialog_over_a_full_screen_page_takes_a_picture_of_the_whole_window", async () => {
    const app = await show();
    vi.spyOn(app.browser, "still").mockResolvedValue(PICTURE);
    app.browser.emit.state(page("a", { full_screen: true }));
    await app.askToQuit();
    await waitFor(() => expect(app.lastCall("place")).toEqual(["place", null]));
    expect(app.picture()!.style.width).toBe("1440px");
    expect(app.picture()!.style.height).toBe("900px");
  });

  it("a_click_in_the_page_closes_an_open_menu", async () => {
    boxes[".menu"] = { x: 500, y: 200, width: 220, height: 100 };
    const app = await show();
    fireEvent.click(app.getByRole("button", { name: "New tab" }));
    await settle();
    const presses: string[] = [];
    for (const type of ["pointerdown", "pointerup"]) window.addEventListener(type, () => presses.push(type), { once: true });
    app.browser.emit.pressed();
    await settle();
    expect(app.queryByRole("menu")).toBeNull();
    expect(app.lastCall("holes")).toEqual(["holes", []]);
    // A press that never ended would read as the owner dragging.
    expect(presses).toEqual(["pointerdown", "pointerup"]);
  });

  it("the_page_that_had_the_keyboard_gets_it_back_when_the_last_dialog_closes", async () => {
    const app = await show();
    // Pressed some time before the page was: the dialog hands the focus back to it, which is nobody taking it.
    app.getByRole("button", { name: "New tab" }).focus();
    app.browser.emit.pressed();
    const calls = app.since();
    await app.askToQuit();
    await waitFor(() => expect(app.lastCall("place")).toEqual(["place", null]));
    expect(calls()[0]).toEqual(["focus", null]);
    await app.cancel();
    expect(calls().slice(-2)).toEqual([
      ["place", "a", PLACED],
      ["focus", "a"],
    ]);
  });

  it("the_address_box_handed_the_focus_by_a_closing_dialog_or_menu_does_not_take_the_keyboard", async () => {
    const app = await show();
    const address = app.getByRole("combobox", { name: "Address" });
    address.focus();
    app.browser.emit.pressed();
    await app.askToQuit();
    let calls = app.since();
    await app.cancel();
    expect(document.activeElement).toBe(address);
    expect(calls().filter(([name]) => name === "focus")).toEqual([["focus", "a"]]);

    const row = app.getByRole("option", { name: /Issue view for GitHub/ });
    fireEvent.contextMenu(row);
    await settle();
    calls = app.since();
    fireEvent.keyDown(app.getByRole("menu"), { key: "Escape" });
    await settle();
    expect(calls().filter(([name]) => name === "focus")).toEqual([["focus", "a"]]);

    // The owner going back to the box does take it.
    address.blur();
    address.focus();
    await app.askToQuit();
    calls = app.since();
    await app.cancel();
    expect(calls().filter(([name]) => name === "focus")).not.toContainEqual(["focus", "a"]);
  });

  it.each([true, false])("a_menu_keeps_the_keyboard_when_another_page_comes_to_the_front_loaded_%s", async (loaded) => {
    boxes[".menu"] = { x: 500, y: 200, width: 220, height: 100 };
    const app = await show();
    const tab = (id: string) => app.getAllByRole("tab").find((el) => el.textContent?.endsWith(id))!;
    if (loaded) {
      fireEvent.click(tab("b"));
      await settle();
      fireEvent.click(tab("a"));
      await settle();
    }
    app.browser.emit.pressed();
    fireEvent.click(app.getByRole("button", { name: "New tab" }));
    await settle();
    const calls = app.since();
    fireEvent.keyDown(app.getByRole("menu"), { code: "KeyW", ctrlKey: true });
    await settle();
    await frame();
    await frame();
    expect(app.lastCall("place")).toEqual(["place", "b", PLACED]);
    const menu = app.getByRole("menu");
    expect(menu.contains(document.activeElement)).toBe(true);
    expect(calls()).not.toContainEqual(["focus", "b"]);

    fireEvent.keyDown(menu, { key: "Escape" });
    await settle();
    expect(app.lastCall("focus")).toEqual(["focus", "b"]);
  });

  it("a_dialog_keeps_the_keyboard_while_pages_come_and_go_behind_it", async () => {
    const app = await show();
    app.browser.emit.pressed();
    await app.askToQuit();
    await waitFor(() => expect(app.lastCall("place")).toEqual(["place", null]));
    const calls = app.since();
    app.browser.emit.opened({ id: "pop", opener: "a", url: "https://example.com/pop", behind: false });
    await frame();
    await frame();
    app.browser.emit.closed("pop");
    await frame();
    await frame();
    expect(calls().filter(([name, id]) => name === "focus" && id !== null)).toEqual([]);
    await app.cancel();
    expect(calls().slice(-2)).toEqual([
      ["place", "a", PLACED],
      ["focus", "a"],
    ]);
  });

  it("the_keyboard_stays_where_the_owner_took_it", async () => {
    const app = await show();
    // Never in the page.
    let calls = app.since();
    await app.askToQuit();
    await app.cancel();
    expect(calls().filter(([name]) => name === "focus")).toEqual([["focus", null]]);

    // Taken by the button that opened the menu, which gets it back.
    app.browser.emit.pressed();
    const plus = app.getByRole("button", { name: "New tab" });
    plus.focus();
    calls = app.since();
    fireEvent.click(plus);
    await settle();
    fireEvent.keyDown(app.getByRole("menu"), { key: "Escape" });
    await settle();
    expect(document.activeElement).toBe(plus);
    expect(calls().filter(([name]) => name === "focus")).toEqual([["focus", null]]);
  });
});

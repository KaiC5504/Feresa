import { describe, expect, it, vi } from "vitest";
import { createFakeBrowser } from "./fake";
import type { Download, OpenedPage, PageAsk, PageKey, PageState } from "./shell";

const page: PageState = {
  id: "p1",
  url: "http://localhost:5173",
  title: "http://localhost:5173",
  loading: false,
  can_go_back: false,
  can_go_forward: false,
  zoom: 1,
  full_screen: false,
  gone: false,
};

describe("fake browser", () => {
  it("opening_a_page_answers_with_its_state", async () => {
    const browser = createFakeBrowser();
    const states: PageState[] = [];
    browser.onState((state) => states.push(state));

    await browser.open("p1", "http://localhost:5173");
    await browser.go("p1", "https://example.com/");

    expect(states).toEqual([
      page,
      { ...page, url: "https://example.com/", title: "https://example.com/", can_go_back: true },
    ]);
    expect(browser.calls).toEqual([
      ["open", "p1", "http://localhost:5173"],
      ["go", "p1", "https://example.com/"],
    ]);
  });

  it("going_somewhere_opens_a_page_that_is_not_open", async () => {
    const browser = createFakeBrowser();
    const states: PageState[] = [];
    browser.onState((state) => states.push(state));

    await browser.go("p1", "http://localhost:5173");
    await browser.go("p1", "http://localhost:5173");

    expect(states).toEqual([page, { ...page, can_go_back: true }]);
  });

  it("the_unfinished_downloads_it_told_of_are_listed", async () => {
    const browser = createFakeBrowser();
    const told = (id: string, state: Download["state"]) =>
      browser.emit.download({ id, page: "p1", url: `https://x.test/${id}`, path: `D:\\${id}`, received: 1, state });
    for (const id of ["a", "b", "c"]) told(id, "running");
    told("b", "paused");
    told("c", "done");
    expect((await browser.downloads()).map(({ id, state }) => [id, state])).toEqual([
      ["a", "running"],
      ["b", "paused"],
    ]);
  });

  it("each_event_reaches_its_handler_until_it_is_dropped", () => {
    const { emit, ...browser } = createFakeBrowser();
    const opened: OpenedPage = { id: "popup-1", opener: "p1", url: "https://example.com/", behind: false };
    const key: PageKey = { page: "p1", code: "KeyT", ctrl: true, shift: false, alt: false };
    const ask: PageAsk = { id: 1, page: "p1", kind: "permission", site: "https://example.com", permission: "camera" };
    const download: Download = {
      id: "d1",
      page: "p1",
      url: "https://example.com/a.zip",
      path: "C:\\Users\\me\\Downloads\\a.zip",
      received: 10,
      speed: 5,
      state: "running",
    };
    const events: [(handler: (...payload: unknown[]) => void) => () => void, () => void, unknown[]][] = [
      [browser.onState, () => emit.state(page), [page]],
      [browser.onOpened, () => emit.opened(opened), [opened]],
      [browser.onClosed, () => emit.closed("p1"), ["p1"]],
      [browser.onSoundLost, () => emit.soundLost(), []],
      [browser.onKey, () => emit.key(key), [key]],
      [browser.onPressed, () => emit.pressed(), []],
      [browser.onAsk, () => emit.ask(ask), [ask]],
      [browser.onAskGone, () => emit.askGone(1), [1]],
      [browser.onDownload, () => emit.download(download), [download]],
      [browser.onNotice, () => emit.notice("Sign-ins put back."), ["Sign-ins put back."]],
    ];
    const handlers = events.map(() => vi.fn());
    const drops = events.map(([on], i) => on(handlers[i]!));

    for (const [, send] of events) send();
    for (const drop of drops) drop();
    for (const [, send] of events) send();

    expect(handlers.map((handler) => handler.mock.calls)).toEqual(events.map(([, , payload]) => [payload]));
  });
});

import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
const listen = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isMaximized: () => Promise.resolve(false),
    onResized: () => Promise.resolve(() => {}),
  }),
}));

const { createTauriHost } = await import("./tauriHost");

beforeEach(() => {
  invoke.mockReset();
  listen.mockReset();
});

describe("tauri host", () => {
  it("open_external_passes_the_link_to_the_app_command", async () => {
    invoke.mockResolvedValue(undefined);
    const host = createTauriHost();

    await host.openExternal("https://example.com/a?b=1");

    expect(invoke).toHaveBeenCalledExactlyOnceWith("open_external", { url: "https://example.com/a?b=1" });
  });

  it("the_picker_asks_the_shell_by_its_own_command_names", async () => {
    invoke.mockResolvedValue(undefined);
    const host = createTauriHost();

    await host.openPicker("folder");
    await host.listFolder(3, "D:\\Repos");
    await host.finishPicker(3, ["D:\\Repos"]);
    await host.closePicker(3);

    expect(invoke.mock.calls).toEqual([
      ["picker_open", { kind: "folder" }],
      ["picker_list", { id: 3, path: "D:\\Repos" }],
      ["picker_finish", { id: 3, paths: ["D:\\Repos"] }],
      ["picker_close", { id: 3 }],
    ]);
  });

  it("a_swap_names_the_kind_of_update_that_was_offered", async () => {
    invoke.mockResolvedValue(undefined);
    await createTauriHost().swapUpdate({ with_core: true, seamless: false });
    expect(invoke).toHaveBeenCalledExactlyOnceWith("update_swap", { withCore: true, seamless: false });
  });

  it("open_external_fails_when_the_app_refuses_the_link", async () => {
    invoke.mockRejectedValue("Only web and email links open outside Feresa.");
    const host = createTauriHost();

    await expect(host.openExternal("file:///C:/Windows")).rejects.toBe("Only web and email links open outside Feresa.");
  });

  it("browser_calls_carry_their_arguments", async () => {
    invoke.mockResolvedValue(undefined);
    const { browser } = createTauriHost();
    const area = { x: 240, y: 80, width: 900, height: 600, radius: 13 };
    const hole = { x: 300, y: 90, width: 200, height: 120, radius: 8 };

    await browser.open("p1", "localhost:5173", 340);
    await browser.place("p1", area);
    await browser.place(null);
    await browser.focus("p1");
    await browser.focus(null);
    await browser.holes([hole]);
    await browser.still("p1");
    await browser.go("p1", "example.com");
    await browser.act("p1", "hard_reload");
    await browser.find("p1", "toast", true);
    await browser.endFind("p1");
    await browser.close("p1");
    await browser.localPages("D:\\Repos\\Atlas", ["docs/index.html"]);
    await browser.answer(4, true);
    await browser.permissions("https://example.com");
    await browser.setPermission("https://example.com", "camera", null);
    await browser.downloads();
    await browser.downloadAct("d1", "show");
    await browser.downloadAct("d1", "pause");
    await browser.downloadAct("d1", "resume");
    await browser.forgetDownloads();
    await browser.clearCookies(null);
    await browser.settle();

    expect(invoke.mock.calls).toEqual([
      ["browser_open", { id: "p1", address: "localhost:5173", scroll: 340 }],
      ["browser_place", { id: "p1", area }],
      ["browser_place", { id: null }],
      ["browser_focus", { id: "p1" }],
      ["browser_focus", { id: null }],
      ["browser_holes", { holes: [hole] }],
      ["browser_still", { id: "p1" }],
      ["browser_go", { id: "p1", typed: "example.com" }],
      ["browser_act", { id: "p1", action: "hard_reload" }],
      ["browser_find", { id: "p1", text: "toast", back: true }],
      ["browser_end_find", { id: "p1" }],
      ["browser_close", { id: "p1" }],
      ["browser_local_pages", { workdir: "D:\\Repos\\Atlas", paths: ["docs/index.html"] }],
      ["browser_answer", { ask: 4, allow: true }],
      ["browser_permissions", { site: "https://example.com" }],
      ["browser_set_permission", { site: "https://example.com", permission: "camera", allowed: null }],
      ["browser_downloads", undefined],
      ["browser_download_act", { id: "d1", action: "show" }],
      ["browser_download_act", { id: "d1", action: "pause" }],
      ["browser_download_act", { id: "d1", action: "resume" }],
      ["browser_forget_downloads", undefined],
      ["browser_clear_cookies", { site: null }],
      ["browser_settle", undefined],
    ]);
  });

  it("a_page_without_a_picture_has_no_still", async () => {
    invoke.mockResolvedValue(null);

    expect(await createTauriHost().browser.still("p1")).toBeUndefined();
  });

  it("browser_events_come_by_their_own_names", () => {
    listen.mockResolvedValue(() => {});
    const { browser } = createTauriHost();
    const names = ["state", "opened", "closed", "key", "pressed", "ask", "ask_gone", "download", "notice"];
    const handlers = names.map(() => vi.fn());

    [
      browser.onState,
      browser.onOpened,
      browser.onClosed,
      browser.onKey,
      browser.onPressed,
      browser.onAsk,
      browser.onAskGone,
      browser.onDownload,
      browser.onNotice,
    ].forEach((on, i) => on(handlers[i]!));
    for (const [event, deliver] of listen.mock.calls) deliver({ payload: event });

    expect(listen.mock.calls.map(([event]) => event)).toEqual(names.map((name) => `feresa://browser/${name}`));
    expect(handlers.map((handler) => handler.mock.calls)).toEqual(
      names.map((name) => [name === "pressed" ? [] : [`feresa://browser/${name}`]]),
    );
  });
});

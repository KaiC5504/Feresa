import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isMaximized: () => Promise.resolve(false),
    onResized: () => Promise.resolve(() => {}),
  }),
}));

const { createTauriHost } = await import("./tauriHost");

beforeEach(() => {
  invoke.mockReset();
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

  it("open_external_fails_when_the_app_refuses_the_link", async () => {
    invoke.mockRejectedValue("Only web and email links open outside Feresa.");
    const host = createTauriHost();

    await expect(host.openExternal("file:///C:/Windows")).rejects.toBe("Only web and email links open outside Feresa.");
  });
});

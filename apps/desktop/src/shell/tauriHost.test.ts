import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isMaximized: () => Promise.resolve(false),
    onResized: () => Promise.resolve(() => {}),
  }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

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

  it("open_external_fails_when_the_app_refuses_the_link", async () => {
    invoke.mockRejectedValue("Only web and email links open outside Feresa.");
    const host = createTauriHost();

    await expect(host.openExternal("file:///C:/Windows")).rejects.toBe("Only web and email links open outside Feresa.");
  });
});

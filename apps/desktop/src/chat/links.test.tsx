import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Markdown } from "./Markdown";

const host = vi.hoisted(() => ({ current: undefined as undefined | { openExternal: (url: string) => Promise<void> } }));
vi.mock("../shell/host", () => ({ detectHost: () => host.current }));

afterEach(() => {
  cleanup();
  host.current = undefined;
  vi.restoreAllMocks();
});

const TEXT = "[docs](https://example.com/a) [mail](mailto:team@example.com) [call](tel:123) [page](#top)";

function clickAll(container: HTMLElement) {
  return [...container.querySelectorAll("a")].map((a) => fireEvent.click(a));
}

describe("links", () => {
  it("links_open_outside_the_app_through_the_host", () => {
    const opened: string[] = [];
    host.current = { openExternal: async (url) => void opened.push(url) };
    const popup = vi.spyOn(window, "open").mockReturnValue(null);
    const view = render(() => <Markdown text={TEXT} />);
    expect(clickAll(view.container)).toEqual([false, false, false, false]);
    expect(opened).toEqual(["https://example.com/a", "mailto:team@example.com"]);
    expect(popup).not.toHaveBeenCalled();
  });

  it("without_a_host_a_link_opens_in_a_new_browser_tab", () => {
    const popup = vi.spyOn(window, "open").mockReturnValue(null);
    const view = render(() => <Markdown text={TEXT} />);
    expect(clickAll(view.container)).toEqual([false, false, false, false]);
    expect(popup.mock.calls).toEqual([
      ["https://example.com/a", "_blank", "noopener,noreferrer"],
      ["mailto:team@example.com", "_blank", "noopener,noreferrer"],
    ]);
  });

  it("a_link_the_host_refuses_falls_back_to_nothing", async () => {
    const asked: string[] = [];
    host.current = {
      openExternal: (url) => {
        asked.push(url);
        return Promise.reject(new Error("refused"));
      },
    };
    const popup = vi.spyOn(window, "open").mockReturnValue(null);
    const view = render(() => <Markdown text={TEXT} />);
    expect(clickAll(view.container)).toEqual([false, false, false, false]);
    await Promise.resolve();
    expect(asked).toEqual(["https://example.com/a", "mailto:team@example.com"]);
    expect(popup).not.toHaveBeenCalled();
  });
});

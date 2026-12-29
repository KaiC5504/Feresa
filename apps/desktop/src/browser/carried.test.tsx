import { cleanup, fireEvent, render } from "@solidjs/testing-library";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { App } from "../App";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import { dropCarried, packCarried, takeCarried } from "../shell/carry";
import { createFakeBrowser } from "./fake";

vi.mock("../chat/ChatView", () => ({ ChatView: () => <textarea class="composer-input" /> }));

const SESSION = "issue-view";

async function show() {
  const browser = createFakeBrowser();
  const view = render(() => (
    <ConnectionContext.Provider value={createFakeConnection(structuredClone(fixtures))}>
      <App browser={browser} />
    </ConnectionContext.Provider>
  ));
  await view.findByRole("combobox", { name: "Address" });
  await new Promise((resolve) => setTimeout(resolve, 0));
  const click = (name: string | RegExp, role = "button") => fireEvent.click(view.getByRole(role, { name }));
  const calls = (method: string) => browser.calls.filter(([name]) => name === method);
  return { ...view, click, calls };
}

beforeEach(() => {
  localStorage.clear();
  localStorage.setItem("feresa.session", SESSION);
  const pages = [{ id: "a", url: "https://example.com/", title: "Example" }];
  localStorage.setItem("feresa.tabs", JSON.stringify({ [SESSION]: { front: "page:a", closed: [], diffs: [], pages } }));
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
  dropCarried();
  vi.unstubAllGlobals();
});

it("a page's tools and screen stand as they did in the interface after an update", async () => {
  const before = await show();
  before.click("Screen size");
  before.click(/Tablet/, "menuitemradio");
  before.click("Screen size");
  before.click("Turn", "menuitem");
  before.click("Developer tools");
  before.click("Network", "tab");
  expect(before.calls("screen").at(-1)).toEqual(["screen", "a", { width: 1180, height: 820, density: 2 }]);
  const packed = packCarried();
  cleanup();

  takeCarried(packed);
  const after = await show();
  expect(after.getByRole("tab", { name: "Network" }).getAttribute("aria-selected")).toBe("true");
  expect(after.getByRole("button", { name: "Screen size" }).getAttribute("aria-pressed")).toBe("true");
  expect(after.calls("tools").slice(0, 2)).toEqual([["tools", "a", "off"], ["tools", "a", "all"]]);
  after.click("Screen size");
  after.click("Turn", "menuitem");
  expect(after.calls("screen").at(-1)).toEqual(["screen", "a", { width: 820, height: 1180, density: 2 }]);
});

it("a site whose errors the owner asked for is still listened to in the interface after an update", async () => {
  const before = await show();
  expect(before.calls("tools")).toEqual([]);
  before.click("Send to chat");
  before.click("Console errors", "menuitem");
  await vi.waitFor(() => expect(before.calls("tools")).toEqual([["tools", "a", "errors"]]));
  const packed = packCarried();
  cleanup();

  takeCarried(packed);
  const after = await show();
  expect(after.calls("tools")).toEqual([["tools", "a", "off"], ["tools", "a", "errors"]]);
});

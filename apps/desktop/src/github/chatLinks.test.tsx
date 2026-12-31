import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { createFakeBrowser, type FakeBrowser } from "../browser/fake";
import { Markdown } from "../chat/Markdown";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { GH_OWNER, githubFixtures } from "../dev/githubFixtures";
import { callsOf } from "./testing";

// A chat that holds only a message with links, as Claude Code writes them after `gh pr create`.
vi.mock("../chat/ChatView", () => ({
  ChatView() {
    const owner = GH_OWNER;
    return (
      <section aria-label="Chat">
        <Markdown
          text={[
            `Opened [the pull request](https://github.com/${owner}/feresa/pull/59).`,
            `It fixes https://github.com/${owner}/Feresa/issues/57#issuecomment-1.`,
            "See [the cli's issue](https://github.com/cli/cli/issues/1).",
          ].join("\n\n")}
        />
      </section>
    );
  },
}));

beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

async function openChat(browser?: FakeBrowser) {
  const conn = createFakeConnection(structuredClone(githubFixtures));
  const app = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App browser={browser} />
    </ConnectionContext.Provider>
  ));
  const nav = within(await app.findByRole("navigation", { name: "Sessions" }));
  fireEvent.click(await nav.findByRole("option", { name: /Agent helper/ }));
  return { app, conn, chat: within(await app.findByRole("region", { name: "Chat" })) };
}

describe("links in a chat", () => {
  it("the_projects_own_pull_request_opens_on_the_github_page", async () => {
    const outside = vi.spyOn(window, "open").mockReturnValue(null);
    const { app, conn, chat } = await openChat();
    fireEvent.click(chat.getByRole("link", { name: "the pull request" }));
    await app.findByRole("region", { name: "GitHub" });
    await waitFor(() => expect(callsOf(conn, "github.pull").some((p) => (p as { number: number }).number === 59)).toBe(true));
    expect(outside).not.toHaveBeenCalled();
  });

  it("a_bare_issue_link_opens_on_the_github_page", async () => {
    const outside = vi.spyOn(window, "open").mockReturnValue(null);
    const { app, conn, chat } = await openChat();
    fireEvent.click(chat.getByRole("link", { name: /issues\/57/ }));
    await app.findByRole("region", { name: "GitHub" });
    await waitFor(() => expect(callsOf(conn, "github.issue").some((p) => (p as { number: number }).number === 57)).toBe(true));
    expect(outside).not.toHaveBeenCalled();
  });

  it.each([
    ["a_pull_request", "the pull request"],
    ["an_issue", /issues\/57/],
  ])("back_from_%s_opened_in_a_session_shows_that_session", async (_, name) => {
    const { app, chat } = await openChat();
    fireEvent.click(chat.getByRole("link", { name }));
    const page = within(await app.findByRole("region", { name: "GitHub" }));
    fireEvent.click(await page.findByRole("button", { name: /^Agent helper/ }));
    expect(app.queryByRole("region", { name: "GitHub" })).toBeNull();
    await app.findByRole("region", { name: "Chat" });
    const nav = within(app.getByRole("navigation", { name: "Sessions" }));
    expect(nav.getByRole("option", { name: /Agent helper/ }).getAttribute("aria-selected")).toBe("true");
  });

  it.each([
    ["Issues", "Terminal loses its scrollback after a core update"],
    ["Pull requests", "Fix #58: keep terminal scrollback through a swap"],
  ])("back_from_an_item_opened_in_the_%s_list_shows_the_list", async (list, title) => {
    const { app, chat } = await openChat();
    // An item opened in the session before leaves nothing behind for the list.
    fireEvent.click(chat.getByRole("link", { name: "the pull request" }));
    fireEvent.click(within(app.getByRole("navigation", { name: "Sessions" })).getByRole("button", { name: "GitHub" }));
    const page = within(await app.findByRole("region", { name: "GitHub" }));
    fireEvent.click(await page.findByRole("button", { name: new RegExp(`^${list}`) }));
    await page.findByRole("list", { name: list });
    fireEvent.click(await page.findByText(title));
    expect(page.queryByRole("list", { name: list })).toBeNull();
    fireEvent.click(page.getByRole("button", { name: list }));
    page.getByRole("list", { name: list });
  });

  it("another_repositorys_link_opens_in_the_browser", async () => {
    const outside = vi.spyOn(window, "open").mockReturnValue(null);
    const { app, chat } = await openChat();
    fireEvent.click(chat.getByRole("link", { name: "the cli's issue" }));
    expect(outside).toHaveBeenCalledWith("https://github.com/cli/cli/issues/1", "_blank", "noopener,noreferrer");
    expect(app.queryByRole("region", { name: "GitHub" })).toBeNull();
  });

  it("a_link_in_the_github_pages_preview_belongs_to_the_pages_project", async () => {
    const outside = vi.spyOn(window, "open").mockReturnValue(null);
    // The session in view is Feresa's; the page is on Kazumi.
    const { app, conn } = await openChat();
    fireEvent.click(within(app.getByRole("navigation", { name: "Sessions" })).getByRole("button", { name: "GitHub" }));
    const page = within(await app.findByRole("region", { name: "GitHub" }));
    fireEvent.click(await page.findByRole("button", { name: "Feresa" }));
    fireEvent.click(app.getByRole("menuitemradio", { name: /Kazumi/ }));
    fireEvent.click(await page.findByRole("button", { name: "New issue" }));
    fireEvent.input(await page.findByRole("textbox", { name: "Description" }), {
      target: { value: `Like [that one](https://github.com/${GH_OWNER}/Kazumi/pull/59).` },
    });
    fireEvent.click(page.getByRole("tab", { name: "Preview" }));

    fireEvent.click(page.getByRole("link", { name: "that one" }));
    await waitFor(() => expect(callsOf(conn, "github.pull")).toContainEqual(expect.objectContaining({ project_id: "kazumi", number: 59 })));
    expect(outside).not.toHaveBeenCalled();
  });

  it("links_on_the_github_page_stay_outside", async () => {
    const outside = vi.spyOn(window, "open").mockReturnValue(null);
    const browser = createFakeBrowser();
    const { app } = await openChat(browser);
    fireEvent.click(within(app.getByRole("navigation", { name: "Sessions" })).getByRole("button", { name: "GitHub" }));
    const page = within(await app.findByRole("region", { name: "GitHub" }));
    fireEvent.click(await page.findByRole("button", { name: "New issue" }));
    fireEvent.input(await page.findByRole("textbox", { name: "Description" }), {
      target: { value: "Like [the docs](https://example.com/docs) and `docs/a.html`." },
    });
    fireEvent.click(page.getByRole("tab", { name: "Preview" }));
    fireEvent.click(page.getByRole("link", { name: "the docs" }));
    expect(outside).toHaveBeenCalledWith("https://example.com/docs", "_blank", "noopener,noreferrer");
    expect(browser.calls).toEqual([]);
  });

  it("a_link_in_a_session_still_being_made_opens_in_the_systems_browser", async () => {
    const outside = vi.spyOn(window, "open").mockReturnValue(null);
    const browser = createFakeBrowser();
    const { app, conn } = await openChat(browser);
    const request = conn.request.bind(conn);
    conn.request = (method, params) => (method === "session.create" ? new Promise(() => {}) : request(method, params));
    fireEvent.click(app.getByRole("button", { name: "New session in Feresa" }));
    const start = within(await app.findByRole("region", { name: "New session" }));
    fireEvent.input(start.getByRole("textbox", { name: "Message" }), { target: { value: "Fix the login form" } });
    fireEvent.click(start.getByRole("button", { name: "Send" }));
    const chat = within(await app.findByRole("region", { name: "Chat" }));
    fireEvent.click(chat.getByRole("link", { name: "the cli's issue" }));
    expect(outside).toHaveBeenCalledWith("https://github.com/cli/cli/issues/1", "_blank", "noopener,noreferrer");
    expect(app.getAllByRole("tab")).toHaveLength(1);
    expect(browser.calls).toEqual([]);
  });
});

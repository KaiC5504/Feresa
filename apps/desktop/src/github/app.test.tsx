import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { GH_OWNER, githubFixtures } from "../dev/githubFixtures";
import type { Session } from "../protocol/Session";
import { Sidebar } from "../shell/Sidebar";
import { callsOf, settle } from "./testing";

// The chat has its own tests; here it only has to show that a chat is open.
vi.mock("../chat/ChatView", () => ({
  ChatView(props: { threadId: string }) {
    const el = document.createElement("section");
    el.setAttribute("aria-label", "Chat");
    el.textContent = props.threadId;
    return el;
  },
}));

beforeEach(() => localStorage.clear());
afterEach(() => cleanup());

function renderApp(extra: Partial<Parameters<typeof createFakeConnection>[0]> = {}) {
  const conn = createFakeConnection({ ...structuredClone(githubFixtures), ...extra });
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App />
    </ConnectionContext.Provider>
  ));
  return { ...view, conn };
}

/** The scrollback session with pull request #59 made from its branch. */
const withPull = (sessions: Session[]): Session[] =>
  sessions.map((s) =>
    s.id === "scrollback"
      ? { ...s, pull: { kind: "pull", number: 59, title: "Fix #58: keep terminal scrollback through a swap", url: `https://github.com/${GH_OWNER}/Feresa/pull/59`, state: "open" } }
      : s,
  );

describe("GitHub in the app", () => {
  it("sidebar_github_row_opens_the_page_and_selects", async () => {
    const app = renderApp();
    const nav = within(await app.findByRole("navigation", { name: "Sessions" }));
    await app.findByRole("region", { name: "Chat" });
    const row = nav.getByRole("button", { name: "GitHub" });
    expect(row.hasAttribute("aria-current")).toBe(false);
    expect(nav.getAllByRole("option").some((o) => o.getAttribute("aria-selected") === "true")).toBe(true);

    fireEvent.click(row);
    app.getByRole("region", { name: "GitHub" });
    expect(row.getAttribute("aria-current")).toBe("page");
    expect(nav.getAllByRole("option").every((o) => o.getAttribute("aria-selected") === "false")).toBe(true);
    expect(app.queryByRole("region", { name: "Chat" })).toBeNull();
    // The tabs and the right panel belong to the session behind the page.
    expect(app.queryByRole("tablist", { name: /tabs/i })).toBeNull();
    expect(app.queryByRole("complementary", { name: "Session details" })).toBeNull();
    await app.findByRole("list", { name: "Issues" });
  });

  it("selecting_a_session_leaves_the_page", async () => {
    const app = renderApp();
    const nav = within(await app.findByRole("navigation", { name: "Sessions" }));
    fireEvent.click(nav.getByRole("button", { name: "GitHub" }));
    await app.findByRole("region", { name: "GitHub" });

    fireEvent.click(nav.getByRole("option", { name: /Agent helper/ }));
    expect(app.queryByRole("region", { name: "GitHub" })).toBeNull();
    expect(nav.getByRole("button", { name: "GitHub" }).hasAttribute("aria-current")).toBe(false);
    expect(nav.getByRole("option", { name: /Agent helper/ }).getAttribute("aria-selected")).toBe("true");
    await app.findByRole("region", { name: "Chat" });
  });

  it("go_to_session_from_an_issue_selects_it", async () => {
    const app = renderApp();
    const nav = within(await app.findByRole("navigation", { name: "Sessions" }));
    fireEvent.click(nav.getByRole("button", { name: "GitHub" }));
    await app.findByRole("list", { name: "Issues" });
    fireEvent.click(app.getByText("Terminal loses its scrollback after a core update"));
    fireEvent.click(app.getByRole("button", { name: "Go to session" }));
    expect(app.queryByRole("region", { name: "GitHub" })).toBeNull();
    expect(nav.getByRole("option", { name: /Scrollback after update/ }).getAttribute("aria-selected")).toBe("true");
  });

  it("start_session_from_an_issue_opens_its_projects_start_page_and_starts_from_it", async () => {
    const app = renderApp();
    const nav = within(await app.findByRole("navigation", { name: "Sessions" }));
    fireEvent.click(nav.getByRole("button", { name: "GitHub" }));
    await app.findByRole("list", { name: "Issues" });
    fireEvent.click(app.getByText("Show the PDF mark for dropped PDFs in sent messages"));
    fireEvent.click(app.getByRole("button", { name: "Start session" }));

    const start = app.getByRole("region", { name: "New session" });
    expect(app.queryByRole("region", { name: "GitHub" })).toBeNull();
    expect(nav.getByRole("button", { name: "GitHub" }).hasAttribute("aria-current")).toBe(false);

    // Leaving the start page goes back to the issue it was opened from.
    fireEvent.keyDown(start, { key: "Escape" });
    app.getByRole("region", { name: "GitHub" });
    fireEvent.click(app.getByRole("button", { name: "Start session" }));

    const box = within(app.getByRole("region", { name: "New session" })).getByRole("textbox", { name: "Message" });
    fireEvent.input(box, { target: { value: "Go" } });
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(callsOf(app.conn, "session.create")).toHaveLength(1));
    expect(callsOf(app.conn, "session.create")[0]).toEqual({
      project_id: "feresa",
      worktree: true,
      from: {
        kind: "issue",
        number: 57,
        title: "Show the PDF mark for dropped PDFs in sent messages",
        url: "https://github.com/KaiC5504/Feresa/issues/57",
      },
    });
    await settle();
    expect(app.queryByRole("region", { name: "GitHub" })).toBeNull();
  });

  it("start_page_from_an_issue_shows_where_it_starts_from", async () => {
    const app = renderApp();
    const nav = within(await app.findByRole("navigation", { name: "Sessions" }));
    fireEvent.click(nav.getByRole("button", { name: "GitHub" }));
    await app.findByRole("list", { name: "Issues" });
    fireEvent.click(app.getByText("Show the PDF mark for dropped PDFs in sent messages"));
    fireEvent.click(app.getByRole("button", { name: "Start session" }));
    const start = within(app.getByRole("region", { name: "New session" }));
    start.getByText(/From issue #57/);
    expect((start.getByRole("textbox", { name: "Message" }) as HTMLTextAreaElement).value).toContain("Work on issue #57:");
  });

  it("the_tab_row_shows_the_sessions_pull_request_and_opens_it_in_feresa", async () => {
    window.innerWidth = 1440;
    const app = renderApp({ sessions: withPull(githubFixtures.sessions) });
    const nav = within(await app.findByRole("navigation", { name: "Sessions" }));
    fireEvent.click(await nav.findByRole("option", { name: /Scrollback after update/ }));
    await app.findByRole("region", { name: "Chat" });
    const mark = await app.findByRole("button", { name: /^Pull request #59: .*keep terminal scrollback/ });
    // In the tab row, and nowhere in the right panel.
    expect(mark.closest(".app-top")).not.toBeNull();
    expect(within(app.getByRole("complementary", { name: "Session details" })).queryByText("#59")).toBeNull();
    expect(app.queryByRole("button", { name: /^Review changes/ })).toBeNull();
    fireEvent.click(mark);
    await app.findByRole("region", { name: "GitHub" });
    await waitFor(() => expect(callsOf(app.conn, "github.pull").some((p) => (p as { number: number }).number === 59)).toBe(true));
    // The marks belong to the session's tabs, which the GitHub page covers.
    expect(app.container.querySelector(".session-marks")).toBeNull();
  });

  it("sidebar_row_shows_issue_number", () => {
    const view = render(() => (
      <Sidebar projects={githubFixtures.projects} sessions={withPull(githubFixtures.sessions)} onSelect={() => {}} onNewSession={() => {}} />
    ));
    const row = view.getByRole("option", { name: /Scrollback after update/ });
    expect(row.querySelector(".sidebar-row-title")!.textContent).toBe("Scrollback after update #58");
    // Its pull request is a mark after the branch, coloured by its state.
    expect(row.querySelector(".sidebar-row-place")!.textContent).toBe("issue-58 #59");
    within(row).getByRole("img", { name: "Open pull request" });
    expect(view.getByRole("option", { name: /Agent helper/ }).textContent).not.toContain("#");
    // Without the GitHub row's props the sidebar has no GitHub row.
    expect(view.queryByRole("button", { name: "GitHub" })).toBeNull();
  });
});

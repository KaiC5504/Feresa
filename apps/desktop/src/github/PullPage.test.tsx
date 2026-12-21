import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { githubFixtures } from "../dev/githubFixtures";
import { renderPage } from "./testing";

const host = vi.hoisted(() => ({ current: undefined as undefined | { openExternal: (url: string) => Promise<void> } }));
vi.mock("../shell/host", () => ({ detectHost: () => host.current }));

beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  host.current = undefined;
});

const openPull = async () => {
  const page = renderPage({ view: { open: { kind: "pull", number: 59 } } });
  await page.findByRole("article", { name: "reviewer-bot reviewed" });
  return page;
};

describe("pull request page", () => {
  it("pull_tabs_switch_conversation_commits_checks_files", async () => {
    const page = await openPull();
    page.getByRole("heading", { name: /Fix #58: keep terminal scrollback through a swap #59/ });
    page.getByText(/wants to merge 3 commits into/);
    const tabs = within(page.getByRole("tablist", { name: "Pull request" }));
    expect(tabs.getAllByRole("tab").map((t) => [t.textContent, t.getAttribute("aria-selected")])).toEqual([
      ["Conversation", "true"],
      ["Commits 3", "false"],
      ["Checks 3", "false"],
      ["Files changed 3", "false"],
    ]);

    fireEvent.click(tabs.getByRole("tab", { name: "Commits 3" }));
    expect(page.queryByRole("article", { name: "reviewer-bot reviewed" })).toBeNull();
    // The commits are hours old, so before 3 am some of them are from yesterday.
    expect(page.getAllByText(/^(Today|Yesterday)$/).length).toBeGreaterThan(0);
    page.getByText("Terminals read their scrollback from the store first");
    page.getByText("a41c9e2");

    fireEvent.click(tabs.getByRole("tab", { name: "Checks 3" }));
    page.getByText("cargo test (windows-latest)");
    page.getByText("4m 12s");
    page.getByText(/running/);

    fireEvent.click(tabs.getByRole("tab", { name: "Files changed 3" }));
    await page.findByRole("tablist", { name: "Files" });

    fireEvent.click(tabs.getByRole("tab", { name: "Conversation" }));
    page.getByRole("article", { name: "reviewer-bot reviewed" });
    page.getByRole("button", { name: "Close pull request" });
  });

  it("review_shows_file_line_and_hunk", async () => {
    const page = await openPull();
    const review = within(page.getByRole("article", { name: "reviewer-bot reviewed" }));
    review.getByText("Changes requested");
    const hunk = within(review.getByRole("region", { name: "crates/core/src/terminals/pty.rs, line 142" }));
    hunk.getByText("crates/core/src/terminals/pty.rs");
    hunk.getByText("line 142");
    const lines = [...review.getByRole("region", { name: /pty\.rs/ }).querySelectorAll(".diff-line")];
    expect(lines.map((l) => [l.classList[1], l.querySelector(".diff-text")!.textContent])).toEqual([
      ["diff-line-context", "    let ring = Ring::new(SCROLLBACK);"],
      ["diff-line-del", "    let history = ring.snapshot();"],
      ["diff-line-add", "    let history = store.scrollback(&id).await?;"],
      ["diff-line-add", "    ring.restore(history);"],
    ]);
    // New-side numbers continue from the hunk's header.
    expect(lines[3]!.querySelectorAll(".diff-num")[1]!.textContent).toBe("141");
    review.getByText(/turns it into an error/);
    // The checks card follows the description.
    page.getByText("2 passed, 1 running");
  });

  it("files_tab_lists_files_and_shows_the_selected_diff", async () => {
    const page = await openPull();
    fireEvent.click(page.getByRole("tab", { name: "Files changed 3" }));
    const files = within(await page.findByRole("tablist", { name: "Files" }));
    expect(files.getAllByRole("tab").map((f) => f.getAttribute("title"))).toEqual([
      "crates/core/src/terminals/pty.rs",
      "crates/core/tests/terminals.rs",
      "docs/shots/terminal.png",
    ]);
    expect(files.getAllByRole("tab")[0]!.getAttribute("aria-selected")).toBe("true");
    const panel = () => page.getByRole("tabpanel", { name: /\.(rs|png)$/ });
    expect(panel().textContent).toContain("let history = store.scrollback(&id).await?;");
    expect(panel().querySelector(".diff-line-add")).not.toBeNull();

    fireEvent.click(files.getByRole("tab", { name: /terminals\.rs/ }));
    expect(files.getByRole("tab", { name: /terminals\.rs/ }).getAttribute("aria-selected")).toBe("true");
    expect(panel().textContent).toContain("fn a_clean_update_keeps_the_history() {");
    expect(panel().textContent).not.toContain("store.scrollback");
  });

  it("a_large_pull_request_names_every_file_and_renders_one_diff", async () => {
    const seed = structuredClone(githubFixtures);
    const [first] = seed.github.files![59]!;
    seed.github.files![59] = Array.from({ length: 223 }, (_, i) => ({ ...first!, path: `src/file_${i}.rs` }));
    const page = renderPage({ seed, view: { open: { kind: "pull", number: 59 } } });
    fireEvent.click(await page.findByRole("tab", { name: /^Files changed/ }));
    const files = within(await page.findByRole("tablist", { name: "Files" }));
    expect(files.getAllByRole("tab")).toHaveLength(223);
    expect(page.container.querySelectorAll(".diff-file")).toHaveLength(1);
    page.getByRole("tabpanel", { name: "src/file_0.rs" });
  });

  it("binary_file_says_no_preview", async () => {
    const page = await openPull();
    fireEvent.click(page.getByRole("tab", { name: "Files changed 3" }));
    fireEvent.click(within(await page.findByRole("tablist", { name: "Files" })).getByRole("tab", { name: /terminal\.png/ }));
    within(page.getByRole("tabpanel", { name: "docs/shots/terminal.png" })).getByText("Binary file, no preview");
  });

  it("checks_details_open_on_github", async () => {
    const opened: string[] = [];
    host.current = { openExternal: async (url) => void opened.push(url) };
    const page = await openPull();
    fireEvent.click(page.getByRole("tab", { name: "Checks 3" }));
    const row = page.getByText("clippy").closest(".gh-check") as HTMLElement;
    fireEvent.click(within(row).getByRole("button", { name: /Details/ }));
    expect(opened).toEqual(["https://github.com/KaiC5504/Feresa/actions/runs/1/job/2"]);
    page.getByText("A check's log opens on GitHub.");
  });

  it("a_pull_request_offers_its_own_session_or_a_new_one", async () => {
    const page = await openPull();
    // #59 is not linked to a session in the fixtures.
    fireEvent.click(page.getByRole("button", { name: "Start session" }));
    expect(page.onStart).toHaveBeenCalledWith("feresa", {
      kind: "pull",
      number: 59,
      title: "Fix #58: keep terminal scrollback through a swap",
      url: "https://github.com/KaiC5504/Feresa/pull/59",
      state: "open",
    });
  });
});

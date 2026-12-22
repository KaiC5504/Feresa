import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { createFakeBrowser, type FakeBrowser } from "../browser/fake";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { ItemBody } from "../protocol/ItemBody";
import type { ThreadEvent } from "../protocol/ThreadEvent";
import { linkedPage, namedPage } from "./links";
import { makeItem, settle, stubLayout } from "./testing";

const SESSION = "issue-view";
const CHAT = `${SESSION}-claude`;
const WORKDIR = fixtures.sessions.find((s) => s.id === SESSION)!.workdir;
const REPORT = "file:///D:/x/docs/report.html";

const said = (text: string, streaming = false): ItemBody => ({ type: "assistant_text", text, streaming });

beforeAll(stubLayout);

let outside: ReturnType<typeof vi.spyOn>;
beforeEach(() => {
  localStorage.clear();
  localStorage.setItem("feresa.session", SESSION);
  outside = vi.spyOn(window, "open").mockReturnValue(null);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

/** The app on a session whose chat holds `bodies`, with these local pages on the disk. */
async function show(bodies: ItemBody[], files: Record<string, string> = {}, change: Partial<FakeBrowser> = {}) {
  const seed = structuredClone(fixtures);
  seed.projects[0]!.github = { owner: "example", repo: "feresa" };
  seed.snapshots[CHAT]!.items = bodies.map((body, i) => makeItem(`i${i}`, body));
  const conn = createFakeConnection(seed);
  const browser = { ...createFakeBrowser(files), ...change };
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App browser={browser} />
    </ConnectionContext.Provider>
  ));
  const chat = within(await view.findByRole("region", { name: "Chat" }));
  await waitFor(() => expect(view.container.querySelectorAll("[data-item-id]").length).toBeGreaterThan(0));
  await settle();
  let seq = 0;
  return {
    ...view,
    conn,
    chat,
    browser,
    calls: (method: string) => browser.calls.filter(([name]) => name === method),
    tabs: () => view.getAllByRole("tab").map((tab) => tab.textContent),
    front: () => view.getAllByRole("tab").find((tab) => tab.getAttribute("aria-selected") === "true")?.textContent,
    emit: async (event: ThreadEvent) => {
      conn.emit("thread.event", { thread_id: CHAT, seq: ++seq, event });
      await settle();
    },
  };
}

describe("web links in a chat", () => {
  it("a_web_link_opens_a_page_in_the_chats_session", async () => {
    const app = await show([said("Running at [the app](http://localhost:5173/a).")]);
    fireEvent.click(app.chat.getByRole("link", { name: "the app" }));
    await settle();
    // Right after the chat it was clicked in, with the keyboard.
    expect(app.tabs()).toEqual(["Claude Code", "http://localhost:5173/a", "Codex"]);
    expect(app.front()).toBe("http://localhost:5173/a");
    expect(app.calls("open").map((call) => call[2])).toEqual(["http://localhost:5173/a"]);
    expect(app.calls("go")).toEqual([]);
    expect(app.calls("focus")).toHaveLength(1);
    expect(outside).not.toHaveBeenCalled();
  });

  it("ctrl_click_opens_the_systems_browser", async () => {
    const app = await show([said("[docs](https://example.com/a) and [ours](https://github.com/example/feresa/issues/7)")]);
    fireEvent.click(app.chat.getByRole("link", { name: "docs" }), { ctrlKey: true });
    fireEvent.click(app.chat.getByRole("link", { name: "ours" }), { ctrlKey: true });
    expect(outside.mock.calls.map(([url]: unknown[]) => url)).toEqual([
      "https://example.com/a",
      "https://github.com/example/feresa/issues/7",
    ]);
    expect(app.tabs()).toEqual(["Claude Code", "Codex"]);
    expect(app.browser.calls).toEqual([]);
  });

  it("mail_links_go_to_the_mail_app", async () => {
    const app = await show([said("[mail](mailto:team@example.com) [call](tel:123) [odd](vscode://file/a)")]);
    for (const link of app.container.querySelectorAll(".md a")) fireEvent.click(link);
    expect(outside.mock.calls.map(([url]: unknown[]) => url)).toEqual(["mailto:team@example.com"]);
    expect(app.tabs()).toEqual(["Claude Code", "Codex"]);
  });

  it("the_projects_own_issue_still_opens_on_the_github_page", async () => {
    const app = await show([said("Fixes [it](https://github.com/example/feresa/issues/7).")]);
    fireEvent.click(app.chat.getByRole("link", { name: "it" }));
    await app.findByRole("region", { name: "GitHub" });
    expect(app.browser.calls).toEqual([]);
    expect(outside).not.toHaveBeenCalled();
  });
});

describe("local pages in a chat", () => {
  it("an_html_path_that_exists_becomes_a_link_once_the_message_is_done", async () => {
    const files = { "docs/report.html": REPORT, "D:\\x\\b c.html": "file:///D:/x/b%20c.html" };
    const text = "Wrote `docs/report.html`, [the other](file:///D:/x/b%20c.html) and [again](docs/report.html).";
    const app = await show([said(text, true)], files);
    expect(app.chat.queryAllByRole("link")).toEqual([]);

    await app.emit({ type: "upsert", item: makeItem("i0", said(text)) });
    await settle();
    // One question for the whole message, each path in it once.
    expect(app.calls("localPages")).toEqual([["localPages", WORKDIR, ["docs/report.html", "D:/x/b c.html"]]]);
    const names = () => app.chat.getAllByRole("link").map((link) => link.textContent);
    expect(names()).toEqual(["docs/report.html", "again"]);

    // Text that goes on asks only for what is new in it.
    await app.emit({ type: "upsert", item: makeItem("i0", said(`${text}\n\nAnd \`other.html\`.`)) });
    await settle();
    expect(app.calls("localPages").slice(1)).toEqual([["localPages", WORKDIR, ["other.html"]]]);
    expect(names()).toEqual(["docs/report.html", "again"]);

    fireEvent.click(app.chat.getByRole("link", { name: "docs/report.html" }));
    await settle();
    expect(app.front()).toBe(REPORT);
    expect(app.calls("open").map((call) => call[2])).toEqual([REPORT]);
    expect(app.calls("go")).toEqual([]);
  });

  it("a_path_that_does_not_exist_stays_code", async () => {
    const app = await show([said("Not there: `gone.html`, [gone](gone.html), `src/main.rs`.")]);
    expect(app.calls("localPages")).toEqual([["localPages", WORKDIR, ["gone.html"]]]);
    expect(app.chat.queryAllByRole("link")).toEqual([]);
    app.chat.getByText("gone.html", { selector: "code" });
    app.chat.getByText("gone");
  });

  it("a_check_that_fails_leaves_the_message_as_it_is", async () => {
    const localPages = () => Promise.reject(new Error("refused"));
    const app = await show([said("See `docs/report.html`.")], {}, { localPages });
    app.chat.getByText("docs/report.html", { selector: "code" });
    expect(app.chat.queryAllByRole("link")).toEqual([]);
  });

  it("code_around_a_link_does_not_become_a_link_around_it", async () => {
    const app = await show([said('<code><a href="https://example.com/">docs/report.html</a></code>')], {
      "docs/report.html": REPORT,
    });
    expect(app.calls("localPages")).toEqual([]);
    expect(app.chat.getByRole("link").getAttribute("href")).toBe("https://example.com/");
  });

  it("the_button_of_a_step_with_an_html_file_says_how_it_ended", async () => {
    const path = `${WORKDIR}\\docs\\report.html`;
    const step = { type: "tool_step", kind: "edit", title: "report.html", detail: path, input: {} } as const;
    const file = { path, change: "modified", added: 12, removed: 3, truncated: false, hunks: [] } as const;
    const app = await show([
      { ...step, status: "failed", result: { type: "error", message: "No match." } },
      said("Again."),
      { ...step, status: "done", result: { type: "diff", files: [{ ...file, hunks: [] }] } },
    ]);
    const names = app.chat.getAllByRole("button", { name: /^report\.html docs\/report\.html/ });
    expect(names).toHaveLength(2);
    app.chat.getByRole("button", { name: "report.html docs/report.html Failed" });
    app.chat.getByRole("button", { name: /^report\.html docs\/report\.html \+12\s?−3$/ });
  });

  it("no_path_is_looked_up_while_the_message_streams", async () => {
    const app = await show([said("See `docs/rep", true)], { "docs/report.html": REPORT });
    await app.emit({ type: "text_delta", item_id: "i0", field: "text", text: "ort.html` and [it](docs/report.html)" });
    await settle();
    app.chat.getByText("docs/report.html");
    expect(app.calls("localPages")).toEqual([]);
    expect(app.chat.queryAllByRole("link")).toEqual([]);
  });

  it("a_file_link_in_a_message_never_reaches_the_system", async () => {
    const links = [
      "[there](docs/report.html)",
      "[gone](file:///D:/x/gone.html)",
      "[server](file://server/share/a.html)",
      "[share](//server/share/a.html)",
      "[hidden](%5C%5Cserver/share/a.html)",
      '<a href="file:///D:/x/raw.html">raw</a>',
      '<a data-page="\\\\server\\share\\a.html" href="https://example.com">sly</a>',
      "`\\\\server\\share\\a.html`",
      "`file://server/share/a.html`",
    ];
    const app = await show([said(links.join(" "))], { "docs/report.html": REPORT });
    // A server's name is never asked about: looking there would send it the owner's sign-in.
    expect(app.calls("localPages")).toEqual([
      ["localPages", WORKDIR, ["docs/report.html", "D:/x/gone.html", "D:/x/raw.html"]],
    ]);
    for (const link of app.container.querySelectorAll(".md a")) {
      if (link.textContent === "sly") continue;
      fireEvent.click(link, { ctrlKey: true });
    }
    await settle();
    expect(outside).not.toHaveBeenCalled();
    // There is nothing but Feresa to open it with, so Ctrl changes nothing.
    expect(app.calls("open").map((call) => call[2])).toEqual([REPORT]);
  });

  it("a_step_that_wrote_an_html_file_links_its_path_and_the_rest_of_the_line_still_folds", async () => {
    const path = `${WORKDIR}\\docs\\report.html`;
    const step = (status: "running" | "done", kind: "write" | "search" = "write"): ItemBody => ({
      type: "tool_step",
      kind,
      title: "report.html",
      detail: path,
      status,
      input: {},
      ...(status === "done" ? { result: { type: "text", text: "Written.", truncated: false } } : {}),
    });
    const app = await show([step("running"), said("And then."), step("done", "search")], { [path]: REPORT });
    expect(app.calls("localPages")).toEqual([]);

    await app.emit({ type: "upsert", item: makeItem("i0", step("done")) });
    await settle();
    await app.emit({ type: "upsert", item: makeItem("i0", { ...step("done"), duration_ms: 5 } as ItemBody) });
    expect(app.calls("localPages")).toEqual([["localPages", WORKDIR, [path]]]);

    const row = within(app.container.querySelector<HTMLElement>('[data-item-id="i0"]')!);
    const line = row.getByRole("button", { name: /^report\.html docs\/report\.html 0\.\d\d s$/ });
    expect(line.title).toBe(path);
    expect(line.contains(row.getByRole("link"))).toBe(false);
    fireEvent.click(line);
    row.getByText("Written.");
    fireEvent.click(line);
    expect(row.queryByText("Written.")).toBeNull();

    fireEvent.click(row.getByRole("link", { name: "docs/report.html" }));
    await settle();
    expect(app.front()).toBe(REPORT);
  });
});

describe("a chat's own folder", () => {
  const page = (id: string) => makeItem(id, said(`See \`${id}.html\`.`));

  it("paths_start_at_the_worktree_and_a_chat_being_left_keeps_its_own", async () => {
    const app = await show([said("See `docs/report.html`.")]);
    expect(WORKDIR).toContain("\\.worktrees\\");
    expect(app.calls("localPages")).toEqual([["localPages", WORKDIR, ["docs/report.html"]]]);

    // The next chat never opens, so the one being left stays in view for a moment.
    const request = app.conn.request.bind(app.conn);
    app.conn.request = (method, params) => (method === "thread.open" ? new Promise(() => {}) : request(method, params));
    fireEvent.click(app.getByRole("option", { name: /Worktree cleanup on delete/ }));
    await settle();
    expect(app.container.querySelector(".chat-going")).not.toBeNull();
    await app.emit({ type: "upsert", item: page("late") });
    expect(app.calls("localPages").slice(1)).toEqual([["localPages", WORKDIR, ["late.html"]]]);
  });

  it("an_answer_after_the_row_has_gone_does_nothing", async () => {
    const answers: ((found: string[]) => void)[] = [];
    const localPages = () => new Promise<string[]>((resolve) => answers.push(resolve));
    const step: ItemBody = {
      type: "tool_step",
      kind: "write",
      title: "report.html",
      detail: `${WORKDIR}\\docs\\report.html`,
      status: "done",
      input: {},
    };
    const app = await show([said("See `docs/report.html`."), step], {}, { localPages });
    const rows = [...app.container.querySelectorAll<HTMLElement>("[data-item-id]")];
    expect(answers).toHaveLength(2);
    fireEvent.click(app.getByRole("tab", { name: "Codex" }));
    await waitFor(() => expect(rows.some((row) => row.isConnected)).toBe(false));

    for (const answer of answers) answer([REPORT]);
    await settle();
    expect(rows.flatMap((row) => [...row.querySelectorAll("a")])).toEqual([]);
    expect(app.queryByRole("link")).toBeNull();
  });
});

describe("paths in a chat's text", () => {
  it("a_link_is_decoded_and_a_file_address_becomes_its_path", () => {
    const rows: [string, string | undefined][] = [
      ["docs/a.html", "docs/a.html"],
      ["docs/a%20b.HTM#top", "docs/a b.HTM#top"],
      ["D:%5Cx%5Ca.html", "D:\\x\\a.html"],
      ["100%.html", "100%.html"],
      ["file:///D:/x/100%25.html#top", "D:/x/100%.html#top"],
      ["FILE:///D:%5Cx%5Ca.html", "D:\\x\\a.html"],
      ["file://localhost/D:/x/a.html", "D:/x/a.html"],
      ["file://server/share/a.html", undefined],
      ["file:////server/share/a.html", undefined],
      ["file:///D:/x/a.txt", undefined],
      ["//server/a.html", undefined],
      ["/%5Cserver/a.html", undefined],
      ["%5C%5C?%5CUNC%5Cserver%5Ca.html", undefined],
      ["https://example.com/a.html", undefined],
      ["vscode://file/D:/a.html", undefined],
      ["a%00.html", undefined],
      ["src/main.rs", undefined],
      ["#top", undefined],
    ];
    for (const [href, path] of rows) expect(linkedPage(href), href).toBe(path);
  });

  it("code_is_taken_as_written", () => {
    expect(namedPage("docs/a%20b.html")).toBe("docs/a%20b.html");
    expect(namedPage("D:\\x\\a.html")).toBe("D:\\x\\a.html");
    expect(namedPage("file:///D:/x/a%20b.html")).toBe("D:/x/a b.html");
    expect(namedPage("\\\\server\\a.html")).toBeUndefined();
    expect(namedPage("npm run dev")).toBeUndefined();
  });
});

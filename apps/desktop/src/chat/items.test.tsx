import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import DOMPurify from "dompurify";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { RpcFailure } from "../client/connection";
import type { ItemBody } from "../protocol/ItemBody";
import { Markdown } from "./Markdown";
import { heldCommand } from "../dev/chatFixtures";
import { makeItem, renderChat, settle, stubLayout } from "./testing";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  localStorage.clear();
});

async function one(body: Parameters<typeof makeItem>[1], extra: Parameters<typeof makeItem>[2] = {}) {
  const view = renderChat({ items: [makeItem("x", body, extra)] });
  await settle();
  const row = view.container.querySelector<HTMLElement>('[data-item-id="x"]');
  expect(row).not.toBeNull();
  return { ...view, row: within(row!) };
}

describe("items", () => {
  it("user_message_shows_a_bubble_with_its_images", async () => {
    const { row } = await one({
      type: "user_message",
      text: "Fetch the open issues",
      images: [{ id: "img-issues", media_type: "image/svg+xml", width: 480, height: 270 }],
      mentions: [],
      queued: false,
    });
    row.getByText("Fetch the open issues");
    await settle();
    const image = row.getByRole("img", { name: "Attached image" }) as HTMLImageElement;
    expect(image.src).toMatch(/^data:image\/svg\+xml;base64,/);
  });

  it("files_sent_with_a_message_show_as_chips_under_its_text", async () => {
    const pdf = String.raw`C:\Users\me\Downloads\slip_710903105759 (2).pdf`;
    const view = renderChat({
      workdir: String.raw`D:\Repos\Apps\Feresa`,
      items: [
        makeItem("x", {
          type: "user_message",
          text: `What is in these?\n\n@"${pdf}" @docs @src/main.rs`,
          images: [],
          mentions: [pdf, "docs", "src/main.rs"],
          attachments: [{ path: pdf }, { path: "docs", folder: true }, { path: "src/main.rs" }],
          queued: false,
        }),
        makeItem("y", {
          type: "user_message",
          text: "@docs",
          images: [],
          mentions: ["docs"],
          attachments: [{ path: "docs", folder: true }],
          queued: false,
        }),
        makeItem("z", { type: "user_message", text: "See @src/lib.rs", images: [], mentions: ["src/lib.rs"], queued: false }),
      ],
    });
    await settle();
    const row = (id: string) => view.container.querySelector<HTMLElement>(`[data-item-id="${id}"]`)!;
    expect(row("x").querySelector(".user-text")!.textContent).toBe("What is in these?");
    const chips = [...row("x").querySelectorAll<HTMLElement>(".user-files .file-chip")];
    expect(chips.map((chip) => chip.getAttribute("title"))).toEqual([
      pdf,
      String.raw`D:\Repos\Apps\Feresa\docs`,
      String.raw`D:\Repos\Apps\Feresa\src\main.rs`,
    ]);
    expect(chips.map((chip) => chip.dataset.kind)).toEqual(["pdf", "folder", "code"]);
    expect(chips.map((chip) => chip.querySelector(".file-chip-name")!.textContent)).toEqual([
      "slip_710903105759 (2).pdf",
      "docs",
      "main.rs",
    ]);
    expect(chips.map((chip) => chip.querySelector(".file-chip-kind")!.textContent)).toEqual(["PDF", "Folder", "RS"]);
    expect(row("x").querySelector(".file-chip-remove")).toBeNull();
    // Chips alone show no text, and a reference picked with @ stays text.
    expect(row("y").querySelector(".user-text")).toBeNull();
    expect(row("y").querySelectorAll(".file-chip")).toHaveLength(1);
    expect(row("z").querySelector(".user-text")!.textContent).toBe("See @src/lib.rs");
    expect(row("z").querySelector(".file-chip")).toBeNull();
  });

  it("assistant_text_renders_markdown_with_a_labelled_code_block", async () => {
    const { row, container } = await one({
      type: "assistant_text",
      text: "See [the docs](https://example.com) and **this**.\n\n```rust\nfn main() {}\n```",
      streaming: false,
    });
    const link = row.getByRole("link", { name: "the docs" });
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.getAttribute("rel")).toBe("noreferrer");
    expect(row.getByText("this").tagName).toBe("STRONG");
    row.getByText("Rust");
    row.getByRole("button", { name: "Copy" });
    expect(container.querySelector(".code-block pre")?.textContent).toBe("fn main() {}");
  });

  it("thinking_is_folded_until_clicked", async () => {
    const { row } = await one({ type: "thinking", text: "Reusing the gh wrapper", streaming: false });
    const toggle = row.getByRole("button", { name: /Thought/ });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    row.getByText("Reusing the gh wrapper");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
  });

  it("tool_step_is_one_line_that_opens_to_its_output", async () => {
    const { row } = await one({
      type: "tool_step",
      kind: "command",
      title: "Ran",
      detail: "cargo test github::",
      status: "done",
      input: { command: "cargo test github::" },
      duration_ms: 820,
      result: { type: "command", output: "test result: ok. 14 passed", exit_code: 0, truncated: false },
    });
    const line = row.getByRole("button", { name: /Ran cargo test github::/ });
    row.getByText("0.82 s");
    expect(row.queryByText("test result: ok. 14 passed")).toBeNull();
    fireEvent.click(line);
    row.getByText("test result: ok. 14 passed");
  });

  it("tool_step_opens_to_a_diff_with_line_numbers", async () => {
    const { row, container } = await one({
      type: "tool_step",
      kind: "edit",
      title: "Edited",
      detail: "src/github/issues.rs",
      status: "done",
      input: {},
      result: {
        type: "diff",
        files: [
          {
            path: "src/github/issues.rs",
            change: "modified",
            added: 1,
            removed: 1,
            truncated: false,
            hunks: [
              {
                old_start: 10,
                old_lines: 2,
                new_start: 10,
                new_lines: 2,
                lines: [
                  { kind: "context", text: "fn a() {" },
                  { kind: "del", text: "    old();" },
                  { kind: "add", text: "    new();" },
                ],
              },
            ],
          },
        ],
      },
    });
    row.getByText("+1");
    row.getByText("−1");
    fireEvent.click(row.getByRole("button", { name: /Edited src\/github\/issues.rs/ }));
    const diff = container.querySelector(".diff")!;
    within(diff as HTMLElement).getByText("src/github/issues.rs");
    expect(diff.querySelector(".diff-line-add")?.textContent).toContain("new();");
    expect(diff.querySelector(".diff-line-del")?.textContent).toContain("old();");
    const numbers = [...diff.querySelectorAll(".diff-line-context .diff-num")].map((n) => n.textContent);
    expect(numbers).toEqual(["10", "10"]);
  });

  it("a_huge_diff_or_output_is_cut_short_when_opened", async () => {
    const lines = Array.from({ length: 10_000 }, (_, i) => ({ kind: "add" as const, text: `line ${i}` }));
    const diff = await one({
      type: "tool_step",
      kind: "write",
      title: "Wrote",
      detail: "big.txt",
      status: "done",
      input: {},
      result: {
        type: "diff",
        files: [
          {
            path: "big.txt",
            change: "added",
            added: 10_000,
            removed: 0,
            truncated: false,
            hunks: [{ old_start: 0, old_lines: 0, new_start: 1, new_lines: 10_000, lines }],
          },
        ],
      },
    });
    fireEvent.click(diff.row.getByRole("button", { name: /Wrote big.txt/ }));
    expect(diff.container.querySelectorAll(".diff-line").length).toBe(2000);
    diff.row.getByText("The rest of this change is too long to show here.");
    cleanup();

    const output = await one({
      type: "tool_step",
      kind: "command",
      title: "Ran",
      detail: "cat huge.log",
      status: "done",
      input: {},
      result: { type: "command", output: "x".repeat(3_000_000), exit_code: 0, truncated: false },
    });
    fireEvent.click(output.row.getByRole("button", { name: /Ran cat huge.log/ }));
    expect(output.container.querySelector(".step-output")!.textContent!.length).toBe(200_000);
    output.row.getByText("The output was cut short.");
  });

  it("approval_is_a_card_with_three_choices", async () => {
    const { row } = await one({
      type: "approval",
      kind: "command",
      title: "Run gh issue list?",
      detail: "gh issue list --limit 30",
      can_allow_for_session: true,
      state: "pending",
    });
    row.getByText("Run gh issue list?");
    row.getByText("gh issue list --limit 30");
    row.getByRole("button", { name: "Allow once" });
    row.getByRole("button", { name: "Allow for this session" });
    row.getByRole("button", { name: "Deny" });
  });

  it("plan_proposal_is_a_card_with_markdown_and_two_choices", async () => {
    const { row } = await one({ type: "plan_proposal", state: "pending", markdown: "1. Read labels\n2. Add the row" });
    expect(row.getByText("Read labels").tagName).toBe("LI");
    row.getByRole("button", { name: "Approve" });
    row.getByRole("button", { name: "Keep planning" });
    row.getByRole("textbox", { name: "Feedback" });
  });

  it("todo_is_a_checklist_that_updates_in_place", async () => {
    const view = await one({
      type: "todo",
      entries: [
        { text: "Read labels", status: "done" },
        { text: "Add the row", status: "in_progress" },
      ],
    });
    const first = view.row.getByText("Read labels").closest("li")!;
    expect(first.dataset.status).toBe("done");
    view.emit({
      type: "upsert",
      item: makeItem("x", {
        type: "todo",
        entries: [
          { text: "Read labels", status: "done" },
          { text: "Add the row", status: "done" },
        ],
      }),
    });
    await settle();
    expect(view.row.getByText("Read labels").closest("li")).toBe(first);
    expect(view.row.getByText("Add the row").closest("li")!.dataset.status).toBe("done");
  });

  it("subagent_is_a_folded_group_of_its_children", async () => {
    const view = renderChat({
      items: [
        makeItem("s", { type: "subagent", label: "Explore", prompt: "Find gh calls", status: "running" }),
        makeItem("c", { type: "assistant_text", text: "Three call sites", streaming: false }, { parent_id: "s" }),
      ],
    });
    await settle();
    expect(view.container.querySelector('[data-item-id="c"]')).toBeNull();
    const toggle = view.getByRole("button", { name: /Explore/ });
    view.getByText("Running");
    fireEvent.click(toggle);
    view.getByText("Find gh calls");
    view.getByText("Three call sites");
  });

  it("notice_is_one_plain_line", async () => {
    const { row } = await one({ type: "notice", kind: "compaction", text: "Earlier messages were summarised." });
    row.getByText("Earlier messages were summarised.");
    expect(row.queryByRole("button")).toBeNull();
  });

  it("a_failed_thread_offers_retry_with_its_last_notice", async () => {
    const gaveUp = "Claude stopped in the middle of its answer 3 times in a row (exit code 1). Press Retry to carry on from where it stopped.";
    const view = renderChat({
      items: [
        makeItem("n1", { type: "notice", kind: "retry", text: "The API was busy. Trying again in 4 s." }),
        makeItem("a", { type: "assistant_text", text: "Half an answer", streaming: false }),
        makeItem("n2", { type: "notice", kind: "error", text: gaveUp }),
      ],
    });
    await settle();
    expect(view.queryByRole("button", { name: "Retry" })).toBeNull();

    let finish: (() => void) | undefined;
    const request = view.conn.request.bind(view.conn);
    view.conn.request = ((name: string, params: unknown) => {
      if (name !== "thread.retry") return request(name as "hello", params as never);
      view.conn.calls.push({ method: name, params });
      return new Promise<Record<string, never>>((resolve) => {
        finish = () => resolve({});
      });
    }) as typeof view.conn.request;

    view.emit({ type: "status", status: "failed" });
    await settle();
    const retry = view.getByRole("button", { name: "Retry" }) as HTMLButtonElement;
    expect(retry.closest('[data-item-id="n2"]')).not.toBeNull();
    expect(view.getAllByRole("button", { name: "Retry" })).toHaveLength(1);

    fireEvent.click(retry);
    await settle();
    expect(view.conn.calls.filter((c) => c.method === "thread.retry").map((c) => c.params)).toEqual([{ thread_id: "chat-thread" }]);
    expect(retry.disabled).toBe(true);
    fireEvent.click(retry);
    await settle();
    expect(view.conn.calls.filter((c) => c.method === "thread.retry")).toHaveLength(1);
    finish?.();
    await settle();
    expect(retry.disabled).toBe(false);

    view.emit({ type: "status", status: "running" });
    await settle();
    expect(view.queryByRole("button", { name: "Retry" })).toBeNull();
  });

  it("a_retry_the_core_refuses_shows_why", async () => {
    const view = renderChat({
      items: [makeItem("n", { type: "notice", kind: "error", text: "Claude could not be started." })],
    });
    await settle();
    const request = view.conn.request.bind(view.conn);
    view.conn.request = ((name: string, params: unknown) =>
      name === "thread.retry"
        ? Promise.reject(new RpcFailure("agent_missing", "Claude Code is not installed. Install it, then press Retry."))
        : request(name as "hello", params as never)) as typeof view.conn.request;
    view.emit({ type: "status", status: "failed" });
    await settle();
    fireEvent.click(view.getByRole("button", { name: "Retry" }));
    await settle();
    view.getByText("Claude Code is not installed. Install it, then press Retry.");
    expect((view.getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("other_items_are_not_shown", async () => {
    const view = renderChat({
      items: [
        makeItem("a", { type: "assistant_text", text: "Searching.", streaming: false }),
        makeItem("x", { type: "other", label: "block/server_tool_use", raw: { name: "code_execution" } }),
        makeItem("s", { type: "subagent", label: "Explore", prompt: "Look", status: "running" }),
        makeItem("y", { type: "other", label: "tool_progress", raw: { heartbeat: true } }, { parent_id: "s" }),
      ],
    });
    await settle();
    view.emit({ type: "upsert", item: makeItem("z", { type: "other", label: "brand_new_kind", raw: {} }) });
    await settle();
    fireEvent.click(view.getByRole("button", { name: /Explore/ }));
    for (const id of ["x", "y", "z"]) expect(view.container.querySelector(`[data-item-id="${id}"]`)).toBeNull();
    expect(view.queryByText(/Something Feresa does not show yet/)).toBeNull();
    view.getByText("Searching.");
  });

  it("old_permission_check_items_are_not_shown", async () => {
    const check = (status: string) => ({
      type: "other" as const,
      label: "system/permission_check_status",
      raw: { type: "system", subtype: "permission_check_status", status, tool_use_id: "toolu_1" },
    });
    const view = renderChat({
      items: [
        makeItem("c1", check("checking")),
        makeItem("toolu_1", { type: "tool_step", kind: "command", title: "List the files", status: "done", input: {} }),
        makeItem("c2", check("done")),
      ],
    });
    await settle();
    expect(view.container.querySelector('[data-item-id="c1"]')).toBeNull();
    expect(view.container.querySelector('[data-item-id="c2"]')).toBeNull();
    expect(view.queryByText(/permission_check_status/)).toBeNull();
    view.getByText("List the files");
  });

  it("a_background_agent_step_says_in_background_until_its_notice", async () => {
    const agent = (status: "running" | "done") =>
      makeItem("s", { type: "subagent", label: "Map the folders", prompt: "Map them", status, background: true, latest_step: "Finding *" });
    const view = renderChat({ items: [agent("running")] });
    await settle();
    const row = within(view.container.querySelector<HTMLElement>('[data-item-id="s"]')!);
    row.getByText("In background");
    expect(row.queryByText("Done")).toBeNull();
    expect(row.queryByText("Running")).toBeNull();
    view.emit({ type: "upsert", item: agent("done") });
    await settle();
    row.getByText("Done");
    expect(row.queryByText("In background")).toBeNull();
  });

  it("a_running_step_shows_how_long_it_has_run", async () => {
    const step = (status: "running" | "done", elapsed_s?: number) =>
      makeItem("b", { type: "tool_step", kind: "command", title: "Build", status, input: {}, ...(elapsed_s === undefined ? {} : { elapsed_s }) });
    const view = renderChat({ items: [step("running")] });
    await settle();
    const row = within(view.container.querySelector<HTMLElement>('[data-item-id="b"]')!);
    row.getByText("Running");
    view.emit({ type: "upsert", item: step("running", 30) });
    await settle();
    row.getByText("30 s");
    view.emit({ type: "upsert", item: step("running", 65) });
    await settle();
    row.getByText("1 min 5 s");
    view.emit({ type: "upsert", item: step("done", 65) });
    await settle();
    expect(row.queryByText("1 min 5 s")).toBeNull();
  });

  it("an_image_that_cannot_be_fetched_leaves_an_empty_frame", async () => {
    const view = renderChat({
      items: [
        makeItem("u", {
          type: "user_message",
          text: "Like this",
          images: [{ id: "img-gone", media_type: "image/png", width: 480, height: 270 }],
          mentions: [],
          queued: false,
        }),
        makeItem("a", { type: "assistant_text", text: "Got it.", streaming: false }),
      ],
    });
    await settle();
    await settle();
    const row = within(view.container.querySelector<HTMLElement>('[data-item-id="u"]')!);
    row.getByText("Like this");
    expect(view.container.querySelector('[data-item-id="u"] .user-image')).not.toBeNull();
    expect(view.container.querySelector('[data-item-id="u"] img')).toBeNull();
    within(view.container.querySelector<HTMLElement>('[data-item-id="a"]')!).getByText("Got it.");
  });

  it("a_resumed_turn_notice_between_two_replies_is_a_quiet_line", async () => {
    const view = renderChat({
      items: [
        makeItem("r1", { type: "assistant_text", text: "Reading the labels.", streaming: false }),
        makeItem("n", { type: "notice", kind: "resumed", text: "The turn was cut off and has been resumed." }),
        makeItem("r2", { type: "assistant_text", text: "Done reading.", streaming: false }),
      ],
    });
    await settle();
    const row = view.container.querySelector<HTMLElement>('[data-item-id="n"]')!;
    within(row).getByText("The turn was cut off and has been resumed.");
    expect(row.querySelector(".card")).toBeNull();
    expect(row.querySelector("p.notice")).not.toBeNull();
    expect(within(row).queryByRole("button")).toBeNull();
  });

  it("an_item_of_a_kind_this_version_does_not_know_shows_its_raw_body", async () => {
    const { row } = await one({ type: "hologram", frames: 3 } as unknown as ItemBody);
    const toggle = row.getByRole("button", { name: /Something Feresa does not show yet/ });
    row.getByText("hologram");
    fireEvent.click(toggle);
    row.getByText(/"frames": 3/);
  });

  it("folds_and_typed_answers_survive_their_row_leaving_the_window", async () => {
    const filler = Array.from({ length: 60 }, (_, i) =>
      makeItem(`f${i}`, { type: "assistant_text", text: `Filler ${i}`, streaming: false }),
    );
    const view = renderChat({
      items: [
        makeItem("t", { type: "thinking", text: "Reusing the gh wrapper", streaming: false }),
        makeItem("p", { type: "plan_proposal", state: "pending", markdown: "Do it" }),
        makeItem("a", { type: "approval", kind: "command", title: "Run it?", can_allow_for_session: false, state: "pending" }),
        ...filler,
      ],
    });
    await settle();
    const scroller = view.container.querySelector<HTMLElement>(".chat-scroll")!;
    const scrollTo = async (top: number) => {
      scroller.scrollTop = top;
      fireEvent.scroll(scroller);
      await settle();
    };
    const row = (id: string) => view.container.querySelector<HTMLElement>(`[data-item-id="${id}"]`);

    await scrollTo(0);
    fireEvent.click(within(row("t")!).getByRole("button", { name: /Thought/ }));
    fireEvent.input(within(row("p")!).getByRole("textbox", { name: "Feedback" }), { target: { value: "Tests first" } });
    fireEvent.click(within(row("a")!).getByRole("button", { name: "Allow once" }));
    await settle();

    await scrollTo(100_000);
    expect(row("p")).toBeNull();
    await scrollTo(0);

    within(row("t")!).getByText("Reusing the gh wrapper");
    expect((within(row("p")!).getByRole("textbox", { name: "Feedback" }) as HTMLTextAreaElement).value).toBe("Tests first");
    within(row("a")!).getByText("Allowed once");
    expect(within(row("a")!).queryByRole("button", { name: "Allow once" })).toBeNull();
  });
});

describe("step paths", () => {
  it("steps_show_paths_from_the_session_folder", async () => {
    const full = "D:\\Repos\\Apps\\Kazumi\\test\\ci\\test_testflight.py";
    const view = renderChat({
      workdir: "D:\\Repos\\Apps\\Kazumi",
      items: [
        makeItem("r", {
          type: "tool_step",
          kind: "edit",
          title: "test_testflight.py",
          detail: full,
          status: "done",
          input: {},
          result: { type: "diff", files: [{ path: full, change: "modified", added: 1, removed: 0, truncated: false, hunks: [] }] },
        }),
      ],
    });
    await settle();
    const row = view.container.querySelector<HTMLElement>('[data-item-id="r"]')!;
    within(row).getByText("test/ci/test_testflight.py");
    expect(row.querySelector(".fold-line")!.getAttribute("title")).toBe(full);
    fireEvent.click(row.querySelector("button")!);
    await settle();
    const head = row.querySelector<HTMLElement>(".diff-path")!;
    expect(head.textContent).toBe("test/ci/test_testflight.py");
    expect(head.getAttribute("title")).toBe(full);
  });
});

describe("runs of steps", () => {
  type Status = "running" | "done" | "pending" | "failed";
  const command = (id: string, status: Status, line = `echo ${id}`) =>
    makeItem(id, { type: "tool_step", kind: "command", title: `Run ${id}`, detail: line, status, input: {} });
  const read = (id: string, status: Status = "done") =>
    makeItem(id, { type: "tool_step", kind: "read", title: `${id}.md`, status, input: {} });
  const say = (id: string, text: string) => makeItem(id, { type: "assistant_text", text, streaming: false });
  const line = (view: ReturnType<typeof renderChat>, key: string) =>
    view.container.querySelector<HTMLElement>(`[data-row-id="${key}"] .run-line`);

  it("a_run_of_steps_shows_one_line_with_counts", async () => {
    const view = renderChat({
      items: [
        say("a", "Merging."),
        command("c1", "done"),
        read("r1"),
        command("c2", "done"),
        makeItem("t1", { type: "thinking", text: "Hmm", streaming: false }),
        makeItem("s1", { type: "subagent", label: "Map it", prompt: "map", status: "done" }),
        makeItem("e1", { type: "tool_step", kind: "edit", title: "notes.md", status: "done", input: {} }),
        say("b", "Merged."),
      ],
    });
    await settle();
    const run = line(view, "c1")!;
    expect(run.textContent).toContain("Ran 2 commands, read 1 file, edited 1 file, started 1 agent");
    expect(run.textContent).not.toMatch(/though/i);
    expect(run.querySelector(".run-check")).not.toBeNull();
    expect(run.getAttribute("aria-expanded")).toBe("false");
    for (const id of ["c1", "r1", "c2", "t1", "s1", "e1"]) expect(view.container.querySelector(`[data-item-id="${id}"]`)).toBeNull();
    view.getByText("Merging.");
    view.getByText("Merged.");
  });

  it("the_line_counts_update_as_steps_finish", async () => {
    const view = renderChat({ items: [say("a", "Merging."), command("c1", "done"), command("c2", "running", "git merge --no-ff stage-2-g")] });
    await settle();
    expect(line(view, "c1")!.textContent).toContain("Ran 1 command · running git merge --no-ff stage-2-g");
    view.emit({ type: "upsert", item: command("c2", "done") });
    await settle();
    expect(line(view, "c1")!.textContent).toContain("Ran 2 commands");
    expect(line(view, "c1")!.textContent).not.toContain("running");
    view.emit({ type: "upsert", item: read("r1", "running") });
    await settle();
    expect(line(view, "c1")!.textContent).toContain("Ran 2 commands · running r1.md");
    view.emit({ type: "upsert", item: read("r1") });
    view.emit({ type: "upsert", item: read("r2") });
    await settle();
    expect(line(view, "c1")!.textContent).toContain("Ran 2 commands, read 2 files");
  });

  it("clicking_the_line_opens_the_steps", async () => {
    const view = renderChat({ items: [say("a", "Merging."), command("c1", "done"), read("r1")] });
    await settle();
    fireEvent.click(line(view, "c1")!);
    await settle();
    expect(line(view, "c1")!.getAttribute("aria-expanded")).toBe("true");
    const step = within(view.container.querySelector<HTMLElement>('[data-item-id="c1"]')!);
    step.getByText("Run c1");
    within(view.container.querySelector<HTMLElement>('[data-item-id="r1"]')!).getByText("r1.md");
    // Kept by the store, so it survives the row leaving the window and coming back.
    view.emit({ type: "upsert", item: read("r2") });
    await settle();
    expect(view.container.querySelector('[data-item-id="r2"]')).not.toBeNull();
    fireEvent.click(line(view, "c1")!);
    await settle();
    expect(view.container.querySelector('[data-item-id="c1"]')).toBeNull();
  });

  it("an_approval_breaks_the_run", async () => {
    const view = renderChat({
      items: [
        say("a", "Cleaning."),
        command("c1", "done"),
        command("c2", "pending"),
        makeItem("ap", {
          type: "approval",
          tool_item_id: "c2",
          kind: "command",
          title: "Delete the build folder",
          can_allow_for_session: true,
          state: "pending",
        }),
        command("c3", "done"),
        command("c4", "done"),
      ],
    });
    await settle();
    expect(line(view, "c1")).not.toBeNull();
    expect(line(view, "c3")!.textContent).toContain("Ran 2 commands");
    const approval = within(view.container.querySelector<HTMLElement>('[data-item-id="ap"]')!);
    approval.getByText("Delete the build folder");
  });

  it("a_todo_update_does_not_break_the_run", async () => {
    const view = renderChat({
      items: [
        say("a", "Planning."),
        command("c1", "done"),
        makeItem("todo", { type: "todo", entries: [{ text: "Merge", status: "in_progress" }] }),
        command("c2", "done"),
      ],
    });
    await settle();
    expect(line(view, "c1")!.textContent).toContain("Ran 2 commands, updated the plan");
    expect(view.container.querySelector('[data-item-id="todo"]')).toBeNull();
  });

  it("the_line_names_failures_and_a_first_running_step", async () => {
    const view = renderChat({ items: [say("a", "Building."), makeItem("t1", { type: "thinking", text: "", streaming: true }), command("c1", "running", "cargo build")] });
    await settle();
    // Nothing has finished yet: the running step starts the line.
    expect(line(view, "t1")!.textContent).toContain("Running cargo build");
    expect(line(view, "t1")!.querySelector(".run-check")).toBeNull();
    view.emit({ type: "upsert", item: makeItem("t1", { type: "thinking", text: "ok", streaming: false }) });
    view.emit({ type: "upsert", item: { ...command("c1", "running"), body: { ...command("c1", "running").body, status: "failed" } as never } });
    await settle();
    expect(line(view, "t1")!.textContent).toContain("Ran 1 command · 1 failed");
    expect(line(view, "t1")!.querySelector(".run-check")).toBeNull();
  });

  it("a_call_feresa_held_is_not_shown_as_failed", async () => {
    const failed = (id: string, message: string) => {
      const item = command(id, "failed");
      return { ...item, body: { ...item.body, result: { type: "error", message } } as never };
    };
    const agent = (id: string, summary: string) =>
      makeItem(id, { type: "subagent", label: "Explore", prompt: "Look", status: "failed", summary });
    const view = renderChat({
      items: [
        say("a", "Building."),
        failed("c1", "PreToolUse:Bash hook error: Feresa held this call; nothing is wrong with it."),
        failed("c2", "PreToolUse:Bash hook error: Feresa stopped this: it posts the issue."),
        agent("c3", "PreToolUse:Agent hook error: Feresa held this call; nothing is wrong with it."),
        say("b", "Again."),
        failed("d1", "Exit code 1\nFeresa held this call"),
        agent("d2", "Out of turns"),
        failed("d3", "PreToolUse:Bash hook error: Feresa could not read this command, so it was not run."),
        failed("d4", "Feresa did not answer in time."),
      ],
    });
    await settle();
    expect(line(view, "c1")!.querySelector(".run-failed")).toBeNull();
    expect(line(view, "c1")!.querySelector(".run-check")).not.toBeNull();
    expect(line(view, "d1")!.textContent).toContain("Ran 3 commands, started 1 agent · 4 failed");

    fireEvent.click(line(view, "c1")!);
    fireEvent.click(line(view, "d1")!);
    await settle();
    const row = (id: string) => view.container.querySelector<HTMLElement>(`[data-item-id="${id}"]`)!;
    for (const id of ["c1", "c2", "c3"]) expect(row(id).querySelector(".step-held")?.textContent).toBe("Held");
    for (const id of ["d1", "d2", "d3", "d4"]) expect(row(id).querySelector(".step-failed")?.textContent).toBe("Failed");

    fireEvent.click(row("c1").querySelector("button")!);
    fireEvent.click(row("d1").querySelector("button")!);
    await settle();
    expect(row("c1").querySelector("p.step-held")?.textContent).toBe("Feresa held this call; nothing is wrong with it.");
    expect(row("d1").querySelector(".step-error")?.textContent).toBe("Exit code 1\nFeresa held this call");
  });

  it("older_steps_joining_the_first_run_keep_the_place_and_the_open_run", async () => {
    // 310 items, so the chat opens on the last 300 and its first run carries on into the 10 before them.
    const items = [
      ...Array.from({ length: 5 }, (_, i) => say(`t${i}`, `Text ${i}`)),
      ...Array.from({ length: 10 }, (_, i) => command(`c${i}`, "done")),
      ...Array.from({ length: 295 }, (_, i) => say(`u${i}`, `Later ${i}`)),
    ];
    const view = renderChat({ items });
    await settle();
    await settle();
    const scroller = view.container.querySelector<HTMLElement>(".chat-scroll")!;
    scroller.scrollTop = 0;
    fireEvent.scroll(scroller);
    // The chat's first row is the run that starts at c5; it is opened before the older items arrive.
    fireEvent.click(line(view, "c5")!);
    await settle();
    await settle();
    expect(view.conn.calls.filter((c) => c.method === "thread.items")).toHaveLength(1);
    // Five text rows went in above the run, which now starts at c0.
    expect(scroller.scrollTop).toBe(5 * 96);
    expect(line(view, "c0")!.getAttribute("aria-expanded")).toBe("true");
    expect(line(view, "c0")!.textContent).toContain("Ran 10 commands");
  });

  it("a_single_step_shows_as_before", async () => {
    const view = renderChat({ items: [say("a", "Reading."), read("r1"), say("b", "Read it.")] });
    await settle();
    expect(view.container.querySelector(".run-line")).toBeNull();
    within(view.container.querySelector<HTMLElement>('[data-item-id="r1"]')!).getByText("r1.md");
  });
});

describe("answers", () => {
  it("approval_buttons_send_the_decision", async () => {
    for (const [label, decision] of [
      ["Allow once", "allowed"],
      ["Allow for this session", "allowed_for_session"],
      ["Deny", "denied"],
    ] as const) {
      const view = await one({
        type: "approval",
        kind: "command",
        title: "Run it?",
        can_allow_for_session: true,
        state: "pending",
      });
      fireEvent.click(view.row.getByRole("button", { name: label }));
      await settle();
      expect(view.conn.calls.filter((c) => c.method === "thread.answer_approval").map((c) => c.params)).toEqual([
        { thread_id: "chat-thread", item_id: "x", decision },
      ]);
      cleanup();
    }
  });

  it("a_plan_answer_is_sent", async () => {
    const view = renderChat({
      items: [
        makeItem("p", { type: "plan_proposal", state: "pending", markdown: "Do it" }),
      ],
    });
    await settle();
    const plan = within(view.container.querySelector<HTMLElement>('[data-item-id="p"]')!);
    fireEvent.input(plan.getByRole("textbox", { name: "Feedback" }), { target: { value: "Add tests first" } });
    fireEvent.click(plan.getByRole("button", { name: "Keep planning" }));
    await settle();

    expect(view.conn.calls.filter((c) => c.method.startsWith("thread.answer_")).map((c) => [c.method, c.params])).toEqual([
      ["thread.answer_plan", { thread_id: "chat-thread", item_id: "p", approve: false, feedback: "Add tests first" }],
    ]);
  });

  it("a_failed_answer_says_so_in_place", async () => {
    const view = renderChat({
      items: [
        makeItem("a", { type: "approval", kind: "command", title: "Run it?", can_allow_for_session: false, state: "pending" }),
        makeItem("p", { type: "plan_proposal", state: "pending", markdown: "Do it" }),
      ],
    });
    await settle();
    const request = view.conn.request.bind(view.conn);
    view.conn.request = ((method: string, params: unknown) =>
      method.startsWith("thread.answer_")
        ? Promise.reject(new RpcFailure("unavailable", "not connected"))
        : request(method as "hello", params as never)) as typeof view.conn.request;

    const card = (id: string) => within(view.container.querySelector<HTMLElement>(`[data-item-id="${id}"]`)!);
    fireEvent.click(card("a").getByRole("button", { name: "Allow once" }));
    fireEvent.click(card("p").getByRole("button", { name: "Approve" }));
    await settle();

    for (const id of ["a", "p"]) card(id).getByText("That did not send. Try again.");
    card("a").getByRole("button", { name: "Allow once" });
    card("p").getByRole("button", { name: "Approve" });
  });
});

describe("a held command", () => {
  const fine = { type: "said", verdict: "looks_fine", why: "It only counts lines." } as const;
  const bad = { type: "said", verdict: "dont_allow", why: "It starts a program from a stranger." } as const;
  const failed = { type: "failed", problem: "It gave no answer." } as const;
  const held = (check: Parameters<typeof heldCommand>[0], state?: Parameters<typeof heldCommand>[1]) =>
    heldCommand(check, state, "sh fix.sh", "cd notes\nsh fix.sh");
  const fold = { name: "The command, and why Feresa held it" };
  const top = (view: { container: HTMLElement }) => view.container.querySelector<HTMLElement>(".held-top")!;
  const box = (view: { container: HTMLElement }) => view.container.querySelector<HTMLElement>(".ask-detail");
  const kinds = (row: Awaited<ReturnType<typeof one>>["row"]) =>
    row.getAllByRole("button", { name: /^(Deny|Allow once)$/ }).map((button) => [button.textContent, button.classList.contains("btn-primary")]);
  const answers = (view: Awaited<ReturnType<typeof one>>) => view.conn.calls.filter((c) => c.method === "thread.answer_approval");

  it("shows_the_reason_and_the_command_while_claude_reads_it", async () => {
    const view = await one(held({ type: "reading" }));
    expect(top(view).dataset.tone).toBe("reading");
    view.row.getByText(/A separate Claude is reading this command/);
    expect(view.row.getByText(/^This command hides what it runs/).tagName).toBe("P");
    expect(view.container.querySelector(".held-risky")!.textContent).toBe("sh fix.sh");
    expect(box(view)!.textContent).toBe("The risky part: sh fix.sh\n\ncd notes\nsh fix.sh");
    expect(view.row.queryByRole("button", fold)).toBeNull();
    expect(kinds(view.row)).toEqual([["Deny", false], ["Allow once", true]]);
  });

  it("names_every_risky_part_and_shows_a_command_that_is_all_risky_once", async () => {
    const why = "The risky part: sh a.sh\nIt hides what it runs.\n\nThe risky part: sh b.sh\nIt runs a stranger's code.";
    const two = { ...held({ type: "reading" }), detail: `${why}\n\nsh a.sh; sh b.sh`, held: { why, check: { type: "reading" } as const } };
    const view = await one(two);
    expect(view.container.querySelector(".held-risky")!.textContent).toBe("sh a.sh\nsh b.sh");
    expect([...view.container.querySelectorAll(".held-why")].map((p) => p.textContent)).toEqual(["It hides what it runs.", "It runs a stranger's code."]);
    cleanup();
    const all = await one(heldCommand({ type: "reading" }, "pending", "sh fix.sh", "sh fix.sh"));
    expect(box(all)!.textContent).toBe("The risky part: sh fix.sh");
  });

  it("leads_with_the_verdict_and_folds_the_command", async () => {
    const view = await one(held(fine));
    within(top(view)).getByText("Claude: looks fine");
    within(top(view)).getByText("It only counts lines.");
    within(top(view)).getByText("Claude can be wrong. You decide.");
    expect(box(view)).toBeNull();
    const toggle = view.row.getByRole("button", fold);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(box(view)!.textContent).toContain("cd notes");
    view.emit({ type: "upsert", item: makeItem("x", held(fine)) });
    await settle();
    expect(box(view)).not.toBeNull();
  });

  it("makes_deny_stand_out_in_its_place_when_claude_says_no", async () => {
    const view = await one(held(bad));
    within(top(view)).getByText("Claude: don't allow it");
    expect(kinds(view.row)).toEqual([["Deny", true], ["Allow once", false]]);
  });

  it("announces_the_verdict_and_takes_no_click_just_as_it_moves_the_buttons", async () => {
    const view = await one(held({ type: "reading" }));
    const live = view.container.querySelector(".held-top [aria-live=polite]")!;
    const now = vi.spyOn(performance, "now").mockReturnValue(10_000);
    try {
      view.emit({ type: "upsert", item: makeItem("x", held(bad)) });
      await settle();
      expect(live.isConnected).toBe(true);
      expect(live.textContent).toContain("Claude: don't allow it");
      now.mockReturnValue(10_399);
      fireEvent.click(view.row.getByRole("button", { name: "Allow once" }));
      await settle();
      expect(answers(view)).toEqual([]);
      now.mockReturnValue(10_400);
      fireEvent.click(view.row.getByRole("button", { name: "Allow once" }));
      await settle();
      expect(answers(view)).toHaveLength(1);
    } finally {
      now.mockRestore();
    }
  });

  it("stays_open_under_an_owner_who_is_at_the_command", async () => {
    for (const touch of [fireEvent.scroll, fireEvent.pointerDown, fireEvent.focusIn]) {
      const view = await one(held({ type: "reading" }));
      const pre = box(view)!;
      touch(pre);
      view.emit({ type: "upsert", item: makeItem("x", held(fine)) });
      await settle();
      expect(box(view)).toBe(pre);
      cleanup();
    }
    const view = await one(held({ type: "reading" }));
    view.emit({ type: "upsert", item: makeItem("x", held(fine)) });
    await settle();
    expect(box(view)).toBeNull();
  });

  it("can_be_read_again_after_a_failure", async () => {
    const view = await one(held(failed));
    within(top(view)).getByText("Claude could not check this. It gave no answer.");
    expect(box(view)).not.toBeNull();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      fireEvent.click(view.row.getByRole("button", { name: "Try again" }));
      expect((view.row.getByRole("button", { name: "Asking…" }) as HTMLButtonElement).disabled).toBe(true);
      await settle();
      expect(view.conn.calls.filter((c) => c.method === "thread.check_held").map((c) => c.params)).toEqual([{ thread_id: "chat-thread", item_id: "x" }]);
      view.row.getByText(/A separate Claude is reading this command/);
      await vi.advanceTimersByTimeAsync(1500);
      await settle();
      view.row.getByText("Claude: looks fine");
    } finally {
      vi.useRealTimers();
    }
  });

  it("says_when_try_again_did_not_send", async () => {
    const view = await one(held(failed));
    view.conn.request = (() => Promise.reject(new RpcFailure("unavailable", "not connected"))) as typeof view.conn.request;
    fireEvent.click(view.row.getByRole("button", { name: "Try again" }));
    await settle();
    view.row.getByText("That did not send. Try again.");
    view.row.getByRole("button", { name: "Try again" });
  });

  it("keeps_only_the_verdict_once_it_is_settled", async () => {
    const said = await one(held(bad, "denied"));
    within(top(said)).getByText("Claude: don't allow it");
    expect(top(said).classList.contains("held-settled")).toBe(true);
    said.row.getByText("Denied");
    expect(box(said)).toBeNull();
    expect(said.row.getAllByRole("button").map((button) => button.textContent)).toEqual([fold.name]);
    cleanup();
    for (const check of [failed, { type: "reading" } as const]) {
      const view = await one(held(check, "expired"));
      expect(top(view).dataset.tone).toBeUndefined();
      expect(top(view).textContent).toBe("");
      view.row.getByText("No longer needed");
      expect(view.row.queryAllByRole("button")).toEqual([]);
      cleanup();
    }
  });

  it("cannot_be_answered_or_read_again_once_the_session_is_elsewhere", async () => {
    const view = renderChat({ items: [makeItem("x", held(failed))], moves: { placeOf: () => ({ type: "moved", device_id: "laptop" }) as never } });
    await settle();
    const row = within(view.container.querySelector<HTMLElement>('[data-item-id="x"]')!);
    row.getByText("Not answered");
    expect(row.queryAllByRole("button")).toEqual([]);
  });

  it("leaves_an_ordinary_approval_as_it_is", async () => {
    const detail = "The risky part: sh fix.sh\nIt hides what it runs.\n\nsh fix.sh";
    const view = await one({ type: "approval", kind: "command", title: "Run it?", detail, can_allow_for_session: true, state: "pending" });
    expect(box(view)!.textContent).toBe(detail);
    expect(view.container.querySelector("[class*=held]")).toBeNull();
    expect(view.container.querySelector(".ask")!.children).toHaveLength(3);
  });
});

describe("markdown", () => {
  it("markdown_is_sanitised", () => {
    const view = render(() => (
      <Markdown text={'Hi <script>window.bad = 1</script><img src="x" onerror="window.bad = 2"> [x](javascript:alert(1))'} />
    ));
    expect(view.container.querySelector("script")).toBeNull();
    expect(view.container.querySelector("[onerror]")).toBeNull();
    expect(view.container.innerHTML).not.toContain("javascript:");
    expect((window as { bad?: number }).bad).toBeUndefined();
  });

  it("a_single_newline_is_a_line_break_outside_code", () => {
    const view = render(() => <Markdown text={"1\n2\n3\n\n```\na\nb\n```"} />);
    const paragraph = view.container.querySelector("p")!;
    expect(paragraph.querySelectorAll("br").length).toBe(2);
    expect(view.container.querySelector("pre")!.querySelector("br")).toBeNull();
    expect(view.container.querySelector("pre")!.textContent).toBe("a\nb");
  });

  it("buttons_written_into_the_text_do_not_survive", () => {
    const view = render(() => <Markdown text={'<button onclick="window.bad = 3">Click</button> and <button data-copy>Copy</button>'} />);
    expect(view.container.querySelector("button")).toBeNull();
  });

  it("the_shared_sanitiser_is_left_alone", () => {
    render(() => <Markdown text="[docs](https://example.com)" />);
    expect(DOMPurify.sanitize('<a href="https://example.com">x</a>')).not.toContain("target");
  });

  it("a_code_block_inside_a_list_has_a_working_copy_button", async () => {
    const writes: string[] = [];
    clipboard({ writeText: async (text: string) => void writes.push(text) });
    const view = render(() => <Markdown text={"- Run this:\n\n  ```sh\n  cargo test\n  ```\n"} />);
    const block = view.container.querySelector("li .code-block")!;
    expect(block).not.toBeNull();
    expect(view.container.querySelectorAll(".code-head").length).toBe(
      view.container.querySelectorAll("button[data-copy]").length,
    );
    const button = block.querySelector<HTMLButtonElement>("button[data-copy]")!;
    fireEvent.click(button);
    await settle();
    expect(writes).toEqual(["cargo test"]);
    expect(button.textContent).toBe("Copied");
    await vi.waitFor(() => expect(block.querySelector("code.hljs")).not.toBeNull());
  });

  it("a_block_names_its_language_and_marks_commands_also_inside_a_list", () => {
    const head = (lang: string, inList: boolean) => {
      const fence = ["```" + lang, "x", "```"].map((line) => (inList ? `  ${line}` : line)).join("\n");
      const view = render(() => <Markdown text={inList ? `- Run:\n\n${fence}\n` : fence} />);
      const block = view.container.querySelector<HTMLElement>(".code-block")!;
      const got = [block.querySelector(".code-lang")!.textContent, block.dataset.shell !== undefined];
      cleanup();
      return got;
    };
    for (const inList of [false, true]) {
      expect(head("powershell", inList)).toEqual(["PowerShell", true]);
      expect(head("pwsh", inList)).toEqual(["PowerShell", true]);
      expect(head("sh", inList)).toEqual(["Terminal", true]);
      expect(head("ts", inList)).toEqual(["TypeScript", false]);
      expect(head("rust", inList)).toEqual(["Rust", false]);
      expect(head("brainfuck", inList)).toEqual(["brainfuck", false]);
      expect(head("", inList)).toEqual(["", false]);
    }
  });

  it("the_program_of_each_command_stands_out_and_the_text_stays_as_written", async () => {
    const code = [
      "# Clean <up>",
      "python -m pip install git-filter-repo",
      "git commit \\",
      "  -m 'a # b' # said \"twice\"",
      "npm test # the lot",
      "$key = 'x'",
      "",
      "cd C:\\Temp",
    ].join("\n");
    const view = render(() => <Markdown text={"```bash\n" + code + "\n```"} />);
    await vi.waitFor(() => expect(view.container.querySelector("code.hljs")).not.toBeNull());
    const texts = (kind: string) => [...view.container.querySelectorAll(`.hljs-${kind}`)].map((e) => e.textContent);
    expect(texts("keyword")).toEqual(["python", "git", "npm", "cd"]);
    expect(texts("comment")).toEqual(["# Clean <up>", " # the lot"]);
    expect(view.container.querySelector("pre")!.textContent).toBe(code);
  });

  it("only_programs_stand_out_in_commands_over_several_lines", async () => {
    const programs = async (lang: string, lines: string[], inList: boolean) => {
      const fence = ["```" + lang, ...lines, "```"].map((line) => (inList ? `  ${line}` : line)).join("\n");
      const view = render(() => <Markdown text={inList ? `- Run:\n\n${fence}\n` : fence} />);
      await vi.waitFor(() => expect(view.container.querySelector("code.hljs")).not.toBeNull());
      expect(view.container.querySelector("pre")!.textContent).toBe(lines.join("\n"));
      const got = [...view.container.querySelectorAll(".hljs-keyword")].map((e) => e.textContent);
      cleanup();
      return got;
    };
    for (const inList of [false, true]) {
      expect(await programs("bash", ['git commit -m "First', "", 'Second line"', "git push"], inList)).toEqual(["git", "git"]);
      expect(await programs("bash", ["cat <<'EOF' > a.txt", "it's here", "EOF", "ls"], inList)).toEqual(["cat", "ls"]);
      expect(await programs("powershell", ["$x = @'", "foo bar", "'@", "git status"], inList)).toEqual(["git"]);
      expect(await programs("powershell", ["cd C:\\Temp\\", "git log `", "  --all", "npm test"], inList)).toEqual(["cd", "git", "npm"]);
      expect(await programs("console", ["$ npm test", "ok 3 passed"], inList)).toEqual(["npm"]);
      expect(await programs("powershell", ["PS C:\\> git status", "On branch main"], inList)).toEqual(["git"]);
    }
  });

  it("copy_says_so_when_the_clipboard_is_missing_or_refuses", async () => {
    for (const board of [undefined, { writeText: () => Promise.reject(new Error("denied")) }]) {
      clipboard(board);
      const view = render(() => <Markdown text={"```sh\ncargo test\n```"} />);
      const button = view.getByRole("button", { name: "Copy" });
      fireEvent.click(button);
      await settle();
      expect(button.textContent).toBe("Could not copy");
      cleanup();
    }
  });
});

function clipboard(value: unknown) {
  Object.defineProperty(navigator, "clipboard", { configurable: true, value });
}

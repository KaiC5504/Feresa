import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import DOMPurify from "dompurify";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { RpcFailure } from "../client/connection";
import type { ItemBody } from "../protocol/ItemBody";
import { Markdown } from "./Markdown";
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
      queued: true,
    });
    row.getByText("Fetch the open issues");
    await settle();
    const image = row.getByRole("img", { name: "Attached image" }) as HTMLImageElement;
    expect(image.src).toMatch(/^data:image\/svg\+xml;base64,/);
    row.getByText("Queued");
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

  it("a_queued_message_offers_send_now", async () => {
    const message = (queued: boolean) =>
      makeItem("q", { type: "user_message", text: "Use the new version number", images: [], mentions: [], queued });
    const view = renderChat({ items: [message(true)] });
    await settle();
    const row = within(view.container.querySelector<HTMLElement>('[data-item-id="q"]')!);
    row.getByText("Queued");
    fireEvent.click(row.getByRole("button", { name: "Send now" }));
    await settle();
    expect(view.conn.calls.filter((c) => c.method === "thread.send_now").map((c) => c.params)).toEqual([
      { thread_id: "chat-thread", item_id: "q" },
    ]);

    view.emit({ type: "upsert", item: message(false) });
    await settle();
    expect(row.queryByText("Queued")).toBeNull();
    expect(row.queryByRole("button", { name: "Send now" })).toBeNull();
  });

  it("a_queued_message_in_a_failed_chat_leaves_sending_to_retry", async () => {
    const view = renderChat({
      items: [makeItem("q", { type: "user_message", text: "Hurry", images: [], mentions: [], queued: true })],
    });
    view.emit({ type: "status", status: "failed" });
    await settle();
    expect(view.queryByRole("button", { name: "Send now" })).toBeNull();
  });

  it("a_send_now_the_core_refuses_says_why", async () => {
    const view = renderChat({
      items: [makeItem("q", { type: "user_message", text: "Hurry", images: [], mentions: [], queued: true })],
    });
    await settle();
    const request = view.conn.request.bind(view.conn);
    view.conn.request = ((name: string, params: unknown) =>
      name === "thread.send_now"
        ? Promise.reject(new RpcFailure("conflict", "That message is not waiting any more."))
        : request(name as "hello", params as never)) as typeof view.conn.request;
    fireEvent.click(view.getByRole("button", { name: "Send now" }));
    await settle();
    view.getByText("That message is not waiting any more.");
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
    row.getByText("rust");
    row.getByRole("button", { name: "Copy" });
    expect(container.querySelector(".code-block pre")?.textContent).toBe("fn main() {}");
  });

  it("thinking_is_folded_until_clicked", async () => {
    const { row } = await one({ type: "thinking", text: "Reusing the gh wrapper", streaming: false });
    const toggle = row.getByRole("button", { name: /Thinking/ });
    expect(row.queryByText("Reusing the gh wrapper")).toBeNull();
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

  it("question_is_a_card_with_its_options_and_a_free_answer", async () => {
    const { row } = await one({
      type: "question",
      state: "pending",
      prompts: [
        {
          header: "Filter",
          question: "Where should the filter go?",
          multi_select: false,
          options: [
            { label: "Above the list", description: "A row of pills" },
            { label: "In the panel", description: "" },
          ],
        },
      ],
    });
    row.getByText("Question");
    expect(row.queryByText("Filter")).toBeNull();
    row.getByText("Where should the filter go?");
    row.getByRole("button", { name: /Above the list/ });
    row.getByText("A row of pills");
    // A box that wraps a long answer onto more lines instead of scrolling sideways.
    const box = row.getByRole("textbox", { name: "Your own answer" }) as HTMLTextAreaElement;
    expect(box.tagName).toBe("TEXTAREA");
    expect(box.placeholder).toBe("Type your answer");
    // A pick sends by itself, so the button shows only once something is typed.
    expect(row.queryByRole("button", { name: "Send answers" })).toBeNull();
    fireEvent.input(box, { target: { value: "Both" } });
    row.getByRole("button", { name: "Send answers" });
  });

  it("picking_the_last_single_choice_sends_the_answers", async () => {
    const view = renderChat({
      items: [
        makeItem("q", {
          type: "question",
          state: "pending",
          prompts: [
            { header: "Filter", question: "Where?", multi_select: false, options: [{ label: "Above", description: "" }] },
            {
              header: "Count",
              question: "Show a count?",
              multi_select: false,
              options: [
                { label: "Yes", description: "" },
                { label: "No", description: "" },
              ],
            },
          ],
        }),
      ],
    });
    await settle();
    const card = within(view.container.querySelector<HTMLElement>('[data-item-id="q"]')!);
    const answered = () => view.conn.calls.filter((c) => c.method === "thread.answer_question").map((c) => c.params);
    card.getByText("Question 1 of 2");
    card.getByText("Question 2 of 2");

    fireEvent.click(card.getByRole("button", { name: "Yes" }));
    await settle();
    expect(answered()).toEqual([]);

    fireEvent.click(card.getByRole("button", { name: "Above" }));
    await settle();
    expect(answered()).toEqual([{ thread_id: "chat-thread", item_id: "q", answers: [["Above"], ["Yes"]] }]);
    expect(card.queryByRole("button", { name: "Send answers" })).toBeNull();
  });

  it("a_card_with_a_several_choice_question_waits_for_send", async () => {
    const view = renderChat({
      items: [
        makeItem("q", {
          type: "question",
          state: "pending",
          prompts: [
            { header: "Filter", question: "Where?", multi_select: false, options: [{ label: "Above", description: "" }] },
            { header: "Labels", question: "Which?", multi_select: true, options: [{ label: "bug", description: "" }] },
          ],
        }),
      ],
    });
    await settle();
    const card = within(view.container.querySelector<HTMLElement>('[data-item-id="q"]')!);
    const answered = () => view.conn.calls.filter((c) => c.method === "thread.answer_question").map((c) => c.params);
    fireEvent.click(card.getByRole("button", { name: "bug" }));
    fireEvent.click(card.getByRole("button", { name: "Above" }));
    await settle();
    expect(answered()).toEqual([]);

    fireEvent.click(card.getByRole("button", { name: "Send answers" }));
    await settle();
    expect(answered()).toEqual([{ thread_id: "chat-thread", item_id: "q", answers: [["Above"], ["bug"]] }]);
  });

  it("enter_in_the_typed_answer_sends_once_every_question_has_one", async () => {
    const view = renderChat({
      items: [
        makeItem("q", {
          type: "question",
          state: "pending",
          prompts: [
            { header: "Filter", question: "Where?", multi_select: false, options: [{ label: "Above", description: "" }] },
            { header: "Labels", question: "Which?", multi_select: true, options: [{ label: "bug", description: "" }] },
          ],
        }),
      ],
    });
    await settle();
    const card = within(view.container.querySelector<HTMLElement>('[data-item-id="q"]')!);
    const [first, second] = card.getAllByRole("textbox", { name: "Your own answer" }) as HTMLTextAreaElement[];
    const answered = () => view.conn.calls.filter((c) => c.method === "thread.answer_question").map((c) => c.params);

    fireEvent.input(first!, { target: { value: "Over the list" } });
    expect(fireEvent.keyDown(first!, { key: "Enter" })).toBe(false);
    await settle();
    expect(answered()).toEqual([]);

    // Enter on an option is the option's own: it never sends.
    fireEvent.keyDown(card.getByRole("button", { name: "bug" }), { key: "Enter" });
    fireEvent.input(second!, { target: { value: "docs" } });
    expect(fireEvent.keyDown(second!, { key: "Enter", shiftKey: true })).toBe(true);
    await settle();
    expect(answered()).toEqual([]);

    fireEvent.keyDown(second!, { key: "Enter" });
    await settle();
    expect(answered()).toEqual([{ thread_id: "chat-thread", item_id: "q", answers: [["Over the list"], ["docs"]] }]);
  });

  it("an_answered_question_keeps_what_was_picked_and_typed", async () => {
    const long = "Put it above the list, and keep the panel one too for when the list is long. ".repeat(3).trim();
    const prompts = [
      {
        header: "Filter",
        question: "Where?",
        multi_select: false,
        options: [
          { label: "Above", description: "" },
          { label: "Panel", description: "" },
        ],
      },
      { header: "Labels", question: "Which?", multi_select: true, options: [{ label: "bug", description: "" }] },
    ];
    const question = (state: "pending" | "allowed", answers?: string[][]) =>
      makeItem("q", { type: "question", state, prompts, ...(answers === undefined ? {} : { answers }) });
    const view = renderChat({ items: [question("pending")] });
    await settle();
    const card = () => within(view.container.querySelector<HTMLElement>('[data-item-id="q"]')!);
    fireEvent.click(card().getByRole("button", { name: "Above" }));
    fireEvent.input(card().getAllByRole("textbox", { name: "Your own answer" })[1]!, { target: { value: long } });
    fireEvent.click(card().getByRole("button", { name: "bug" }));
    fireEvent.click(card().getByRole("button", { name: "Send answers" }));
    await settle();

    // Sent, before the core says so: the picks and the typed text stay, read only.
    const check = () => {
      expect(card().getByRole("button", { name: "Above" }).getAttribute("aria-pressed")).toBe("true");
      expect(card().getByRole("button", { name: "Panel" }).getAttribute("aria-pressed")).toBe("false");
      expect(card().getByRole("button", { name: "bug" }).getAttribute("aria-pressed")).toBe("true");
      expect(card().queryByRole("textbox")).toBeNull();
      expect(card().getByLabelText("Your own answer").textContent).toBe(long);
    };
    check();

    view.emit({ type: "upsert", item: question("allowed", [["Above"], ["bug", long]]) });
    await settle();
    check();
    card().getByText("Answered");
    cleanup();

    // Opened again later, from what the core kept.
    const reopened = renderChat({ items: [question("allowed", [["Panel"], [long]])] });
    await settle();
    const again = within(reopened.container.querySelector<HTMLElement>('[data-item-id="q"]')!);
    expect(again.getByRole("button", { name: "Panel" }).getAttribute("aria-pressed")).toBe("true");
    expect(again.getByRole("button", { name: "Above" }).getAttribute("aria-pressed")).toBe("false");
    expect(again.getByRole("button", { name: "bug" }).getAttribute("aria-pressed")).toBe("false");
    expect(again.getAllByLabelText("Your own answer").map((el) => el.textContent)).toEqual([long]);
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
        makeItem("q", {
          type: "question",
          state: "pending",
          prompts: [
            { header: "Filter", question: "Where?", multi_select: false, options: [{ label: "Above", description: "" }] },
          ],
        }),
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
    fireEvent.click(within(row("t")!).getByRole("button", { name: /Thinking/ }));
    const question = within(row("q")!);
    // Typed first: a pick on its own would send.
    fireEvent.input(question.getByRole("textbox", { name: "Your own answer" }), { target: { value: "and the panel" } });
    fireEvent.click(question.getByRole("button", { name: "Above" }));
    fireEvent.input(within(row("p")!).getByRole("textbox", { name: "Feedback" }), { target: { value: "Tests first" } });
    fireEvent.click(within(row("a")!).getByRole("button", { name: "Allow once" }));
    await settle();

    await scrollTo(100_000);
    expect(row("q")).toBeNull();
    await scrollTo(0);

    within(row("t")!).getByText("Reusing the gh wrapper");
    expect(within(row("q")!).getByRole("button", { name: "Above" }).getAttribute("aria-pressed")).toBe("true");
    expect((within(row("q")!).getByRole("textbox", { name: "Your own answer" }) as HTMLTextAreaElement).value).toBe(
      "and the panel",
    );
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
    fireEvent.click(row.querySelector(".fold-line")!);
    await settle();
    const head = row.querySelector<HTMLElement>(".diff-path")!;
    expect(head.textContent).toBe("test/ci/test_testflight.py");
    expect(head.getAttribute("title")).toBe(full);
  });
});

describe("runs of steps", () => {
  type Status = "running" | "done" | "pending";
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
    expect(run.textContent).toContain("Ran 2 commands, read 1 file, edited 1 file, started 1 agent, thought 1 time");
    expect(run.querySelectorAll(".run-icon")).toHaveLength(3);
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
    // Nothing has finished yet: the running step starts the line, and its kind already has an icon.
    expect(line(view, "t1")!.textContent).toContain("Running cargo build");
    expect(line(view, "t1")!.querySelectorAll(".run-icon")).toHaveLength(2);
    view.emit({ type: "upsert", item: makeItem("t1", { type: "thinking", text: "ok", streaming: false }) });
    view.emit({ type: "upsert", item: { ...command("c1", "running"), body: { ...command("c1", "running").body, status: "failed" } as never } });
    await settle();
    expect(line(view, "t1")!.textContent).toContain("Ran 1 command, thought 1 time, 1 failed");
  });

  it("revealing_an_item_inside_a_run_opens_the_run", async () => {
    const view = renderChat({
      items: [
        say("a", "Starting agents."),
        command("c1", "done"),
        makeItem("s1", { type: "subagent", label: "Map it", prompt: "map", status: "running", background: true }),
        command("c2", "done"),
        say("b", "Both are running."),
      ],
    });
    await settle();
    expect(view.container.querySelector('[data-item-id="s1"]')).toBeNull();
    view.store().reveal("s1");
    await settle();
    expect(line(view, "c1")!.getAttribute("aria-expanded")).toBe("true");
    expect(view.container.querySelector('.run-list [data-item-id="s1"]')).not.toBeNull();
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

  it("question_and_plan_answers_are_sent", async () => {
    const view = renderChat({
      items: [
        makeItem("q", {
          type: "question",
          state: "pending",
          prompts: [
            {
              header: "Filter",
              question: "Where?",
              multi_select: false,
              options: [
                { label: "Above", description: "" },
                { label: "Panel", description: "" },
              ],
            },
            {
              header: "Labels",
              question: "Which?",
              multi_select: true,
              options: [
                { label: "bug", description: "" },
                { label: "enhancement", description: "" },
              ],
            },
          ],
        }),
        makeItem("p", { type: "plan_proposal", state: "pending", markdown: "Do it" }),
      ],
    });
    await settle();
    const question = within(view.container.querySelector<HTMLElement>('[data-item-id="q"]')!);
    fireEvent.click(question.getByRole("button", { name: "Above" }));
    fireEvent.click(question.getByRole("button", { name: "bug" }));
    fireEvent.click(question.getByRole("button", { name: "enhancement" }));
    const free = question.getAllByRole("textbox", { name: "Your own answer" })[1]!;
    fireEvent.input(free, { target: { value: "docs" } });
    fireEvent.click(question.getByRole("button", { name: "Send answers" }));

    const plan = within(view.container.querySelector<HTMLElement>('[data-item-id="p"]')!);
    fireEvent.input(plan.getByRole("textbox", { name: "Feedback" }), { target: { value: "Add tests first" } });
    fireEvent.click(plan.getByRole("button", { name: "Keep planning" }));
    await settle();

    expect(view.conn.calls.filter((c) => c.method.startsWith("thread.answer_")).map((c) => [c.method, c.params])).toEqual([
      ["thread.answer_question", { thread_id: "chat-thread", item_id: "q", answers: [["Above"], ["bug", "enhancement", "docs"]] }],
      ["thread.answer_plan", { thread_id: "chat-thread", item_id: "p", approve: false, feedback: "Add tests first" }],
    ]);
  });

  it("a_failed_answer_says_so_in_place", async () => {
    const view = renderChat({
      items: [
        makeItem("a", { type: "approval", kind: "command", title: "Run it?", can_allow_for_session: false, state: "pending" }),
        makeItem("q", {
          type: "question",
          state: "pending",
          prompts: [{ header: "Filter", question: "Where?", multi_select: false, options: [{ label: "Above", description: "" }] }],
        }),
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
    fireEvent.click(card("q").getByRole("button", { name: "Above" }));
    fireEvent.click(card("p").getByRole("button", { name: "Approve" }));
    await settle();

    for (const id of ["a", "q", "p"]) card(id).getByText("That did not send. Try again.");
    card("a").getByRole("button", { name: "Allow once" });
    card("q").getByRole("button", { name: "Send answers" });
    card("p").getByRole("button", { name: "Approve" });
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

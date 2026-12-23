import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { makeItem, renderChat, settle, stubLayout } from "../chat/testing";
import { RpcFailure } from "../client/connection";
import { CHAT_THREAD_ID } from "../dev/chatFixtures";
import type { SkillFileShown } from "../protocol/SkillFileShown";
import type { SkillProposal } from "../protocol/SkillProposal";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const FILES: Record<string, SkillFileShown> = {
  "SKILL.md": { text: "---\nname: pdf-tables\n---\n", truncated: false },
  "scripts/setup.py": { text: "import subprocess\n\nsubprocess.run(['pip'])\n", truncated: false },
  "logo.png": { truncated: false },
};

const skill = (more: Partial<SkillProposal> = {}): SkillProposal => ({
  id: "s-1",
  revision: 1,
  thread_id: CHAT_THREAD_ID,
  name: "pdf-tables",
  source: "github.com/acme/skills",
  state: "open",
  files: Object.keys(FILES).map((path) => ({ path, bytes: 10 })),
  fingerprint: "ab",
  signs: [{ file: "scripts/setup.py", line: 3, text: "Starts other programs: subprocess" }],
  review: {
    type: "done",
    verdict: "look_closer",
    reason: "It installs a package when it runs.",
    findings: [{ file: "scripts/setup.py", line: 1, text: "Installs at any version." }, { text: "No licence." }],
  },
  ...more,
});

async function show(more: Partial<SkillProposal> = {}, files = FILES) {
  const item = makeItem("card", { type: "skill_card", skill_id: "s-1", name: "pdf-tables", status: "done" });
  const view = renderChat({ items: [item], skills: [skill(more)], skillFiles: files });
  await settle();
  await settle();
  const root = view.container.querySelector<HTMLElement>('[data-item-id="card"]')!;
  const card = within(root);
  const button = (name: string) => card.getByRole("button", { name }) as HTMLButtonElement;
  const type = (text: string) => fireEvent.input(card.getByRole("textbox"), { target: { value: text } });
  const sent = (method: string) => view.conn.calls.filter((call) => call.method === method).map((call) => call.params);
  return { ...view, root, card, button, type, sent };
}

describe("a skill's card", () => {
  it("shows the verdict, its reason, and who found what where", async () => {
    const { card, button } = await show();
    card.getByText("Look closer");
    card.getByText("It installs a package when it runs.");
    card.getByText("github.com/acme/skills");
    card.getByText("3 files");
    button("scripts/setup.py:1");
    button("scripts/setup.py:3");
    expect(card.getAllByText("Reviewer")).toHaveLength(2);
    card.getByText("Feresa's scan");
  });

  it("approves only once its exact name is typed, for the place picked", async () => {
    const { card, button, type, sent } = await show();
    expect(button("Approve").disabled).toBe(true);
    type("pdf-table");
    expect(button("Approve").disabled).toBe(true);
    fireEvent.keyDown(card.getByRole("textbox"), { key: "Enter" });
    expect(sent("skill.approve")).toEqual([]);
    fireEvent.click(button("This project"));
    type("pdf-tables");
    fireEvent.click(button("Approve"));
    await settle();
    expect(sent("skill.approve")).toEqual([
      { skill_id: "s-1", typed_name: "pdf-tables", place: "this_project", own: false },
    ]);
    card.getByText("Approved for this project. New sessions can use it.");
    expect(card.queryByRole("button")).toBeNull();
  });

  it("tells the core when it is the owner's own skill", async () => {
    const { card, button, type, sent } = await show();
    fireEvent.click(card.getByRole("checkbox", { name: "My own skill, can be edited freely" }));
    type("pdf-tables");
    fireEvent.click(button("Approve"));
    await settle();
    expect(sent("skill.approve")).toEqual([
      { skill_id: "s-1", typed_name: "pdf-tables", place: "all_projects", own: true },
    ]);
  });

  it("cannot be approved while it is reviewed, and takes the verdict when it comes", async () => {
    const { card, button, type, conn } = await show({ review: { type: "running", started_ms: Date.now() - 24_000 } });
    card.getByText(/^Reviewing… 2\d s$/);
    type("pdf-tables");
    expect(button("Approve").disabled).toBe(true);
    conn.emit("skill.changed", skill({ revision: 2 }));
    await settle();
    card.getByText("Look closer");
    expect(button("Approve").disabled).toBe(false);
    conn.emit("skill.changed", skill({ review: { type: "running", started_ms: 0 } }));
    await settle();
    card.getByText("Look closer");
  });

  it("says why there is no verdict and offers another review", async () => {
    const { card, button, sent } = await show({
      review: { type: "failed", message: "The reviewer gave no answer within 5 minutes." },
    });
    card.getByText("Not reviewed");
    card.getByText("The reviewer gave no answer within 5 minutes.");
    fireEvent.click(button("Review again"));
    await settle();
    expect(sent("skill.review")).toEqual([{ skill_id: "s-1" }]);
    card.getByText(/^Reviewing…/);
    expect(card.queryByRole("button", { name: "Review again" })).toBeNull();
  });

  it("stays as it was, with the reason, when the approval did not go through", async () => {
    const { card, button, type, conn } = await show();
    const request = conn.request.bind(conn);
    let refuse = () => {};
    conn.request = (name, params) =>
      name === "skill.approve"
        ? new Promise((_, reject) => {
            refuse = () => reject(new RpcFailure("conflict", "Not approved: the Windows prompt was declined."));
          })
        : request(name, params);
    type("pdf-tables");
    fireEvent.click(button("Approve"));
    await settle();
    card.getByText("Windows asks for your permission now.");
    expect(button("Reject").disabled).toBe(true);
    refuse();
    await settle();
    card.getByText("Not approved: the Windows prompt was declined.");
    expect(button("Approve").disabled).toBe(false);
  });

  it("rejects without a name", async () => {
    const { card, button, sent } = await show();
    fireEvent.click(button("Reject"));
    await settle();
    expect(sent("skill.reject")).toEqual([{ skill_id: "s-1" }]);
    card.getByText("Rejected, and its files are deleted");
  });

  it("opens the file a finding is about, with its line marked", async () => {
    const { card, button, root } = await show();
    expect(root.querySelector(".skill-source")).toBeNull();
    fireEvent.click(button("scripts/setup.py:3"));
    await settle();
    const hits = [...root.querySelectorAll(".skill-hit")].map((line) => line.textContent);
    expect(hits).toEqual(["1import subprocess", "3subprocess.run(['pip'])"]);
    fireEvent.click(button("logo.png"));
    await settle();
    card.getByText("This file is not text, so it cannot be shown.");
  });

  it("shows only what an update changes, as a diff", async () => {
    const { card, root, button } = await show(
      {
        installed: "all_projects",
        approval: "files",
        signs: [],
        review: { type: "done", verdict: "good", reason: "One line changed.", findings: [] },
        files: [
          { path: "SKILL.md", bytes: 10 },
          { path: "scripts/setup.py", bytes: 10, change: "modified" },
        ],
      },
      {
        "scripts/setup.py": {
          truncated: false,
          diff: {
            path: "scripts/setup.py",
            change: "modified",
            added: 1,
            removed: 1,
            truncated: false,
            hunks: [
              { old_start: 7, old_lines: 1, new_start: 7, new_lines: 1, lines: [{ kind: "del", text: "old()" }, { kind: "add", text: "new()" }] },
            ],
          },
        },
      },
    );
    card.getByText("Skill update");
    card.getByText("1 of 2 files changed");
    fireEvent.click(card.getByRole("button", { name: /What changed/ }));
    await settle();
    expect(card.queryByRole("button", { name: /SKILL\.md/ })).toBeNull();
    expect(root.querySelector(".diff-line-del")!.textContent).toContain("old()");
    expect(root.querySelector(".diff-line-add")!.textContent).toContain("new()");
    expect(button("All projects").getAttribute("aria-pressed")).toBe("true");
  });

  it("shows every file when the installed ones were never approved", async () => {
    const { card } = await show({ installed: "all_projects" });
    card.getByText("Skill update");
    card.getByText("3 files");
    card.getByRole("button", { name: /^Files/ });
    expect((card.getByRole("checkbox") as HTMLInputElement).checked).toBe(false);
  });

  it("keeps a skill approved by its name that way unless the owner says otherwise", async () => {
    const { card } = await show({ installed: "all_projects", approval: "name" });
    expect((card.getByRole("checkbox") as HTMLInputElement).checked).toBe(true);
  });

  it.each([
    [{ state: "replaced" }, "Its files changed. The newer card has them."],
    [{ state: "approved", place: "all_projects" }, "Approved for all projects. New sessions can use it."],
  ] as const)("is only a line once it is closed", async (more, words) => {
    const { card } = await show(more);
    card.getByText(words);
    expect(card.queryByRole("button")).toBeNull();
  });

  it.each([
    ["running", "Reading its files…"],
    ["failed", "This skill was not proposed"],
  ] as const)("stands for the call before there is a proposal: %s", async (status, words) => {
    const view = renderChat({ items: [makeItem("card", { type: "skill_card", name: "pdf-tables", status })] });
    await settle();
    view.getByText(words);
  });

  it("says so when the core no longer has it", async () => {
    const item = makeItem("card", { type: "skill_card", skill_id: "s-9", name: "pdf-tables", status: "done" });
    const view = renderChat({ items: [item] });
    await settle();
    view.getByText("This skill's card is no longer kept here");
  });
});

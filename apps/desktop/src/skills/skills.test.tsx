import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { makeItem, renderChat, settle, stubLayout } from "../chat/testing";
import { RpcFailure } from "../client/connection";
import { FAKE_PIN } from "../client/fake";
import { CHAT_THREAD_ID } from "../dev/chatFixtures";
import type { SkillFileShown } from "../protocol/SkillFileShown";
import type { SkillLockState } from "../protocol/SkillLockState";
import type { SkillProposal } from "../protocol/SkillProposal";
import { skillsOf } from "./skillsStore";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

/** What the card shows of the skill, which goes with the approval. */
const SHOWN = { name: "pdf-tables", fingerprint: "ab" };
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

type Chat = NonNullable<Parameters<typeof renderChat>[0]>;

async function show(more: Partial<SkillProposal> = {}, files = FILES, chat: Chat = {}) {
  const item = makeItem("card", { type: "skill_card", skill_id: "s-1", name: "pdf-tables", status: "done" });
  const view = renderChat({ items: [item], skills: [skill(more)], skillFiles: files, skillLock: "pin", ...chat });
  await settle();
  await settle();
  const root = view.container.querySelector<HTMLElement>('[data-item-id="card"]')!;
  const card = within(root);
  const button = (name: string) => card.getByRole("button", { name }) as HTMLButtonElement;
  const pin = () => card.getByPlaceholderText<HTMLInputElement>("PIN");
  const type = (text: string) => fireEvent.input(pin(), { target: { value: text } });
  const sent = (method: string) => view.conn.calls.filter((call) => call.method === method).map((call) => call.params);
  return { ...view, root, card, button, pin, type, sent };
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

  it("approves with the PIN, for the place picked", async () => {
    const { card, button, pin, type, sent } = await show();
    expect(pin().type).toBe("password");
    expect(pin().autocomplete).toBe("off");
    expect(button("Approve").disabled).toBe(true);
    fireEvent.keyDown(pin(), { key: "Enter" });
    expect(sent("skill.approve")).toEqual([]);
    fireEvent.click(button("This project"));
    type(FAKE_PIN);
    fireEvent.keyDown(pin(), { key: "Enter" });
    await settle();
    expect(sent("skill.approve")).toEqual([{ skill_id: "s-1", ...SHOWN, pin: FAKE_PIN, place: "this_project", own: false }]);
    card.getByText("Approved for this project. New sessions can use it.");
    expect(card.queryByRole("button")).toBeNull();
  });

  it("approves with the button alone where the owner set that", async () => {
    const { card, button, sent } = await show({}, FILES, { skillLock: "button" });
    expect(card.queryByPlaceholderText("PIN")).toBeNull();
    fireEvent.click(button("Approve"));
    await settle();
    expect(sent("skill.approve")).toEqual([{ skill_id: "s-1", ...SHOWN, place: "all_projects", own: false }]);
    card.getByText("Approved for all projects. New sessions can use it.");
  });

  it("forgets a wrong PIN, says what the core says, and reads the lock again", async () => {
    const { card, button, pin, type, sent } = await show();
    type("135791");
    pin().focus();
    const before = sent("skill.lock").length;
    fireEvent.click(button("Approve"));
    await settle();
    card.getByText("That is not your PIN. You have 2 more tries.");
    expect(pin().value).toBe("");
    expect(document.activeElement).toBe(pin());
    expect(button("Approve").disabled).toBe(true);
    expect(sent("skill.lock")).toHaveLength(before + 1);
  });

  it("offers to set approving up first, and takes what was set at once", async () => {
    const onSettings = vi.fn();
    const { card, button, pin, conn, sent } = await show({}, FILES, { skillLock: "unset", onSettings });
    expect(card.queryByRole("button", { name: "Approve" })).toBeNull();
    expect(card.queryByPlaceholderText("PIN")).toBeNull();
    fireEvent.click(button("Set up approving…"));
    expect(onSettings).toHaveBeenCalledExactlyOnceWith("skills");
    await skillsOf(conn).setLock({ proof: "button", reset: false });
    expect(button("Approve").disabled).toBe(false);
    await skillsOf(conn).setLock({ proof: "pin", pin: "abcdef", reset: false });
    expect(pin().value).toBe("");
    expect(sent("skill.lock")).toHaveLength(1);
  });

  it("keeps the newest of two answers about the lock", async () => {
    const { button, conn, card } = await show({}, FILES, { skillLock: "button" });
    const request = conn.request.bind(conn);
    let answer = (_: SkillLockState) => {};
    conn.request = ((name, params) =>
      name === "skill.lock" ? new Promise((resolve) => (answer = resolve as typeof answer)) : request(name, params)) as typeof request;
    void skillsOf(conn).readLock();
    await skillsOf(conn).setLock({ proof: "pin", pin: "abcdef", reset: false });
    answer({ here: true, proof: "button" });
    await settle();
    card.getByPlaceholderText("PIN");
    expect(button("Approve").disabled).toBe(true);
  });

  it("says why nothing can be approved where the lock cannot be read", async () => {
    const onSettings = vi.fn();
    const { card, conn } = await show({ state: "replaced" }, FILES, { onSettings });
    const request = conn.request.bind(conn);
    conn.request = (name, params) =>
      name === "skill.lock" ? Promise.reject(new RpcFailure("bad_request", "Only the window on that device can do this.")) : request(name, params);
    conn.emit("skill.changed", skill({ revision: 2 }));
    await settle();
    await settle();
    card.getByText("Only the window on that device can do this.");
    card.getByRole("button", { name: "Reject" });
    expect(card.queryByRole("button", { name: /Approve|approving/ })).toBeNull();
    expect(card.queryByPlaceholderText("PIN")).toBeNull();
  });

  it("offers nothing to approve with on a PC without a skill lock", async () => {
    const { card } = await show({}, FILES, { skillLock: "absent" });
    card.getByText("This PC has no skill lock, so no skill can be approved here.");
    expect(card.queryByRole("button", { name: /Approve|approving/ })).toBeNull();
  });

  it("tells the core when it is the owner's own skill", async () => {
    const { card, button, type, sent } = await show();
    fireEvent.click(card.getByRole("checkbox", { name: "My own skill, can be edited freely" }));
    type(FAKE_PIN);
    fireEvent.click(button("Approve"));
    await settle();
    expect(sent("skill.approve")).toEqual([{ skill_id: "s-1", ...SHOWN, pin: FAKE_PIN, place: "all_projects", own: true }]);
  });

  it("cannot be approved while it is reviewed, and takes the verdict when it comes", async () => {
    const { card, button, type, conn } = await show({ review: { type: "running", started_ms: Date.now() - 24_000 } });
    card.getByText(/^Reviewing… 2\d s$/);
    type(FAKE_PIN);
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
    const { card, button, pin, type, conn } = await show();
    const request = conn.request.bind(conn);
    let refuse = () => {};
    conn.request = (name, params) =>
      name === "skill.approve"
        ? new Promise((_, reject) => {
            refuse = () => reject(new RpcFailure("conflict", "Not approved: the skill lock did not answer."));
          })
        : request(name, params);
    type(FAKE_PIN);
    fireEvent.click(button("Approve"));
    await settle();
    button("Approving…");
    expect(pin().readOnly).toBe(true);
    expect(button("Reject").disabled).toBe(true);
    refuse();
    await settle();
    card.getByText("Not approved: the skill lock did not answer.");
    type(FAKE_PIN);
    expect(button("Approve").disabled).toBe(false);
  });

  it("rejects without a PIN", async () => {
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

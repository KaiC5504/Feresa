import { cleanup, fireEvent, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { CHAT_SESSION_ID } from "../../dev/chatFixtures";
import type { DraftsEnv } from "../../drafts/context";
import type { Session } from "../../protocol/Session";
import type { StepStatus } from "../../protocol/StepStatus";
import { makeItem, renderChat, settle, stubLayout } from "../testing";

beforeAll(stubLayout);
afterEach(cleanup);

const FACTS = ["All work is committed and merged into main", "2 extra worktrees removed, 9.1 GB freed"];

const ISSUE = { kind: "issue", number: 118, title: "Filter by label", url: "" };

const report = (id: string, status: StepStatus, facts = status === "done" ? FACTS : []) =>
  makeItem(id, { type: "safe_to_remove", summary: "Added the PC load readout.", facts, status });

async function show(items: ReturnType<typeof report>[], safe = true) {
  const [marked, setMarked] = createSignal(safe);
  const askDelete = vi.fn();
  const drafts = {
    repoOf: () => undefined,
    openIssue: () => {},
    sessions: () => [{ id: CHAT_SESSION_ID, title: "PC load", safe_to_remove: marked(), issue: ISSUE } as unknown as Session],
    leftover: () => false,
    startingIn: () => false,
    showSession: () => {},
    askDelete,
  } satisfies DraftsEnv;
  const view = renderChat({ items, drafts });
  await settle();
  const row = (id: string) => within(view.container.querySelector<HTMLElement>(`[data-item-id="${id}"]`)!);
  return { row, askDelete, setMarked };
}

describe("the card of a session that is safe to remove", () => {
  it("shows what was checked, and its button asks before anything is deleted", async () => {
    const { row, askDelete } = await show([report("r", "done")]);
    const card = row("r");
    card.getByText("Safe to remove this session");
    card.getByText("Added the PC load readout.");
    expect(card.getAllByRole("listitem").map((fact) => fact.textContent)).toEqual(FACTS);
    fireEvent.click(card.getByRole("button", { name: "Delete session" }));
    expect(askDelete.mock.calls).toEqual([[CHAT_SESSION_ID]]);
  });

  it("goes grey with no button once the session works again", async () => {
    const { row, setMarked } = await show([report("r", "done")]);
    setMarked(false);
    const card = row("r");
    card.getByText("Changed since this check");
    expect(card.queryByRole("button")).toBeNull();
    expect(card.queryByRole("listitem")).toBeNull();
    expect(card.queryByText(/Safe to remove/)).toBeNull();
  });

  it("names the folders still here, each with its own button", async () => {
    const here = { ...report("r", "done") };
    here.body = { ...here.body, still_here: ["D:\\r\\owners"] } as typeof here.body;
    const { row, setMarked } = await show([here]);
    const card = row("r");
    card.getByText("Still here, not known to be this session's:");
    card.getByText("D:\\r\\owners");
    setMarked(false);
    expect(card.queryByText("D:\\r\\owners")).toBeNull();
  });

  it("tells what each issue got and how to test it, also once the session works again", async () => {
    const told = report("r", "done");
    told.body = {
      ...told.body,
      completed: [{ issue: 118, done: ["A Labels button", "The pick is remembered"] }],
      how_to_test: ["Open GitHub and press Labels."],
    } as typeof told.body;
    const { row, setMarked } = await show([told]);
    const card = row("r");
    const said = ["A Labels button", "The pick is remembered", "Open GitHub and press Labels."];
    const listed = () => card.getAllByRole("listitem").map((line) => line.textContent);
    card.getByText("#118");
    card.getByText("Filter by label");
    expect(listed()).toEqual([...said, ...FACTS]);
    setMarked(false);
    expect(listed()).toEqual(said);
  });

  it("tells it for a session without an issue too, under its summary", async () => {
    const told = report("r", "done");
    told.body = { ...told.body, completed: [{ done: ["The readout is smaller"] }], how_to_test: [] } as typeof told.body;
    const card = (await show([told])).row("r");
    card.getByText("Added the PC load readout.");
    card.getByRole("heading", { name: "Completed" });
    expect(card.getAllByRole("listitem").map((line) => line.textContent)).toEqual(["The readout is smaller", ...FACTS]);
    expect(card.queryByRole("heading", { name: "How to test it" })).toBeNull();
  });

  it("is only the last one when the session was checked twice", async () => {
    const { row } = await show([report("first", "done"), report("second", "done")]);
    row("first").getByText("Changed since this check");
    row("second").getByRole("button", { name: "Delete session" });
  });

  it("shows no card while it checks, nor when something is left", async () => {
    const { row } = await show([report("now", "running"), report("left", "failed")]);
    row("now").getByText("Checking whether this session can go…");
    row("left").getByText("Not safe to remove yet");
    for (const id of ["now", "left"]) expect(row(id).queryByRole("button")).toBeNull();
  });
});

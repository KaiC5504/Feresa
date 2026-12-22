import { cleanup, fireEvent, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { RpcFailure } from "../../client/connection";
import { CHAT_THREAD_ID } from "../../dev/chatFixtures";
import type { FolderCheck } from "../../protocol/FolderCheck";
import type { StepStatus } from "../../protocol/StepStatus";
import { makeItem, renderChat, settle, stubLayout } from "../testing";

beforeAll(stubLayout);
afterEach(cleanup);

const folder = (name: string, more: Partial<FolderCheck> = {}): FolderCheck => ({
  path: `D:\\r\\${name}`,
  whose: "A worktree of app",
  gone: false,
  uncommitted: 0,
  unbranched: 0,
  ...more,
});

const CORE = folder("x-core");
const SHELL = folder("x-shell", { uncommitted: 2, unbranched: 1 });
const THEIRS = folder("issue-41", { whose: "", stays: "another session works in it" });

const ask = (folders: FolderCheck[], status: StepStatus = "done") =>
  makeItem("ask", { type: "delete_ask", folders: folders.map((one) => one.path), status });

async function show(folders: FolderCheck[]) {
  const view = renderChat({ items: [ask(folders)], folders, folderSizes: [{ path: CORE.path, bytes: 671_088_640 }] });
  await settle();
  await settle();
  const card = within(view.container.querySelector<HTMLElement>('[data-item-id="ask"]')!);
  const row = (one: FolderCheck) => within(card.getByText(one.path).closest("li")!);
  return { ...view, card, row };
}

describe("the card that asks to delete folders", () => {
  it("tells what each holds, and offers no button for one that stays", async () => {
    const { card, row } = await show([CORE, SHELL, THEIRS]);
    card.getByText("Claude asks to delete 3 folders");
    row(CORE).getByText("640 MB");
    row(CORE).getByRole("button", { name: "Delete: x-core" });
    row(SHELL).getByText("2 files not committed, 1 commit found nowhere else");
    row(SHELL).getByRole("button", { name: "Delete anyway: x-shell" });
    row(THEIRS).getByText("another session works in it");
    row(THEIRS).getByText("Stays");
    expect(row(THEIRS).queryByRole("button")).toBeNull();
  });

  it("names what git ignores in a project", async () => {
    const few = folder("few", { ignored: [".env"] });
    const many = folder("many", { ignored: [".env", "data.db", "dist/", "node_modules/", "target/"] });
    const { row } = await show([few, many]);
    row(few).getByText("Git ignores .env: deleted too");
    row(many).getByText("Git ignores .env, data.db, dist/ and 2 more: deleted too");
  });

  it("deletes only the folder whose button is clicked, agreeing to what was shown", async () => {
    const { conn, row } = await show([CORE, SHELL]);
    const deletes = () => conn.calls.filter((call) => call.method === "folder.delete");
    expect(deletes()).toEqual([]);
    fireEvent.click(row(CORE).getByRole("button"));
    await settle();
    row(CORE).getByText("Deleted, 640 MB freed");
    row(SHELL).getByRole("button", { name: "Delete anyway: x-shell" });
    expect(deletes().map((call) => call.params)).toEqual([
      { thread_id: CHAT_THREAD_ID, folder: CORE.path, agreed: "check-folders" },
    ]);
  });

  it("says why one could not go, and looks at it again before the next click", async () => {
    const { conn, row } = await show([CORE]);
    const request = conn.request.bind(conn);
    conn.request = async (name, params) => {
      if (name === "folder.delete") throw new RpcFailure("conflict", "A program works in it.");
      return request(name, params);
    };
    fireEvent.click(row(CORE).getByRole("button"));
    await settle();
    row(CORE).getByText("A program works in it.");
    expect((row(CORE).getByRole("button") as HTMLButtonElement).disabled).toBe(true);
    await waitFor(() => expect((row(CORE).getByRole("button") as HTMLButtonElement).disabled).toBe(false));
    expect(conn.calls.filter((call) => call.method === "folder.check")).toHaveLength(2);
  });

  it.each([
    ["running", "Looking at the folders to delete…"],
    ["failed", "No folder to delete was shown"],
  ] as const)("shows a line and no card when it is %s", async (status, text) => {
    const view = renderChat({ items: [ask([], status)] });
    await settle();
    view.getByText(text);
    expect(view.queryByText(/Claude asks to delete/)).toBeNull();
  });
});

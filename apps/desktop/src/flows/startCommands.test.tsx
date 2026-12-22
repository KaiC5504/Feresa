import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { App } from "../App";
import { rememberCommands } from "../chat/metaCache";
import { stubLayout } from "../chat/testing";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { SlashCommand } from "../protocol/SlashCommand";

const commands: SlashCommand[] = [
  { name: "compact", description: "Shorten the conversation" },
  { name: "review", description: "Review the changes (user)" },
  { name: "ship", description: "Ship a Feresa change (project)" },
];

beforeEach(() => {
  localStorage.clear();
  stubLayout();
});
afterEach(cleanup);

/** The app on a chat of Feresa's whose Claude has reported `reported`. */
async function openApp(reported: SlashCommand[]) {
  const seed = structuredClone(fixtures);
  const session = seed.sessions.find((s) => s.project_id === "feresa" && !s.archived)!;
  const threadId = `${session.id}-claude`;
  seed.snapshots[threadId]!.meta.slash_commands = reported;
  localStorage.setItem("feresa.session", session.id);
  const conn = createFakeConnection(seed);
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App />
    </ConnectionContext.Provider>
  ));
  await waitFor(() =>
    expect(conn.calls).toContainEqual({ method: "thread.open", params: expect.objectContaining({ thread_id: threadId }) }),
  );
  await new Promise((resolve) => setTimeout(resolve, 0));

  /** What the picker shows for `text` typed on the project's start page. */
  async function typed(project: string, text: string) {
    fireEvent.click(view.getByRole("button", { name: `New session in ${project}` }));
    const page = within(await view.findByRole("region", { name: "New session" }));
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: text } });
    const list = within(page.getByRole("listbox", { name: "Commands" }));
    const names = list.queryAllByRole("option").map((o) => o.querySelector(".popover-item-label")!.textContent);
    return { names, list };
  }
  /** Claude reports its commands in the open chat. */
  async function report(slash_commands: SlashCommand[]) {
    const meta = { ...seed.snapshots[threadId]!.meta, slash_commands };
    conn.emit("thread.event", { thread_id: threadId, seq: 1, event: { type: "meta", meta } });
    await new Promise((resolve) => requestAnimationFrame(resolve));
  }
  return { typed, report };
}

describe("commands on the start page", () => {
  it("are_the_ones_the_projects_chats_have_and_narrow_as_typed", async () => {
    const { typed } = await openApp(commands);
    expect((await typed("Feresa", "/")).names).toEqual(["/compact", "/review", "/ship"]);
    expect((await typed("Feresa", "/sh")).names).toEqual(["/ship"]);
    const none = await typed("Feresa", "/zzz");
    expect(none.names).toEqual([]);
    none.list.getByText("No commands match.");
  });

  it("leave_out_another_projects_own_ones", async () => {
    const { typed } = await openApp(commands);
    expect((await typed("Lockbox", "/")).names).toEqual(["/compact", "/review"]);
  });

  it("stay_the_newest_when_an_older_chat_is_opened_until_its_claude_reports", async () => {
    const deploy = { name: "deploy", description: "Deploy the site (project)" };
    rememberCommands("feresa", [...commands, deploy], Date.now());
    const { typed, report } = await openApp(commands);
    expect((await typed("Feresa", "/")).names).toEqual(["/compact", "/review", "/ship", "/deploy"]);

    // The first closes the picker, the second the page.
    for (let i = 0; i < 2; i++) fireEvent.keyDown(document.querySelector(".start-page textarea")!, { key: "Escape" });
    await new Promise((resolve) => setTimeout(resolve, 0));
    await report([deploy]);
    expect((await typed("Feresa", "/")).names).toEqual(["/deploy"]);
  });

  it("say_when_they_will_show_if_no_chat_has_reported_any", async () => {
    const { typed } = await openApp([]);
    const { names, list } = await typed("Feresa", "/");
    expect(names).toEqual([]);
    list.getByText("Commands appear once Claude starts.");
  });
});

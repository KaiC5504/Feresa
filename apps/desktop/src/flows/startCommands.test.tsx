import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { App } from "../App";
import { stubLayout } from "../chat/testing";
import { ConnectionContext, RpcFailure } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";

const compact = { name: "compact", description: "Shorten the conversation" };
const review = { name: "review", description: "Review the changes (user)" };
const ship = { name: "ship", description: "Ship a Feresa change (project)" };

beforeEach(() => {
  localStorage.clear();
  stubLayout();
});
afterEach(cleanup);

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

async function openApp(prepare: (conn: FakeConnection) => void = () => {}) {
  const commands = { feresa: [compact, review, ship], lockbox: [compact, review] };
  const conn = createFakeConnection({ ...structuredClone(fixtures), commands });
  prepare(conn);
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <App />
    </ConnectionContext.Provider>
  ));
  await settle();

  /** What the picker shows for `text` typed on the project's start page. */
  async function typed(project: string, text: string) {
    fireEvent.click(view.getByRole("button", { name: `New session in ${project}` }));
    await settle();
    const page = within(view.getByRole("region", { name: "New session" }));
    fireEvent.input(page.getByRole("textbox", { name: "Message" }), { target: { value: text } });
    const list = within(page.getByRole("listbox", { name: "Commands" }));
    const names = list.queryAllByRole("option").map((o) => o.querySelector(".popover-item-label")!.textContent);
    return { names, list };
  }
  return typed;
}

describe("commands on the start page", () => {
  it("are_the_projects_and_narrow_as_typed", async () => {
    const typed = await openApp();
    expect((await typed("Feresa", "/")).names).toEqual(["/compact", "/review", "/ship"]);
    expect((await typed("Feresa", "/sh")).names).toEqual(["/ship"]);
    const none = await typed("Feresa", "/zzz");
    expect(none.names).toEqual([]);
    none.list.getByText("No commands match.");
    expect((await typed("Lockbox", "/")).names).toEqual(["/compact", "/review"]);
  });

  it("say_the_same_when_an_older_core_does_not_know_the_request", async () => {
    const typed = await openApp((conn) => {
      const request = conn.request.bind(conn);
      conn.request = async (method, params) => {
        if (method === "project.commands") throw new RpcFailure("bad_request", "Unknown method project.commands.");
        return request(method, params);
      };
    });
    (await typed("Feresa", "/")).list.getByText("Commands appear once Claude starts.");
  });

  it("say_when_they_will_show_if_none_are_known", async () => {
    const typed = await openApp();
    const { names, list } = await typed("CanvasAlert", "/");
    expect(names).toEqual([]);
    list.getByText("Commands appear once Claude starts.");
  });
});

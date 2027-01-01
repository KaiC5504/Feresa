import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { settle, stubLayout } from "../chat/testing";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import { called, open } from "../devices/testing";
import type { AfterMerge } from "../protocol/AfterMerge";
import type { Landing } from "../protocol/Landing";
import { AfterMergeCard } from "./AfterMergeCard";

beforeAll(stubLayout);
beforeEach(() => localStorage.clear());
afterEach(cleanup);

const landing = (over: Partial<Landing> = {}): Landing => ({ session_id: "toast", pull: 521, done: 18, total: 23, ...over });
const bar = () => document.querySelector<HTMLElement>(".landing");

describe("the bar of a pull request that merges by itself", () => {
  it("shows in its own session's chat alone", async () => {
    await open({ landings: [landing()] });
    expect(bar()?.textContent).toContain("Merges #521 when checks pass");
    cleanup();
    await open({ landings: [landing({ session_id: "resume" })] });
    expect(document.querySelector(".composer")).not.toBeNull();
    expect(bar()).toBeNull();
  });

  it("counts the checks once GitHub lists them", async () => {
    const { conn } = await open();
    expect(bar()).toBeNull();
    conn.emit("landing.changed", { session_id: "toast", now: landing({ done: 0, total: 0 }) });
    await settle();
    expect(bar()!.textContent).toContain("Waiting for the checks to start");
    expect(bar()!.querySelector(".landing-track")).toBeNull();
    conn.emit("landing.changed", { session_id: "toast", now: landing() });
    await settle();
    expect(bar()!.querySelector(".landing-count")!.textContent).toBe("18 of 23");
    expect(bar()!.querySelector<HTMLElement>(".landing-track i")!.style.transform).toMatch(/^scaleX\(0\.7826/);
  });

  it("goes once it is merged", async () => {
    const { conn } = await open({ landings: [landing()] });
    conn.emit("landing.changed", { session_id: "toast" });
    await settle();
    expect(document.querySelector(".landing-fold")!.classList.contains("landing-gone")).toBe(true);
    await waitFor(() => expect(bar()).toBeNull());
  });

  it("says why GitHub cannot be asked, until it can", async () => {
    const trouble = "gh is signed out. Run gh auth login.";
    const { conn } = await open({ landings: [landing({ trouble })] });
    expect(within(bar()!).getByRole("status").textContent).toBe(`Can’t merge yet: ${trouble}`);
    conn.emit("landing.changed", { session_id: "toast", now: landing() });
    await settle();
    expect(within(bar()!).queryByRole("status")).toBeNull();
  });

  it("shows the command that runs after the merge, and stops it", async () => {
    const { conn } = await open({ landings: [landing({ after: "due", done: 0, total: 0 })] });
    expect(bar()!.querySelector("strong")!.textContent).toBe("#521 is merged");
    expect(bar()!.textContent).toContain("The command that follows runs soon");
    expect(within(bar()!).queryByRole("button")).toBeNull();
    conn.emit("landing.changed", { session_id: "toast", now: landing({ after: "runs", done: 0, total: 0 }) });
    await settle();
    expect(bar()!.textContent).toContain("Running the command that follows");
    fireEvent.click(within(bar()!).getByRole("button", { name: "Stop" }));
    await settle();
    expect(called(conn, "landing.stop").map((c) => c.params)).toEqual([{ session_id: "toast" }]);
    expect(called(conn, "landing.cancel")).toEqual([]);
    await waitFor(() => expect(bar()).toBeNull());
  });

  it("shows the iPhone app's install, and what it waits for until that is stopped", async () => {
    const { conn } = await open({ landings: [landing({ after: "installs", done: 0, total: 0 })] });
    expect(bar()!.textContent).toContain("Installing the iPhone app");
    expect(within(bar()!).queryByRole("status")).toBeNull();
    within(bar()!).getByRole("button", { name: "Stop" });
    const needs = "Unlock the iPhone and keep it on the Mac's Wi-Fi";
    conn.emit("landing.changed", { session_id: "toast", now: landing({ after: "away", needs, done: 0, total: 0 }) });
    await settle();
    expect(bar()!.textContent).toContain("The app waits for the iPhone");
    const said = within(bar()!).getByRole("status");
    within(said).getByText(needs);
    within(said).getByText("Feresa tries again by itself.");
    fireEvent.click(within(bar()!).getByRole("button", { name: "Stop" }));
    await settle();
    expect(called(conn, "landing.stop").map((c) => c.params)).toEqual([{ session_id: "toast" }]);
    await waitFor(() => expect(bar()).toBeNull());
  });

  it("is called off with Cancel, and says when that failed", async () => {
    const { conn } = await open({ landings: [landing()] });
    const cancel = () => within(bar()!).getByRole("button", { name: "Cancel" }) as HTMLButtonElement;
    const request = conn.request;
    conn.request = (() => Promise.reject(new Error("The core is busy."))) as typeof conn.request;
    fireEvent.click(cancel());
    expect(cancel().disabled).toBe(true);
    await settle();
    expect(within(bar()!).getByRole("alert").textContent).toContain("The core is busy.");
    expect(cancel().disabled).toBe(false);
    conn.request = request;
    fireEvent.click(cancel());
    await settle();
    expect(called(conn, "landing.cancel").map((c) => c.params)).toEqual([{ session_id: "toast" }]);
    await waitFor(() => expect(bar()).toBeNull());
  });
});

describe("the card of a command after a merge", () => {
  const suggestion: AfterMerge = {
    id: "a-1",
    revision: 1,
    thread_id: "toast-claude",
    project_id: "feresa",
    project: "Feresa",
    command: "pwsh tools/stage.ps1 -AfterCI",
    why: "The script was renamed.",
    before: "pwsh tools/update.ps1 -AfterCI",
    state: "open",
  };

  async function show(over: Partial<AfterMerge> = {}) {
    const conn = createFakeConnection({ ...fixtures, afterMerges: [{ ...suggestion, ...over }] });
    const view = render(() => (
      <ConnectionContext.Provider value={conn}>
        <AfterMergeCard
          suggestionId="a-1"
          command={suggestion.command}
          status="done"
          keep={(_key, initial) => {
            const [get, set] = createSignal(initial);
            return [get, set];
          }}
        />
      </ConnectionContext.Provider>
    ));
    await settle();
    return { conn, view };
  }
  const settings = (conn: ReturnType<typeof createFakeConnection>) => conn.request("project.start_settings", { project_id: "feresa" });

  it("says what would run and what runs until then, and is approved there", async () => {
    const { conn, view } = await show();
    const card = within(view.getByRole("group", { name: "Run this after a merge in Feresa?" }));
    card.getByText("The script was renamed.");
    expect(view.container.querySelector("pre")!.textContent).toBe(suggestion.command);
    expect(view.container.querySelector(".after-merge-before")!.textContent).toBe(
      "Until you approve, the command you approved before keeps running: pwsh tools/update.ps1 -AfterCI",
    );
    fireEvent.click(card.getByRole("button", { name: "Approve" }));
    await settle();
    expect(called(conn, "after_merge.decide").map((c) => c.params)).toEqual([{ id: "a-1", approve: true }]);
    view.getByText("Runs after every merge");
    expect((await settings(conn)).after_merge).toBe(suggestion.command);
  });

  it("is declined without changing anything", async () => {
    const { conn, view } = await show({ before: undefined });
    expect(view.container.querySelector(".after-merge-before")).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Decline" }));
    await settle();
    view.getByText("Declined");
    expect((await settings(conn)).after_merge).toBeUndefined();
  });

  describe("that installs the iPhone app", () => {
    const install = { command: "python scripts/mac.py phone", before: undefined, app_paths: ["ios", "crates/phone"] };
    const when = (view: Awaited<ReturnType<typeof show>>["view"]) => view.container.querySelector(".after-merge-when")?.textContent;

    it("says for which changes, and is approved without touching the other command", async () => {
      const { conn, view } = await show(install);
      await conn.request("project.set_start_settings", { project_id: "feresa", files: [], after_merge: "npm run deploy" });
      view.getByRole("group", { name: "Install the iPhone app after a merge in Feresa?" });
      expect(when(view)).toBe("Installed only when ios or crates/phone changes");
      expect(view.container.querySelector(".after-merge-before")).toBeNull();
      fireEvent.click(view.getByRole("button", { name: "Approve" }));
      await settle();
      view.getByText("Installs the iPhone app after a merge");
      expect(await settings(conn)).toMatchObject({
        after_merge: "npm run deploy",
        app_install: { command: install.command, paths: install.app_paths },
      });
    });

    it("says how it is installed until then", async () => {
      const { view } = await show({ ...install, app_paths: [], before: "python phone.py", app_paths_before: ["ios", "shared", "Cargo.lock"] });
      expect(when(view)).toBe("Installed after every merge");
      expect(view.container.querySelector(".after-merge-before")!.textContent).toBe(
        "Until you approve, the app is installed as before, only when ios, shared or Cargo.lock changes: python phone.py",
      );
    });

    it("leaves the open card of the other command alone", async () => {
      const { conn } = await show();
      const propose = (app_paths?: string[]) =>
        conn.request("after_merge.propose", { thread_id: suggestion.thread_id, command: "x", why: "y", app_paths });
      const state = async (id: string) => (await conn.request("after_merge.get", { id })).state;
      const first = await propose(["ios"]);
      expect(await state("a-1")).toBe("open");
      await propose([]);
      expect([await state("a-1"), await state(first.id)]).toEqual(["open", "replaced"]);
      await propose();
      expect(await state("a-1")).toBe("replaced");
    });
  });

  it("closes when a newer one takes its place", async () => {
    const { conn, view } = await show();
    conn.emit("after_merge.changed", { ...suggestion, revision: 2, state: "replaced" });
    await settle();
    view.getByText("A newer card has the latest command");
    expect(view.queryByRole("button", { name: "Approve" })).toBeNull();
  });
});

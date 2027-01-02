import { cleanup, fireEvent, render, waitFor, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { settle, stubLayout } from "../chat/testing";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import { called, open } from "../devices/testing";
import type { AfterMerge } from "../protocol/AfterMerge";
import type { AfterMergeRun } from "../protocol/AfterMergeRun";
import type { Landing } from "../protocol/Landing";
import { AfterMergeCard } from "./AfterMergeCard";
import { mergeShare, paceWords, shareOf } from "./pace";

beforeAll(stubLayout);
beforeEach(() => localStorage.clear());
afterEach(cleanup);

const landing = (over: Partial<Landing> = {}): Landing => ({ session_id: "toast", pull: 521, done: 18, total: 23, ...over });
const command: AfterMergeRun = { command: "npm run stage", started_ms: 0, done: false };
const running = (run: Partial<AfterMergeRun>) => landing({ after: "runs", done: 0, total: 0, run: { ...command, ...run } });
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
    conn.emit("landing.changed", { session_id: "toast", now: landing() });
    await settle();
    expect(bar()!.querySelector(".landing-time")!.textContent).toBe("18 of 23");
    expect(mergeShare(landing({ done: 0, total: 0 }))).toBeUndefined();
    expect(mergeShare(landing())).toBeCloseTo(18 / 23);
    expect(mergeShare(landing({ done: 23 }))).toBe(0.99);
    expect(mergeShare(landing({ merged: true }))).toBe(1);
  });

  it("turns the pull request's mark from open to merged for a moment, before what follows", async () => {
    const { conn } = await open({ landings: [landing()] });
    const mark = () => bar()!.querySelector(".landing-mark .icon")!.classList;
    expect(mark()).toContain("issue-mark-open");
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    try {
      conn.emit("landing.changed", { session_id: "toast", now: landing({ done: 23, merged: true }) });
      conn.emit("landing.changed", { session_id: "toast", now: running({ about: "Stages the newest build" }) });
      await vi.advanceTimersByTimeAsync(2000);
      expect(bar()!.textContent).toBe("Merged #521");
      expect(mark()).toContain("issue-mark-merged");
      expect(within(bar()!).queryByRole("button")).toBeNull();
      await vi.advanceTimersByTimeAsync(700);
      expect(bar()!.querySelector("strong")!.textContent).toBe("Stages the newest build");
      expect(bar()!.querySelector(".landing-mark")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("opens the checks with a click on the row, and names the one on its second try", async () => {
    const checks: Landing["checks"] = [
      { name: "lint", state: "success" },
      { name: "window", state: "pending" },
      { name: "rust (core)", state: "pending", again: true },
      { name: "docs", state: "neutral" },
    ];
    await open({ landings: [landing({ checks })] });
    expect(bar()!.querySelector("strong")!.textContent).toBe("Second try: rust (core)");
    expect(bar()!.dataset.tone).toBe("again");
    const row = within(bar()!).getByRole("button", { name: "The checks" });
    expect(row.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(row);
    expect(row.getAttribute("aria-expanded")).toBe("true");
    const list = document.getElementById(row.getAttribute("aria-controls")!)!;
    expect([...list.querySelectorAll("li")].map((it) => it.textContent)).toEqual([
      "rust (core)Second try",
      "windowRunning",
      "lintPassed",
      "docsSkipped",
    ]);
  });

  it("keeps what failed to be seen for a while, and less long when something follows", async () => {
    const { conn } = await open({ landings: [landing()] });
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    try {
      const fails = () => {
        conn.emit("landing.changed", { session_id: "toast", now: landing({ failed: "Failed: rust (core)" }) });
        conn.emit("landing.changed", { session_id: "toast" });
      };
      fails();
      await vi.advanceTimersByTimeAsync(50_000);
      expect(bar()!.querySelector("strong")!.textContent).toBe("Failed: rust (core)");
      expect(bar()!.querySelector(".landing-time")!.textContent).toBe("Claude fixes it");
      expect(bar()!.dataset.tone).toBe("failed");
      expect(bar()!.querySelector(".landing-mark .icon")!.classList).toContain("issue-mark-checks-failure");
      expect(within(bar()!).queryByRole("button", { name: "Cancel" })).toBeNull();
      await vi.advanceTimersByTimeAsync(11_000);
      expect(bar()).toBeNull();
      fails();
      conn.emit("landing.changed", { session_id: "toast", now: landing() });
      await vi.advanceTimersByTimeAsync(5_000);
      expect(bar()!.dataset.tone).toBe("failed");
      await vi.advanceTimersByTimeAsync(2_000);
      expect(bar()!.querySelector("strong")!.textContent).toBe("Merges #521 when checks pass");
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows a failure that comes while the merge is still to be seen", async () => {
    const { conn } = await open({ landings: [landing()] });
    const title = () => bar()!.querySelector("strong")!.textContent;
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    try {
      conn.emit("landing.changed", { session_id: "toast", now: landing({ merged: true }) });
      conn.emit("landing.changed", { session_id: "toast", now: running({}) });
      conn.emit("landing.changed", { session_id: "toast", now: { ...running({}), failed: "The command failed" } });
      conn.emit("landing.changed", { session_id: "toast" });
      await vi.advanceTimersByTimeAsync(2_000);
      expect(title()).toBe("Merged #521");
      await vi.advanceTimersByTimeAsync(1_000);
      expect(title()).toBe("The command failed");
      await vi.advanceTimersByTimeAsync(50_000);
      expect(title()).toBe("The command failed");
      await vi.advanceTimersByTimeAsync(11_000);
      expect(bar()).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("says what the command says it is at, until it has failed or is done", async () => {
    const stage = { title: "Second try: rust (core)", done: 24, total: 25, again: true };
    const about = "Builds the new version";
    const { conn } = await open({ landings: [running({ about, stage })] });
    const shown = () => [bar()!.querySelector("strong")!.textContent, bar()!.querySelector(".landing-time")!.textContent, bar()!.dataset.tone];
    expect(shown()).toEqual(["Second try: rust (core)", "24 of 25", "again"]);
    expect(shareOf({ ...command, stage }, 0)).toBe(0.96);
    conn.emit("landing.changed", { session_id: "toast", now: { ...running({ about, stage }), failed: "Failed: rust (core)" } });
    await settle();
    expect(shown()).toEqual(["Failed: rust (core)", "Claude fixes it", "failed"]);
    expect(within(bar()!).queryByRole("button", { name: "Stop" })).toBeNull();
    within(bar()!).getByRole("button", { name: "The command and its output" });
    cleanup();
    await open({ landings: [running({ about, stage: { title: "New version is ready", done: 0, total: 0, again: false }, done: true })] });
    expect(shown()).toEqual(["New version is ready", "Done", "plain"]);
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
    expect(within(bar()!).getByRole("status").textContent).toBe(trouble);
    expect(bar()!.dataset.tone).toBe("again");
    conn.emit("landing.changed", { session_id: "toast", now: landing() });
    await settle();
    expect(within(bar()!).queryByRole("status")).toBeNull();
  });

  it("shows the command that runs after the merge, and stops it", async () => {
    const { conn } = await open({ landings: [landing({ after: "due", done: 0, total: 0 })] });
    expect(bar()!.textContent).toBe("The command that follows runs soon");
    expect(within(bar()!).queryByRole("button")).toBeNull();
    conn.emit("landing.changed", { session_id: "toast", now: running({ command: "git pull\npwsh tools/update.ps1\n" }) });
    await settle();
    expect(bar()!.querySelector("strong")!.textContent).toBe("pwsh tools/update.ps1");
    conn.emit("landing.changed", { session_id: "toast", now: running({ about: "Stages the newest build" }) });
    await settle();
    expect(bar()!.querySelector("strong")!.textContent).toBe("Stages the newest build");
    fireEvent.click(within(bar()!).getByRole("button", { name: "Stop" }));
    await settle();
    expect(called(conn, "landing.stop").map((c) => c.params)).toEqual([{ session_id: "toast" }]);
    expect(called(conn, "landing.cancel")).toEqual([]);
    await waitFor(() => expect(bar()).toBeNull());
  });

  it("names what runs for a core that does not say more", async () => {
    await open({ landings: [landing({ after: "runs", done: 0, total: 0 })] });
    expect(bar()!.querySelector("strong")!.textContent).toBe("Running the command that follows");
    within(bar()!).getByRole("button", { name: "Stop" });
    expect(within(bar()!).queryByRole("button", { name: "The command and its output" })).toBeNull();
  });

  it("opens the whole command and what it has printed so far", async () => {
    const landingOutput = ["Fast-forward"];
    const { conn } = await open({ landings: [running({ command: "git pull\nnpm run stage" })], landingOutput });
    const shown = () => [...bar()!.querySelectorAll("pre")].map((pre) => pre.textContent);
    expect(called(conn, "landing.output")).toEqual([]);
    const button = within(bar()!).getByRole("button", { name: "The command and its output" });
    fireEvent.click(button);
    await settle();
    expect(button.getAttribute("aria-expanded")).toBe("true");
    expect(shown()).toEqual(["git pull\nnpm run stage", "Fast-forward"]);
    landingOutput.push("Staged");
    conn.emit("landing.changed", { session_id: "toast", now: running({ last: "Staged" }) });
    await settle();
    expect(shown()[1]).toBe("Fast-forward\nStaged");
    landingOutput.length = 0;
    conn.emit("landing.changed", { session_id: "toast", now: running({ last: "Staged", done: true }) });
    await settle();
    expect(called(conn, "landing.output")).toHaveLength(3);
    expect(shown()[1]).toBe("Fast-forward\nStaged");
  });

  it("stays a moment once it is done, though what comes next changes meanwhile", async () => {
    const { conn } = await open({ landings: [running({})] });
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    try {
      conn.emit("landing.changed", { session_id: "toast", now: running({ done: true }) });
      const install = (started_ms: number) =>
        conn.emit("landing.changed", { session_id: "toast", now: { ...running({ started_ms }), after: "installs" } });
      install(1);
      await vi.advanceTimersByTimeAsync(2000);
      expect(bar()!.querySelector(".landing-time b")!.textContent).toBe("Done");
      expect(within(bar()!).queryByRole("button", { name: "Stop" })).toBeNull();
      install(2);
      await vi.advanceTimersByTimeAsync(700);
      expect(bar()!.querySelector("strong")!.textContent).toBe("Installing the iPhone app");
      conn.emit("landing.changed", { session_id: "toast" });
      await vi.advanceTimersByTimeAsync(500);
      expect(bar()).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows the iPhone app's install, and what it waits for until that is stopped", async () => {
    const { conn } = await open({ landings: [landing({ after: "installs", done: 0, total: 0 })] });
    expect(bar()!.textContent).toContain("Installing the iPhone app");
    expect(within(bar()!).queryByRole("status")).toBeNull();
    within(bar()!).getByRole("button", { name: "Stop" });
    const needs = "Unlock the iPhone and keep it on the Mac's Wi-Fi";
    conn.emit("landing.changed", { session_id: "toast", now: landing({ after: "away", needs, done: 0, total: 0 }) });
    await settle();
    expect(bar()!.querySelector(".landing-time")!.textContent).toBe("Waiting");
    expect(within(bar()!).getByRole("status").textContent).toBe(needs);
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

describe("how far the command after a merge is", () => {
  const pace = { whole_ms: 600_000, reached_ms: 240_000, since_ms: 200_000, next_ms: 360_000 };
  const said = (run: Partial<AfterMergeRun>, now: number) => paceWords({ ...command, ...run }, now).filter(Boolean).join(" · ");

  it("is told by the run before, and no percentage is made up without one", () => {
    expect(said({}, 45_000)).toBe("First run · 45s");
    expect(shareOf(command, 45_000)).toBeUndefined();
    expect(said({ pace }, 200_000)).toBe("40% · about 6m left");
    expect(said({ pace }, 260_000)).toBe("50% · about 5m left");
    expect(said({ pace: { ...pace, whole_ms: 7_500_000 } }, 200_000)).toBe("3% · about 2h 1m left");
  });

  it("waits at the next line both runs print, and says so once that is late", () => {
    expect(said({ pace }, 330_000)).toBe("60% · about 4m left");
    expect(said({ pace }, 400_000)).toBe("60% · slower than usual");
  });

  it("is never full before it is done", () => {
    const end = { ...pace, reached_ms: 590_000, next_ms: 600_000 };
    expect(said({ pace: end }, 212_000)).toBe("99% · less than 1m left");
    expect(said({ pace: end, done: true }, 540_000)).toBe("Done");
    expect(shareOf({ ...command, pace: end, done: true }, 540_000)).toBe(1);
  });

  it("does not go back when this device's clock is behind the core's", () => {
    expect(said({ pace }, 100_000)).toBe("40% · about 6m left");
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
    view.getByText("Runs after every merge in Feresa");
    expect((await settings(conn)).after_merge).toBe(suggestion.command);
  });

  it("says what the bar will say, and not that the same command runs until then", async () => {
    const { conn, view } = await show({ about: "Stages the newest build", before: suggestion.command });
    view.getByText("While it runs, the bar says “Stages the newest build”.");
    expect(view.container.querySelector(".after-merge-before")).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Approve" }));
    await settle();
    expect((await settings(conn)).after_merge_about).toBe("Stages the newest build");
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
      view.getByText("Installs the iPhone app after a merge in Feresa");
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

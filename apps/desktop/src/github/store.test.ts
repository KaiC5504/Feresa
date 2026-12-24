import { createRoot } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { createFakeConnection } from "../client/fake";
import { githubFixtures } from "../dev/githubFixtures";
import type { GithubLink } from "../protocol/GithubLink";
import type { StartFailure } from "../state/app";
import { createGithubStore } from "./store";
import { settle } from "./testing";

let dispose: (() => void) | undefined;
afterEach(() => dispose?.());

describe("github store", () => {
  it("closing_an_item_changes_it_only_in_its_own_project", async () => {
    const conn = createFakeConnection(structuredClone(githubFixtures));
    const store = createRoot((done) => {
      dispose = done;
      return createGithubStore(conn);
    });
    for (const projectId of ["a", "b"]) {
      store.loadList(projectId, "issue");
      store.loadIssue(projectId, 58);
    }
    await settle();
    const stateIn = (projectId: string) => ({
      listed: store.list(projectId, "issue")?.items.find((s) => s.number === 58)?.state,
      opened: store.issue(projectId, 58)?.value?.summary.state,
    });
    expect(stateIn("b")).toEqual({ listed: "open", opened: "open" });

    await store.setOpen("a", "issue", 58, false);
    expect(stateIn("a")).toEqual({ listed: undefined, opened: "completed" });
    store.setFilter("a", "issue", { ...store.filter("a", "issue"), closed: true });
    expect(stateIn("a").listed).toBe("completed");
    expect(stateIn("b")).toEqual({ listed: "open", opened: "open" });
  });

  it("a picked start and the ticked start share one start per project", async () => {
    const conn = createFakeConnection(structuredClone(githubFixtures));
    const store = createRoot((done) => {
      dispose = done;
      return createGithubStore(conn);
    });
    const link = (number: number): GithubLink => ({ kind: "issue", number, title: `#${number}`, url: `u/${number}` });
    let finish = () => {};
    const runs: number[][] = [];
    const run = (issues: GithubLink[]) => {
      runs.push(issues.map((l) => l.number));
      return new Promise<StartFailure[]>((resolve) => (finish = () => resolve([])));
    };

    const first = store.startPicked("a", [link(1)], true, run);
    expect(store.starting("a")).toBe(true);
    expect(store.starting("b")).toBe(false);
    const refused = await store.startPicked("a", [link(2)], true, run);
    expect(refused.map((f) => f.link.number)).toEqual([2]);
    store.setTicked("a", [
      { kind: "issue", number: 3, title: "#3", state: "open", draft: false, author: "", created_ms: 0, updated_ms: 0, comments: 0, labels: [], url: "u/3" },
    ]);
    await store.startTicked("a", true, run);
    expect(runs).toEqual([[1]]);

    finish();
    expect(await first).toEqual([]);
    expect(store.starting("a")).toBe(false);
    const ticked = store.startTicked("a", true, run);
    expect(store.starting("a")).toBe(true);
    expect(await store.startPicked("a", [link(4)], true, run)).toHaveLength(1);
    finish();
    await ticked;
    expect(runs).toEqual([[1], [3]]);
  });
});

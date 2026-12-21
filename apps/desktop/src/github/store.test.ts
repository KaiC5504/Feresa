import { createRoot } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { createFakeConnection } from "../client/fake";
import { githubFixtures } from "../dev/githubFixtures";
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
    expect(stateIn("a")).toEqual({ listed: "completed", opened: "completed" });
    expect(stateIn("b")).toEqual({ listed: "open", opened: "open" });
  });
});

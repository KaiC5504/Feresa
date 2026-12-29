import { createSignal } from "solid-js";
import { type Connection, RpcFailure } from "../client/connection";
import { onEvent } from "../client/watch";
import type { Methods } from "../protocol/methods";
import { messageOf } from "../state/app";
import { createGithubStore, type GithubStore } from "./store";

/** What the store asks of GitHub that Feresa answers for the issues it keeps itself. */
const KEPT_HERE: Partial<Record<keyof Methods, keyof Methods>> = {
  "github.counts": "local_issues.counts",
  "github.meta": "local_issues.meta",
  "github.list": "local_issues.list",
  "github.issue": "local_issues.issue",
  "github.summary": "local_issues.summary",
  "github.comment": "local_issues.comment",
  "github.set_state": "local_issues.set_state",
  "github.change": "local_issues.change",
};

/** Whether the issues of a project are kept on this PC, as it has no GitHub remote. */
export const isKeptHere = (project: { github?: unknown } | undefined) => project !== undefined && project.github === undefined;

/**
 * The issues Feresa keeps itself, in a store of their own: a project that got its GitHub remote later
 * can have a #3 in both. `github` takes in the ones posted there.
 */
export function createLocalIssues(conn: Connection, github: GithubStore) {
  const store = createGithubStore({
    state: conn.state,
    on: conn.on,
    // Each pair takes the same params and gives the same result, which the table cannot say.
    request: (method, params) => conn.request((KEPT_HERE[method] ?? method) as typeof method, params),
  });
  const [posting, setPosting] = createSignal<Readonly<Record<string, number>>>({});
  const [problems, setProblems] = createSignal<Readonly<Record<string, string | undefined>>>({});

  onEvent(conn, "local_issues.changed", ({ project_id, number }) => {
    conn.request("local_issues.summary", { project_id, kind: "issue", number }).then(
      (summary) => store.changedElsewhere(project_id, summary),
      (error: unknown) => {
        if (error instanceof RpcFailure && error.code === "not_found") store.forget(project_id, "issue", number);
      },
    );
  });

  return {
    store,
    /** The number of the project's issue on its way to GitHub now. */
    posting: (projectId: string): number | undefined => posting()[projectId],
    /** Why the last post in the project failed. */
    problem: (projectId: string) => problems()[projectId],
    /** Posts them one after another and stops at the first that fails; answers with the last one posted. */
    async post(projectId: string, numbers: number[]) {
      if (posting()[projectId] !== undefined) return undefined;
      setProblems((now) => ({ ...now, [projectId]: undefined }));
      try {
        let link;
        for (const number of numbers) {
          setPosting((now) => ({ ...now, [projectId]: number }));
          const labels = store.summary(projectId, "issue", number)?.labels.map((label) => label.name) ?? [];
          link = await conn.request("local_issues.post", { project_id: projectId, number });
          store.forget(projectId, "issue", number);
          github.made(projectId, link, labels);
        }
        return link;
      } catch (error) {
        setProblems((now) => ({ ...now, [projectId]: messageOf(error) }));
        return undefined;
      } finally {
        setPosting(({ [projectId]: _, ...rest }) => rest);
      }
    },
  };
}

export type LocalIssues = ReturnType<typeof createLocalIssues>;

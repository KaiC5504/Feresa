import { render } from "@solidjs/testing-library";
import { Show } from "solid-js";
import { vi } from "vitest";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { githubFixtures } from "../dev/githubFixtures";
import type { GithubLink } from "../protocol/GithubLink";
import { type AppState, createAppState, type GithubView } from "../state/app";
import { GithubPage } from "./GithubPage";

export type Seed = Parameters<typeof createFakeConnection>[0];

/** The GitHub page over the real app state and a fake core, as App shows it. */
export function renderPage(options: { seed?: Seed; view?: Partial<GithubView>; startIssues?: boolean; onlyOn?: (projectId: string) => { name: string } | undefined } = {}) {
  const conn: FakeConnection = createFakeConnection(structuredClone(options.seed ?? githubFixtures));
  const onStart = vi.fn();
  const onGoToSession = vi.fn();
  let state!: AppState;
  const view = render(() => {
    state = createAppState(conn);
    state.showGithub(options.view);
    return (
      <ConnectionContext.Provider value={conn}>
        <Show when={state.lists().state === "ready" && state.github()}>
          {(shown) => (
            <GithubPage
              projects={state.projects()}
              sessions={state.sessions()}
              view={shown()}
              onView={state.showGithub}
              onlyOn={options.onlyOn}
              onStart={onStart}
              {...(options.startIssues === true
                ? {
                    onStartIssues: (projectId: string, issues: GithubLink[], together: boolean) =>
                      state.startIssues(projectId, issues, together, { agent: "claude" }, () => {}),
                    startStep: (projectId: string) => state.startStep(projectId),
                    leftover: (sessionId: string) => state.leftover(sessionId),
                  }
                : {})}
              onGoToSession={onGoToSession}
            />
          )}
        </Show>
      </ConnectionContext.Provider>
    );
  });
  return { ...view, conn, state: () => state, onStart, onGoToSession };
}

export const callsOf = (conn: FakeConnection, method: string) =>
  conn.calls.filter((c) => c.method === method).map((c) => c.params as Record<string, unknown>);

/** Lets pending fake requests and what they set off finish. */
export const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

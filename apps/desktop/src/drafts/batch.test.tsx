import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { settle, stubLayout } from "../chat/testing";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { StepStatus } from "../protocol/StepStatus";
import type { StartFailure } from "../state/app";
import { BatchCard } from "./BatchCard";
import { DraftsContext } from "./context";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  localStorage.clear();
});

const project: Project = {
  id: "feresa",
  name: "Feresa",
  path: "D:\Repos\Apps\Feresa",
  is_git: true,
  github: { owner: "KaiC5504", repo: "Feresa" },
  created_ms: 0,
  position: 0,
  collapsed: false,
};

const issue = (number: number, title: string, state: GithubSummary["state"] = "open"): GithubSummary => ({
  kind: "issue",
  number,
  title,
  state,
  draft: false,
  author: "KaiC5504",
  created_ms: 0,
  updated_ms: 0,
  comments: 0,
  labels: [],
  url: `https://github.com/KaiC5504/Feresa/issues/${number}`,
});

const session = (id: string, issues: number[]): Session =>
  ({
    id,
    project_id: "feresa",
    title: id,
    archived: false,
    issue: { kind: "issue", number: issues[0]!, title: "", url: "" },
    more_issues: issues.slice(1).map((number) => ({ kind: "issue", number, title: "", url: "" })),
  }) as unknown as Session;

function show(options: {
  issues?: number[];
  status?: StepStatus;
  sessions?: Session[];
  start?: (issues: GithubLink[], together: boolean) => Promise<StartFailure[]>;
}) {
  const conn = createFakeConnection({
    projects: [project],
    sessions: [],
    threads: [],
    snapshots: {},
    github: {
      pages: { issue: [issue(14, "Idle chat starts late"), issue(15, "Core not answering"), issue(16, "Retry does not send"), issue(9, "Old", "completed")] },
    },
  });
  const [sessions, setSessions] = createSignal(options.sessions ?? []);
  const started: { issues: GithubLink[]; together: boolean }[] = [];
  const shown: string[] = [];
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <DraftsContext.Provider
        value={{
          repoOf: () => "KaiC5504/Feresa",
          openIssue: () => {},
          sessions,
          leftover: () => false,
          showSession: (id) => shown.push(id),
          startIssues: async (_project, issues, together) => {
            started.push({ issues, together });
            return options.start?.(issues, together) ?? [];
          },
        }}
      >
        <BatchCard
          issues={options.issues ?? [14, 15, 16]}
          reason="All in how a chat starts its agent."
          status={options.status ?? "done"}
          projectId="feresa"
          unticked={createSignal<number[]>([])}
        />
      </DraftsContext.Provider>
    </ConnectionContext.Provider>
  ));
  return { view, started, shown, setSessions, card: within(view.container) };
}

const ticks = (card: ReturnType<typeof show>["card"]) =>
  card.getAllByRole("checkbox").map((box) => box.getAttribute("aria-checked"));

describe("BatchCard", () => {
  it("shows a call still under way with nothing to press", async () => {
    const { card } = show({ status: "running" });
    await settle();
    card.getByText("3 issues for one session");
    card.getByText("Proposing…");
    expect(card.queryAllByRole("button")).toHaveLength(0);
  });

  it("starts the ticked issues in one session, as the GitHub page's bar does", async () => {
    const { card, started } = show({});
    await settle();
    card.getByText("All in how a chat starts its agent.");
    card.getByText("Idle chat starts late");
    card.getByText("Retry does not send");
    expect(ticks(card)).toEqual(["true", "true", "true"]);
    card.getByRole("button", { name: "3 sessions" });

    fireEvent.click(card.getByRole("checkbox", { name: "Include #15" }));
    expect(ticks(card)).toEqual(["true", "false", "true"]);
    fireEvent.click(card.getByRole("button", { name: "One session" }));
    await settle();
    expect(started).toHaveLength(1);
    expect(started[0]!.together).toBe(true);
    expect(started[0]!.issues.map((link) => [link.number, link.title, link.url])).toEqual([
      [14, "Idle chat starts late", "https://github.com/KaiC5504/Feresa/issues/14"],
      [16, "Retry does not send", "https://github.com/KaiC5504/Feresa/issues/16"],
    ]);
  });

  it("starts a session each, and one issue left reads Start session", async () => {
    const { card, started } = show({});
    await settle();
    fireEvent.click(card.getByRole("button", { name: "3 sessions" }));
    await settle();
    expect(started[0]!.together).toBe(false);

    fireEvent.click(card.getByRole("checkbox", { name: "Include #14" }));
    fireEvent.click(card.getByRole("checkbox", { name: "Include #15" }));
    expect(card.queryByRole("button", { name: "One session" })).toBeNull();
    card.getByRole("button", { name: "Start session" });
  });

  it("locks issues already in a session or closed", async () => {
    const { card, started } = show({ issues: [14, 15, 9], sessions: [session("s1", [15])] });
    await settle();
    expect(ticks(card)).toEqual(["true", "false", "false"]);
    expect((card.getByRole("checkbox", { name: "Include #15" }) as HTMLButtonElement).disabled).toBe(true);
    card.getByText("In a session");
    card.getByText("Closed");
    fireEvent.click(card.getByRole("button", { name: "Start session" }));
    await settle();
    expect(started[0]!.issues.map((link) => link.number)).toEqual([14]);
  });

  it("points at the session once every issue went to it", async () => {
    const { card, shown, setSessions } = show({});
    await settle();
    setSessions([session("s9", [14, 15, 16])]);
    await settle();
    expect(card.queryByRole("button", { name: "One session" })).toBeNull();
    fireEvent.click(card.getByRole("button", { name: "Open session" }));
    expect(shown).toEqual(["s9"]);
  });

  it("says which issues did not start", async () => {
    const { card } = show({
      start: async (issues) => issues.map((link) => ({ link, message: "git said no." })),
    });
    await settle();
    fireEvent.click(card.getByRole("button", { name: "One session" }));
    await settle();
    card.getByText("#14, #15, #16 did not start: git said no.");
  });
});

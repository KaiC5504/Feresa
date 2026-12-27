import { cleanup, fireEvent, render, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { ConnectionContext, RpcFailure } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { makeItem, renderChat, settle, stubLayout } from "../chat/testing";
import { CHAT_SESSION_ID } from "../dev/chatFixtures";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Project } from "../protocol/Project";
import type { Session } from "../protocol/Session";
import type { StepStatus } from "../protocol/StepStatus";
import type { StartFailure } from "../state/app";
import { BatchCard } from "./BatchCard";
import { DraftsContext, type DraftsEnv } from "./context";

beforeAll(stubLayout);
afterEach(() => {
  cleanup();
  localStorage.clear();
});

const project: Project = {
  id: "feresa",
  name: "Feresa",
  path: "D:\\Repos\\Apps\\Feresa",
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

const linkTo = (number: number) => ({ kind: "issue", number, title: "", url: `https://github.com/KaiC5504/Feresa/issues/${number}` });

const session = (id: string, issues: number[]): Session =>
  ({
    id,
    project_id: "feresa",
    title: id,
    archived: false,
    issue: linkTo(issues[0]!),
    more_issues: issues.slice(1).map(linkTo),
  }) as unknown as Session;

function show(options: {
  issues?: number[];
  status?: StepStatus;
  sessions?: Session[];
  leftover?: string[];
  start?: (issues: GithubLink[], together: boolean) => Promise<StartFailure[]>;
  hold?: (conn: ReturnType<typeof createFakeConnection>) => void;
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
  options.hold?.(conn);
  const [sessions, setSessions] = createSignal(options.sessions ?? []);
  const [busy, setBusy] = createSignal(false);
  const started: { issues: GithubLink[]; together: boolean }[] = [];
  const shown: string[] = [];
  const view = render(() => (
    <ConnectionContext.Provider value={conn}>
      <DraftsContext.Provider
        value={{
          repoOf: () => "KaiC5504/Feresa",
          openIssue: () => {},
          sessions,
          leftover: (id) => options.leftover?.includes(id) === true,
          startingIn: busy,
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
          problem={createSignal<string>()}
        />
      </DraftsContext.Provider>
    </ConnectionContext.Provider>
  ));
  return { view, started, shown, setSessions, setBusy, card: within(view.container) };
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
    card.getByRole("button", { name: "In a session" });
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

  it("ticks an issue only once GitHub says it is open", async () => {
    let release = () => {};
    const { card, started } = show({
      issues: [14, 404],
      hold: (conn) => {
        const request = conn.request.bind(conn);
        conn.request = async (name, params) => {
          if (name === "github.summary" && (params as { number: number }).number === 14)
            await new Promise<void>((resolve) => (release = resolve));
          return request(name, params);
        };
      },
    });
    await settle();
    expect(ticks(card)).toEqual(["false", "false"]);
    card.getByText("Not found");
    expect(card.queryByRole("button", { name: "Start session" })).toBeNull();
    release();
    await settle();
    expect(ticks(card)).toEqual(["true", "false"]);
    fireEvent.click(card.getByRole("button", { name: "Start session" }));
    await settle();
    expect(started[0]!.issues.map((link) => link.number)).toEqual([14]);
  });

  it("holds while any start in the project runs", async () => {
    const { card, started, setBusy } = show({});
    await settle();
    setBusy(true);
    await settle();
    const one = card.getByRole("button", { name: "One session" }) as HTMLButtonElement;
    expect(one.disabled).toBe(true);
    fireEvent.click(one);
    expect(started).toHaveLength(0);
    setBusy(false);
    await settle();
    expect(one.disabled).toBe(false);
  });

  it("trusts a session only while it still exists, and offers a leftover's issues again", async () => {
    localStorage.setItem(
      "feresa.github.summaries",
      JSON.stringify([["feresa/issue/14", { summary: { ...issue(14, "Idle chat starts late"), session_id: "gone" }, at: Date.now() }]]),
    );
    const { card } = show({ issues: [14, 15], sessions: [session("half-made", [15])], leftover: ["half-made"] });
    await settle();
    expect(ticks(card)).toEqual(["true", "true"]);
    expect(card.queryByRole("button", { name: "In a session" })).toBeNull();
  });

  it("keeps an archived session's issue locked, as the GitHub page does", async () => {
    // The core marks an issue with its session, archived or not.
    const { card } = show({
      issues: [14],
      sessions: [{ ...session("shelf", [14]), archived: true } as Session],
      hold: (conn) => {
        const request = conn.request.bind(conn);
        conn.request = async (name, params) => {
          const answer = await request(name, params);
          return name === "github.summary" ? { ...(answer as GithubSummary), session_id: "shelf" } : answer;
        };
      },
    });
    await settle();
    expect(ticks(card)).toEqual(["false"]);
    card.getByRole("button", { name: "In a session" });
  });

  it("offers Retry when GitHub could not be asked, and Not found only for a missing issue", async () => {
    let down = true;
    const { card } = show({
      issues: [14, 404],
      hold: (conn) => {
        const request = conn.request.bind(conn);
        conn.request = async (name, params) => {
          if (name === "github.summary" && down && (params as { number: number }).number === 14)
            throw new RpcFailure("github_unavailable", "gh did not answer.");
          return request(name, params);
        };
      },
    });
    await settle();
    expect(ticks(card)).toEqual(["false", "false"]);
    expect(card.getAllByText("Not found")).toHaveLength(1);
    down = false;
    fireEvent.click(card.getByRole("button", { name: "Retry" }));
    await settle();
    expect(ticks(card)).toEqual(["true", "false"]);
    expect(card.queryByRole("button", { name: "Retry" })).toBeNull();
  });

  it("opens each issue's session when they went to several", async () => {
    const { card, shown } = show({ sessions: [session("s1", [14]), session("s2", [15, 16])] });
    await settle();
    expect(card.queryByRole("button", { name: "Open session" })).toBeNull();
    const held = card.getAllByRole("button", { name: "In a session" });
    expect(held).toHaveLength(3);
    fireEvent.click(held[1]!);
    expect(shown).toEqual(["s2"]);
  });

  it("says why a call ended without a card", async () => {
    const { card } = show({ status: "failed" });
    await settle();
    card.getByText("Couldn't propose these issues");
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

describe("the chat's issue_batch item", () => {
  it("finds the project from the chat's session and keeps the unticks with the chat", async () => {
    localStorage.setItem(
      "feresa.github.summaries",
      JSON.stringify(
        [issue(14, "Idle chat starts late"), issue(15, "Core not answering")].map((s) => [`feresa/issue/${s.number}`, { summary: s, at: Date.now() }]),
      ),
    );
    const started: GithubLink[][] = [];
    const drafts: DraftsEnv = {
      repoOf: () => "KaiC5504/Feresa",
      openIssue: () => {},
      sessions: () => [{ ...session(CHAT_SESSION_ID, [1]), issue: undefined, more_issues: [] } as unknown as Session],
      leftover: () => false,
      startingIn: () => false,
      showSession: () => {},
      startIssues: async (_project, issues) => {
        started.push(issues);
        return [];
      },
    };
    const view = renderChat({
      items: [makeItem("b", { type: "issue_batch", issues: [14, 15], reason: "Same files.", status: "done" })],
      drafts,
    });
    await settle();
    const row = within(view.container.querySelector<HTMLElement>('[data-item-id="b"]')!);
    row.getByText("Idle chat starts late");
    fireEvent.click(row.getByRole("checkbox", { name: "Include #15" }));
    expect(view.store().local<number[]>("b", "unticked", [])[0]()).toEqual([15]);
    fireEvent.click(row.getByRole("button", { name: "Start session" }));
    await settle();
    expect(started.map((issues) => issues.map((link) => link.number))).toEqual([[14]]);
  });
});

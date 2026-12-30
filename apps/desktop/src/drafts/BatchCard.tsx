import { type Accessor, createMemo, createSignal, For, onCleanup, type Setter, Show, untrack } from "solid-js";
import { RpcFailure, useConnection } from "../client/connection";
import { onEvent } from "../client/watch";
import { ALLOW_FIRST, BY_OUTSIDER } from "../github/format";
import { issuesOf, linkOf, sameItem } from "../github/links";
import { summariesFor } from "../panel/summaries";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { KeptIssue } from "../protocol/KeptIssue";
import type { StepStatus } from "../protocol/StepStatus";
import { messageOf } from "../state/app";
import { withEntry } from "../state/collections";
import { Button } from "../ui/Button";
import { Drawing } from "../ui/Icon";
import { useDraftsEnv } from "./context";
import { IssueMark, stateWord } from "./icons";
import "./drafts.css";
import { QuietCard } from "./ProposalCard";

type Kept<T> = [Accessor<T>, Setter<T>];

/**
 * Issues Claude proposed for one session, as the GitHub page's ticks would pick them: the owner
 * unticks any, then starts one session and worktree for the rest, or a session each.
 */
export function BatchCard(props: {
  issues: number[];
  /** Those of them Feresa itself kept when the card was made; absent when the numbers are GitHub's. */
  kept?: KeptIssue[];
  reason: string;
  status: StepStatus;
  /** The chat's project; unknown while its session loads. */
  projectId?: string;
  /** The chat is on another device, so it has to say that the sessions start on this one. */
  isAfar?: boolean;
  /** The issues the owner unticked, kept by the chat as its rows come and go. */
  unticked: Kept<number[]>;
  /** Why the last start failed, kept the same way. */
  problem: Kept<string | undefined>;
}) {
  const working = () => props.status === "pending" || props.status === "running";
  return (
    <Show
      when={props.status === "done" && props.projectId}
      fallback={
        <QuietCard mark={<BatchMark />} title={titleOf(props.issues)}>
          {working() ? "Proposing…" : props.status === "done" ? props.reason : "Couldn't propose these issues"}
        </QuietCard>
      }
    >
      {(projectId) => <Ready {...props} projectId={projectId()} />}
    </Show>
  );
}

const titleOf = (issues: number[]) => (issues.length === 1 ? "1 issue" : `${issues.length} issues`) + " for one session";

function Ready(props: {
  issues: number[];
  kept?: KeptIssue[];
  reason: string;
  projectId: string;
  isAfar?: boolean;
  unticked: Kept<number[]>;
  problem: Kept<string | undefined>;
}) {
  const env = useDraftsEnv();
  const summaries = useSummaries(props.projectId, props.issues, props.kept, env.keepsIssues?.(props.projectId) === true);
  const [unticked, setUnticked] = props.unticked;
  const [problem, setProblem] = props.problem;
  // Only the card that was pressed says so; any other start in the project just holds it.
  const [pressed, setPressed] = createSignal(false);
  const busy = () => env.startingIn(props.projectId);

  /** What is known of an issue before its summary comes. */
  const named = (number: number): GithubLink | undefined => {
    if (props.kept !== undefined) {
      const title = props.kept.find((issue) => issue.number === number)?.title;
      return title === undefined ? undefined : { kind: "issue", number, title, url: "" };
    }
    const repo = env.repoOf(props.projectId);
    return repo === undefined ? undefined : { kind: "issue", number, title: `#${number}`, url: `https://github.com/${repo}/issues/${number}` };
  };
  const isIt = (link: GithubLink, number: number) => {
    const known = summaries.of(number) ?? (props.kept && named(number));
    if (known !== undefined) return sameItem(link, known);
    return props.kept === undefined && link.number === number;
  };
  const holder = (number: number) => {
    // A kept summary can name a session deleted since.
    const marked = summaries.of(number)?.session_id;
    if (marked !== undefined && env.sessions().some((s) => s.id === marked)) return marked;
    return env
      .sessions()
      .find(
        (s) =>
          s.project_id === props.projectId &&
          !s.archived &&
          issuesOf(s).some((issue) => isIt(issue, number)),
      )?.id;
  };
  // Only an issue whose summary came can start, so a wrong number or a pull request's never starts.
  const free = (number: number) => {
    const summary = summaries.of(number);
    if (summary?.kind !== "issue" || summary.state !== "open" || summary.outside?.description) return false;
    const id = holder(number);
    return id === undefined || env.leftover(id);
  };
  const ticked = createMemo(() => props.issues.filter((n) => free(n) && !unticked().includes(n)));
  const toggle = (number: number) =>
    setUnticked((now) => (now.includes(number) ? now.filter((n) => n !== number) : [...now, number]));
  const onlyHolder = createMemo(() => {
    const ids = new Set(props.issues.map((n) => (free(n) ? undefined : holder(n))));
    return ids.size === 1 ? [...ids][0] : undefined;
  });
  const openRow = (number: number) => {
    const known = summaries.of(number);
    const link = known === undefined ? named(number) : linkOf(known);
    if (link !== undefined) env.openIssue(link, props.projectId);
  };

  function start(together: boolean) {
    const startIssues = env.startIssues;
    const picked = ticked().flatMap((n) => summaries.of(n) ?? []);
    if (startIssues === undefined || picked.length === 0 || busy()) return;
    setPressed(true);
    setProblem();
    startIssues(props.projectId, picked.map(linkOf), together)
      .then((failed) => {
        const numbers = failed.map((f) => `#${f.link.number}`).join(", ");
        if (failed.length > 0) setProblem(`${numbers} did not start: ${failed[0]!.message}`);
      })
      .catch((error: unknown) => setProblem(messageOf(error)))
      .finally(() => setPressed(false));
  }

  return (
    <div class="draft-card batch-card" aria-label="Issues for one session">
      <div class="draft-head">
        <BatchMark />
        <span class="draft-title">{titleOf(props.issues)}</span>
        <span class="draft-acts">
          <Show
            when={ticked().length > 0 && env.startIssues !== undefined}
            fallback={
              <Show when={onlyHolder()}>
                {(id) => (
                  <Button size="sm" onClick={() => env.showSession(id())}>
                    Open session
                  </Button>
                )}
              </Show>
            }
          >
            <Show
              when={ticked().length > 1}
              fallback={
                <Button kind="primary" size="sm" disabled={busy()} onClick={() => start(true)}>
                  {pressed() ? "Starting…" : "Start session"}
                </Button>
              }
            >
              <Button kind="primary" size="sm" disabled={busy()} onClick={() => start(true)}>
                {pressed() ? "Starting…" : "One session"}
              </Button>
              <Button size="sm" disabled={busy()} onClick={() => start(false)}>
                {`${ticked().length} sessions`}
              </Button>
            </Show>
          </Show>
        </span>
        <span class="draft-meta">{(pressed() ? env.startStep?.(props.projectId) : undefined) ?? (props.isAfar ? `Starts on this PC. ${props.reason}` : props.reason)}</span>
      </div>
      <Show when={problem()}>{(text) => <p class="draft-problem">{text()}</p>}</Show>
      <ul class="batch-rows in-stack">
        <For each={props.issues}>
          {(number) => {
            const summary = () => summaries.of(number);
            const state = () => summary()?.state;
            // One posted to GitHub since has another number there.
            const shown = () => `#${summary()?.number ?? number}`;
            const held = () => (free(number) ? undefined : holder(number));
            const why = () => {
              const problem = summaries.problem(number);
              if (problem !== undefined) return problem.missing ? "Not found" : undefined;
              const now = state();
              if (now !== undefined && now !== "open") return stateWord(now);
              return summary()?.outside?.description ? BY_OUTSIDER : undefined;
            };
            const locked = () => (held() !== undefined ? "Already in a session" : why() === BY_OUTSIDER ? ALLOW_FIRST : why());
            const on = () => free(number) && !unticked().includes(number);
            return (
              <li classList={{ "batch-off": !on() }}>
                <button
                  type="button"
                  role="checkbox"
                  class="tick batch-tick"
                  aria-checked={on()}
                  aria-label={`Include ${shown()}`}
                  title={locked()}
                  disabled={!free(number) || busy()}
                  onClick={() => toggle(number)}
                >
                  <Drawing path="m6 12.5 4 4 8-9" />
                </button>
                <button
                  type="button"
                  class="batch-row in-row"
                  title={summaries.problem(number)?.message ?? summary()?.title}
                  onClick={() => openRow(number)}
                >
                  <IssueMark state={state() ?? "open"} muted={state() === undefined} label={state() && stateWord(state()!)} />
                  <span class="batch-title one-line">
                    {summary()?.title ?? named(number)?.title ?? `Issue ${shown()}`}
                  </span>
                  <Show when={why()}>{(text) => <span class="batch-why">{text()}</span>}</Show>
                  <span class="batch-number">{shown()}</span>
                </button>
                <Show when={summaries.problem(number)?.missing === false}>
                  <button type="button" class="batch-held" onClick={() => summaries.ask(number)}>
                    Retry
                  </button>
                </Show>
                <Show when={held()}>
                  {(id) => (
                    <button type="button" class="batch-held" onClick={() => env.showSession(id())}>
                      In a session
                    </button>
                  )}
                </Show>
              </li>
            );
          }}
        </For>
      </ul>
    </div>
  );
}

type Problem = { message: string; missing: boolean };

/**
 * Each issue's summary: the one last seen at once, and a fresh one each time the card shows,
 * as a kept copy can be minutes old and the card decides what can start.
 */
function useSummaries(projectId: string, numbers: number[], names: KeptIssue[] | undefined, local: boolean) {
  const conn = useConnection();
  const kept = summariesFor(conn);
  const [seen, setSeen] = createSignal<ReadonlyMap<number, GithubSummary>>(new Map());
  const [problems, setProblems] = createSignal<ReadonlyMap<number, Problem>>(new Map());
  let live = true;
  onCleanup(() => (live = false));
  const put = <T,>(set: Setter<ReadonlyMap<number, T>>, number: number, value: T | undefined) =>
    set((now) => withEntry(now, number, value));
  const request = async (number: number) => {
    if (names === undefined) return conn.request("github.summary", { project_id: projectId, kind: "issue", number });
    const issue = names.find((it) => it.number === number);
    if (issue === undefined) throw new RpcFailure("not_found", `There was no issue #${number} when this was proposed.`);
    return conn.request("local_issues.follow", { project_id: projectId, issue });
  };
  const ask = (number: number) => {
    put(setProblems, number, undefined);
    // A kept issue can be GitHub's by now, and its old summary must not start meanwhile.
    if (names !== undefined) put(setSeen, number, undefined);
    request(number).then(
      (found) => {
        kept.put(projectId, found);
        if (live) put(setSeen, number, found);
      },
      (error: unknown) => {
        if (!live || untrack(seen).has(number)) return;
        const missing = error instanceof RpcFailure && error.code === "not_found";
        put(setProblems, number, { message: messageOf(error), missing });
      },
    );
  };
  if (names !== undefined)
    onEvent(conn, "local_issues.changed", (changed) => {
      if (changed.project_id === projectId && names.some((it) => it.number === changed.number)) ask(changed.number);
    });
  for (const number of numbers) {
    // What was last seen under a kept issue's number can be another device's, or posted since.
    const known = names === undefined ? kept.get(projectId, "issue", number, local) : undefined;
    if (known !== undefined) put(setSeen, number, known.summary);
    ask(number);
  }
  return {
    of: (number: number) => seen().get(number),
    problem: (number: number) => problems().get(number),
    ask,
  };
}

/** Stacked issue circles: several issues, one session. */
function BatchMark() {
  return (
    <svg class="icon issue-mark issue-mark-draft" viewBox="0 0 24 24" aria-hidden="true">
      <circle cx="9" cy="12" r="6" />
      <path d="M14.5 6.6a6 6 0 0 1 0 10.8" />
    </svg>
  );
}

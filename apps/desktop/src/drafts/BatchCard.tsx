import { type Accessor, createMemo, createSignal, For, onCleanup, type Setter, Show } from "solid-js";
import { useConnection } from "../client/connection";
import { issuesOf } from "../github/links";
import { STALE_MS, summariesFor } from "../panel/summaries";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { StepStatus } from "../protocol/StepStatus";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { useDraftsEnv } from "./context";
import { IssueMark, stateWord } from "./icons";
import "./drafts.css";

/**
 * Issues Claude proposed for one session, as the GitHub page's ticks would pick them: the owner
 * unticks any, then starts one session and worktree for the rest, or a session each.
 */
export function BatchCard(props: {
  issues: number[];
  reason: string;
  status: StepStatus;
  /** The chat's project; unknown while its session loads. */
  projectId?: string;
  /** The issues the owner unticked, kept by the chat as its rows come and go. */
  unticked: [Accessor<number[]>, Setter<number[]>];
}) {
  const working = () => props.status === "pending" || props.status === "running";
  return (
    <Show
      when={props.status === "done" && props.projectId}
      fallback={
        <div class="draft-card draft-quiet">
          <div class="draft-head">
            <BatchMark />
            <span class="draft-title">{titleOf(props.issues)}</span>
            <span class="draft-meta">
              {working() ? "Proposing…" : props.status === "done" ? props.reason : "Couldn't propose these issues"}
            </span>
          </div>
        </div>
      }
    >
      {(projectId) => <Ready {...props} projectId={projectId()} />}
    </Show>
  );
}

const titleOf = (issues: number[]) => (issues.length === 1 ? "1 issue" : `${issues.length} issues`) + " for one session";

function Ready(props: {
  issues: number[];
  reason: string;
  projectId: string;
  unticked: [Accessor<number[]>, Setter<number[]>];
}) {
  const env = useDraftsEnv();
  const summaries = useSummaries(() => props.projectId, () => props.issues);
  const [unticked, setUnticked] = props.unticked;
  const [starting, setStarting] = createSignal(false);
  const [problem, setProblem] = createSignal<string>();

  const holder = (number: number) => {
    const marked = summaries.of(number)?.session_id;
    if (marked !== undefined) return marked;
    return env
      .sessions()
      .find((s) => s.project_id === props.projectId && !s.archived && issuesOf(s).some((issue) => issue.number === number))?.id;
  };
  const free = (number: number) => {
    const id = holder(number);
    const state = summaries.of(number)?.state;
    return (id === undefined || env.leftover(id)) && (state === undefined || state === "open");
  };
  const ticked = createMemo(() => props.issues.filter((n) => free(n) && !unticked().includes(n)));
  const toggle = (number: number) =>
    setUnticked((now) => (now.includes(number) ? now.filter((n) => n !== number) : [...now, number]));
  // Once none is left to start, the card points at the session they went to.
  const started = createMemo(() => {
    if (props.issues.some(free)) return undefined;
    const ids = new Set(props.issues.map(holder).filter((id) => id !== undefined));
    return ids.size === 1 ? [...ids][0] : undefined;
  });
  const settled = () => !props.issues.some(free);

  const linkOf = (number: number): GithubLink => {
    const known = summaries.of(number);
    const repo = env.repoOf(props.projectId);
    return {
      kind: "issue",
      number,
      title: known?.title ?? `#${number}`,
      url: known?.url ?? (repo === undefined ? "" : `https://github.com/${repo}/issues/${number}`),
      ...(known === undefined ? {} : { state: known.state }),
    };
  };

  function start(together: boolean) {
    const startIssues = env.startIssues;
    if (startIssues === undefined || ticked().length === 0) return;
    setStarting(true);
    setProblem();
    startIssues(props.projectId, ticked().map(linkOf), together).then(
      (failed) => {
        setStarting(false);
        if (failed.length > 0) {
          const numbers = failed.map((f) => `#${f.link.number}`).join(", ");
          setProblem(`${numbers} did not start: ${failed[0]!.message}`);
        }
      },
      (error: unknown) => {
        setStarting(false);
        setProblem(messageOf(error));
      },
    );
  }

  return (
    <div class="draft-card batch-card" aria-label="Issues for one session">
      <div class="draft-head">
        <BatchMark />
        <span class="draft-title">{titleOf(props.issues)}</span>
        <span class="draft-acts">
          <Show when={!settled() && env.startIssues !== undefined}>
            <Show
              when={ticked().length > 1}
              fallback={
                <Button kind="primary" size="sm" disabled={starting() || ticked().length === 0} onClick={() => start(true)}>
                  {starting() ? "Starting…" : "Start session"}
                </Button>
              }
            >
              <Button size="sm" disabled={starting()} onClick={() => start(false)}>
                {`${ticked().length} sessions`}
              </Button>
              <Button kind="primary" size="sm" disabled={starting()} onClick={() => start(true)}>
                {starting() ? "Starting…" : "One session"}
              </Button>
            </Show>
          </Show>
          <Show when={started()}>
            {(id) => (
              <Button size="sm" onClick={() => env.showSession(id())}>
                Open session
              </Button>
            )}
          </Show>
        </span>
        <span class="draft-meta">{props.reason}</span>
      </div>
      <Show when={problem()}>{(text) => <p class="draft-problem">{text()}</p>}</Show>
      <ul class="batch-rows">
        <For each={props.issues}>
          {(number) => {
            const summary = () => summaries.of(number);
            const state = () => summary()?.state;
            const locked = () => !free(number);
            const why = () => {
              if (holder(number) !== undefined && !free(number)) return "In a session";
              const now = state();
              return now !== undefined && now !== "open" ? stateWord(now) : undefined;
            };
            return (
              <li classList={{ "batch-off": locked() || unticked().includes(number) }}>
                <button
                  type="button"
                  role="checkbox"
                  class="batch-tick"
                  aria-checked={!locked() && !unticked().includes(number)}
                  aria-label={`Include #${number}`}
                  title={why()}
                  disabled={locked() || starting()}
                  onClick={() => toggle(number)}
                >
                  <TickMark />
                </button>
                <button
                  type="button"
                  class="batch-row"
                  title={summaries.problem(number) ?? summary()?.title}
                  onClick={() => env.openIssue(linkOf(number))}
                >
                  <IssueMark state={state() ?? "open"} muted={state() === undefined} label={state() && stateWord(state()!)} />
                  <span class="batch-title">{summary()?.title ?? `Issue #${number}`}</span>
                  <Show when={why()}>{(text) => <span class="batch-why">{text()}</span>}</Show>
                  <span class="batch-number">{`#${number}`}</span>
                </button>
              </li>
            );
          }}
        </For>
      </ul>
    </div>
  );
}

/** Each issue's summary as last seen, asked again when there is none or it is stale. */
function useSummaries(projectId: () => string, numbers: () => number[]) {
  const conn = useConnection();
  const kept = summariesFor(conn);
  const [seen, setSeen] = createSignal<ReadonlyMap<number, GithubSummary>>(new Map());
  const [problems, setProblems] = createSignal<ReadonlyMap<number, string>>(new Map());
  let live = true;
  onCleanup(() => (live = false));
  const project = projectId();
  const put = <T,>(set: Setter<ReadonlyMap<number, T>>, number: number, value: T) =>
    set((now) => new Map(now).set(number, value));
  for (const number of numbers()) {
    const known = kept.get(project, "issue", number);
    if (known !== undefined) put(setSeen, number, known.summary);
    if (known !== undefined && Date.now() - known.at <= STALE_MS) continue;
    conn.request("github.summary", { project_id: project, kind: "issue", number }).then(
      (found) => {
        kept.put(project, found);
        if (live) put(setSeen, number, found);
      },
      (error: unknown) => {
        if (live) put(setProblems, number, messageOf(error));
      },
    );
  }
  return {
    of: (number: number) => seen().get(number),
    problem: (number: number) => problems().get(number),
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

function TickMark() {
  return (
    <svg class="icon" viewBox="0 0 24 24" aria-hidden="true">
      <path d="m6 12.5 4 4 8-9" />
    </svg>
  );
}

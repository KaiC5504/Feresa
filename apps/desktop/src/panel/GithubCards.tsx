import { type Accessor, createEffect, createMemo, createSignal, For, on, onCleanup, Show } from "solid-js";
import { useConnection } from "../client/connection";
import { IssueMark, PullMark, stateWord } from "../drafts/icons";
import { issuesOf } from "../github/links";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { ThreadStatus } from "../protocol/ThreadStatus";
import type { Session } from "../protocol/Session";
import { messageOf } from "../state/app";
import { STALE_MS, summariesFor } from "./summaries";
import "./panel.css";

const WORKING = new Set<ThreadStatus>(["starting", "running", "resuming"]);

/**
 * Counts the session's turns as they end, so its GitHub rows read GitHub again then; never on a timer.
 * One for the panel, made only while the session has issues or a pull request.
 */
export function createPanelTurns(sessionId: string, session: () => Session | undefined): Accessor<number> {
  const linked = createMemo(() => {
    const shown = session();
    return shown !== undefined && (issuesOf(shown).length > 0 || shown.pull !== undefined);
  });
  const turns = createMemo(() => (linked() ? createTurnEnds(sessionId) : undefined));
  return () => turns()?.() ?? 0;
}

function createTurnEnds(sessionId: string): Accessor<number> {
  const conn = useConnection();
  const [turns, setTurns] = createSignal(0);
  const was = new Map<string, ThreadStatus>();
  onCleanup(
    conn.on("thread.changed", (thread) => {
      if (thread.session_id !== sessionId) return;
      const before = was.get(thread.id);
      was.set(thread.id, thread.status);
      if (before !== undefined && WORKING.has(before) && !WORKING.has(thread.status)) setTurns((n) => n + 1);
    }),
  );
  // A turn already under way when the rows open counts once it ends. An event that came first is
  // newer; without the list, only turns seen starting count.
  conn.request("thread.list", { session_id: sessionId }).then(
    (threads) => {
      for (const thread of threads) if (!was.has(thread.id)) was.set(thread.id, thread.status);
    },
    () => {},
  );
  return turns;
}

/** The session's issues, one line each; a click opens one on the GitHub page. */
export function IssuesCard(props: { session: Session; turns: number; onOpen(link: GithubLink): void }) {
  // Keyed on the numbers, as every session update brings fresh link objects.
  const numbers = createMemo(
    () => issuesOf(props.session).map((link) => link.number),
    [],
    { equals: (a, b) => a.length === b.length && a.every((n, i) => n === b[i]) },
  );
  return (
    <Show when={numbers().length > 0}>
      <section class="panel-card" aria-label={numbers().length === 1 ? "Issue" : "Issues"}>
        <h2 class="panel-sec">
          <span>{numbers().length === 1 ? "Issue" : "Issues"}</span>
          <Show when={numbers().length > 1}>
            <span class="panel-count">{numbers().length}</span>
          </Show>
        </h2>
        <IssueRows session={props.session} numbers={numbers()} turns={props.turns} onOpen={props.onOpen} />
      </section>
    </Show>
  );
}

function IssueRows(props: { session: Session; numbers: number[]; turns: number; onOpen(link: GithubLink): void }) {
  return (
    <div class="panel-gh-rows">
      <For each={props.numbers}>
        {(number) => (
          <GithubRow
            link={issuesOf(props.session).find((issue) => issue.number === number)!}
            projectId={props.session.project_id}
            turns={props.turns}
            onOpen={props.onOpen}
          />
        )}
      </For>
    </div>
  );
}

/**
 * An issue or pull request on one line: its state, its title as GitHub has it now, and its number.
 * It shows the summary last seen at once, and asks GitHub again only when it has none, when one of
 * the session's turns ends, when the core's stored state or title disagrees, or when its copy is stale.
 */
export function GithubRow(props: { link: GithubLink; projectId: string; turns: number; onOpen(link: GithubLink): void }) {
  const conn = useConnection();
  const summaries = summariesFor(conn);
  const kept = summaries.get(props.projectId, props.link.kind, props.link.number);
  const [summary, setSummary] = createSignal<GithubSummary | undefined>(kept?.summary);
  const [problem, setProblem] = createSignal<string>();
  let asked = 0;
  let answered = 0;
  // The core brings a pull request's stored link up to GitHub's answer and says so before the
  // answer itself arrives: a change while a request is out is weighed once that answer is in.
  let movedMeanwhile = false;
  // An answer can land after the row is gone, and its link with it: it is kept and nothing more.
  let live = true;
  onCleanup(() => (live = false));
  const ask = () => {
    const mine = ++asked;
    const projectId = props.projectId;
    conn.request("github.summary", { project_id: projectId, kind: props.link.kind, number: props.link.number }).then(
      (found) => {
        if (mine !== asked) return;
        summaries.put(projectId, found);
        if (!live) return;
        answered = mine;
        setSummary(found);
        setProblem();
        if (movedMeanwhile) {
          movedMeanwhile = false;
          if (disagrees()) ask();
        }
      },
      (error: unknown) => {
        if (!live || mine !== asked) return;
        answered = mine;
        movedMeanwhile = false;
        setProblem(messageOf(error));
      },
    );
  };
  // Only a link with a state is one the core keeps current; the others keep the words they were made with.
  const disagrees = () => {
    const seen = summary();
    return props.link.state !== undefined && seen !== undefined && (props.link.state !== seen.state || props.link.title !== seen.title);
  };
  if (kept === undefined || Date.now() - kept.at > STALE_MS || disagrees()) ask();
  createEffect(on(() => props.turns, ask, { defer: true }));
  const stored = createMemo(() => ({ state: props.link.state, title: props.link.title }), undefined, {
    equals: (a, b) => a.state === b.state && a.title === b.title,
  });
  createEffect(
    on(
      stored,
      () => {
        if (answered !== asked) movedMeanwhile = true;
        else if (disagrees()) ask();
      },
      { defer: true },
    ),
  );
  const title = () => summary()?.title ?? props.link.title;
  const state = () => summary()?.state ?? props.link.state;
  const checks = () => (summary()?.kind === "pull" ? summary()?.checks?.state : undefined);
  return (
    <button type="button" class="panel-gh-row" title={problem() ?? title()} onClick={() => props.onOpen(props.link)}>
      {props.link.kind === "issue" ? (
        <IssueMark state={state() ?? "open"} muted={state() === undefined} label={state() && stateWord(state()!)} />
      ) : (
        <PullMark
          state={state() ?? "open"}
          draft={summary()?.draft}
          muted={state() === undefined}
          label={state() && stateWord(state()!)}
        />
      )}
      <span class="panel-gh-title" data-truncate>
        {title()}
      </span>
      <span class="panel-gh-number">
        <Show when={checks()}>
          {(checks) => <span class={`panel-gh-dot panel-gh-dot-${checks()}`} role="img" aria-label={checkWords[checks()]} />}
        </Show>
        {`#${props.link.number}`}
      </span>
    </button>
  );
}

const checkWords = {
  pending: "Checks running",
  success: "Checks passed",
  failure: "Checks failed",
  neutral: "Checks done",
} as const;

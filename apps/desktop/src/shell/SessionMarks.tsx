import { type Accessor, createEffect, createMemo, createSignal, mapArray, on, onCleanup, Show } from "solid-js";
import { Counts } from "../chat/DiffView";
import { type Connection, useConnection } from "../client/connection";
import { checkWords, IssueMark, PullMark, stateWord } from "../drafts/icons";
import type { MenuEntry, Point } from "../flows/Menu";
import { isLocal, issuesOf, sameItem } from "../github/links";
import { createChangesStore } from "../panel/changesStore";
import { STALE_MS, summariesFor } from "../panel/summaries";
import type { GithubLink } from "../protocol/GithubLink";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Session } from "../protocol/Session";
import type { ThreadStatus } from "../protocol/ThreadStatus";
import { messageOf } from "../state/app";
import "./SessionMarks.css";

const WORKING = new Set<ThreadStatus>(["starting", "running", "resuming"]);
/** How often GitHub is asked again while a pull request's checks run. */
const CHECKS_MS = 60_000;
/** How often it is asked for checks that are not there yet: they come a moment after the push. */
const CHECKS_LOOKS = 2;

/**
 * What the session works on, small at the end of the tab row: its issues, then its pull request, or
 * its changes until it has one. A click opens it. Made afresh for each session.
 */
export function SessionMarks(props: {
  session: Session;
  /** The core is still making the session, so there is nothing to ask about yet. */
  making?: boolean;
  /** The other device that keeps the session's issues, when its project here has issues of its own. */
  keptOn?: string;
  onOpen(link: GithubLink): void;
  onReview(): void;
  /** Lists the issues, when there are several. */
  onMenu(at: Point, entries: MenuEntry[]): void;
}) {
  const turns = createTurns(props.session.id, () => props.session);
  // Keyed on what each names, as every session update brings fresh link objects.
  const nameOf = (link: GithubLink) => `${isLocal(link) ? "local-" : ""}${link.number}`;
  const names = createMemo(
    () => issuesOf(props.session).map(nameOf),
    [],
    { equals: (a, b) => a.length === b.length && a.every((n, i) => n === b[i]) },
  );
  const issues = createMemo(
    mapArray(names, (name) =>
      createLinkSummary(() => issuesOf(props.session).find((link) => nameOf(link) === name), props.session.project_id, turns, () => props.keptOn),
    ),
  );
  return (
    <div class="session-marks">
      <Show when={issues().length === 1 && issues()[0]} keyed>
        {(issue) => (
          <button
            type="button"
            class="session-mark"
            title={issue.hint()}
            aria-label={issue.name()}
            aria-disabled={issue.elsewhere() !== undefined || undefined}
            onClick={() => issue.elsewhere() === undefined && props.onOpen(issue.link())}
          >
            <IssueMark state={issue.state() ?? "open"} muted={issue.state() === undefined} />
            {`#${issue.link().number}`}
          </button>
        )}
      </Show>
      <Show when={issues().length > 1}>
        <IssuesMark issues={issues()} onOpen={props.onOpen} onMenu={props.onMenu} />
      </Show>
      <Show
        when={props.session.pull?.number}
        keyed
        fallback={
          <Show when={!props.making}>
            <ChangesMark sessionId={props.session.id} folder={props.session.works_in} onReview={props.onReview} />
          </Show>
        }
      >
        {(_number) => (
          <PullButton pull={createLinkSummary(() => props.session.pull, props.session.project_id, turns)} onOpen={props.onOpen} />
        )}
      </Show>
    </div>
  );
}

function IssuesMark(props: {
  issues: LinkSummary[];
  onOpen(link: GithubLink): void;
  onMenu(at: Point, entries: MenuEntry[]): void;
}) {
  // One still open keeps the mark open.
  const lead = () => props.issues.find((issue) => issue.state() === "open") ?? props.issues[0]!;
  return (
    <button
      type="button"
      class="session-mark"
      title={`${props.issues.length} issues`}
      aria-label={`${props.issues.length} issues`}
      aria-haspopup="menu"
      onClick={(event) => {
        const box = event.currentTarget.getBoundingClientRect();
        props.onMenu(
          { x: box.left, y: box.bottom + 4 },
          props.issues.map((issue) => ({
            label: issue.title(),
            detail: [`#${issue.link().number}`, issue.elsewhere()].filter((word) => word !== undefined).join(" · "),
            icon: () => (
              <IssueMark
                state={issue.state() ?? "open"}
                muted={issue.state() === undefined}
                label={issue.state() && stateWord(issue.state()!)}
              />
            ),
            onSelect: () => {
              if (issue.elsewhere() === undefined) props.onOpen(issue.link());
            },
          })),
        );
      }}
    >
      <IssueMark state={lead().state() ?? "open"} muted={lead().state() === undefined} />
      {props.issues.length}
    </button>
  );
}

function PullButton(props: { pull: LinkSummary; onOpen(link: GithubLink): void }) {
  const pull = props.pull;
  return (
    <button
      type="button"
      class={`session-mark session-mark-pull ${pull.checks() === undefined ? "" : `session-mark-${pull.checks()}`}`}
      title={pull.hint()}
      aria-label={pull.name()}
      onClick={() => props.onOpen(pull.link())}
    >
      <PullMark state={pull.state() ?? "open"} draft={pull.draft()} muted={pull.state() === undefined} checks={pull.checks()} />
      {`#${pull.link().number}`}
    </button>
  );
}

type Totals = { added: number; removed: number };
// The last totals of each session, so a switch back shows them at once and the marks beside them stay put.
const lastTotals = new WeakMap<Connection, Map<string, Totals>>();

/** The lines added and removed; nothing where there are none or the folder has no git. */
function ChangesMark(props: { sessionId: string; folder: string | undefined; onReview(): void }) {
  const conn = useConnection();
  const store = createChangesStore(conn, props.sessionId, () => props.folder);
  if (!lastTotals.has(conn)) lastTotals.set(conn, new Map());
  const kept = lastTotals.get(conn)!;
  const totals = createMemo<Totals | undefined>((last) => {
    const files = store.changes()?.files;
    if (files === undefined) return last;
    const now = files.reduce((sum, file) => ({ added: sum.added + file.added, removed: sum.removed + file.removed }), {
      added: 0,
      removed: 0,
    });
    if (files.length === 0) kept.delete(props.sessionId);
    else kept.set(props.sessionId, now);
    return files.length === 0 ? undefined : now;
  }, kept.get(props.sessionId));
  return (
    <Show when={totals()}>
      {(totals) => (
        <button
          type="button"
          class="session-mark session-mark-changes"
          title="Review changes"
          aria-label={`Review changes, +${totals().added} −${totals().removed}`}
          onClick={() => props.onReview()}
        >
          <Counts added={totals().added} removed={totals().removed} />
        </button>
      )}
    </Show>
  );
}

/** Counts the session's turns as they end; watches only while the session has issues or a pull request. */
function createTurns(sessionId: string, session: () => Session): Accessor<number> {
  const linked = createMemo(() => issuesOf(session()).length > 0 || session().pull !== undefined);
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

type LinkSummary = ReturnType<typeof createLinkSummary>;

/**
 * An issue or pull request as it is now, on GitHub or kept by Feresa. It gives the summary last seen
 * at once, and asks again only when it has none, when one of the session's turns ends, when the core's stored
 * state or title disagrees, when its copy is stale, or every minute while checks run or may be coming.
 */
function createLinkSummary(
  current: () => GithubLink | undefined,
  projectId: string,
  turns: Accessor<number>,
  keptOn: Accessor<string | undefined> = () => undefined,
) {
  // The link can go a moment before what shows it does.
  const link = createMemo<GithubLink>((last) => current() ?? last, current()!);
  const conn = useConnection();
  const summaries = summariesFor(conn);
  const kept = summaries.get(projectId, link().kind, link().number, isLocal(link()));
  const [found, setFound] = createSignal<GithubSummary | undefined>(kept?.summary);
  // A session that came from another device can name an issue left there, whose number is another's here.
  const isAnother = () => found() !== undefined && isLocal(link()) && !sameItem(link(), found()!);
  const summary = () => (isAnother() ? undefined : found());
  const elsewhere = () => {
    if (!isLocal(link())) return undefined;
    if (keptOn() !== undefined) return `Kept on ${keptOn()}`;
    return isAnother() ? "Kept on another device" : undefined;
  };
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
    const method = isLocal(link()) ? "local_issues.summary" : "github.summary";
    conn.request(method, { project_id: projectId, kind: link().kind, number: link().number }).then(
      (fresh) => {
        if (mine !== asked) return;
        summaries.put(projectId, fresh);
        if (!live) return;
        answered = mine;
        setFound(fresh);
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
    return link().state !== undefined && seen !== undefined && (link().state !== seen.state || link().title !== seen.title);
  };
  const running = () => (summary()?.checks?.pending ?? 0) > 0;
  if (kept === undefined || Date.now() - kept.at > (running() ? CHECKS_MS : STALE_MS) || disagrees()) ask();
  createEffect(on(turns, ask, { defer: true }));
  const stored = createMemo(() => ({ state: link().state, title: link().title }), undefined, {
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
  const title = () => summary()?.title ?? link().title;
  const state = () => summary()?.state ?? link().state;
  // Once merged or closed, how its checks went no longer matters.
  const checks = createMemo(() => {
    const seen = summary()?.checks?.state;
    return state() === "open" && seen !== "neutral" ? seen : undefined;
  });
  // One failed check says "failed" while others still run, so what is left counts, not the state.
  const awaited = createMemo(() => {
    if (link().kind !== "pull" || state() !== "open" || summary() === undefined) return undefined;
    return running() ? "running" : summary()!.checks === undefined ? "coming" : undefined;
  });
  createEffect(() => {
    const wait = awaited();
    if (wait === undefined || (wait === "coming" && kept !== undefined && turns() === 0)) return;
    let left = wait === "coming" ? CHECKS_LOOKS : Infinity;
    const timer = setInterval(() => {
      if (document.visibilityState !== "visible") return;
      ask();
      if (--left === 0) clearInterval(timer);
    }, CHECKS_MS);
    onCleanup(() => clearInterval(timer));
  });
  const words = () =>
    [state() && stateWord(state()!), checks() && checkWords[checks()!], elsewhere()].filter((word) => word !== undefined);
  return {
    link,
    /** Where the issue is instead, when this device's page would show another one. */
    elsewhere,
    title,
    state,
    checks,
    draft: () => summary()?.draft,
    hint: () => (problem() === undefined ? [title(), ...words()] : [problem(), elsewhere()]).filter((word) => word !== undefined).join(" · "),
    name: () => [`${link().kind === "issue" ? "Issue" : "Pull request"} #${link().number}: ${title()}`, ...words()].join(", "),
  };
}

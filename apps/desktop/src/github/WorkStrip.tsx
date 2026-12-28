import { createMemo, createSignal, For, type JSX, Match, onMount, Show, Switch } from "solid-js";
import { useConnection } from "../client/connection";
import type { GithubLabel } from "../protocol/GithubLabel";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Session } from "../protocol/Session";
import type { WorkIssue } from "../protocol/WorkIssue";
import type { WorkThrough as Work } from "../protocol/WorkThrough";
import { messageOf } from "../state/app";
import { StatusMark } from "../ui/StatusMark";
import { linkedSession } from "./GithubList";
import { GhIcon } from "./icons";
import { isLow, isRare, LOW, RARE } from "./lists";
import { Labels, labelColor, Problem, SkeletonRows } from "./parts";
import { keepPicks, picksOf, workThroughsOf } from "./workThroughs";
import "./workStrip.css";

const AT_ONCE = [1, 2, 3];

type Places = { onOpenIssue(number: number): void; onGoToSession(sessionId: string): void };

/** The strip above the issues: sets Claude to work through them, then says how far it is. */
export function WorkStrip(props: { projectId: string; sessions: Session[] } & Places) {
  const store = workThroughsOf(useConnection());
  const now = () => store.all()?.get(props.projectId);
  const [open, setOpen] = createSignal(false);
  const [asking, setAsking] = createSignal(false);
  const [problem, setProblem] = createSignal<string>();

  async function act(call: Promise<void>, then?: () => void) {
    setAsking(true);
    setProblem();
    try {
      await call;
      then?.();
    } catch (error) {
      setProblem(messageOf(error));
    } finally {
      setAsking(false);
    }
  }

  const toggle = (shown: string, hidden: string) => (
    <button type="button" class="gh-pill gh-ghost" aria-expanded={open()} onClick={() => setOpen((is) => !is)}>
      {open() ? shown : hidden}
    </button>
  );

  return (
    <Show when={store.all()}>
      <section class="work" aria-label="Claude works through the issues">
        <Show
          when={now()}
          fallback={
            <>
              <div class="work-line">
                <GhIcon name="list" class="work-dim" />
                <span class="work-title">Let Claude work through the issues</span>
                <span class="gh-space" />
                {toggle("Cancel", "Set up")}
              </div>
              <Show when={open()}>
                <SetUp
                  projectId={props.projectId}
                  sessions={props.sessions}
                  load={() => store.issues(props.projectId)}
                  starting={asking()}
                  onStart={(issues, atOnce) => void act(store.start(props.projectId, issues, atOnce), () => setOpen(false))}
                  onOpenIssue={props.onOpenIssue}
                />
              </Show>
            </>
          }
        >
          {(work) => (
            <>
              <div class="work-line">
                <Show
                  when={!allDone(work())}
                  fallback={<GhIcon name="check" class="work-dim" />}
                >
                  <StatusMark status={markOf(work())} label={work().state === "ended" ? "Ended" : "Under way"} />
                </Show>
                <span class="work-title">{titleOf(work())}</span>
                <span class="work-now">
                  <Doing work={work()} />
                </span>
                <span class="gh-space" />
                {toggle("Hide", "Show")}
                <Show when={work().state === "on"}>
                  <button type="button" class="gh-pill" disabled={asking()} onClick={() => void act(store.stop(props.projectId))}>
                    {stopWords(work())}
                  </button>
                </Show>
                <Show when={work().state === "ended"}>
                  <button
                    type="button"
                    class="gh-icon-button"
                    aria-label="Dismiss"
                    title="Dismiss"
                    disabled={asking()}
                    onClick={() => void act(store.clear(props.projectId), () => setOpen(false))}
                  >
                    <GhIcon name="cross" />
                  </button>
                </Show>
              </div>
              <Show when={open()}>
                <ul class="work-list work-part" aria-label="Issues">
                  <For each={work().issues}>
                    {(issue) => <Taken issue={issue} onOpenIssue={props.onOpenIssue} onGoToSession={props.onGoToSession} />}
                  </For>
                </ul>
              </Show>
            </>
          )}
        </Show>
        <Show when={problem()}>
          {(message) => (
            <p class="work-problem" role="alert">
              {message()}
            </p>
          )}
        </Show>
      </section>
    </Show>
  );
}

const those = (work: Work, state: WorkIssue["state"]) => work.issues.filter((issue) => issue.state === state);

const allDone = (work: Work) => work.state === "ended" && those(work, "done").length === work.issues.length;

function titleOf(work: Work) {
  const count = work.issues.length;
  if (allDone(work)) return count === 1 ? "The issue is done" : `All ${count} issues are done`;
  return `${those(work, "done").length} of ${count} done`;
}

function markOf(work: Work) {
  if (those(work, "working").length > 0) return "running";
  return those(work, "needs_you").length > 0 ? "needs_you" : "idle";
}

function stopWords(work: Work) {
  const working = those(work, "working").length;
  if (working === 0) return "Stop";
  return working === 1 ? "Stop after this one" : "Stop after these";
}

const numbers = (issues: WorkIssue[]) => issues.map((issue) => `#${issue.link.number}`).join(", ");

function Doing(props: { work: Work }) {
  const parts = () => {
    const working = those(props.work, "working");
    const waiting = those(props.work, "needs_you");
    const found: { text: string; tone?: string }[] = [];
    if (working.length > 0) {
      found.push({ text: `${props.work.state === "stopping" ? "Stops after" : "Working on"} ${numbers(working)}` });
    }
    if (waiting.length > 0) {
      found.push({ text: `${numbers(waiting)} ${waiting.length === 1 ? "needs" : "need"} you`, tone: "work-need" });
    }
    if (props.work.held !== undefined) found.push({ text: props.work.held });
    return found;
  };
  return (
    <For each={parts()}>
      {(part, at) => (
        <>
          <Show when={at() > 0}> · </Show>
          <span class={part.tone}>{part.text}</span>
        </>
      )}
    </For>
  );
}

/** An issue of the run, which opens its session, or the issue while it has none. */
function Taken(props: { issue: WorkIssue } & Places) {
  const words = () => {
    const { state, note, merged_in } = props.issue;
    if (merged_in !== undefined) return `Merged in #${merged_in}`;
    if (note !== undefined) return note;
    return state === "working" ? "Working" : state === "needs_you" ? "Asks you something" : "";
  };
  return (
    <li>
      <button
        type="button"
        class="work-row"
        classList={{ "work-off": props.issue.state === "left" }}
        onClick={() => {
          const { session_id, state, link } = props.issue;
          if (session_id !== undefined && state !== "left") props.onGoToSession(session_id);
          else props.onOpenIssue(link.number);
        }}
      >
        <span class="work-mark">
          <Switch>
            <Match when={props.issue.state === "working"}>
              <StatusMark status="running" />
            </Match>
            <Match when={props.issue.state === "needs_you"}>
              <StatusMark status="needs_you" />
            </Match>
            <Match when={props.issue.state === "done"}>
              <GhIcon name="check" class="work-dim" />
            </Match>
          </Switch>
        </span>
        <span class="gh-mono work-dim">#{props.issue.link.number}</span>
        <span class="work-name">{props.issue.link.title}</span>
        <Show when={props.issue.state !== "waiting"} fallback={<LabelsOf labels={props.issue.labels} />}>
          <span class="work-said" classList={{ "work-need": props.issue.state === "needs_you" }}>
            {words()}
          </span>
        </Show>
      </button>
    </li>
  );
}

const LabelsOf = (props: { labels: GithubLabel[] }) => (
  <span class="work-labels">
    <Labels labels={props.labels} />
  </span>
);

function SetUp(props: {
  projectId: string;
  sessions: Session[];
  load(): Promise<GithubSummary[]>;
  starting: boolean;
  onStart(issues: number[], atOnce: number): void;
  onOpenIssue(number: number): void;
}) {
  const [found, setFound] = createSignal<GithubSummary[]>();
  const [failed, setFailed] = createSignal<string>();
  const [picks, setPicks] = createSignal(picksOf(props.projectId));
  const pick = (change: Partial<ReturnType<typeof picks>>) =>
    keepPicks(props.projectId, setPicks((before) => ({ ...before, ...change })));

  async function load() {
    setFailed();
    try {
      setFound(await props.load());
    } catch (error) {
      setFailed(messageOf(error));
    }
  }
  onMount(() => void load());

  const free = createMemo(() => found()?.filter((issue) => linkedSession(issue, props.sessions, props.projectId) === undefined));
  const labels = createMemo(() => {
    const counted = new Map<string, { label: GithubLabel; count: number }>();
    for (const label of free()?.flatMap((issue) => issue.labels) ?? []) {
      const one = counted.get(label.name) ?? { label, count: 0 };
      counted.set(label.name, { ...one, count: one.count + 1 });
    }
    return [...counted.values()].sort((a, b) => b.count - a.count).map((one) => one.label);
  });
  // A label remembered from before that no free issue has any more would leave an empty list.
  const label = () => labels().find((one) => one.name === picks().label)?.name;
  const shown = createMemo(() => {
    const only = label();
    return free()?.filter((issue) => only === undefined || issue.labels.some((one) => one.name === only)) ?? [];
  });
  // Rare or waiting ones are worked on only when asked for, one by one or by their label.
  const apart = (issue: GithubSummary) => isLow(issue) || isRare(issue);
  const askedFor = () => [LOW, RARE].includes(label()?.toLowerCase() ?? "");
  const ticked = (issue: GithubSummary) =>
    picks().ticked.includes(issue.number) || (!picks().unticked.includes(issue.number) && (!apart(issue) || askedFor()));
  const tick = (issue: GithubSummary, on: boolean) => {
    const without = (numbers: number[]) => numbers.filter((number) => number !== issue.number);
    const unticked = without(picks().unticked);
    const byHand = without(picks().ticked);
    pick(on ? { unticked, ticked: apart(issue) ? [...byHand, issue.number] : byHand } : { unticked: [...unticked, issue.number], ticked: byHand });
  };
  const chosen = () => shown().filter(ticked);

  const chip = (on: () => boolean, press: () => void, words: JSX.Element) => (
    <button type="button" class="work-chip" aria-pressed={on()} onClick={press}>
      {words}
    </button>
  );

  return (
    <Switch>
      <Match when={failed()}>
        {(message) => (
          <div class="work-part">
            <Problem message={message()} onRetry={() => void load()} />
          </div>
        )}
      </Match>
      <Match when={free() === undefined}>
        <div class="work-part" aria-busy="true">
          <SkeletonRows count={3} />
        </div>
      </Match>
      <Match when={free()!.length === 0}>
        <p class="work-part work-dim">No open issue of yours is free. Those already in a session, or by someone else, are left alone.</p>
      </Match>
      <Match when={true}>
        <div class="work-part work-options">
          <span class="work-dim">Work on</span>
          <div class="work-chips" role="group" aria-label="Work on">
            {chip(() => label() === undefined, () => pick({ label: undefined }), "All issues")}
            <For each={labels()}>
              {(one) =>
                chip(
                  () => label() === one.name,
                  () => pick({ label: one.name }),
                  <>
                    <i style={{ background: labelColor(one.color) }} />
                    {one.name}
                  </>,
                )
              }
            </For>
          </div>
          <span class="work-dim">At once</span>
          <div class="work-chips" role="group" aria-label="At once">
            <For each={AT_ONCE}>{(count) => chip(() => picks().atOnce === count, () => pick({ atOnce: count }), count)}</For>
          </div>
        </div>
        <ul class="work-list work-choose" aria-label="Issues to work on, in this order">
          <For each={shown()}>
            {(issue) => (
              <li class="work-row" classList={{ "work-off": !ticked(issue) }}>
                <button
                  type="button"
                  role="checkbox"
                  class="work-tick"
                  aria-checked={ticked(issue)}
                  aria-label={`Work on #${issue.number}`}
                  onClick={() => tick(issue, !ticked(issue))}
                >
                  <GhIcon name="check" />
                </button>
                <span class="gh-mono work-dim">#{issue.number}</span>
                <button type="button" class="work-name" onClick={() => props.onOpenIssue(issue.number)}>
                  {issue.title}
                </button>
                <LabelsOf labels={issue.labels} />
              </li>
            )}
          </For>
        </ul>
        <div class="work-foot">
          <span class="work-dim">Merges each one by itself once its checks pass</span>
          <button
            type="button"
            class="gh-pill gh-primary"
            disabled={props.starting || chosen().length === 0}
            onClick={() =>
              props.onStart(
                chosen().map((issue) => issue.number),
                picks().atOnce,
              )
            }
          >
            <GhIcon name="play" />
            Start {chosen().length} {chosen().length === 1 ? "issue" : "issues"}
          </button>
        </div>
      </Match>
    </Switch>
  );
}

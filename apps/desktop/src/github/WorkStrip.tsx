import { createMemo, createSignal, For, Match, onMount, Show, Switch } from "solid-js";
import { useConnection } from "../client/connection";
import { count } from "../flows/losses";
import type { GithubLabel } from "../protocol/GithubLabel";
import type { GithubSummary } from "../protocol/GithubSummary";
import type { Session } from "../protocol/Session";
import type { WorkIssue } from "../protocol/WorkIssue";
import type { WorkThrough as Work } from "../protocol/WorkThrough";
import { createAsk } from "../state/ask";
import { Alert } from "../ui/Alert";
import { StatusMark } from "../ui/StatusMark";
import { linkedSession } from "./GithubList";
import { GhIcon } from "./icons";
import { isLow, isRare, LOW, RARE } from "./lists";
import { GhButton, GhIconButton, labelColor, Problem, SkeletonRows } from "./parts";
import { AtOnce, Blocks, Chip, LabelsOf, PickSetUp, Proposed, sessionsOf, Tick } from "./WorkPicks";
import { keepPicks, type Picks, picksOf, workThroughsOf } from "./workThroughs";
import "./workStrip.css";

type Places = { onOpenIssue(number: number): void; onGoToSession(sessionId: string): void };

/** The strip above the issues: sets Claude to work through them, then says how far it is. */
export function WorkStrip(props: { projectId: string; sessions: Session[] } & Places) {
  const store = workThroughsOf(useConnection());
  const now = () => store.all()?.get(props.projectId);
  const [open, setOpen] = createSignal(false);
  const { busy: asking, problem, run } = createAsk();
  const fold = () => setOpen(false);

  const toggle = (shown: string, hidden: string) => (
    <GhButton kind="ghost" expanded={open()} onClick={() => setOpen((is) => !is)}>{open() ? shown : hidden}</GhButton>
  );

  const proposed = () => (now()?.state === "proposed" ? now() : undefined);

  return (
    <Show when={store.all()}>
      <section class="work ui-stack" aria-label="Claude works through the issues">
        <Switch
          fallback={
            <>
              <div class="work-line ui-row">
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
                  onStart={(issues, atOnce) => void run(() => store.start(props.projectId, issues, atOnce).then(fold))}
                  onLetPick={({ howMany, atOnce }, lowToo) =>
                    void run(() =>
                      store.pick(props.projectId, {
                        ...(howMany === "stop" ? {} : { how_many: howMany }),
                        low_too: lowToo,
                        at_once: atOnce,
                        without: [],
                      }),
                    )
                  }
                  onOpenIssue={props.onOpenIssue}
                />
              </Show>
            </>
          }
        >
          <Match when={proposed()}>
            {(work) => (
              <Proposed
                work={work()}
                asking={asking()}
                onPickAgain={(without) => {
                  const { how_many, low_too } = work().pick!;
                  void run(() =>
                    store.pick(props.projectId, {
                      ...(how_many === undefined ? {} : { how_many }),
                      low_too,
                      at_once: work().at_once,
                      without,
                    }),
                  );
                }}
                onStart={(issues) => void run(() => store.startPicked(props.projectId, issues).then(fold))}
                onDrop={(toSetUp) => void run(() => store.clear(props.projectId).then(() => setOpen(toSetUp)))}
                onOpenIssue={props.onOpenIssue}
              />
            )}
          </Match>
          <Match when={now()}>
            {(work) => (
              <>
                <div class="work-line ui-row">
                  <Show
                    when={!allDone(work())}
                    fallback={<GhIcon name="check" class="work-dim" />}
                  >
                    <StatusMark status={markOf(work())} label={work().state === "ended" ? "Ended" : "Under way"} />
                  </Show>
                  <span class="work-title">{titleOf(work())}</span>
                  <span class="work-now ui-cut">
                    <Doing work={work()} />
                  </span>
                  <span class="gh-space" />
                  {toggle("Hide", "Show")}
                  <Show when={work().state === "on"}>
                    <GhButton disabled={asking()} onClick={() => void run(() => store.stop(props.projectId))}>{stopWords(work())}</GhButton>
                  </Show>
                  <Show when={work().state === "ended"}>
                    <GhIconButton
                      icon="cross"
                      label="Dismiss"
                      disabled={asking()}
                      onClick={() => void run(() => store.clear(props.projectId).then(fold))}
                    />
                  </Show>
                </div>
                <Show when={open()}>
                  <Show
                    when={work().pick}
                    fallback={
                      <ul class="work-list work-part" aria-label="Issues">
                        <For each={work().issues}>
                          {(issue) => <Taken issue={issue} onOpenIssue={props.onOpenIssue} onGoToSession={props.onGoToSession} />}
                        </For>
                      </ul>
                    }
                  >
                    <Blocks label="Issues" issues={work().issues}>
                      {(issue) => <Taken issue={issue} onOpenIssue={props.onOpenIssue} onGoToSession={props.onGoToSession} />}
                    </Blocks>
                  </Show>
                </Show>
              </>
            )}
          </Match>
        </Switch>
        <Alert class="work-problem" text={problem()} />
      </section>
    </Show>
  );
}

const those = (work: Work, state: WorkIssue["state"]) => work.issues.filter((issue) => issue.state === state);

const untilStopped = (work: Work) => work.pick !== undefined && work.pick.how_many === undefined;

const allDone = (work: Work) => work.state === "ended" && those(work, "done").length === work.issues.length;

function titleOf(work: Work) {
  const count = work.issues.length;
  if (untilStopped(work)) {
    const done = `${those(work, "done").length} done`;
    return work.state === "on" ? `${done}, until you stop it` : done;
  }
  if (allDone(work)) return count === 1 ? "The issue is done" : `All ${count} issues are done`;
  return `${those(work, "done").length} of ${count} done`;
}

function markOf(work: Work) {
  if (those(work, "working").length > 0 || work.pick?.under_way) return "running";
  return those(work, "needs_you").length > 0 ? "needs_you" : "idle";
}

function stopWords(work: Work) {
  const working = sessionsOf(those(work, "working")).length;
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
    if (props.work.pick?.under_way) found.push({ text: "Picking the next ones" });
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
        <span class="ui-center">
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
        <span class="work-name ui-cut">{props.issue.link.title}</span>
        <Show when={props.issue.state !== "waiting"} fallback={<LabelsOf labels={props.issue.labels} />}>
          <span class="work-said ui-cut" classList={{ "work-need": props.issue.state === "needs_you" }}>
            {words()}
          </span>
        </Show>
        <Show when={props.issue.state === "waiting" && props.issue.why}>{(why) => <span class="work-why">{why()}</span>}</Show>
      </button>
    </li>
  );
}

function SetUp(props: {
  projectId: string;
  sessions: Session[];
  load(): Promise<GithubSummary[]>;
  starting: boolean;
  onStart(issues: number[], atOnce: number): void;
  onLetPick(picks: Picks, lowToo: boolean): void;
  onOpenIssue(number: number): void;
}) {
  const [picks, setPicks] = createSignal(picksOf(props.projectId));
  const pick = (change: Partial<Picks>) => keepPicks(props.projectId, setPicks((before) => ({ ...before, ...change })));
  const who = (by: Picks["by"], words: string) => (
    <button type="button" aria-pressed={picks().by === by} onClick={() => pick({ by })}>
      {words}
    </button>
  );
  return (
    <>
      <div class="work-part work-options work-who">
        <span class="work-dim">Who picks</span>
        <div>
          <div class="work-switch ui-inline" role="group" aria-label="Who picks">
            {who("claude", "Claude picks")}
            {who("me", "I pick")}
          </div>
        </div>
      </div>
      <Show
        when={picks().by === "me"}
        fallback={<PickSetUp picks={picks()} onPick={pick} starting={props.starting} onStart={(lowToo) => props.onLetPick(picks(), lowToo)} />}
      >
        <TickThem {...props} picks={picks()} onPick={pick} />
      </Show>
    </>
  );
}

function TickThem(props: {
  projectId: string;
  sessions: Session[];
  picks: Picks;
  onPick(change: Partial<Picks>): void;
  load(): Promise<GithubSummary[]>;
  starting: boolean;
  onStart(issues: number[], atOnce: number): void;
  onOpenIssue(number: number): void;
}) {
  const [found, setFound] = createSignal<GithubSummary[]>();
  const { problem: failed, run } = createAsk();
  const picks = () => props.picks;
  const pick = (change: Partial<Picks>) => props.onPick(change);

  const load = () => void run(async () => setFound(await props.load()));
  onMount(load);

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

  return (
    <Switch>
      <Match when={failed()}>
        {(message) => (
          <div class="work-part">
            <Problem message={message()} onRetry={load} />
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
            <Chip on={label() === undefined} onPress={() => pick({ label: undefined })}>
              All issues
            </Chip>
            <For each={labels()}>
              {(one) => (
                <Chip on={label() === one.name} onPress={() => pick({ label: one.name })}>
                  <i style={{ background: labelColor(one.color) }} />
                  {one.name}
                </Chip>
              )}
            </For>
          </div>
          <AtOnce atOnce={picks().atOnce} onPick={(atOnce) => pick({ atOnce })} />
        </div>
        <ul class="work-list work-choose" aria-label="Issues to work on, in this order">
          <For each={shown()}>
            {(issue) => (
              <li class="work-row" classList={{ "work-off": !ticked(issue) }}>
                <Tick number={issue.number} on={ticked(issue)} onTick={(on) => tick(issue, on)} />
                <span class="gh-mono work-dim">#{issue.number}</span>
                <button type="button" class="work-name ui-cut" onClick={() => props.onOpenIssue(issue.number)}>
                  {issue.title}
                </button>
                <LabelsOf labels={issue.labels} />
              </li>
            )}
          </For>
        </ul>
        <div class="work-foot ui-row">
          <span class="work-dim">Merges each one by itself once its checks pass</span>
          <GhButton
            kind="primary"
            icon="play"
            disabled={props.starting || chosen().length === 0}
            onClick={() =>
              props.onStart(
                chosen().map((issue) => issue.number),
                picks().atOnce,
              )
            }
          >
            Start {count(chosen().length, "issue")}
          </GhButton>
        </div>
      </Match>
    </Switch>
  );
}

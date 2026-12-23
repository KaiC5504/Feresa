import { createEffect, createMemo, createSignal, For, Index, type JSX, onCleanup, Show } from "solid-js";
import type { BackgroundTask } from "../protocol/BackgroundTask";
import type { ItemBody } from "../protocol/ItemBody";
import type { TaskKind } from "../protocol/TaskKind";
import type { TaskOutcome } from "../protocol/TaskOutcome";
import type { TodoEntry } from "../protocol/TodoEntry";
import { ChatIcon, type ChatIconName } from "../chat/icons";
import type { ThreadStore } from "../chat/threadStore";
import { useDraftsEnv } from "../drafts/context";
import type { GithubLink } from "../protocol/GithubLink";
import type { Session } from "../protocol/Session";
import { messageOf } from "../state/app";
import { IssuesCard } from "./GithubCards";
import { STAR } from "../ui/PlanMark";
import { ENDED_SHOWN_MS, elapsed, runningGroups } from "./running";
import "./panel.css";

/** The cards for one chat, in the owner's order: the session's issues, Progress, Running. */
export function PanelCards(props: {
  store: ThreadStore;
  session?: Session;
  /** The session's turns ended so far, which read its issues again. */
  turns?: number;
  onOpenGithub?(link: GithubLink): void;
}) {
  const store = props.store;
  const latestTodo = createMemo(() => {
    const ids = store.ids();
    for (let i = ids.length - 1; i >= 0; i--) if (store.kindOf(ids[i]!) === "todo") return ids[i];
    return undefined;
  });
  const github = useDraftsEnv();
  return (
    <>
      <Show when={props.session}>
        {(session) => (
          <IssuesCard
            session={session()}
            turns={props.turns ?? 0}
            onOpen={(link) => (props.onOpenGithub ?? github.openIssue)(link)}
          />
        )}
      </Show>
      <Show when={latestTodo()} keyed>
        {(id) => {
          const body = () => store.item(id)().body as Extract<ItemBody, { type: "todo" }>;
          return <ProgressCard entries={body().entries} />;
        }}
      </Show>
      <RunningCard store={store} />
    </>
  );
}

function PanelCard(props: { title: string; count?: number | string; children: JSX.Element }) {
  return (
    <section class="panel-card" aria-label={props.title}>
      <h2 class="panel-sec">
        <span>{props.title}</span>
        <Show when={props.count !== undefined}>
          <span class="panel-count">{props.count}</span>
        </Show>
      </h2>
      {props.children}
    </section>
  );
}

const todoState = { done: "Done", in_progress: "Working on it", pending: "Not started" } as const;

/** Where each step's star sits across the sky, over and over down a long list. */
const SKY_X = [9, 25, 14, 30, 12, 24, 8];
/** Longer lists fold their finished steps, all but the last ones. */
const UNFOLDED_STEPS = 12;
const DONE_KEPT = 2;

type Step = { entry: TodoEntry; x: number };

function ProgressCard(props: { entries: TodoEntry[] }) {
  const [open, setOpen] = createSignal(false);
  const steps = createMemo(() => props.entries.map((entry, i): Step => ({ entry, x: SKY_X[i % SKY_X.length]! })));
  const done = () => props.entries.filter((entry) => entry.status === "done").length;
  const folded = () => (props.entries.length > UNFOLDED_STEPS ? Math.max(0, done() - DONE_KEPT) : 0);
  const shown = createMemo(() => {
    let toFold = open() ? 0 : folded();
    return steps().filter((step) => step.entry.status !== "done" || toFold-- <= 0);
  });
  return (
    <Show when={props.entries.length > 0}>
      <PanelCard title="Progress" count={`${done()} of ${props.entries.length}`}>
        <Show when={folded() > 0}>
          <button type="button" class="panel-steps-fold" aria-expanded={open()} onClick={() => setOpen(!open())}>
            {folded()} done
            <ChatIcon name="chev-d" />
          </button>
        </Show>
        <ul class="panel-steps">
          <Index each={shown()}>{(step, i) => <StepRow step={step()} next={shown()[i + 1]} />}</Index>
        </ul>
      </PanelCard>
    </Show>
  );
}

/**
 * The line to the next star is stretched to the row's own height, so it meets that star however
 * many lines the text takes. Each star's halo in the card's colour covers the ends of the lines.
 */
function StepRow(props: { step: Step; next?: Step }) {
  const status = () => props.step.entry.status;
  const lit = () => status() === "done" && props.next?.entry.status !== "pending";
  return (
    <li class={`panel-step panel-step-${status()}`}>
      <Show when={props.next}>
        {(next) => (
          <svg class="panel-step-line" classList={{ "panel-step-lit": lit() }} viewBox="0 0 40 30" preserveAspectRatio="none" aria-hidden="true">
            <line x1={props.step.x} y1="0" x2={next().x} y2="30" />
          </svg>
        )}
      </Show>
      <svg class="panel-step-mark" viewBox="0 0 40 30" role="img" aria-label={todoState[status()]}>
        <g transform={`translate(${props.step.x} 15)`}>
          <circle r="7" class="panel-step-halo" />
          <circle r="1.8" class="panel-step-dot" />
          <g class="panel-step-star">
            <path d={STAR} transform="translate(-8 -8)" />
          </g>
        </g>
      </svg>
      {props.step.entry.text}
    </li>
  );
}

const taskIcons: Record<TaskKind, ChatIconName> = {
  agent: "agents",
  command: "terminal",
  monitor: "eye",
  workflow: "flow",
  other: "tool",
};

const stateLabels: Record<TaskOutcome | "running", string> = {
  running: "Running",
  done: "Done",
  failed: "Failed",
  stopped: "Stopped",
};

/** The item to scroll to for an agent: its own, or the top-level agent that started it. */
function revealable(store: ThreadStore, task: BackgroundTask): string | undefined {
  let id = task.item_id;
  if (task.kind !== "agent" || id === undefined || store.kindOf(id) === undefined) return undefined;
  for (let parent = store.item(id)().parent_id; parent !== undefined && store.kindOf(parent) !== undefined; ) {
    id = parent;
    parent = store.item(id)().parent_id;
  }
  return id;
}

/** What runs in the background, from the agent's own list; hidden when nothing does. */
function RunningCard(props: { store: ThreadStore }) {
  const [now, setNow] = createSignal(Date.now());
  const groups = createMemo(() => runningGroups(props.store.meta().background_tasks, now()));
  const shown = createMemo(() => groups().length > 0);
  // The clock ticks only while the card is up; it is set again the moment the card comes back.
  createEffect(() => {
    if (!shown()) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    onCleanup(() => clearInterval(timer));
  });
  // Rows are keyed by id, not by the task objects each report replaces, so a fading row lives on.
  const byId = createMemo(() => new Map(groups().flatMap((group) => group.tasks.map((task) => [task.id, task]))));
  const running = () => [...byId().values()].filter((task) => task.ended === undefined).length;
  return (
    <Show when={shown()}>
      <PanelCard title="Running" count={running()}>
        <For each={groups().map((group) => group.title)}>
          {(title) => (
            <>
              <h3 class="panel-group">{title}</h3>
              <ul class="panel-tasks">
                <For each={groups().find((group) => group.title === title)?.tasks.map((task) => task.id) ?? []}>
                  {(id) => (
                    <Show when={byId().get(id)}>
                      {(task) => <TaskRow store={props.store} task={task()} now={now()} />}
                    </Show>
                  )}
                </For>
              </ul>
            </>
          )}
        </For>
      </PanelCard>
    </Show>
  );
}

function TaskRow(props: { store: ThreadStore; task: BackgroundTask; now: number }) {
  const state = () => props.task.ended?.outcome ?? "running";
  const [problem, setProblem] = createSignal<string>();
  function stop() {
    setProblem();
    props.store.stopTask(props.task.id).catch((error: unknown) => setProblem(messageOf(error)));
  }
  const parts = () => (
    <>
      <span class="panel-task-icon">
        <ChatIcon name={taskIcons[props.task.kind]} />
      </span>
      <span class="panel-task-name" data-truncate title={props.task.name}>
        {props.task.name}
      </span>
      <span class="panel-task-time">
        <span class={`panel-dot panel-dot-${state()}`} role="img" aria-label={stateLabels[state()]} />
        {props.task.ended?.outcome ?? elapsed(props.now - props.task.started_ms)}
      </span>
      <Show when={props.task.detail}>
        {(detail) => (
          <span class="panel-task-detail" data-truncate title={detail()}>
            {detail()}
          </span>
        )}
      </Show>
    </>
  );
  const target = () => revealable(props.store, props.task);
  return (
    <li
      class="panel-task"
      classList={{
        "panel-task-ended": props.task.ended !== undefined,
        "panel-task-gone": props.task.ended !== undefined && props.now - props.task.ended.at_ms >= ENDED_SHOWN_MS,
      }}
    >
      <Show when={target()} fallback={<div class="panel-task-row">{parts()}</div>}>
        {(id) => (
          <button type="button" class="panel-task-row" onClick={() => props.store.reveal(id())}>
            {parts()}
          </button>
        )}
      </Show>
      {/* Beside the row, not in it: an agent's row is itself a button. */}
      <Show when={props.task.ended === undefined}>
        <button
          type="button"
          class="panel-task-stop"
          aria-label={`Stop ${props.task.name}`}
          onClick={stop}
        >
          <ChatIcon name="square" />
        </button>
      </Show>
      <Show when={problem()}>{(text) => <p class="panel-reset">{text()}</p>}</Show>
    </li>
  );
}

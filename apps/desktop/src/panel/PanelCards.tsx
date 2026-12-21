import { createEffect, createMemo, createSignal, For, type JSX, onCleanup, Show } from "solid-js";
import { useConnection } from "../client/connection";
import type { BackgroundTask } from "../protocol/BackgroundTask";
import type { ItemBody } from "../protocol/ItemBody";
import type { RateLimit } from "../protocol/RateLimit";
import type { TaskKind } from "../protocol/TaskKind";
import type { TaskOutcome } from "../protocol/TaskOutcome";
import type { TodoEntry } from "../protocol/TodoEntry";
import { ChatIcon, type ChatIconName } from "../chat/icons";
import type { ThreadStore } from "../chat/threadStore";
import { useDraftsEnv } from "../drafts/context";
import type { GithubLink } from "../protocol/GithubLink";
import type { Session } from "../protocol/Session";
import { messageOf } from "../state/app";
import { type ContextStore, createContextStore, headline, rows, shortTokens } from "./contextStore";
import { IssuesCard } from "./GithubCards";
import { PlanMark } from "../ui/PlanMark";
import { ENDED_SHOWN_MS, elapsed, runningGroups } from "./running";
import "./panel.css";

// The plan's own limits. The other windows Claude Code reports (overage, per model) are parts of
// these, and showing them beside the limits reads as more limits than the plan has.
const SHOWN_LIMITS = new Set(["5-hour limit", "Weekly limit"]);

export const shownLimits = (limits: RateLimit[]) => limits.filter((limit) => SHOWN_LIMITS.has(limit.label));

/** The account's limits to keep after a report: a report with none of them keeps the ones before. */
export function keepLimits(before: RateLimit[] | undefined, reported: RateLimit[]): RateLimit[] | undefined {
  const shown = shownLimits(reported);
  return shown.length > 0 ? shown : before;
}

/** The cards for one chat, in the owner's order: the session's issues, Plan, Running, Context, Usage. */
/** `limits` are the account's usage windows as last reported by any chat, since they are not per chat. */
export function PanelCards(props: {
  store: ThreadStore;
  limits?: RateLimit[];
  session?: Session;
  /** The session's turns ended so far, which read its issues again. */
  turns?: number;
  onOpenGithub?(link: GithubLink): void;
}) {
  const store = props.store;
  const conn = useConnection();
  const threadId = createMemo(() => store.thread()?.id);
  const context = createMemo(() => {
    const id = threadId();
    return id === undefined ? undefined : createContextStore(conn, id);
  });
  const limits = () => shownLimits(props.limits ?? store.meta().rate_limits);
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
          return <TodoCard entries={body().entries} />;
        }}
      </Show>
      <RunningCard store={store} />
      <Show when={headline(store.meta())}>
        {(line) => (
          <ContextCard
            line={line()}
            percent={percentOf(store.meta().context?.used_tokens, store.meta().compact_at ?? store.meta().context?.max_tokens)}
            report={context()}
          />
        )}
      </Show>
      <Show when={limits().length > 0}>
        <UsageCard limits={limits()} />
      </Show>
    </>
  );
}

function PanelCard(props: { title: string; count?: number; children: JSX.Element }) {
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

export function TodoCard(props: { entries: TodoEntry[] }) {
  return (
    <PanelCard title="Plan" count={props.entries.length}>
      <ul class="panel-todo">
        <For each={props.entries}>
          {(entry) => (
            <li class={`panel-todo-${entry.status}`}>
              <PlanMark status={entry.status} label={todoState[entry.status]} />
              {entry.text}
            </li>
          )}
        </For>
      </ul>
    </PanelCard>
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

const percentOf = (used?: number, limit?: number) =>
  used === undefined || limit === undefined || limit === 0 ? 0 : Math.min(100, (100 * used) / limit);

export function ContextCard(props: { line: string; percent: number; report?: ContextStore }) {
  const [open, setOpen] = createSignal(false);
  function toggle() {
    const opening = !open();
    setOpen(opening);
    if (opening) void props.report?.refresh();
  }
  return (
    <PanelCard title="Context">
      <button type="button" class="panel-use panel-context-head" aria-expanded={open()} onClick={toggle}>
        <span>{props.line}</span>
        <span class="panel-context-end">
          {Math.round(props.percent)}%
          <ChatIcon name="chev-d" class={open() ? "panel-chev-open" : ""} />
        </span>
      </button>
      <div class="panel-meter" role="meter" aria-label="Context used" aria-valuenow={Math.round(props.percent)} aria-valuemin={0} aria-valuemax={100}>
        <i style={{ width: `${props.percent}%` }} />
      </div>
      <Show when={open()}>
        <Show when={props.report?.problem()}>{(text) => <p class="panel-reset">{text()}</p>}</Show>
        <Show when={props.report?.loading() && props.report?.report() === undefined}>
          <p class="panel-reset">Reading the context…</p>
        </Show>
        <Show when={props.report?.report()}>
          {(report) => (
            <>
              <CategoryList label="What uses it" items={report().categories} />
              <Show when={report().breakdown.length > 0}>
                <CategoryList label="Messages" items={report().breakdown} />
              </Show>
            </>
          )}
        </Show>
      </Show>
    </PanelCard>
  );
}

function CategoryList(props: { label: string; items: { name: string; tokens: number }[] }) {
  return (
    <div class="panel-categories" role="list" aria-label={props.label}>
      <p class="panel-sub">{props.label}</p>
      <For each={rows(props.items)}>
        {(row) => (
          <div class="panel-category" role="listitem">
            <div class="panel-use">
              <span data-truncate>{row.name}</span>
              <span>{shortTokens(row.tokens)}</span>
            </div>
            <div class="panel-bar">
              <i style={{ width: `${row.share * 100}%` }} />
            </div>
          </div>
        )}
      </For>
    </div>
  );
}

export function UsageCard(props: { limits: { label: string; used_percent: number; resets_ms?: number }[] }) {
  return (
    <PanelCard title="Usage">
      <For each={props.limits}>
        {(limit) => (
          <div class="panel-limit">
            <div class="panel-use">
              <span>Claude · {limit.label}</span>
              <span>{Math.round(limit.used_percent)}%</span>
            </div>
            <div class="panel-meter" role="meter" aria-label={`Claude · ${limit.label}`} aria-valuenow={Math.round(limit.used_percent)} aria-valuemin={0} aria-valuemax={100}>
              <i style={{ width: `${Math.min(100, limit.used_percent)}%` }} />
            </div>
            <Show when={limit.resets_ms}>
              {(at) => <p class="panel-reset">Resets {resetText(at())}</p>}
            </Show>
          </div>
        )}
      </For>
    </PanelCard>
  );
}

function resetText(ms: number) {
  return new Date(ms).toLocaleString(undefined, { weekday: "short", hour: "numeric", minute: "2-digit" });
}

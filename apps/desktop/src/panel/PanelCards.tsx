import { createEffect, createMemo, createSignal, For, Index, type JSX, onCleanup, Show } from "solid-js";
import type { BackgroundTask } from "../protocol/BackgroundTask";
import type { ItemBody } from "../protocol/ItemBody";
import type { Program } from "../protocol/Program";
import type { ProgramLeft } from "../protocol/ProgramLeft";
import type { ProgramStopped } from "../protocol/ProgramStopped";
import type { TaskKind } from "../protocol/TaskKind";
import type { TaskOutcome } from "../protocol/TaskOutcome";
import type { TodoEntry } from "../protocol/TodoEntry";
import { ChatIcon, type ChatIconName } from "../chat/icons";
import type { ThreadStore } from "../chat/threadStore";
import { RpcFailure, useConnection } from "../client/connection";
import { shownSize } from "../picker/listing";
import { messageOf } from "../state/app";
import { STAR } from "../ui/PlanMark";
import { Pulsar } from "../ui/Pulsar";
import { createPrograms } from "./programsStore";
import { backgroundPrograms, codeOf, ENDED_SHOWN_MS, elapsed, helperName, NO_NAME, programName, runningTasks } from "./running";
import "./panel.css";

/** The cards for one chat, in the owner's order: Progress, Running. */
export function PanelCards(props: {
  store: ThreadStore;
  /** The agent whose tab is in front, by its item. */
  shownAgent?: string;
  onOpenAgent?(itemId: string, name: string): void;
}) {
  const store = props.store;
  const latestTodo = createMemo(() => {
    const ids = store.ids();
    for (let i = ids.length - 1; i >= 0; i--) if (store.kindOf(ids[i]!) === "todo") return ids[i];
    return store.stepsBefore();
  });
  return (
    <>
      <Show when={latestTodo()} keyed>
        {(id) => {
          const body = () => store.item(id)().body as Extract<ItemBody, { type: "todo" }>;
          return <ProgressCard entries={body().entries} />;
        }}
      </Show>
      <RunningCard store={store} shownAgent={props.shownAgent} onOpenAgent={props.onOpenAgent} />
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

const stateLabels: Record<TaskOutcome | "running" | "ended", string> = {
  running: "Running",
  ended: "Ended",
  done: "Done",
  failed: "Failed",
  stopped: "Stopped",
};

/** What runs in the background, from the agent's own list and the PC's; hidden when nothing does. */
function RunningCard(props: {
  store: ThreadStore;
  shownAgent?: string;
  onOpenAgent?(itemId: string, name: string): void;
}) {
  const conn = useConnection();
  const threadId = () => props.store.thread()?.id;
  const programs = createPrograms(conn, threadId);
  const [now, setNow] = createSignal(Date.now());
  /** What a stop did not end, by its process id. */
  const [left, setLeft] = createSignal<ReadonlyMap<number, ProgramLeft>>(new Map());
  /** Tasks whose programs are being ended, which still run whatever the agent says of the task. */
  const [stoppingTasks, setStoppingTasks] = createSignal<ReadonlySet<string>>(new Set());
  const tasks = () =>
    props.store
      .meta()
      .background_tasks?.map((task) => (stoppingTasks().has(task.id) ? { ...task, ended: undefined } : task));
  const listed = createMemo(() => runningTasks(tasks(), now()));
  const leftOf = ({ pid }: Program) => (pid === undefined ? undefined : left().get(pid));
  const seen = new Set<string>();
  const stopped = new Set<string>();
  const background = createMemo(() => {
    const all = programs()?.programs;
    const list = backgroundPrograms(all, seen, now());
    // Its command outlived the task that was stopped, so no other row has it.
    const kept = (all ?? []).filter((p) => p.kind === "command" && p.ended === undefined && leftOf(p) !== undefined);
    for (const program of list) seen.add(program.id);
    return [...list, ...kept];
  });
  const helpers = createMemo(() => background().filter((program) => helperName(program) !== undefined));
  const liveHelpers = () => helpers().filter((program) => program.ended === undefined);
  const others = createMemo(() => background().filter((program) => helperName(program) === undefined));
  const unsure = () => programs()?.unsure ?? [];
  const shown = createMemo(() => listed().length > 0 || background().length > 0 || unsure().length > 0);
  // The clock ticks only while the card is up; it is set again the moment the card comes back.
  createEffect(() => {
    if (!shown()) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    onCleanup(() => clearInterval(timer));
  });
  // Rows are keyed by id, not by the task objects each report replaces, so a fading row lives on.
  const byId = createMemo(() => new Map(listed().map((task) => [task.id, task])));
  const backgroundById = createMemo(() => new Map(others().map((program) => [program.id, program])));
  const running = () => [...listed(), ...others()].filter((row) => row.ended === undefined).length;
  // Leftovers alone are no work under way, so then there is no count.
  const count = () => (running() === 0 && liveHelpers().length > 0 ? undefined : running());

  const programOf = (task: BackgroundTask) =>
    task.item_id === undefined || (task.kind !== "command" && task.kind !== "monitor")
      ? undefined
      : programs()?.programs.find((p) => p.kind === "command" && p.ended === undefined && p.item_id === task.item_id);

  /** Whether the PC still runs it, as far as Feresa has seen. */
  const runs = (it: ProgramLeft) =>
    it.pid === null ||
    (programs()?.programs ?? []).some((p) => p.ended === undefined && (p.pid === it.pid || p.inside.some((i) => i.pid === it.pid)));

  function openOf({ kind, item_id, name }: BackgroundTask): (() => void) | undefined {
    if (kind !== "agent" || item_id === undefined) return undefined;
    return () => props.onOpenAgent?.(item_id, name);
  }

  async function stopProgram(id: string): Promise<ProgramLeft[]> {
    const thread_id = threadId();
    if (thread_id === undefined) return [];
    stopped.add(id);
    let answer: ProgramStopped;
    try {
      answer = await conn.request("programs.stop", { thread_id, program: id });
    } catch (error) {
      stopped.delete(id);
      throw error;
    }
    if (answer.left.length > 0) stopped.delete(id);
    const named = answer.left.flatMap((it) => (it.pid === null ? [] : [[it.pid, it] as const]));
    if (named.length > 0) setLeft((before) => new Map([...before, ...named]));
    return answer.left;
  }

  async function stopTask(task: BackgroundTask): Promise<ProgramLeft[]> {
    const program = programOf(task);
    if (program === undefined) {
      await props.store.stopTask(task.id);
      return [];
    }
    setStoppingTasks((before) => new Set([...before, task.id]));
    try {
      await props.store.stopTask(task.id);
      return await stopProgram(program.id);
    } catch (error) {
      // Claude Code has ended all of it already.
      if (error instanceof RpcFailure && error.code === "not_found") return [];
      throw error;
    } finally {
      setStoppingTasks((before) => new Set([...before].filter((id) => id !== task.id)));
    }
  }

  function endOf({ id, ended }: Program): RowEnd | undefined {
    if (ended === undefined) return undefined;
    const { at_ms, code } = ended;
    if (stopped.has(id)) return { outcome: "stopped", at_ms };
    if (code === undefined) return { outcome: "ended", at_ms };
    return { outcome: code === 0 ? "done" : "failed", at_ms };
  }

  async function stopHelpers(): Promise<ProgramLeft[]> {
    const went = await Promise.allSettled(liveHelpers().map((program) => stopProgram(program.id)));
    const left = went.flatMap((it) => (it.status === "fulfilled" ? it.value : []));
    const failed = went.find((it) => it.status === "rejected");
    if (left.length === 0 && failed !== undefined) throw failed.reason;
    return left;
  }

  const helpersEnd = (): RowEnd | undefined => {
    if (liveHelpers().length > 0) return undefined;
    const ends = helpers().map((program) => program.ended!.at_ms);
    return { outcome: helpers().some(({ id }) => stopped.has(id)) ? "stopped" : "ended", at_ms: Math.max(...ends) };
  };
  const helpersName = () => {
    const n = liveHelpers().length;
    return `${n === 0 ? "Leftovers" : n === 1 ? "1 leftover" : `${n} leftovers`} from building`;
  };
  /** Its program, where the name does not say which one it is. */
  const hintOf = (program: Program) =>
    program.title === undefined || others().some((it) => it.id !== program.id && it.title === program.title)
      ? program.name
      : undefined;

  return (
    <Show when={shown()}>
      <PanelCard title="Running" count={count()}>
        <ul class="panel-tasks">
          <For each={listed().map((task) => task.id)}>
            {(id) => (
              <Show when={byId().get(id)}>
                {(task) => (
                  <RunRow
                    icon={taskIcons[task().kind]}
                    name={codeOf(task()) === undefined ? task().name : NO_NAME}
                    hint={codeOf(task())}
                    started_ms={task().started_ms}
                    ended={task().ended}
                    now={now()}
                    uses={usesOf(programOf(task()))}
                    runs={runs}
                    onOpen={openOf(task())}
                    shown={task().item_id !== undefined && task().item_id === props.shownAgent}
                    stop={() => stopTask(task())}
                  />
                )}
              </Show>
            )}
          </For>
          <For each={others().map((program) => program.id)}>
            {(id) => (
              <Show when={backgroundById().get(id)}>
                {(program) => (
                  <RunRow
                    icon="terminal"
                    name={programName(program())}
                    hint={hintOf(program())}
                    started_ms={program().started_ms}
                    ended={endOf(program())}
                    now={now()}
                    uses={usesOf(program())}
                    left={leftOf(program())}
                    runs={runs}
                    stop={() => stopProgram(id)}
                  />
                )}
              </Show>
            )}
          </For>
          <Show when={helpers().length > 0}>
            <RunRow
              icon="archive"
              name={helpersName()}
              ended={helpersEnd()}
              now={now()}
              uses={liveHelpers().map((program) => ({ name: helperName(program)!, cpu: program.cpu, ram: program.ram }))}
              runs={runs}
              stop={stopHelpers}
            />
          </Show>
        </ul>
        <Show when={unsure().length > 0}>
          <p class="panel-unsure">{unsure().join(" ")}</p>
        </Show>
      </PanelCard>
    </Show>
  );
}

const cpuText = (cpu: number | undefined) => (cpu === undefined ? "" : `${Math.round(cpu)}%`);

type Uses = { name: string; cpu?: number; ram: number };

const usesOf = (program: Program | undefined): Uses[] =>
  program === undefined ? [] : [{ name: "CPU and RAM", cpu: program.cpu, ram: program.ram }];

type RowEnd = { outcome: TaskOutcome | "ended"; at_ms: number };

function RunRow(props: {
  icon: ChatIconName;
  name: string;
  /** Shown in place of the name on hover. */
  hint?: string;
  /** Absent for what build tools leave behind, which is no work of anyone's. */
  started_ms?: number;
  ended: RowEnd | undefined;
  now: number;
  /** What it uses, shown once the row is opened. */
  uses: Uses[];
  /** What an earlier stop left of it. */
  left?: ProgramLeft;
  runs: (it: ProgramLeft) => boolean;
  /** Opens an agent's tab. */
  onOpen?: () => void;
  /** Whether that tab is in front. */
  shown?: boolean;
  /** Resolves with what still runs. */
  stop: () => Promise<ProgramLeft[]>;
}) {
  const [problem, setProblem] = createSignal<string>();
  const [stopping, setStopping] = createSignal(false);
  const [still, setStill] = createSignal<ProgramLeft[]>([]);
  const [open, setOpen] = createSignal(false);
  const survivors = () => {
    const own = still();
    const { left } = props;
    const all = left === undefined || own.some((it) => it.pid === left.pid) ? own : [...own, left];
    return all.filter(props.runs);
  };
  // With something of it left it has not ended, whatever the task says.
  const ended = () => (survivors().length > 0 ? undefined : props.ended);
  const state = () => ended()?.outcome ?? "running";
  const inside = () => (ended() === undefined ? props.uses : []);

  async function stop() {
    setProblem();
    setStopping(true);
    try {
      setStill(await props.stop());
    } catch (error) {
      setProblem(messageOf(error));
    } finally {
      setStopping(false);
    }
  }

  const parts = () => (
    <>
      <span class="panel-task-icon">
        <ChatIcon name={props.icon} />
      </span>
      <span class="panel-task-name" data-truncate title={props.hint ?? props.name}>
        {props.name}
      </span>
      <span class="panel-task-time">
        <Show when={props.started_ms !== undefined || ended() !== undefined || stopping()}>
          <Show
            when={state() === "running"}
            fallback={<span class={`panel-dot panel-dot-${state()}`} role="img" aria-label={stateLabels[state()]} />}
          >
            <Pulsar label={stateLabels.running} />
          </Show>
          {ended()?.outcome ?? (stopping() ? "stopping" : elapsed(props.now - props.started_ms!))}
        </Show>
      </span>
    </>
  );
  return (
    <li
      class="panel-task"
      classList={{
        "panel-task-quiet": props.started_ms === undefined,
        "panel-task-ended": ended() !== undefined || stopping(),
        "panel-task-gone": ended() !== undefined && props.now - ended()!.at_ms >= ENDED_SHOWN_MS,
      }}
    >
      <Show
        when={props.onOpen === undefined && inside().length > 0}
        fallback={
          <Show when={props.onOpen} fallback={<div class="panel-task-row">{parts()}</div>}>
            <button
              type="button"
              class="panel-task-row panel-task-opens"
              aria-current={props.shown ? "true" : undefined}
              onClick={() => props.onOpen?.()}
            >
              {parts()}
            </button>
          </Show>
        }
      >
        <button type="button" class="panel-task-row" aria-expanded={open()} onClick={() => setOpen(!open())}>
          {parts()}
        </button>
      </Show>
      {/* Beside the row, not in it: a row can itself be a button. */}
      <Show when={ended() === undefined}>
        <button type="button" class="panel-task-stop" aria-label={`Stop ${props.name}`} disabled={stopping()} onClick={stop}>
          <ChatIcon name="square" />
        </button>
      </Show>
      <Show when={inside().length > 0}>
        <div class="panel-inside" classList={{ "panel-inside-open": open() }} inert={!open()}>
          <ul>
            <Index each={inside()}>
              {(it) => (
                <li>
                  <span class="panel-task-what">{it().name}</span>
                  <span>{cpuText(it().cpu)}</span>
                  <span>{shownSize(it().ram)}</span>
                </li>
              )}
            </Index>
          </ul>
        </div>
      </Show>
      <For each={survivors()}>
        {(it) => (
          <p class="panel-left">
            Still running: {it.name}
            {it.pid === null ? "" : ` (${it.pid})`}. {it.why}
          </p>
        )}
      </For>
      <Show when={problem()}>{(text) => <p class="panel-reset">{text()}</p>}</Show>
    </li>
  );
}

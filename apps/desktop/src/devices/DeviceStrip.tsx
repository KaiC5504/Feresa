import { createEffect, createSignal, For, on, onCleanup, Show, untrack } from "solid-js";
import { ChatIcon } from "../chat/icons";
import { elapsed } from "../panel/running";
import { shownSize } from "../picker/listing";
import type { BusyDevice } from "../protocol/BusyDevice";
import type { DeviceTask } from "../protocol/DeviceTask";
import type { Load } from "../protocol/Load";
import type { SessionId } from "../protocol/SessionId";
import type { TaskProgress } from "../protocol/TaskProgress";
import { messageOf } from "../state/app";
import { Icon } from "../ui/Icon";
import { Pulsar } from "../ui/Pulsar";
import { type DeviceTasksEnv, useDeviceTasks } from "./tasksStore";
import "../panel/panel.css";
import "./DeviceStrip.css";

/** The folding's length, as `.strip-fold` in DeviceStrip.css has it. */
const FOLD_MS = 420;

const live = (task: DeviceTask) => task.ended_ms === undefined;
const looks = (task: DeviceTask) => (task.silent && live(task) ? "silent" : task.state.type);
const took = (task: DeviceTask) => elapsed((task.ended_ms ?? task.started_ms) - task.started_ms);
const share = ({ done, total }: TaskProgress) => Math.min(100, (100 * done) / Math.max(1, total));

function counted(progress: TaskProgress): string {
  const { done, total, unit } = progress;
  if (unit === "percent") return `${Math.round(share(progress))}%`;
  if (unit === "bytes") {
    const [sent, all] = [shownSize(done).split(" "), shownSize(total).split(" ")];
    return `${sent[1] === all[1] ? sent[0] : sent.join(" ")} of ${all.join(" ")}`;
  }
  return `${done} of ${total} ${unit}`;
}

const ENDED = { done: "Done", failed: "Failed", stopped: "Stopped" } as const;

/** Its time while it runs, then how it ended. */
function timeOrEnd(task: DeviceTask, now: number): string {
  const { type } = task.state;
  return type === "done" || type === "failed" || type === "stopped" ? ENDED[type] : elapsed(now - task.started_ms);
}

function lastWord(task: DeviceTask): string {
  if (looks(task) === "silent") return "Not answering";
  switch (task.state.type) {
    case "sending":
      return "Sending the files";
    case "waiting":
      return "Waiting for another task there";
    case "running":
      return task.lines.at(-1) ?? "No output yet";
    case "done":
      return `Took ${took(task)}`;
    case "failed":
      return /^Exit code -?\d+$/.test(task.state.why) ? `${task.state.why} after ${took(task)}` : task.state.why;
    case "stopped":
      return `Stopped after ${took(task)}`;
  }
}

/** The one task the folded strip has room for: what went wrong first, then what still runs. */
function foremost(devices: BusyDevice[]): { task: DeviceTask; device: BusyDevice } | undefined {
  const all = devices.flatMap((device) => device.tasks.map((task) => ({ task, device })));
  const urgent = (task: DeviceTask) => ["failed", "silent"].indexOf(looks(task));
  return (
    all.filter(({ task }) => urgent(task) >= 0).sort((a, b) => urgent(a.task) - urgent(b.task))[0] ??
    all.find(({ task }) => live(task)) ??
    all.at(-1)
  );
}

function TinyRing(props: { name: string; percent: number | undefined; value: string | undefined; high?: boolean }) {
  return (
    <span classList={{ "strip-high": props.high }}>
      <svg viewBox="0 0 36 36" aria-hidden="true">
        <circle cx="18" cy="18" r="15" />
        <Show when={props.percent !== undefined}>
          <circle cx="18" cy="18" r="15" pathLength="100" style={{ "stroke-dasharray": `${props.percent} 100` }} />
        </Show>
      </svg>
      <span class="strip-ring-name">{props.name}</span>
      {props.value ?? "–"}
    </span>
  );
}

function TinyRings(props: { device: string; load: Load | undefined }) {
  const ram = () => props.load && Math.round((100 * props.load.ram_used) / props.load.ram_total);
  // Its data folder, where the files go, is on the drive of its temporary files unless one was moved.
  const disk = () => props.load?.drives.find((d) => d.letter === props.load?.temp_drive) ?? props.load?.drives[0];
  const used = () => {
    const drive = disk();
    return drive && (100 * (drive.total - drive.free)) / drive.total;
  };
  const percent = (value: number | undefined) => (value === undefined ? undefined : `${value}%`);
  return (
    <span class="strip-rings" role="group" aria-label={`${props.device} load`}>
      <TinyRing name="CPU" percent={props.load?.cpu} value={percent(props.load?.cpu)} high={props.load?.cpu_high} />
      <TinyRing name="RAM" percent={ram()} value={percent(ram())} high={props.load?.ram_high} />
      <TinyRing name="Disk" percent={used()} value={shownSize(disk()?.free) || undefined} high={disk()?.low} />
    </span>
  );
}

function TaskRow(props: { task: DeviceTask; from: string | undefined; env: DeviceTasksEnv }) {
  const [open, setOpen] = createSignal(false);
  const [problem, setProblem] = createSignal<string>();
  const [stopping, setStopping] = createSignal(false);
  const dot = () => {
    const now = looks(props.task);
    return now === "sending" ? "running" : now;
  };
  function stop() {
    setProblem();
    setStopping(true);
    props.env.stop(props.task.id).catch((error: unknown) => {
      setStopping(false);
      setProblem(messageOf(error));
    });
  }
  return (
    <li class={`strip-task strip-${looks(props.task)}`}>
      <button type="button" class="strip-row" aria-expanded={open()} onClick={() => setOpen(!open())}>
        <span class="strip-top">
          <span class="strip-command" data-truncate title={props.task.command}>
            {props.task.command}
          </span>
          <span class="strip-time">
            <Show when={dot() === "running"} fallback={<span class={`panel-dot panel-dot-${dot()}`} />}>
              <Pulsar />
            </Show>
            {timeOrEnd(props.task, props.env.now())}
          </span>
        </span>
        <Show when={props.task.progress}>
          {(progress) => (
            <span class="strip-bar">
              <i style={{ width: `${share(progress())}%` }} />
            </span>
          )}
        </Show>
        <span class="strip-sub">
          <span class="strip-last" data-truncate title={lastWord(props.task)}>
            {lastWord(props.task)}
          </span>
          <Show when={props.task.progress}>{(progress) => <span class="strip-count">{counted(progress())}</span>}</Show>
        </span>
        <Show when={props.from}>
          {(from) => (
            <span class="strip-sub">
              <span class="strip-from" data-truncate>
                from {from()}
              </span>
            </span>
          )}
        </Show>
      </button>
      {/* Beside the row, not in it: the row is itself a button. */}
      <Show when={live(props.task)}>
        <button
          type="button"
          class="panel-task-stop"
          aria-label={`Stop ${props.task.command}`}
          disabled={stopping()}
          onClick={stop}
        >
          <ChatIcon name="square" />
        </button>
      </Show>
      <Show when={live(props.task) && problem()}>{(text) => <p class="strip-problem">{text()}</p>}</Show>
      <Show when={open()}>
        <pre class="strip-output">{props.task.lines.join("\n") || "No output yet"}</pre>
      </Show>
    </li>
  );
}

function Strip(props: { env: DeviceTasksEnv; session: SessionId | undefined }) {
  const { env } = untrack(() => props);
  const [shut, setShut] = createSignal(false);
  createEffect(on(env.busy, (busy) => setShut(!busy)));
  let fold!: HTMLButtonElement;
  let line!: HTMLButtonElement;
  function toggle(folded: boolean) {
    env.setFolded(folded);
    queueMicrotask(() => (folded ? line : fold).focus({ preventScroll: true }));
  }
  const count = () => env.devices.reduce((sum, device) => sum + device.tasks.length, 0);
  const from = (task: DeviceTask) =>
    task.session_id !== undefined && (count() > 1 || task.session_id !== props.session)
      ? env.sessionTitle(task.session_id)
      : undefined;
  return (
    <section class="strip" aria-label="On your other devices">
      <div class="strip-fold" classList={{ "strip-shut": shut() || env.folded() }} inert={shut() || env.folded()}>
        <div>
          <div class="strip-card">
            <For each={env.devices}>
              {(device, index) => (
                <>
                  <div class="strip-device">
                    <Icon name={device.kind} />
                    <span class="strip-name" data-truncate>
                      {device.name}
                    </span>
                    <TinyRings device={device.name} load={device.load} />
                    <Show when={index() === 0}>
                      <button
                        type="button"
                        class="strip-toggle"
                        aria-label="Fold to one line"
                        ref={fold}
                        onClick={() => toggle(true)}
                      >
                        <Icon name="down" />
                      </button>
                    </Show>
                  </div>
                  <ul class="strip-tasks">
                    <For each={device.tasks}>{(task) => <TaskRow task={task} from={from(task)} env={env} />}</For>
                  </ul>
                </>
              )}
            </For>
          </div>
        </div>
      </div>
      <div class="strip-fold" classList={{ "strip-shut": shut() || !env.folded() }} inert={shut() || !env.folded()}>
        <div>
          <Show when={foremost(env.devices)}>
            {(first) => {
              const task = () => first().task;
              const says = () => {
                const now = looks(task());
                return now === "silent" ? "Not answering" : now === "waiting" ? "Waiting" : timeOrEnd(task(), env.now());
              };
              return (
                <button
                  type="button"
                  class={`strip-card strip-line strip-${looks(task())}`}
                  aria-expanded="false"
                  title={`On ${first().device.name}`}
                  ref={line}
                  onClick={() => toggle(false)}
                >
                  <Icon name={first().device.kind} />
                  <span class="strip-command" data-truncate>
                    {task().command}
                  </span>
                  <Show when={count() > 1}>
                    <span class="strip-more">and {count() - 1} more</span>
                  </Show>
                  <span class="strip-end">
                    <Show when={task().progress}>
                      {(progress) => (
                        <>
                          <span class="strip-bar">
                            <i style={{ width: `${share(progress())}%` }} />
                          </span>
                          <span class="strip-count">{counted(progress())}</span>
                        </>
                      )}
                    </Show>
                    <span class="strip-state">{says()}</span>
                    <Icon name="up" />
                  </span>
                </button>
              );
            }}
          </Show>
        </div>
      </div>
    </section>
  );
}

/** What runs on the other devices, on top of the message box while it does and for a minute after. */
export function DeviceStrip(props: { session: SessionId | undefined }) {
  const env = useDeviceTasks();
  if (env === undefined) return null;
  const [there, setThere] = createSignal(untrack(env.busy));
  // A chat that opens while something runs has the strip from its first frame.
  const [rises, setRises] = createSignal(false);
  createEffect(
    on(
      env.busy,
      (busy) => {
        if (busy) {
          if (!there()) setRises(true);
          setThere(true);
          return;
        }
        const timer = setTimeout(() => setThere(false), FOLD_MS);
        onCleanup(() => clearTimeout(timer));
      },
      { defer: true },
    ),
  );
  return (
    <Show when={there()}>
      <div class="strip-place" classList={{ "strip-rises": rises() }}>
        <Strip env={env} session={props.session} />
      </div>
    </Show>
  );
}

/** Says why this device is busy, over its own load. */
export function Helping() {
  const env = useDeviceTasks();
  const names = () => env?.helping() ?? [];
  return (
    <Show when={names().length > 0}>
      <p class="helping" data-truncate>
        Running a command for {names().join(" and ")}
      </p>
    </Show>
  );
}

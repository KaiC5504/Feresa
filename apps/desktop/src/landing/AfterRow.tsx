import { createEffect, createMemo, createSignal, createUniqueId, on, onCleanup, onMount, Show } from "solid-js";
import { useConnection } from "../client/connection";
import type { AfterMergeStep } from "../protocol/AfterMergeStep";
import type { Landing } from "../protocol/Landing";
import { prefersReducedMotion } from "../shell/panelMotion";
import { useSeconds } from "../state/clock";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { landingsOf } from "./landingsStore";
import { paceWords, shareOf } from "./pace";
import { showTide, type Words } from "./tide";

const stepWords: Record<AfterMergeStep, string> = {
  due: "The command that follows runs soon",
  runs: "Running the command that follows",
  installs: "Installing the iPhone app",
  away: "The app waits for the iPhone",
};

const lastLine = (command: string) => command.trim().split("\n").at(-1)!.trim();

/** What follows a merge: what runs, how far it is as the white that fills the bar, and its output once opened. */
export function AfterRow(props: { landing: Landing; present: () => boolean; stopping: boolean; onStop(): void }) {
  let canvas!: HTMLCanvasElement;
  let title!: HTMLElement;
  let time: HTMLSpanElement | undefined;
  let row!: HTMLDivElement;
  const id = createUniqueId();
  const [open, setOpen] = createSignal(false);
  const run = () => props.landing.run;
  const command = () => (run()?.about === undefined && props.landing.after === "runs" ? run()?.command : undefined);
  const now = useSeconds(() => run() !== undefined && !run()!.done);
  const words = createMemo(() => {
    const it = run();
    return it && paceWords(it, it.done ? Date.now() : now());
  });

  onMount(() => {
    const places: Words = { title: 0, time: 0, end: 0 };
    const tide = showTide(canvas, {
      share: () => {
        const it = run();
        return it && shareOf(it, Date.now());
      },
      flows: () => props.landing.after === "runs" || props.landing.after === "installs",
      words: () => places,
      watched: () => props.present(),
      still: prefersReducedMotion(),
    });
    const measure = () => {
      places.title = title.offsetLeft + title.offsetWidth + 5;
      places.time = (time?.isConnected ? time.offsetLeft : title.offsetLeft + title.offsetWidth) - 5;
      places.end = row.clientWidth - 58;
    };
    createEffect(
      on([words, () => props.landing], () => {
        measure();
        tide.wake();
      }),
    );
    createEffect(() => {
      if (props.present()) tide.wake();
    });
    const size = new ResizeObserver(measure);
    size.observe(row);
    onCleanup(() => {
      size.disconnect();
      tide.stop();
    });
  });

  return (
    <>
      <canvas class="landing-tide" ref={canvas} aria-hidden="true" />
      <div class="landing-row" ref={row}>
        <strong ref={title} classList={{ "landing-command": command() !== undefined }} title={run()?.about ?? command()}>
          {run()?.about ?? (command() === undefined ? stepWords[props.landing.after!] : lastLine(command()!))}
        </strong>
        <Show when={words()}>
          {(said) => (
            <>
              <span class="landing-time" ref={time}>
                <b>{said()[0]}</b>
                <span classList={{ "landing-left": run()?.pace !== undefined }}> · {said()[1]}</span>
              </span>
              <button
                type="button"
                class="landing-open"
                aria-label="The command and its output"
                aria-expanded={open()}
                aria-controls={id}
                onClick={() => setOpen(!open())}
              >
                <Icon name="down" />
              </button>
            </>
          )}
        </Show>
        <Show when={props.landing.after !== "due" && !run()?.done}>
          <Button kind="ghost" size="sm" disabled={props.stopping} onClick={props.onStop}>
            Stop
          </Button>
        </Show>
      </div>
      <Show when={run()}>
        {(it) => (
          <div class="landing-more" classList={{ "landing-opened": open() }} id={id} inert={!open()}>
            <div>
              <pre class="landing-script">{it().command}</pre>
              <Output landing={props.landing} open={open()} />
            </div>
          </div>
        )}
      </Show>
    </>
  );
}

function Output(props: { landing: Landing; open: boolean }) {
  let box!: HTMLPreElement;
  const landings = landingsOf(useConnection());
  const [lines, setLines] = createSignal<string[]>([]);
  const started = createMemo(() => props.landing.run?.started_ms);
  createEffect(on(started, () => setLines([]), { defer: true }));
  createEffect(() => {
    if (!props.open || props.landing.run === undefined) return;
    const of = started();
    landings.output(props.landing.session_id).then(
      (all) => {
        // Once it has ended the core keeps no lines, so those that were read stay.
        if (of !== started() || all.length === 0) return;
        const atEnd = box.scrollTop + box.clientHeight >= box.scrollHeight - 4;
        setLines(all);
        if (atEnd) box.scrollTop = box.scrollHeight;
      },
      () => {},
    );
  });
  return <pre ref={box}>{lines().join("\n") || "No output yet"}</pre>;
}

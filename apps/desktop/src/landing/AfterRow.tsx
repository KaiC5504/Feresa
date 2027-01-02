import { createEffect, createMemo, createSignal, createUniqueId, on, Show } from "solid-js";
import { useConnection } from "../client/connection";
import type { AfterMergeStep } from "../protocol/AfterMergeStep";
import type { Landing } from "../protocol/Landing";
import { useSeconds } from "../state/clock";
import { Button } from "../ui/Button";
import { landingsOf } from "./landingsStore";
import { paceWords, shareOf } from "./pace";
import type { Tone } from "./tide";
import { TideRow } from "./TideRow";

const stepWords: Record<AfterMergeStep, string> = {
  due: "The command that follows runs soon",
  runs: "Running the command that follows",
  installs: "Installing the iPhone app",
  away: "Installing the iPhone app",
};

const lastLine = (command: string) => command.trim().split("\n").at(-1)!.trim();

/** What follows a merge: what runs, how far it is as the white that fills the bar, and its output once opened. */
export function AfterRow(props: { landing: Landing; tone: Tone; present: () => boolean; stopping: boolean; onStop(): void }) {
  const id = createUniqueId();
  const [open, setOpen] = createSignal(false);
  const run = () => props.landing.run;
  const said = () => props.landing.failed ?? run()?.stage?.title ?? run()?.about;
  const command = () => (said() === undefined && props.landing.after === "runs" ? run()?.command : undefined);
  const now = useSeconds(() => run() !== undefined && !run()!.done);
  const words = createMemo((): [string, string] | undefined => {
    if (props.landing.failed !== undefined) return ["", "Claude fixes it"];
    if (props.landing.after === "away") return ["", "Waiting"];
    const it = run();
    if (it === undefined) return undefined;
    const [far, left] = paceWords(it, it.done ? Date.now() : now());
    return [far, left && ` · ${left}`];
  });

  return (
    <>
      <TideRow
        share={() => {
          const it = run();
          return it && shareOf(it, Date.now());
        }}
        flows={props.landing.after !== "due"}
        tone={props.tone}
        present={props.present}
        title={said() ?? (command() === undefined ? stepWords[props.landing.after!] : lastLine(command()!))}
        hint={command()}
        code={command() !== undefined}
        far={words()}
        spare={run()?.pace !== undefined && props.landing.failed === undefined}
        details={run() && { label: "The command and its output", id, open: open(), toggle: () => setOpen(!open()) }}
      >
        <Show when={props.landing.after !== "due" && !run()?.done && props.landing.failed === undefined}>
          <Button kind="ghost" size="sm" disabled={props.stopping} onClick={props.onStop}>
            Stop
          </Button>
        </Show>
      </TideRow>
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
    landings.output(props.landing.session_id, of).then(
      (all) => {
        // The core keeps the lines of the run that ended last alone, so those that were read stay.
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

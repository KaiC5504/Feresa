import { createEffect, onCleanup, onMount, Show } from "solid-js";
import { prefersReducedMotion } from "../shell/panelMotion";
import { dayTime } from "./clock";
import type { NewState } from "./news";
import { showDust } from "./stardust";
import "./AnswerLine.css";

const arrived = new Set<string>();

/** The thin line above something the agent said, with its time, and the New pill in it. */
export function AnswerLine(props: { id: string; at: number; state?: NewState; present: () => boolean }) {
  return (
    <div class="answer-line in-row" data-new={props.state}>
      <Show when={props.state}>{(state) => <NewPill id={props.id} going={state() === "going"} present={props.present} />}</Show>
      <span class="answer-rule" />
      <AnswerTime at={props.at} />
    </div>
  );
}

export function AnswerTime(props: { at: number }) {
  return <time datetime={new Date(props.at).toISOString()}>{dayTime(props.at)}</time>;
}

function NewPill(props: { id: string; going: boolean; present: () => boolean }) {
  let canvas!: HTMLCanvasElement;
  let word!: HTMLSpanElement;
  onMount(() => {
    const dust = showDust(canvas, word, {
      arrives: !arrived.has(props.id),
      still: prefersReducedMotion(),
      watched: () => props.present(),
    });
    arrived.add(props.id);
    createEffect(() => {
      if (props.going) dust.leave();
    });
    createEffect(() => {
      if (props.present()) dust.wake();
    });
    onCleanup(dust.stop);
  });
  return (
    <span class="new-pill">
      <canvas ref={canvas} aria-hidden="true" />
      <span ref={word}>New</span>
    </span>
  );
}

import { createEffect, type JSX, on, onCleanup, onMount, Show } from "solid-js";
import { prefersReducedMotion } from "../shell/panelMotion";
import { showTide, type Tone, type Words } from "./tide";

/** How far the white has come when it is under the mark. */
const MARK_AT = 24;

type Props = {
  /** From 0 to 1, `undefined` while that is not known; asked again for every picture. */
  share: () => number | undefined;
  flows: boolean;
  tone: Tone;
  present: () => boolean;
  /** Stands beside the words, in its own colours. */
  mark?: JSX.Element;
  title: string;
  hint?: string;
  code?: boolean;
  /** How far it is, in a word and the rest; `spare` when a narrow chat can do without the rest. */
  far?: [word: string, rest: string];
  spare?: boolean;
  /** What a click anywhere on the row opens: its name and the element it is in. */
  details?: { label: string; id: string; open: boolean; toggle(): void };
  children?: JSX.Element;
};

/** A row whose whole width is the progress, as a tide of dust behind its words. */
export function TideRow(props: Props) {
  let canvas!: HTMLCanvasElement;
  let title!: HTMLElement;
  let far: HTMLSpanElement | undefined;
  let row!: HTMLDivElement;
  let mark: HTMLSpanElement | undefined;

  onMount(() => {
    const words = (): Words => {
      const end = title.offsetLeft + title.offsetWidth;
      return { title: end + 5, time: (far?.isConnected ? far.offsetLeft : end) - 5, end: row.clientWidth - 58 };
    };
    const tide = showTide(canvas, {
      share: () => props.share(),
      flows: () => props.flows,
      tone: () => props.tone,
      words,
      watched: () => props.present(),
      still: prefersReducedMotion(),
      reached: (front) => mark?.toggleAttribute("data-on-white", front > MARK_AT),
    });
    createEffect(
      on([() => props.title, () => props.far?.join(), () => props.share(), () => props.tone], () => tide.wake()),
    );
    createEffect(() => {
      if (props.present()) tide.wake();
    });
    onCleanup(tide.stop);
  });

  return (
    <>
      <canvas class="landing-tide" ref={canvas} aria-hidden="true" />
      <Show when={props.details}>
        {(details) => (
          <button
            type="button"
            class="landing-whole"
            title={props.hint}
            aria-label={details().label}
            aria-expanded={details().open}
            aria-controls={details().id}
            onClick={() => details().toggle()}
          />
        )}
      </Show>
      <div class="landing-row" classList={{ "landing-marked": props.mark !== undefined }} ref={row}>
        <strong ref={title} classList={{ "landing-command": props.code }} title={props.hint}>
          {props.title}
        </strong>
        <Show when={props.far}>
          {(said) => (
            <span class="landing-time" ref={far}>
              <b>{said()[0]}</b>
              <span classList={{ "landing-left": props.spare }}>{said()[1]}</span>
            </span>
          )}
        </Show>
        {props.children}
      </div>
      <Show when={props.mark}>
        <span class="landing-mark" ref={mark}>
          {props.mark}
        </span>
      </Show>
    </>
  );
}

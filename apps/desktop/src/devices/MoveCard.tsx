import { createEffect, createMemo, Match, on, Show, Switch } from "solid-js";
import type { DeviceKind } from "../protocol/DeviceKind";
import type { Move } from "../protocol/Move";
import type { MovePhase } from "../protocol/MovePhase";
import { prefersReducedMotion } from "../shell/panelMotion";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { PlanMark } from "../ui/PlanMark";
import { StatusMark } from "../ui/StatusMark";
import { megabytes } from "./words";
import "./moves.css";

const EASE = "cubic-bezier(0.22, 1, 0.36, 1)";
const KEEP_ON = "Leave this PC on";
const STAYS = "The session stays here and you can go on.";

type Shown = "waiting" | "going" | "there" | "done" | "failed" | "cancelled";

const shownAs: Record<MovePhase["type"], Shown> = {
  waiting: "waiting",
  closing: "going",
  sending: "going",
  starting: "there",
  handing_over: "there",
  done: "done",
  failed: "failed",
  cancelled: "cancelled",
};

function words(move: Move, turnRunning: boolean): { title: string; sub?: string } {
  const { phase, device } = move;
  switch (phase.type) {
    case "waiting":
      return {
        title: turnRunning ? "Moves when this turn ends" : "Moves when nothing here is running any more",
        sub: "Send a message to cancel",
      };
    case "closing":
      return { title: "Closing the chats", sub: KEEP_ON };
    case "sending":
      return {
        title: "Sending the work",
        sub: phase.total === 0 ? KEEP_ON : `${megabytes(phase.sent)} of ${megabytes(phase.total)} MB. ${KEEP_ON}`,
      };
    case "starting":
    case "handing_over":
      return { title: `Starting on ${device}`, sub: KEEP_ON };
    case "done":
      return {
        title: `Running on ${device}. You can shut this PC down.`,
        sub: move.left_out.length === 0 ? undefined : `Not sent: ${move.left_out.join(", ")}`,
      };
    case "failed":
      return { title: `Could not move to ${device}`, sub: `${phase.why} ${STAYS}` };
    case "cancelled":
      return { title: `Move to ${device} cancelled`, sub: STAYS };
  }
}

/** A session's way from this device to another: the star stands where the work has got to. */
export function MoveCard(props: {
  move: Move;
  kind: DeviceKind;
  /** How much of the work has gone over, from 0 to 1. */
  reached: number;
  /** Whether the chat it is shown in is mid-answer, which a waiting move then waits for. */
  turnRunning: boolean;
  onTryAgain(): void;
}) {
  let card!: HTMLDivElement;
  let star!: HTMLSpanElement;
  let text!: HTMLDivElement;
  const phase = createMemo(() => props.move.phase.type);
  const shown = () => shownAs[phase()];
  const said = createMemo(() => words(props.move, props.turnRunning));

  let height = 0;
  let growing: Animation | undefined;
  createEffect(
    on(phase, (_, before) => {
      growing?.cancel();
      const from = height;
      height = card.offsetHeight;
      if (before === undefined || prefersReducedMotion() || card.animate === undefined) return;
      text.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 200, easing: "ease" });
      if (shownAs[before] !== shown())
        star.animate([{ opacity: 0, scale: 0.6 }, { opacity: 1, scale: 1 }], { duration: 200, easing: EASE });
      if (from !== height)
        growing = card.animate([{ height: `${from}px` }, { height: `${height}px` }], { duration: 420, easing: EASE });
    }),
  );

  return (
    <div ref={card} class="card path-card" data-s={shown()}>
      <div class="path" style={{ "--p": props.reached }}>
        <span class="path-end" data-lit={shown() === "done" ? undefined : ""}>
          <Icon name="desktop" />
          This PC
        </span>
        <span class="path-track">
          <i class="path-fill" />
          <span class="path-star">
            <span ref={star}>
              <Switch>
                <Match when={shown() === "waiting"}>
                  <PlanMark status="in_progress" />
                </Match>
                <Match when={shown() === "going" || shown() === "there"}>
                  <StatusMark status="running" label="Moving" />
                </Match>
                <Match when={shown() === "done"}>
                  <StatusMark status="idle" unread label="Moved" />
                </Match>
                <Match when={shown() === "failed"}>
                  <StatusMark status="failed" />
                </Match>
                <Match when={shown() === "cancelled"}>
                  <StatusMark status="idle" label="Cancelled" />
                </Match>
              </Switch>
            </span>
          </span>
        </span>
        <span class="path-end" data-lit={shown() === "done" || shown() === "there" ? "" : undefined}>
          <Icon name={props.kind} />
          {props.move.device}
        </span>
      </div>
      <div ref={text} class="path-words">
        <b role="status">{said().title}</b>
        <Show when={said().sub}>{(sub) => <p>{sub()}</p>}</Show>
        <Show when={shown() === "failed"}>
          <Button size="sm" onClick={props.onTryAgain}>
            Try again
          </Button>
        </Show>
      </div>
    </div>
  );
}

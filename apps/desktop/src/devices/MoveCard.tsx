import { createEffect, createMemo, createSignal, For, Match, on, Show, Switch } from "solid-js";
import type { DeviceKind } from "../protocol/DeviceKind";
import type { Move } from "../protocol/Move";
import type { MovePhase } from "../protocol/MovePhase";
import { prefersReducedMotion } from "../shell/panelMotion";
import { messageOf } from "../state/app";
import type { Reach } from "../state/devices";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { PlanMark } from "../ui/PlanMark";
import { StatusMark } from "../ui/StatusMark";
import { megabytes } from "./words";
import "./moves.css";

const EASE = "cubic-bezier(0.22, 1, 0.36, 1)";
const keepOn = (from?: string) => `Leave ${from ?? "this PC"} on`;
const stays = (from?: string) => `The session stays ${from === undefined ? "here" : `on ${from}`} and you can go on.`;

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

function doneWords(device: string, stillHere: number): string {
  if (stillHere === 0) return `Running on ${device}. You can shut this PC down.`;
  const others = stillHere === 1 ? "1 other session is" : `${stillHere} other sessions are`;
  return `Running on ${device}. ${others} still working on this PC.`;
}

function handingWords(device: string, reach: Reach, keep: string): string {
  if (reach === "on") return keep;
  if (reach === "off") return `${device} is off. It starts there once ${device} is back on. ${keep}`;
  return `${device} is not paired with this device any more, so it cannot be told to start.`;
}

/** `from` names the device it leaves when that is not this one. */
function words(move: Move, stillHere: number, reach: Reach, from?: string): { title: string; sub?: string } {
  const { phase, device } = move;
  const keep = keepOn(from);
  switch (phase.type) {
    case "waiting":
      return { title: "Moves once the running work is done", sub: "Send a message to cancel" };
    case "closing":
      return { title: "Closing the chats", sub: keep };
    case "sending":
      return {
        title: "Sending the work",
        sub: phase.total === 0 ? keep : `${megabytes(phase.sent)} of ${megabytes(phase.total)} MB. ${keep}`,
      };
    case "starting":
      return { title: `Starting on ${device}`, sub: keep };
    case "handing_over":
      return { title: `Starting on ${device}`, sub: handingWords(device, reach, keep) };
    case "done":
      return {
        title: doneWords(device, stillHere),
        sub: move.left_out.length === 0 ? undefined : `Not sent: ${move.left_out.join(", ")}`,
      };
    case "failed":
      return { title: `Could not move to ${device}`, sub: `${phase.why} ${stays(from)}` };
    case "cancelled":
      return { title: `Move to ${device} cancelled`, sub: stays(from) };
  }
}

/** A session's way from one device to another: the star stands where the work has got to. */
export function MoveCard(props: {
  move: Move;
  /** The device it leaves, with its name when that is not this one. */
  from: { kind: DeviceKind; name?: string };
  /** What the one it moves to is. */
  kind: DeviceKind;
  /** How much of the work has gone over, from 0 to 1. */
  reached: number;
  /** Whether the other device can be reached. */
  reach: Reach;
  /** How many other sessions still need this device. */
  stillHere: number;
  onTryAgain(): Promise<void>;
  onUseHere(): void;
}) {
  let card!: HTMLDivElement;
  let star!: HTMLSpanElement;
  let text!: HTMLDivElement;
  const phase = createMemo(() => props.move.phase.type);
  const shown = () => shownAs[phase()];
  const said = createMemo(() => ({ ...words(props.move, props.stillHere, props.reach, props.from.name), notes: props.move.notes }));

  /** Nobody can say whether the other device has it, so the owner may take it back. */
  const inDoubt = () => phase() === "handing_over" && props.reach !== "on";

  const [trying, setTrying] = createSignal(false);
  const [refused, setRefused] = createSignal<string>();
  async function tryAgain() {
    setTrying(true);
    setRefused();
    try {
      await props.onTryAgain();
    } catch (error) {
      setRefused(messageOf(error));
    }
    setTrying(false);
  }

  let height = 0;
  let growing: Animation | undefined;
  createEffect(
    on([phase, said, inDoubt, refused], ([now], before) => {
      const was = before?.[0];
      if (was === now) {
        // Words that change within a phase change the height the next one starts from.
        if (growing?.playState !== "running") height = card.offsetHeight;
        return;
      }
      growing?.cancel();
      const from = height;
      height = card.offsetHeight;
      if (was === undefined || prefersReducedMotion() || card.animate === undefined) return;
      text.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 200, easing: "ease" });
      if (shownAs[was] !== shown())
        star.animate([{ opacity: 0, scale: 0.6 }, { opacity: 1, scale: 1 }], { duration: 200, easing: EASE });
      if (from !== height)
        growing = card.animate([{ height: `${from}px` }, { height: `${height}px` }], { duration: 420, easing: EASE });
    }),
  );

  return (
    <div ref={card} class="card path-card" data-s={shown()}>
      <div class="path" style={{ "--p": props.reached }}>
        <span class="path-end" data-lit={shown() === "done" ? undefined : ""}>
          <Icon name={props.from.kind} />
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
        <For each={said().notes}>{(note) => <p>{note}</p>}</For>
        <Show when={shown() === "failed" && refused()}>
          {(why) => (
            <p class="path-refused" role="alert">
              {why()}
            </p>
          )}
        </Show>
        <Show when={shown() === "failed"}>
          <Button size="sm" disabled={trying()} onClick={() => void tryAgain()}>
            {trying() ? "Trying again…" : "Try again"}
          </Button>
        </Show>
        <Show when={inDoubt()}>
          <Button size="sm" onClick={props.onUseHere}>
            Use here again
          </Button>
        </Show>
      </div>
    </div>
  );
}

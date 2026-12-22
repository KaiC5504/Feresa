import { createMemo, createSignal, createUniqueId, For, Show } from "solid-js";
import { ChatIcon } from "../chat/icons";
import type { DeviceKind } from "../protocol/DeviceKind";
import type { Move } from "../protocol/Move";
import type { TodoStatus } from "../protocol/TodoStatus";
import type { Reach } from "../state/devices";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { PlanMark } from "../ui/PlanMark";
import { megabytes } from "./words";
import "./moves.css";

type Step = { status: TodoStatus; text: string; amount?: string };

const HAND_OVER = 2;

/** The step an arriving session is on. Without its move, as after a restart, only the letting go is left. */
function stepOf(move: Move | undefined): number {
  if (move === undefined || move.phase.type === "handing_over") return HAND_OVER;
  return move.phase.type === "starting" ? 1 : 0;
}

/** A session on its way here, in place of its chats: it starts by itself once the other device lets go. */
export function ArrivingCard(props: {
  device: string;
  kind: DeviceKind;
  move?: Move;
  /** Whether the device it comes from can be reached. */
  from: Reach;
  onTake(): void;
}) {
  const [asked, setAsked] = createSignal(false);
  const bodyId = createUniqueId();
  const step = createMemo(() => stepOf(props.move));
  const total = createMemo<number | undefined>((before) => {
    const phase = props.move?.phase;
    return phase?.type === "sending" ? phase.total : before;
  });
  const amount = () => {
    const phase = props.move?.phase;
    const all = total();
    if (all === undefined || all === 0) return undefined;
    return phase?.type === "sending" ? `${megabytes(phase.sent)} of ${megabytes(all)} MB` : `${megabytes(all)} MB`;
  };
  const status = (at: number): TodoStatus => (at < step() ? "done" : at === step() ? "in_progress" : "pending");
  const steps = (): Step[] => [
    { status: status(0), text: step() > 0 ? "The work is here" : "Receiving the work", amount: amount() },
    { status: status(1), text: step() > 1 ? "Claude can carry on" : "Checking Claude can carry on" },
    { status: status(HAND_OVER), text: `Waiting for ${props.device} to let go` },
  ];
  const stuck = () => step() === HAND_OVER && props.from !== "on";
  const foot = () => {
    if (props.from === "on") return "It starts by itself.";
    if (props.from === "off") return `${props.device} is off. This starts by itself once ${props.device} is back on.`;
    return `${props.device} is not paired with this device any more, so this cannot start by itself.`;
  };

  return (
    <div class="arriving">
      <div class="arriving-column">
        <div class="card">
          <div class="move-head">
            <Icon name={props.kind} />
            Arriving from {props.device}
          </div>
          <ul class="move-steps">
            <For each={[0, 1, HAND_OVER]}>
              {(at) => (
                <li data-s={status(at)}>
                  <PlanMark status={status(at)} />
                  <span>{steps()[at]!.text}</span>
                  <Show when={steps()[at]!.amount}>{(text) => <span class="move-amount">{text()}</span>}</Show>
                </li>
              )}
            </For>
          </ul>
          <p class="move-foot" role="status">
            {foot()}
          </p>
          <Show when={stuck()}>
            <div class="giveup">
              <button
                type="button"
                aria-expanded={asked()}
                aria-controls={asked() ? bodyId : undefined}
                onClick={() => setAsked(!asked())}
              >
                <ChatIcon name="chevron" />
                {props.device} not coming back?
              </button>
            </div>
            <Show when={asked()}>
              <div id={bodyId} class="giveup-body">
                <p>You can carry on without it. {props.device} may have newer work.</p>
                <Button kind="ghost" size="sm" onClick={props.onTake}>
                  Carry on here
                </Button>
              </div>
            </Show>
          </Show>
        </div>
      </div>
    </div>
  );
}

import { createMemo, Show } from "solid-js";
import { AnswerTime } from "./AnswerLine";
import { clock, createElapsed } from "./clock";
import { ChatIcon } from "./icons";
import type { ThreadStore } from "./threadStore";
import type { Turn } from "./turns";
import "./TurnLine.css";

const ENDED = { completed: "Worked for", stopped: "Stopped after", failed: "Failed after" };

/** Under the owner's message: how long the agent has been at it, and once it is done, the fold it is behind. */
export function TurnLine(props: { turn: Turn; store: ThreadStore; here: boolean; open: boolean; onToggle(): void }) {
  const at = (id: string) => props.store.item(id)().at_ms;
  const worked = createMemo(() => {
    const message = props.turn.message;
    const body = message === undefined ? undefined : props.store.item(message)().body;
    return body?.type === "user_message" ? body.worked : undefined;
  });
  /** The time its seconds count from while they go up. */
  const since = createMemo(() => {
    const { live, message } = props.turn;
    if (!live || !props.here || message === undefined) return undefined;
    const now = worked();
    if (now === undefined) return at(message);
    return now.since_ms === undefined ? undefined : now.since_ms - now.ms;
  });
  const ended = () => {
    const { message, last } = props.turn;
    if (message === undefined) return "Earlier steps";
    const ms = worked()?.ms ?? (last === undefined ? 0 : at(last) - at(message));
    return `${props.turn.live ? "Working for" : ENDED[worked()?.outcome ?? "completed"]} ${clock(Math.max(0, ms))}`;
  };
  const label = () => (
    <Show when={since()} fallback={<span>{ended()}</span>}>
      {(since) => {
        const elapsed = createElapsed(since);
        return <span>Working for {clock(elapsed())}</span>;
      }}
    </Show>
  );
  return (
    <div class="turn-head in-row" classList={{ "turn-ruled": !props.turn.bare }}>
      <Show when={props.turn.folds} fallback={<div class="turn-line">{label()}</div>}>
        <button type="button" class="turn-line" aria-expanded={props.open} onClick={() => props.onToggle()}>
          {label()}
          <ChatIcon name="chevron" class="turn-chevron" />
        </button>
      </Show>
      <Show when={props.turn.at}>{(at) => <AnswerTime at={at()} />}</Show>
    </div>
  );
}

import type { DeltaField } from "./DeltaField";
import type { ItemBody } from "./ItemBody";
import type { ItemId } from "./ItemId";
import type { ThreadEvent } from "./ThreadEvent";
import type { ThreadState } from "./ThreadState";

/**
 * Applies `event` to `state` by the rules of `ThreadState::apply` in crates/protocol/src/event.rs;
 * both are held to the cases in crates/protocol/tests/golden/reduce.
 * `seq` must be `state.seq + 1`; on "gap" the state is unchanged and a fresh snapshot is needed.
 * The state keeps the event's objects without copying them, since an event is applied once.
 */
export function applyEvent(
  state: ThreadState,
  seq: number,
  event: ThreadEvent,
): "ok" | "gap" | "unknown_item" {
  if (seq !== state.seq + 1) return "gap";
  state.seq = seq;
  switch (event.type) {
    case "upsert": {
      const index = indexOf(state, event.item.id);
      if (index === -1) state.items.push(event.item);
      else state.items[index] = event.item;
      return "ok";
    }
    case "text_delta": {
      const index = indexOf(state, event.item_id);
      const item = index === -1 ? undefined : state.items[index];
      if (item === undefined || !appendDelta(item.body, event.field, event.text)) {
        return "unknown_item";
      }
      return "ok";
    }
    case "turn_started":
    case "turn_ended":
      return "ok";
    case "status":
      state.status = event.status;
      return "ok";
    case "meta":
      state.meta = event.meta;
      return "ok";
  }
}

function indexOf(state: ThreadState, id: ItemId): number {
  // Searched from the end: updates and deltas almost always target the newest items.
  for (let i = state.items.length - 1; i >= 0; i--) {
    if (state.items[i]?.id === id) return i;
  }
  return -1;
}

/** Appends `text` to the string `field` names in `body`; false if `body` has no such string. */
function appendDelta(body: ItemBody, field: DeltaField, text: string): boolean {
  if (field === "text" && (body.type === "assistant_text" || body.type === "thinking")) {
    body.text += text;
    return true;
  }
  if (field === "output" && body.type === "tool_step") {
    if (body.result === undefined) {
      body.result = { type: "command", output: text, truncated: false };
      return true;
    }
    if (body.result.type === "command") {
      body.result.output += text;
      return true;
    }
  }
  return false;
}
